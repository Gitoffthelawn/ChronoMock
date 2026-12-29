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
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Threading::{
    CreateThread, ExitProcess, GetExitCodeProcess, INFINITE, OpenThread, THREAD_CREATION_FLAGS,
    THREAD_QUERY_LIMITED_INFORMATION, THREAD_SYNCHRONIZE,
};

use crate::log;
use crate::block::{CORE_PID, ctl_ptr, DETACHED, joined_as, still_ours};
use crate::change::Changes;
use crate::clock::{real_quit, session_clocks};
use crate::duration::release_duration_axes;
use crate::follow::{let_timers_go, settle_windows};
use crate::late::{late_pending, late_scan};
use crate::notify::{tell_running_program, tell_running_program_thread};
use crate::threads::{main_thread_id, program_left, trust_thread_flags, Left, ThreadEnd, Threads};
use crate::waits::{pause, wait_any_raw, WAIT_OBJECT_0_CODE, wait_raw, WAIT_TIMEOUT_CODE};

/// A SYNCHRONIZE handle to the core process, which the watcher waits on.
static CORE_HANDLE: OnceLock<usize> = OnceLock::new();

/// The core process, to be waited on: signalled for good once it is gone. `None` when it could not be opened.
pub(crate) fn core_handle() -> Option<HANDLE> {
    CORE_HANDLE.get().map(|&core| HANDLE(core as *mut c_void))
}

static WATCHER_STARTED: AtomicBool = AtomicBool::new(false);
/// The program's main thread, opened in `install` to be waited on and asked how it ended. The watcher takes
/// it over when it starts. Unset when it could not be found or opened, and the watcher then waits on the
/// core alone.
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
/// The loop settles into one long wait as soon as `late_scan` reports nothing left to settle, which for a
/// target whose modules were all present at `DllMain` is the FIRST look. A target that never loads one of
/// them keeps looking for the whole session, backing off to one look a second (`late_poll_interval`).
///
/// The same wait hears that the session jumped or changed speed, and this thread then sets the application's
/// running timers again (`Changes::take_in`, ADR-36). It looks for a change by itself every ten seconds as
/// well, because a wake-up can be missed (`LOOK_ANYWAY_MS`). A window timer half-way through its period takes
/// two steps, so for a moment after a change the wait is a shorter one (`settle_windows`).
///
/// The same wait takes in the program: its main thread, and once that has ended, its other threads one after
/// another (`Program`). The watcher is a thread of the program's process, and Windows ends a process when its last
/// thread ends, so a program that ends by returning from its entry point, without `ExitProcess`, would run
/// on as long as the session did, with the session waiting for it to end (measured on a program built that
/// way: until the timeout). When nothing of the program is left, the watcher ends the process as Windows
/// would have (`let_program_end`).
unsafe extern "system" fn watcher_proc(_p: *mut c_void) -> u32 { unsafe {
    let main_thread = MAIN_THREAD.get().map(|&m| HANDLE(m as *mut c_void));
    let mut program = Program { threads: Threads::new(main_thread), ended: None };
    let mut changes = Changes::since_joining();
    if joined_as().running {
        // The program has been on the real clock until now, and a date it showed or a zone its C runtime read
        // is the real one (ADR-40).
        tell_running_program();
    }
    if let Some(handle) = core_handle() {
        let mut tries: u32 = 0;
        let mut said = false;
        loop {
            // Look FIRST, wait second. The watcher is spawned from the first detour, which for most
            // targets fires before `main` - so by the time the loop is running the modules a target
            // pulls in early may already be there, and sleeping before the first look would hand
            // back a whole interval for nothing.
            late_scan();
            changes.take_in();
            let polling = (late_pending() || program.asking()).then(|| late_poll_interval(tries));
            let interval = shortest(changes.poll_ms(), [polling, settle_windows(session_clocks).map(whole_ms)]);
            tries = tries.saturating_add(1);
            let thread = program.threads.first();
            let mut result = wait_for_news(handle, thread, &mut changes, interval);
            if result == WAIT_CHANGE_CODE {
                if !changes.take_in() {
                    // The event stands and nothing changed: it is another session's by now. The core of this
                    // one is gone then, which the next wait says. The pause keeps this from spinning.
                    pause(SPURIOUS_PAUSE_MS);
                }
                result = WAIT_TIMEOUT_CODE;
            } else if program.after_wait(result) {
                program.look();
            }
            if thread.is_some() && matches!(result, WAIT_SECOND_OBJECT_CODE | WAIT_FAILED_CODE) {
                // The thread ended, or a wait that took it in failed: the core's own state is read on the
                // next wait, not from this one.
                result = WAIT_TIMEOUT_CODE;
            }
            match read_core_wait(result, || core_exit_code(handle)) {
                CoreWait::Running => {}
                CoreWait::Gone => break, // detach, and install nothing more
                CoreWait::Failed => {
                    if !said {
                        log("[chrono_hook] a wait on the core failed while the core runs - watching on");
                        said = true;
                    }
                    pause(WATCH_RETRY_MS);
                }
            }
        }
    }
    // What the session's clocks said last, which the timers still running are to be set by.
    let last = changes.last_clocks();
    release_duration_axes();
    DETACHED.store(true, Ordering::SeqCst);
    let_timers_go(|| last.map(|last| last.let_go(real_quit())));
    // The program goes back to the real clock, its C runtimes to this machine's zone, which they read again
    // now that the zone channel answers with it, and its windows hear that the time changed. This thread is
    // the hook's own and holds no lock.
    tell_running_program();
    // The process's code if the program's threads ended while the core went, and this one is the last.
    program.code()
}}

/// Wait for the core to go, for the program's `thread` to end and for the session's clock to change, whichever
/// comes first. Answers what a wait on the first two would, or `WAIT_CHANGE_CODE`.
///
/// # Safety
/// `core` and `thread` must be handles to wait on.
unsafe fn wait_for_news(core: HANDLE, thread: Option<HANDLE>, changes: &mut Changes, interval: u32) -> u32 { unsafe {
    let change = changes.next();
    let result = match (thread, change) {
        (Some(thread), Some(change)) => wait_any_raw(&[core, thread, change], interval),
        (Some(thread), None) => wait_any_raw(&[core, thread], interval),
        (None, Some(change)) => match wait_any_raw(&[core, change], interval) {
            WAIT_SECOND_OBJECT_CODE => WAIT_CHANGE_CODE,
            other => other,
        },
        (None, None) => wait_raw(core, interval),
    };
    if result == WAIT_FAILED_CODE
        && let Some(change) = change
        && wait_raw(change, 0) == WAIT_FAILED_CODE
    {
        // The event is the one that no longer answers, so the core and the thread are waited on without it.
        changes.go_deaf();
        return WAIT_TIMEOUT_CODE;
    }
    result
}}

/// The shortest of the waits asked for, and no longer than `longest`.
fn shortest(longest: u32, waits: [Option<u32>; 2]) -> u32 {
    waits.into_iter().flatten().fold(longest, u32::min)
}

/// A real time (100 ns) in whole milliseconds, rounded up so the wait is not over before it.
fn whole_ms(time: i64) -> u32 {
    u32::try_from(time.saturating_add(9_999) / 10_000).unwrap_or(INFINITE - 1)
}

/// What the watcher knows of the program whose process it is in.
///
/// It waits on one thread of the program at a time and holds the others it found with it, so a program that
/// ends its main thread first and lives on in its other threads has the machine's threads listed again only
/// when all of those have ended. Holding them is also what tells which of them ended last. How a thread
/// ended that started after one listing and was gone before the next is not known.
struct Program {
    /// The threads that ran when the program was last looked at, less those that have ended since.
    threads: Threads,
    /// How the last thread to end did, once one has.
    ended: Option<ThreadEnd>,
}

impl Program {
    /// Whether a thread waited on has ended and what is left of the program is still to be found out.
    fn asking(&self) -> bool {
        self.threads.first().is_none() && self.ended.is_some()
    }

    /// Take in the result of one wait. `true` when it is time to look at what is left of the program: at
    /// once when its main thread ends, which is how a program without `ExitProcess` ends, and after one
    /// interval from there on, so threads that come and go do not have the machine's threads listed without
    /// a pause.
    fn after_wait(&mut self, result: u32) -> bool {
        match result {
            WAIT_TIMEOUT_CODE => self.asking(),
            WAIT_SECOND_OBJECT_CODE => {
                let main_thread = self.ended.is_none();
                self.ended = ThreadEnd::later(self.ended, self.threads.take_ended());
                main_thread && self.asking()
            }
            WAIT_FAILED_CODE => {
                // A program can close a handle that is not its own by mistake, and the number then stands for
                // something else of the program's. So the handle is let be: closing it could take that away.
                self.threads.forget_first();
                false
            }
            _ => false,
        }
    }

    /// Look at what is left of the program, and end its process when that is nothing.
    fn look(&mut self) {
        match program_left(&mut self.threads) {
            Left::Nothing => let_program_end(self.code()),
            Left::Runs | Left::Unsure => {}
        }
    }

    /// The code Windows would end the process with: the one its last thread ended with.
    fn code(&self) -> u32 {
        self.ended.map_or(0, |end| end.code)
    }
}

/// `WAIT_OBJECT_0 + 1` as the raw value the wait returns: the program's thread ended.
const WAIT_SECOND_OBJECT_CODE: u32 = 1;

/// `WAIT_OBJECT_0 + 2`: the session's clock changed.
const WAIT_CHANGE_CODE: u32 = 2;

/// How long the watcher pauses when it was woken for a change that is not there.
const SPURIOUS_PAUSE_MS: u32 = 50;

/// `WAIT_FAILED` as the raw value a wait returns.
const WAIT_FAILED_CODE: u32 = u32::MAX;

/// End the process for a program whose own threads are all gone, the last one with `code`, as Windows ends
/// it when its last thread ends and with the same code. Through `ExitProcess`, so the libraries are told
/// the process is ending, this one among them, which marks the exit for the core as for any other.
fn let_program_end(code: u32) -> ! {
    log("[chrono_hook] the program's threads have all ended - ending its process with the last one's code");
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

/// Spawn the watcher once, lazily - NOT from DllMain, to stay clear of the loader lock. The exception is a
/// program that was running before the hook came (`install`): it may sit in one wait and read no clock for
/// hours, and somebody has to tell it about its new date. The new thread starts once the loader lock is
/// free, and nothing under the lock waits for it.
pub(crate) fn ensure_watcher() {
    // Relaxed load first, and it is the hot path that pays for it. `detached()` calls this on nearly
    // every detour - every clock read, every scaled wait, every timer arm, though not the waits that are
    // only counted (`enter_object_wait`) - and `compare_exchange` emits a LOCKED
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
    if let Some(core) = core_handle()
        && WATCHER_STARTED
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    {
        if over_at_first_look(core) {
            // What the watcher would do the moment it woke, done before this call returns, because the
            // caller reads `DETACHED` next. No thread: there is no core left to wait on, and a session
            // that is over installs nothing more (`watcher_proc`).
            release_duration_axes();
            DETACHED.store(true, Ordering::SeqCst);
            // The C runtimes read this machine's zone again and the windows hear the time changed as well,
            // on a thread of their own: this is a detour's path, where the runtime's locks have no place.
            if let Ok(h) =
                unsafe { CreateThread(None, 0, Some(tell_running_program_thread), None, THREAD_CREATION_FLAGS(0), None) }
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
        trust_thread_flags(thread);
        let _ = MAIN_THREAD.set(thread.0 as usize);
    }
    main
}}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::WAIT_FAILED;
    use windows::Win32::System::Threading::{
        GetExitCodeThread, ResumeThread, THREAD_CREATE_SUSPENDED, WaitForSingleObject,
    };

    unsafe extern "system" fn ends_with(code: *mut c_void) -> u32 {
        code as usize as u32
    }

    /// A thread of this process that ends with `code` once it is let run.
    fn held_thread(code: u32) -> HANDLE {
        let with = Some(code as usize as *const c_void);
        let thread = unsafe { CreateThread(None, 0, Some(ends_with), with, THREAD_CREATE_SUSPENDED, None) };
        thread.expect("a thread can be started")
    }

    /// Lets `thread` run to its end.
    fn end(thread: HANDLE) {
        unsafe { ResumeThread(thread) };
        assert_eq!(unsafe { WaitForSingleObject(thread, 10_000) }.0, WAIT_OBJECT_0_CODE);
    }

    /// A thread of this process that has ended with `code`.
    fn ended_thread(code: u32) -> HANDLE {
        let thread = held_thread(code);
        end(thread);
        thread
    }

    /// What is known of a program: whether a thread of it is held, and the code it would end with.
    fn known(program: &Program) -> (bool, Option<u32>) {
        (program.threads.first().is_some(), program.ended.map(|end| end.code))
    }

    /// A program whose main thread ends is looked at once, and one that lives on in other threads after an
    /// interval each time one of them ends, so threads that come and go cost one look per interval. The code
    /// is the last thread's, which is the one Windows gives a process whose last thread ends.
    #[test]
    fn the_program_is_looked_at_when_its_thread_ends_and_keeps_the_last_threads_code() {
        let mut program = Program { threads: Threads::new(Some(ended_thread(7))), ended: None };
        assert!(!program.after_wait(WAIT_TIMEOUT_CODE), "nothing ended, and the threads were to be listed");
        assert!(!program.asking());
        assert!(program.after_wait(WAIT_SECOND_OBJECT_CODE), "the main thread ended and nobody looked");
        assert_eq!(known(&program), (false, Some(7)));

        // Nothing could be said: asked again after an interval, and not when the core went.
        assert!(program.asking());
        assert!(!program.after_wait(WAIT_OBJECT_0_CODE), "the core went, and the threads were to be listed");
        assert!(program.after_wait(WAIT_TIMEOUT_CODE), "an interval passed and nobody looked");

        // Another thread of the program was found, and it ends too.
        program.threads = Threads::new(Some(ended_thread(9)));
        assert!(!program.after_wait(WAIT_TIMEOUT_CODE), "a thread runs, and the threads were to be listed");
        assert!(!program.after_wait(WAIT_SECOND_OBJECT_CODE), "a later thread's end was looked at without a pause");
        assert_eq!(known(&program), (false, Some(9)));
        assert!(program.after_wait(WAIT_TIMEOUT_CODE));
    }

    /// Of the threads a program lives on in, the one waited on is not always the last to end. Both have ended
    /// here before the watcher wakes, in either order, and the code is the later one's. While one of them
    /// still runs, nothing is listed and the wait goes on with it.
    #[test]
    fn the_code_is_the_one_of_the_thread_that_ended_last_and_not_of_the_one_waited_on() {
        // Longer than a tick of the machine's clock, which is what the ends are told apart by.
        let between = std::time::Duration::from_millis(50);
        for waited_on_ends_last in [false, true] {
            let (waited_on, other) = (held_thread(9), held_thread(3));
            let mut program = Program { threads: Threads::new(Some(ended_thread(7))), ended: None };
            assert!(program.after_wait(WAIT_SECOND_OBJECT_CODE));
            for thread in [waited_on, other] {
                *program.threads.room().expect("two threads fit") = Some(thread);
            }
            let (first, last, code) = if waited_on_ends_last { (other, waited_on, 9) } else { (waited_on, other, 3) };
            end(first);
            std::thread::sleep(between);
            end(last);
            assert!(!program.after_wait(WAIT_SECOND_OBJECT_CODE), "a later thread's end was looked at without a pause");
            assert_eq!(known(&program), (false, Some(code)), "the one waited on ended last: {waited_on_ends_last}");
        }

        let mut program = Program { threads: Threads::new(Some(ended_thread(7))), ended: None };
        program.after_wait(WAIT_SECOND_OBJECT_CODE);
        let (ends, runs) = (ended_thread(9), held_thread(3));
        for thread in [ends, runs] {
            *program.threads.room().expect("two threads fit") = Some(thread);
        }
        assert!(!program.after_wait(WAIT_SECOND_OBJECT_CODE));
        assert_eq!((known(&program), program.threads.first(), program.asking()), ((true, Some(9)), Some(runs), false));
        end(runs);
    }

    /// The handles of the threads held are closed when the watcher is done with them, so a program that lives
    /// on after its session does not keep them.
    #[test]
    fn the_threads_held_are_closed_when_the_watcher_ends() {
        // A code no other test uses, because the number of a closed handle is given out again.
        let ends_with = 0x5117;
        let thread = ended_thread(ends_with);
        let mut code = 0;
        let mut answers = || unsafe { GetExitCodeThread(thread, &mut code) }.is_ok() && code == ends_with;
        assert!(answers(), "the handle does not answer before it is closed");
        drop(Program { threads: Threads::new(Some(thread)), ended: None });
        assert!(!answers(), "the handle still answers for the thread");
    }

    /// A wait that fails before any thread was seen to end says nothing about the program, so it runs on and
    /// the watcher waits on the core alone.
    #[test]
    fn a_failed_wait_on_the_main_thread_is_not_its_end() {
        let thread = ended_thread(7);
        let mut program = Program { threads: Threads::new(Some(thread)), ended: None };
        assert!(!program.after_wait(WAIT_FAILED_CODE));
        assert_eq!((known(&program), program.asking()), ((false, None), false));
        assert!(!program.after_wait(WAIT_TIMEOUT_CODE), "a program nobody saw end was to be looked at");
        let _ = unsafe { CloseHandle(thread) };
    }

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
        pause(40);
        let waited = started.elapsed();
        assert!(waited >= std::time::Duration::from_millis(30), "the pause returned after {waited:?}");
    }
}
