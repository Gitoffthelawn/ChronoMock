//! Self-detach: let go of the target when the core vanishes.
//!
//! The core writes its PID into the control block - we open a SYNCHRONIZE handle to it.
//! On the first time call we spawn a watcher that blocks on that handle. When the core
//! dies (clean end, crash, or kill -9) the OS signals it, we flip DETACHED, and the
//! target is let go: the wall clock and the zone return to the real ones, and the
//! duration axes carry on at rate 1 from where they stood (`RELEASED`), because handing
//! back the real value there would rewind them (untouchable rule 3, measured 2026-09-24).

use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use chrono_ctl::{Ctl, read_ended};
use chrono_ctl::inject::STILL_ACTIVE_CODE;
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, Thread32First, Thread32Next, THREADENTRY32,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
use windows::Win32::System::Threading::{
    CreateThread, ExitProcess, GetCurrentProcessId, GetCurrentThread, GetCurrentThreadId,
    GetExitCodeProcess, GetExitCodeThread, GetThreadTimes, INFINITE, OpenThread, THREAD_CREATION_FLAGS,
    THREAD_QUERY_LIMITED_INFORMATION, THREAD_SYNCHRONIZE,
};
use windows::core::s;

use crate::log;
use crate::block::{CORE_PID, ctl_ptr, DETACHED, still_ours};
use crate::clock::ft_to_i64;
use crate::duration::release_duration_axes;
use crate::late::{late_pending, late_scan};
use crate::notify::{after_let_go, after_let_go_thread};
use crate::waits::{wait_any_raw, WAIT_OBJECT_0_CODE, wait_raw, WAIT_TIMEOUT_CODE};

/// A SYNCHRONIZE handle to the core process, which the watcher waits on.
static CORE_HANDLE: OnceLock<usize> = OnceLock::new();

static WATCHER_STARTED: AtomicBool = AtomicBool::new(false);
/// The program's main thread, opened in `install` to be waited on and asked how it ended, and never closed.
/// Unset when it could not be found or opened, and the watcher then waits on the core alone.
static MAIN_THREAD: OnceLock<usize> = OnceLock::new();

/// How long the watcher sleeps between two looks, while a target is still starting up.
///
/// The interval is a compromise with two sides that pull opposite ways, and both were measured rather
/// than guessed. Short is better for COVERAGE: everything the target calls before the hook lands runs
/// on the real clock, and on `timeGetTime` that window ends in a JUMP, because the channel rejoins the
/// shared duration base - which under x60 had drifted 138 694 ms from the real one after ~2 s. Long is
/// better for COST: this is a thread inside somebody else's application, and every wake-up is charged
/// to them for the whole session.
///
/// Hence two speeds instead of one number - though the measurement that settled them also said the
/// interval is NOT what dominates, and that is worth writing down rather than implying otherwise.
/// A flat 100 ms lost 7 calls out of 101, identically across three runs. Dropping to 20 ms - five
/// times as often - moved it to 4-10, which is not a win. What actually moved it was giving the
/// WATCHER a head start: the thread is spawned lazily from the first detour, so a target that loads
/// its modules before touching any covered channel pays for the thread's creation as well, and
/// letting it exist first took the loss to a steady 4-5.
///
/// So the floor is roughly 60-100 ms and it is scheduling, not sleeping. The fast interval is still
/// worth its cost for a DIFFERENT case than the one the probe exercises: a module pulled in minutes
/// into a session, long after the watcher exists, where the interval is the only thing between the
/// module and the hook.
const LATE_POLL_FAST_MS: u32 = 20;

/// The first interval after the startup burst is over. It doubles from here up to
/// [`LATE_POLL_CEILING_MS`].
const LATE_POLL_SLOW_MS: u32 = 250;

/// The longest interval, kept for the rest of the session once reached (R5, WY13). A target that never
/// loads one of the late modules - a console program never loads user32 - looks for it as long as the
/// session lasts, and at a flat 250 ms that was four wake-ups a second for hours. The price is a module
/// pulled in late being hooked up to a second after it arrives instead of a quarter, a window the
/// audit already reports, since its counts are floors.
const LATE_POLL_CEILING_MS: u32 = 1_000;

/// How many fast looks before backing off - 100 x 20 ms covers the first two seconds of the target's
/// life. A target that pulls in a module later than that (a plugin loaded on demand) is still picked
/// up, just at the backed-off interval, where a wake-up costs at most four a second instead of fifty.
const LATE_FAST_TRIES: u32 = 100;

/// How long the watcher waits before its next look for a late module, after `tries` looks: the fast
/// interval through the startup burst, then 250, 500 and 1 000 ms, and the ceiling from there on.
fn late_poll_interval(tries: u32) -> u32 {
    let Some(slow) = tries.checked_sub(LATE_FAST_TRIES) else {
        return LATE_POLL_FAST_MS;
    };
    // The shift is capped, so it cannot overflow however long the session runs.
    LATE_POLL_SLOW_MS.saturating_mul(1 << slow.min(4)).min(LATE_POLL_CEILING_MS)
}

/// Watch the core AND look for modules that arrive after `DllMain`.
///
/// These two jobs share one loop rather than one thread each, because they are the same wait: the
/// watcher already blocks on the core's handle, and a bounded wait on that handle is both "has the
/// core died" and "time to look again". A second thread in the target would buy nothing and cost a
/// stack.
///
/// The loop degenerates to the original INFINITE block as soon as `late_scan` reports nothing left to
/// settle, which for a target whose modules were all present at `DllMain` is the FIRST look - so that
/// case pays no timed wait at all. A target that never loads one of them keeps looking for the whole
/// session, backing off to one look a second (`late_poll_interval`).
///
/// The same wait takes in the program's main thread. The watcher is a thread of the program's process,
/// and Windows ends a process when its last thread ends, so a program that ends by returning from its
/// entry point, without `ExitProcess`, would run on as long as the session did, with the session waiting
/// for it to end (measured on a program built that way: until the timeout). Once the main thread has
/// ended, the watcher asks whether it is the last thread left, and when it is, it ends the process with
/// the main thread's code (`let_program_end`). Until then it asks again at the late interval, which a
/// program that ends its main thread first and lives on in its other threads pays once a second.
unsafe extern "system" fn watcher_proc(_p: *mut c_void) -> u32 { unsafe {
    // The code the program's main thread ended with, once it has.
    let mut main_ended_with: Option<u32> = None;
    if let Some(&h) = CORE_HANDLE.get() {
        let handle = HANDLE(h as *mut c_void);
        let mut main = MAIN_THREAD.get().map(|&m| HANDLE(m as *mut c_void));
        let mut tries: u32 = 0;
        let mut said = false;
        loop {
            // Look FIRST, wait second. The watcher is spawned from the first detour, which for most
            // targets fires before `main` - so by the time the loop is running the modules a target
            // pulls in early may already be there, and sleeping before the first look would hand
            // back a whole interval for nothing.
            late_scan();
            let polling = late_pending() || main_ended_with.is_some();
            let interval = if polling { late_poll_interval(tries) } else { INFINITE };
            tries = tries.saturating_add(1);
            let mut result = match main {
                Some(m) => wait_any_raw(&[handle, m], interval),
                None => wait_raw(handle, interval),
            };
            if let Some(m) = main
                && matches!(result, WAIT_SECOND_OBJECT_CODE | WAIT_FAILED_CODE)
            {
                // The main thread ended, or the two-object wait failed: the core alone from here, and
                // the core's own state is read on the next wait, not from this one.
                main = None;
                if result == WAIT_SECOND_OBJECT_CODE {
                    main_ended_with = thread_exit_code(m);
                }
                result = WAIT_TIMEOUT_CODE;
            }
            if let Some(code) = main_ended_with
                && last_thread_left()
            {
                let_program_end(code);
            }
            match read_core_wait(result, || core_exit_code(handle)) {
                CoreWait::Running => {}
                CoreWait::Gone => break, // detach, and install nothing more
                CoreWait::Failed => {
                    if !said {
                        log("[chrono_hook] a wait on the core failed while the core runs - watching on");
                        said = true;
                    }
                    pause_watcher(WATCH_RETRY_MS);
                }
            }
        }
    }
    release_duration_axes();
    DETACHED.store(true, Ordering::SeqCst);
    // The program goes back to the real clock, its C runtimes to this machine's zone, which they read again
    // now that the zone channel answers with it, and its windows hear that the time changed. This thread is
    // the hook's own and holds no lock.
    after_let_go();
    // The process's code if the program's threads ended while the core went, and this one is the last.
    main_ended_with.unwrap_or(0)
}}

/// `WAIT_OBJECT_0 + 1` as the raw value the two-object wait returns: the program's main thread ended.
const WAIT_SECOND_OBJECT_CODE: u32 = 1;

/// `WAIT_FAILED` as the raw value a wait returns.
const WAIT_FAILED_CODE: u32 = u32::MAX;

/// The code thread `thread` ended with, or `None` when the handle cannot say.
fn thread_exit_code(thread: HANDLE) -> Option<u32> {
    let mut code: u32 = 0;
    unsafe { GetExitCodeThread(thread, &mut code) }.ok().map(|()| code)
}

/// `ThreadAmILastThread`, the class of `NtQueryInformationThread` that answers whether the calling thread
/// is the last one in its process (phnt `ntpsapi.h`). The system's own way to end a process with its last
/// thread asks the same.
const THREAD_AM_I_LAST_THREAD: u32 = 12;

/// `NtQueryInformationThread` as ntdll exports it: the thread, the class, the buffer and its size, and
/// where the size written goes.
type NtQueryInformationThreadFn = unsafe extern "system" fn(HANDLE, u32, *mut c_void, u32, *mut u32) -> i32;

/// Whether the thread running this is the last one left in its process. `false` when the system cannot be
/// asked, which leaves the program running, as it did before the watcher asked at all.
fn last_thread_left() -> bool {
    unsafe {
        let Some(query) =
            GetModuleHandleA(s!("ntdll.dll")).ok().and_then(|ntdll| GetProcAddress(ntdll, s!("NtQueryInformationThread")))
        else {
            return false;
        };
        let query = std::mem::transmute::<unsafe extern "system" fn() -> isize, NtQueryInformationThreadFn>(query);
        let mut last: u32 = 0;
        let asked = query(
            GetCurrentThread(),
            THREAD_AM_I_LAST_THREAD,
            (&raw mut last).cast(),
            size_of::<u32>() as u32,
            std::ptr::null_mut(),
        );
        asked >= 0 && last != 0
    }
}

/// End the process for a program whose own threads are all gone, the main thread with `code`, as Windows
/// ends it when its last thread ends. Through `ExitProcess`, so the libraries are told the process is
/// ending, this one among them, which marks the exit for the core as for any other.
///
/// The code is the main thread's, where Windows gives the code of the thread that ended last. The two
/// differ only for a program whose main thread ended before its other threads, and the code of those is
/// not known here.
fn let_program_end(code: u32) -> ! {
    log("[chrono_hook] the program's threads have all ended - ending its process with its main thread's code");
    unsafe { ExitProcess(code) }
}

/// How long the watcher pauses after a wait that failed while the core was still running, before it
/// waits again. Long enough not to spin on a handle that keeps failing, short against a session.
const WATCH_RETRY_MS: u32 = 100;

/// What one wait on the core's handle says about the core (R4-N6).
#[derive(Debug, PartialEq, Eq)]
enum CoreWait {
    /// The interval ran out and the core is still there.
    Running,
    /// The core is gone: its handle was signalled, or the wait failed and nothing shows it running.
    Gone,
    /// The wait failed, yet the core's exit code says it is still running.
    Failed,
}

/// Read one wait on the core. Every result but a timeout used to count as the core's death, a FAILED
/// wait included, so a single failure let the target go back to the real clock under a session that
/// was still running. A failure now asks the core's exit code through the same handle, and only a core
/// that has one - or that cannot be asked - is gone.
fn read_core_wait(result: u32, exit_code: impl FnOnce() -> Option<u32>) -> CoreWait {
    match result {
        WAIT_TIMEOUT_CODE => CoreWait::Running,
        WAIT_OBJECT_0_CODE => CoreWait::Gone,
        _ if exit_code() == Some(STILL_ACTIVE_CODE) => CoreWait::Failed,
        _ => CoreWait::Gone,
    }
}

/// The core's exit code, or `None` when the handle cannot say. `STILL_ACTIVE_CODE` while it runs.
fn core_exit_code(handle: HANDLE) -> Option<u32> {
    let mut code: u32 = 0;
    unsafe { GetExitCodeProcess(handle, &mut code) }.ok().map(|()| code)
}

/// Pause the watcher for `ms` without a `Sleep`, which the hook counts and scales as the application's
/// own under `--scale-duration`. A wait on this thread's own handle cannot be signalled while the thread
/// runs, so it times out after `ms`, and `wait_raw` keeps it out of the audit.
fn pause_watcher(ms: u32) {
    unsafe {
        let _ = wait_raw(GetCurrentThread(), ms);
    }
}

/// Spawn the watcher once, lazily - NOT from DllMain, to stay clear of the loader lock.
fn ensure_watcher() {
    // Relaxed load first, and it is the hot path that pays for it. `detached()` calls this on nearly
    // every detour - every clock read, every scaled wait, every timer arm, though not the waits that are
    // only counted (`enter_observed_wait`) - and `compare_exchange` emits a LOCKED
    // read-modify-write whether or not it succeeds. So the one-time setup below was charging a bus
    // lock to the hottest path this product has, forever, to re-learn a fact settled once.
    //
    // A relaxed read is enough because nothing is published alongside the flag (the watcher's own
    // result travels through DETACHED), and it only goes back down after a failed start, below. Both
    // ways of racing are harmless - a stale `false` falls through to the CAS, which then fails exactly
    // as it does today, and a `true` means some thread already won, or is trying and will put the flag
    // down for a later call if it fails.
    if WATCHER_STARTED.load(Ordering::Relaxed) {
        return;
    }
    start_watcher();
}

/// The rest of `ensure_watcher`, out of line: it runs once per process (or a few times after a failed
/// start), and keeping it apart keeps the check above small enough to stay inside every detour. The
/// retry grew this part, and with it in the same function a hooked clock read measured about 1.5 ns
/// dearer than on main - after the split, 0.25 ns (median of six pairs of 200 million reads,
/// tools/probes/r4-6/hotpath.ps1, alternating builds).
#[cold]
#[inline(never)]
fn start_watcher() {
    if let Some(&core) = CORE_HANDLE.get()
        && WATCHER_STARTED
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    {
        if over_at_first_look(HANDLE(core as *mut c_void)) {
            // What the watcher would do the moment it woke, done before this call returns, because the
            // caller reads `DETACHED` next. No thread: there is no core left to wait on, and a session
            // that is over installs nothing more (`watcher_proc`).
            release_duration_axes();
            DETACHED.store(true, Ordering::SeqCst);
            // The C runtimes read this machine's zone again and the windows hear the time changed as well,
            // on a thread of their own: this is a detour's path, where the runtime's locks have no place.
            if let Ok(h) =
                unsafe { CreateThread(None, 0, Some(after_let_go_thread), None, THREAD_CREATION_FLAGS(0), None) }
            {
                let _ = unsafe { CloseHandle(h) };
            }
            return;
        }
        unsafe {
            match CreateThread(None, 0, Some(watcher_proc), None, THREAD_CREATION_FLAGS(0), None) {
                Ok(h) => {
                    let _ = CloseHandle(h);
                }
                Err(_) => {
                    // The flag used to stay up after a failed start, so a process whose watcher never
                    // ran was never let go - it stayed on the session's clock after the session, and
                    // counted into the next one's slot (R4-N6). A later detour tries again, a bounded
                    // number of times, so a process that cannot start threads does not pay for the
                    // attempt on every clock read. A literal message: this runs on a detour's path.
                    log("[chrono_hook] could not start the watcher on the core - a later call tries again");
                    let failures = WATCHER_FAILURES.fetch_add(1, Ordering::SeqCst).saturating_add(1);
                    if watcher_start_again(failures) {
                        WATCHER_STARTED.store(false, Ordering::SeqCst);
                    }
                }
            }
        }
    }
}

/// How many times a watcher that failed to start is tried again. Each try is one `CreateThread` on some
/// detour's path, and a process that cannot create one thread rarely can a few calls later - but a
/// transient failure deserves more than the single chance it used to get.
const WATCHER_START_TRIES: u32 = 16;

/// Failed starts of the watcher so far.
static WATCHER_FAILURES: AtomicU32 = AtomicU32::new(0);

/// Whether a watcher that has failed to start `failures` times gets another try.
fn watcher_start_again(failures: u32) -> bool {
    failures < WATCHER_START_TRIES
}

/// Has the core vanished? Also lazily starts the watcher on the first call.
pub(crate) fn detached() -> bool {
    ensure_watcher();
    DETACHED.load(Ordering::SeqCst)
}

/// Whether the block says the session this process joined is over: it carries the end mark, or it names
/// another session. The mark comes first, because after an ordered end the block keeps naming this
/// session until a new core takes it over, so `still_ours` alone reads "running" for as long as the
/// watcher has not woken.
fn block_says_over(ended: bool, ours: impl FnOnce() -> bool) -> bool {
    ended || !ours()
}

/// Whether the session this process joined is over, as far as it can tell right now: the watcher saw its
/// core go, or the block says so. Asked before a child is followed, so a process the session left running
/// starts its children as it would without us (R4-W2).
pub(crate) fn session_over() -> bool {
    if detached() {
        return true;
    }
    match ctl_ptr() {
        Some(p) => {
            let p = p as *const Ctl;
            block_says_over(unsafe { read_ended(p) }, || still_ours(p))
        }
        None => true,
    }
}

/// Whether the session is over at the moment this process first reaches for its watcher, which it does
/// from its first detour, not when it joins (`ensure_watcher`). A process that touches no detour while
/// its session runs therefore starts the watcher only after the end - and until that new thread had run,
/// every read came back on the session's clock: measured on a probe that read no clock while its session
/// ran, five reads in a row after the end at the session's date (`tools/probes/r4-6`, case M1).
fn over_at_first_look(core: HANDLE) -> bool {
    let block_over = match ctl_ptr() {
        Some(p) => {
            let p = p as *const Ctl;
            block_says_over(unsafe { read_ended(p) }, || still_ours(p))
        }
        None => true,
    };
    block_over || read_core_wait(unsafe { wait_raw(core, 0) }, || core_exit_code(core)) == CoreWait::Gone
}

/// The id of this process's main thread: the oldest of its threads but the one running this, because the
/// main thread is created with the process and every other thread after it. `None` when the threads
/// cannot be listed, or when the creation time of one of them cannot be read: that one could be the main
/// thread, and the oldest of the rest would then be another thread, whose end the watcher would take for
/// the program's and whose queue the zone read would go to. Without an id the watcher waits on the core
/// alone and the zone read is reported as not made, which is the safe direction. A thread that ended
/// between the listing and the question counts as unreadable too.
///
/// # Safety
/// Called from `install` only.
unsafe fn main_thread_id() -> Option<u32> { unsafe {
    let pid = GetCurrentProcessId();
    let own = GetCurrentThreadId();
    let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0).ok()?;
    let mut entry = THREADENTRY32 { dwSize: size_of::<THREADENTRY32>() as u32, ..Default::default() };
    let mut oldest: Option<(u64, u32)> = None;
    let mut unreadable = false;
    let mut listed = Thread32First(snapshot, &mut entry).is_ok();
    while listed {
        if entry.th32OwnerProcessID == pid && entry.th32ThreadID != own {
            match thread_created(entry.th32ThreadID) {
                Some(created) if oldest.is_none_or(|(at, _)| created < at) => {
                    oldest = Some((created, entry.th32ThreadID));
                }
                Some(_) => {}
                None => unreadable = true,
            }
        }
        listed = Thread32Next(snapshot, &mut entry).is_ok();
    }
    let _ = CloseHandle(snapshot);
    if unreadable { None } else { oldest.map(|(_, id)| id) }
}}

/// Remember the session this process joined and what its watcher waits on: the core's pid, which
/// `still_ours` compares on every anchor read (R2-S6), the core's handle, and the program's main thread,
/// opened to be waited on and asked how it ended (`watcher_proc`). The watcher reads them once, when it
/// starts, so they are set before any detour can start it. The main thread's id is handed back for the
/// zone read queued on it, which needs another right and opens its own handle.
///
/// # Safety
/// Called from `install` only, with the core's handle when one was opened.
pub(crate) unsafe fn remember_core_and_main_thread(core_pid: u32, core: Option<HANDLE>) -> Option<u32> { unsafe {
    let _ = CORE_PID.set(core_pid);
    if let Some(h) = core {
        let _ = CORE_HANDLE.set(h.0 as usize);
    }
    let main = main_thread_id();
    if let Some(thread) = main.and_then(|id| OpenThread(THREAD_SYNCHRONIZE | THREAD_QUERY_LIMITED_INFORMATION, false, id).ok()) {
        let _ = MAIN_THREAD.set(thread.0 as usize);
    }
    main
}}

/// When thread `id` was created, in FILETIME units, or `None` when it cannot be read.
///
/// # Safety
/// Called from `main_thread_id` only, inside `install`.
unsafe fn thread_created(id: u32) -> Option<u64> { unsafe {
    let thread = OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, id).ok()?;
    let (mut created, mut exited, mut kernel, mut user) =
        (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    let read = GetThreadTimes(thread, &mut created, &mut exited, &mut kernel, &mut user).is_ok();
    let _ = CloseHandle(thread);
    read.then(|| ft_to_i64(created) as u64)
}}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::WAIT_FAILED;

    /// A failed wait is not the core's death while the core's exit code says it runs (R4-N6). Only a
    /// signalled handle, or a failure the exit code cannot explain, lets the process go.
    #[test]
    fn only_a_signalled_core_or_one_that_cannot_be_asked_is_gone() {
        let no_question = || -> Option<u32> { panic!("a wait that answered needs no exit code") };
        assert_eq!(read_core_wait(WAIT_TIMEOUT_CODE, no_question), CoreWait::Running);
        assert_eq!(read_core_wait(WAIT_OBJECT_0_CODE, no_question), CoreWait::Gone);
        assert_eq!(read_core_wait(WAIT_FAILED.0, || Some(STILL_ACTIVE_CODE)), CoreWait::Failed);
        assert_eq!(read_core_wait(WAIT_FAILED.0, || Some(0)), CoreWait::Gone);
        assert_eq!(read_core_wait(WAIT_FAILED.0, || None), CoreWait::Gone);
    }

    /// A block is over when it carries the end mark or names another session. The mark answers alone,
    /// because after an ordered end the block still names this session until a new core takes it over.
    #[test]
    fn a_block_with_the_end_mark_or_another_sessions_name_is_over() {
        assert!(!block_says_over(false, || true), "a live block of this session read as over");
        assert!(block_says_over(true, || true), "an ended block still naming this session read as running");
        assert!(block_says_over(false, || false), "a block naming another session read as running");
    }

    /// The late scan looks fast through the startup burst, then backs off to a ceiling and stays
    /// there, so a module that never arrives costs one wake-up a second rather than four (R5, WY13).
    #[test]
    fn the_late_scan_backs_off_to_one_look_a_second() {
        assert_eq!(late_poll_interval(0), LATE_POLL_FAST_MS);
        assert_eq!(late_poll_interval(LATE_FAST_TRIES - 1), LATE_POLL_FAST_MS);
        let backed_off: Vec<u32> = (LATE_FAST_TRIES..LATE_FAST_TRIES + 5).map(late_poll_interval).collect();
        assert_eq!(backed_off, [250, 500, 1_000, 1_000, 1_000]);
        assert_eq!(late_poll_interval(u32::MAX), LATE_POLL_CEILING_MS, "a long session overflowed the back-off");
    }

    /// A watcher that failed to start gets more chances than the one it had, and not endless ones.
    #[test]
    fn a_watcher_that_failed_to_start_is_tried_again_a_bounded_number_of_times() {
        assert!(watcher_start_again(1), "one failure ended the attempts, as before R4-N6");
        assert!(watcher_start_again(WATCHER_START_TRIES - 1));
        assert!(!watcher_start_again(WATCHER_START_TRIES), "the attempts never end");
    }

    /// The watcher's pause is a wait on its own thread's handle, which nothing signals while the thread
    /// runs - so it lasts the full interval rather than returning at once and spinning.
    #[test]
    fn the_watcher_pause_lasts_its_interval() {
        let started = std::time::Instant::now();
        pause_watcher(40);
        let waited = started.elapsed();
        assert!(waited >= std::time::Duration::from_millis(30), "the pause returned after {waited:?}");
    }
}
