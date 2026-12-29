//! Loading this library into a child (ADR-3): the child's start, its park before the entry point (ADR-25),
//! and the remote load itself. Which children, and what is said about them, is `children`.

use std::ffi::c_void;
use std::sync::OnceLock;

use chrono_ctl::{abandon_load_gate, close_load_gate, Ctl, find_pid_slot, JoinsAs, open_load_gate};
use chrono_ctl::inject::{self as remote_load, budget_left_ms, INJECT_TIMEOUT_MS};
use windows::Win32::Foundation::{
    CloseHandle, DUPLICATE_CLOSE_SOURCE, DUPLICATE_SAME_ACCESS, DuplicateHandle, FILETIME, HANDLE, HMODULE,
};
use windows::Win32::System::Diagnostics::Debug::WriteProcessMemory;
use windows::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleA, GetProcAddress};
use windows::Win32::System::Memory::{
    MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAllocEx, VirtualFreeEx,
};
use windows::Win32::System::SystemInformation::{IMAGE_FILE_MACHINE, IMAGE_FILE_MACHINE_UNKNOWN};
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, CreateRemoteThread, GetCurrentProcess, GetExitCodeProcess, GetExitCodeThread,
    GetProcessId, GetProcessTimes, INFINITE, IsWow64Process2, LPTHREAD_START_ROUTINE, ReleaseMutex, SetEvent,
};
use windows::core::s;

use crate::log;
use crate::block::{ctl_ptr, joined_as};
use crate::clock::{ft_to_i64, real_quit};
use crate::originals::NtQueueApcFn;
use crate::waits::{wait_any_raw, WAIT_OBJECT_0_CODE, wait_raw, WAIT_TIMEOUT_CODE};

/// Our own module handle, to load this same library into a child (ADR-3).
pub(crate) static SELF_HMOD: OnceLock<usize> = OnceLock::new();

/// Inject this DLL into `hproc` by writing our own module path and running LoadLibraryW there, and
/// wait for the load. Says what it came to, read the way the mechanism reads its own target's
/// (`chrono_ctl::inject`, R5-A7).
///
/// Best-effort in the sense that a failure never stops the child: this runs inside somebody else's
/// application, which asked for that process, so killing it (what `mech::prepare` does for the target
/// it launched itself) would change the behaviour under test. What the failure MUST do is get counted,
/// so the audit can say a child ran on the real clock instead of quietly reporting a smaller family
/// (R2-S2, untouchable rule 4).
///
/// The load is waited for at most `limit_ms`, what the child's start left of the injection's budget.
///
/// # Safety
/// `hproc` must be a valid process handle with injection rights.
unsafe fn inject_self(hproc: HANDLE, limit_ms: u32) -> remote_load::Outcome { unsafe {
    let gate = open_gate(hproc);
    // What the child is can only be said at the gate. Without one it would join as a program somebody
    // started, and the session would last for as long as it runs. So it is left out and counted instead.
    if gate.is_none() && joined_as().for_a_child() != JoinsAs::default() {
        return remote_load::Outcome::LibraryNotLoaded;
    }
    match begin_remote_load(hproc) {
        Some(load) => end_remote_load(hproc, load, limit_ms, gate),
        None => {
            close_gate(gate);
            remote_load::Outcome::LibraryNotLoaded
        }
    }
}}

/// Open the gate the child's hook passes before it installs (ADR-25, `chrono_ctl::open_load_gate`), so
/// that a load this side stops waiting for cannot hook the child's program halfway through its run. `None`
/// when the child cannot be named or the table is full, said in the log: the load then goes ahead without
/// one.
///
/// # Safety
/// `hproc` must be a process handle with at least `PROCESS_QUERY_LIMITED_INFORMATION`.
unsafe fn open_gate(hproc: HANDLE) -> Option<usize> { unsafe {
    let ctl = ctl_ptr()?;
    let gate = process_created(hproc)
        .and_then(|created| open_load_gate(ctl, GetProcessId(hproc), created, joined_as().for_a_child()));
    if gate.is_none() {
        log("[chrono_hook] no gate for this child's load - if the wait for it runs out, a load that ends later still hooks its program");
    }
    gate
}}

/// Give a gate back once the load it stands for has ended.
fn close_gate(gate: Option<usize>) {
    if let (Some(ctl), Some(i)) = (ctl_ptr(), gate) {
        // SAFETY: the block this process joined, and an index `open_load_gate` returned.
        unsafe { close_load_gate(ctl, i) };
    }
}

/// Wait for a remote load's thread, through the hook's own unseen wait, and read how the wait ended.
///
/// # Safety
/// `thread` must be a thread handle to wait on.
unsafe fn wait_for_load(thread: HANDLE, ms: u32) -> remote_load::Wait { unsafe {
    match wait_raw(thread, ms) {
        WAIT_OBJECT_0_CODE => remote_load::Wait::ThreadDone,
        WAIT_TIMEOUT_CODE => remote_load::Wait::TimedOut,
        _ => remote_load::Wait::Failed,
    }
}}

/// A load of this DLL started in a child: the remote thread running `LoadLibraryW` there, and the page
/// in the child that holds the path it reads.
struct RemoteLoad {
    thread: HANDLE,
    page: *mut c_void,
}

/// Write this DLL's path into `hproc` and start `LoadLibraryW` there on a remote thread. `None` when
/// nothing was started - the child is of the other bitness, or a step before the thread failed - and
/// then nothing is left behind in the child either.
///
/// # Safety
/// `hproc` must be a valid process handle with injection rights.
unsafe fn begin_remote_load(hproc: HANDLE) -> Option<RemoteLoad> { unsafe {
    let addr = *SELF_HMOD.get().unwrap_or(&0);
    if addr == 0 {
        return None;
    }
    // A child of the other bitness cannot load this library, so nothing is written into it and no thread
    // is started there (R4-N9). The remote load used to be tried anyway and to come back empty, which
    // counted the child right, but only after allocating in it and starting a thread at an address that
    // means nothing in its half of the machine.
    if bitness_differs(process_machine(hproc), process_machine(GetCurrentProcess())) {
        log("[chrono_hook] child of the other bitness - not injected, it runs on the real clock");
        return None;
    }
    let hmod = HMODULE(addr as *mut c_void);
    // GetModuleFileNameW returns the char count WITHOUT the NUL on success, or the buffer length on
    // truncation (ERROR_INSUFFICIENT_BUFFER) - it never says how much room it needed. A single MAX_PATH
    // buffer therefore silently disabled child inheritance for any install whose path reached 260 chars,
    // which is reachable for a portable tool (a long user name plus an unpacked release folder plus
    // the core folder and the hook DLL gets close on its own, and a network share goes past). Grow up
    // to the Win32 extended-path limit, so the length of a folder name is not what decides whether the
    // audit covers a child.
    let mut buf = vec![0u16; 260];
    let n = loop {
        let n = GetModuleFileNameW(Some(hmod), &mut buf) as usize;
        if n == 0 {
            log("[chrono_hook] GetModuleFileNameW failed, child not injected");
            return None;
        }
        if n < buf.len() {
            break n;
        }
        if buf.len() >= 32_768 {
            // Past the extended-path maximum: give up, but SAY so - the audit will report the child as
            // uncovered, and without this line nobody could tell why (rule 6).
            log("[chrono_hook] own module path exceeds the path limit, child not injected");
            return None;
        }
        buf.resize(buf.len() * 4, 0);
    };
    let bytes = (n + 1) * 2; // include the NUL terminator
    let remote = VirtualAllocEx(hproc, None, bytes, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
    if remote.is_null() {
        return None;
    }
    // With no thread started, nothing reads the page, so every way out before one frees it.
    let give_up = || {
        let _ = VirtualFreeEx(hproc, remote, 0, MEM_RELEASE);
        None
    };
    if WriteProcessMemory(hproc, remote, buf.as_ptr() as *const c_void, bytes, None).is_err() {
        return give_up();
    }
    let Ok(k32) = GetModuleHandleA(s!("kernel32.dll")) else {
        return give_up();
    };
    // Check the export before transmuting (L-5, matching mech::inject): a None from GetProcAddress would
    // otherwise transmute to a null start routine and CreateRemoteThread would run at address 0, faulting
    // the child. LoadLibraryW is always present in kernel32, so this only bails on a genuine anomaly.
    let Some(loadlib) = GetProcAddress(k32, s!("LoadLibraryW")) else {
        return give_up();
    };
    let start: LPTHREAD_START_ROUTINE = Some(std::mem::transmute::<
        unsafe extern "system" fn() -> isize,
        unsafe extern "system" fn(*mut c_void) -> u32,
    >(loadlib));
    match CreateRemoteThread(hproc, None, 0, start, Some(remote as *const c_void), 0, None) {
        Ok(thread) => Some(RemoteLoad { thread, page: remote }),
        Err(_) => give_up(),
    }
}}

/// Wait for a load started by `begin_remote_load` and read how it ended, the way the mechanism reads
/// its own target's (`chrono_ctl::inject::outcome`): the child's own exit code before the thread's, so
/// a child its loader ended is not taken for one the hook loaded into, and a loader status is never
/// taken for a module (R5-A7, R5-F8). A load that ran out of time after the child signed in is a stuck
/// thread end, not a missing hook (`signed_in_after_all`). Closes the thread, and frees the page once
/// nothing reads it.
///
/// # Safety
/// `hproc` must be the process `load` was started in, still open.
unsafe fn end_remote_load(hproc: HANDLE, load: RemoteLoad, limit_ms: u32, gate: Option<usize>) -> remote_load::Outcome { unsafe {
    // Finite wait (RELEASE-009): a child wedged in loader lock must not hang whoever waits here.
    let mut wait = wait_for_load(load.thread, limit_ms);
    let mut gate = gate;
    if wait != remote_load::Wait::ThreadDone
        && let (Some(ctl), Some(i)) = (ctl_ptr(), gate)
    {
        if abandon_load_gate(ctl, i) {
            // The child's hook refuses if this load ever reaches it, and frees the entry then.
            gate = None;
        } else {
            // Its hook passed the gate first and is installing, with the child still parked - letting the
            // child go now would run its program under detours half made. The install takes milliseconds,
            // and the limit only keeps a hook that hangs there from holding the caller for good.
            log("[chrono_hook] the hook joined the child as the wait ran out - waiting for its install");
            wait = wait_for_load(load.thread, INJECT_TIMEOUT_MS);
        }
    }
    // Signalled first, then the code: read the other way round, a child that ends between the two reads
    // would be a signalled process with the code of a live one.
    let signalled = wait_raw(hproc, 0) == WAIT_OBJECT_0_CODE;
    let mut process_code: u32 = 0;
    let process = remote_load::ProcessAfter {
        signalled,
        code: GetExitCodeProcess(hproc, &mut process_code).is_ok().then_some(process_code),
    };
    // Only a finished thread's code is a result - a running one reads 259.
    let mut thread_code: u32 = 0;
    let thread_code = (wait == remote_load::Wait::ThreadDone && GetExitCodeThread(load.thread, &mut thread_code).is_ok())
        .then_some(thread_code);
    let _ = CloseHandle(load.thread);
    // A gate not abandoned has done its work: the load ended, or its hook joined and the second wait ran
    // out too - either way nothing will pass it again.
    close_gate(gate);
    let outcome = remote_load::signed_in_after_all(remote_load::outcome(wait, process, thread_code), || {
        ctl_ptr().is_some_and(|p| find_pid_slot(p as *const Ctl, GetProcessId(hproc), process_created(hproc)).is_some())
    });
    if remote_load::page_released_safely(outcome) {
        let _ = VirtualFreeEx(hproc, load.page, 0, MEM_RELEASE);
    } else {
        // Deliberately leaked: the path, a few hundred bytes of committed memory, in a child that is
        // already wedged in its own loader, against the chance of faulting it - `LoadLibraryW` may still
        // be reading it. Said out loud rather than done quietly (rule 6), and this is why the wait above
        // is generous: a child load costs about 68 ms, and a shorter limit would only make this branch
        // more likely.
        log("[chrono_hook] the thread that loads the hook has not ended in the child - leaving its path buffer allocated");
    }
    match outcome {
        remote_load::Outcome::Loaded => {}
        remote_load::Outcome::TargetEnded(_) | remote_load::Outcome::TargetEndedUnread => {
            log("[chrono_hook] child ended while Windows was loading it - it never ran, nothing to cover");
        }
        remote_load::Outcome::ThreadEndStuck => {
            log("[chrono_hook] the hook loaded in the child and joined the session, but the thread that loaded it did not end in time - the child is covered");
        }
        _ => log("[chrono_hook] child not covered - LoadLibraryW did not load the hook there"),
    }
    outcome
}}


/// The park of a child's main thread (ADR-25): the child's own main thread starts the process, then
/// waits before its entry point while the hook is loaded. The same queue the mechanism puts on its
/// target, where the measurements and the reasons stand (`chrono-mech`, module `park`): signal `parked`,
/// wait for `go`, close both handles of the child's own. A remote thread that was the child's first
/// thread started the process itself, and a runtime that takes "the process is attaching" for its main
/// thread crashed (a Free Pascal application, measured). These are this process's handles to the two.
/// Dropped, `go` lets the child through - also one whose calls are delivered late, and a suspension is
/// never what holds it - and both are closed. No allocation: a detour of process creation reaches it.
///
/// `go` is a mutex the thread that put the park on owns, where that thread is also the one to let the child
/// go: Windows gives up a mutex whose owner has ended, so a child whose parent is terminated at that moment
/// goes on by itself instead of standing at its park for good (ADR-39).
pub(crate) struct ChildPark {
    parked: HANDLE,
    go: HANDLE,
    release: Release,
}

/// Which thread of this process lets a parked child go.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Release {
    /// The one that put the park on, and no other - a mutex answers to its owner alone.
    ByThisThread,
    /// Whichever drops it: an event. For a debugged child, which a thread of its own follows and which
    /// Windows ends together with its debugger.
    ByAnyThread,
}

impl ChildPark {
    /// Put the park on `thread`, the child's main thread, created suspended and not resumed. `None` when
    /// it could not be put, and then nothing waits in the child: a refusal after the first call was
    /// queued leaves two handles in it, and the drop sets `go`, so what was queued passes through.
    ///
    /// # Safety
    /// `process` must be the child's handle with handle-duplication access, `thread` its main thread with
    /// the access to queue a call, and the child of this process's bitness - the calls are this process's
    /// addresses. With `Release::ByThisThread` the park must be dropped on the calling thread.
    pub(crate) unsafe fn put_on(process: HANDLE, thread: HANDLE, release: Release) -> Option<Self> { unsafe {
        let ntdll = GetModuleHandleA(s!("ntdll.dll")).ok()?;
        let k32 = GetModuleHandleA(s!("kernel32.dll")).ok()?;
        let queue = GetProcAddress(ntdll, s!("NtQueueApcThread"))?;
        let queue = std::mem::transmute::<unsafe extern "system" fn() -> isize, NtQueueApcFn>(queue);
        let wait = GetProcAddress(ntdll, s!("NtWaitForSingleObject"))? as *const c_void;
        let set_event = GetProcAddress(k32, s!("SetEvent"))? as *const c_void;
        let close = GetProcAddress(k32, s!("CloseHandle"))? as *const c_void;
        let parked = CreateEventW(None, true, false, None).ok()?;
        let go = match release {
            Release::ByThisThread => CreateMutexW(None, true, None),
            Release::ByAnyThread => CreateEventW(None, true, false, None),
        };
        let Ok(go) = go else {
            let _ = CloseHandle(parked);
            return None;
        };
        let park = ChildPark { parked, go, release };
        let parked_there = handle_in(process, parked)?;
        let Some(go_there) = handle_in(process, go) else {
            close_in(process, parked_there);
            return None;
        };
        // SAFETY of the queued calls: `inherit_into_child` puts a park only on a child it did not find to be
        // of the other bitness, so the routines, this process's addresses of ntdll and kernel32, are theirs in
        // the child too - the assumption the remote `LoadLibraryW` has always made. Each handle a call takes
        // is the child's own and stays open there until the last two calls close it, after the wait.
        // Each routine is called with the three arguments the dispatcher passes, the ones it does not take
        // null - the module `park` of `chrono-mech` has why that holds on x86 too.
        let one = |function: *const c_void, argument: HANDLE| {
            queue(thread, function, argument.0, std::ptr::null(), std::ptr::null()) >= 0
        };
        if !one(set_event, parked_there) {
            close_in(process, parked_there);
            close_in(process, go_there);
            return None;
        }
        // From here a queued call may use either handle, so a refusal leaves both in the child rather than
        // risk a call on a handle the child has reused.
        if queue(thread, wait, go_there.0, std::ptr::null(), std::ptr::null()) < 0
            || !one(close, parked_there)
            || !one(close, go_there)
        {
            log("[chrono_hook] the child's start could not be fully held - two handles stay in it");
            return None;
        }
        Some(park)
    }}

    /// Wait until the child's main thread has parked, the child has ended, or `ms` has passed, and read
    /// which, the child first (`chrono_ctl::inject::park_outcome`). The waits are the hook's own, unseen by
    /// the audit.
    ///
    /// # Safety
    /// `process` must be the child the park was put on, still open.
    unsafe fn wait(&self, process: HANDLE, ms: u32) -> remote_load::Park { unsafe {
        let woke = wait_any_raw(&[self.parked, process], ms);
        let wait = match woke {
            WAIT_OBJECT_0_CODE => remote_load::ParkWait::Parked,
            WAIT_TIMEOUT_CODE => remote_load::ParkWait::TimedOut,
            w if w == WAIT_OBJECT_0_CODE + 1 => remote_load::ParkWait::ProcessSignalled,
            _ => remote_load::ParkWait::Failed,
        };
        // Signalled first, then the code, as `end_remote_load` reads them.
        let signalled = wait_raw(process, 0) == WAIT_OBJECT_0_CODE;
        let mut code: u32 = 0;
        let after = remote_load::ProcessAfter {
            signalled,
            code: GetExitCodeProcess(process, &mut code).is_ok().then_some(code),
        };
        remote_load::park_outcome(wait, after)
    }}
}

impl Drop for ChildPark {
    fn drop(&mut self) {
        // SAFETY: both handles are this value's own and closed once, here.
        unsafe {
            let _ = match self.release {
                Release::ByThisThread => ReleaseMutex(self.go),
                Release::ByAnyThread => SetEvent(self.go),
            };
            let _ = CloseHandle(self.parked);
            let _ = CloseHandle(self.go);
        }
    }
}

/// A handle in `process` to the object `own` names here.
///
/// # Safety
/// `own` must be an open handle of this process, and `process` a process handle with handle-duplication
/// access.
unsafe fn handle_in(process: HANDLE, own: HANDLE) -> Option<HANDLE> { unsafe {
    let mut there = HANDLE::default();
    DuplicateHandle(GetCurrentProcess(), own, process, &mut there, 0, false, DUPLICATE_SAME_ACCESS)
        .ok()
        .map(|()| there)
}}

/// Close a handle of `process`'s own that nothing there uses. With no target process the source is closed
/// and nothing is duplicated.
///
/// # Safety
/// `process` must be a process handle with handle-duplication access, and `there` a handle of its own
/// that nothing in it uses or will use.
unsafe fn close_in(process: HANDLE, there: HANDLE) { unsafe {
    let _ = DuplicateHandle(process, there, HANDLE::default(), std::ptr::null_mut(), 0, false, DUPLICATE_CLOSE_SOURCE);
}}

/// What a child's injection came to: the load's outcome once its main thread parked in time, the start's
/// when it did not, said in the hook's log either way.
///
/// The start and the load share one budget, `INJECT_TIMEOUT_MS`, counted from `began`, the `real_quit`
/// reading taken when the child was resumed for its start (`chrono_ctl::inject::budget_left_ms`), as the
/// mechanism counts its own target's. `None` is a child its caller holds: its start begins whenever the
/// caller resumes it, so the wait for its park has no limit, and that time is the caller's, not the load's.
///
/// # Safety
/// `process` must be the child the park was put on, still open.
pub(crate) unsafe fn load_into_parked(process: HANDLE, park: &ChildPark, began: Option<i64>) -> remote_load::Outcome { unsafe {
    let spent = || began.map_or(0, ms_since);
    let start_limit_ms = match began {
        Some(_) => budget_left_ms(spent()).unwrap_or(0),
        None => INFINITE,
    };
    let started = park.wait(process, start_limit_ms);
    match started.unloaded() {
        None => match budget_left_ms(spent()) {
            Some(limit_ms) => inject_self(process, limit_ms),
            None => {
                log("[chrono_hook] the child's start used all the time allowed for starting it and loading the hook - not injected, it runs uncovered");
                remote_load::Outcome::TimedOut
            }
        },
        Some(outcome) => {
            match outcome {
                remote_load::Outcome::TargetEnded(_) | remote_load::Outcome::TargetEndedUnread => {
                    log("[chrono_hook] child ended while Windows was starting it - it never ran, nothing to cover");
                }
                _ => log("[chrono_hook] the child's start did not finish in time - not injected, it runs uncovered"),
            }
            outcome
        }
    }
}}

/// Milliseconds since `began`, a `real_quit` reading: the real interrupt clock, which the session's own
/// scaling never reaches, so a child's budget is real time whatever rate the application runs at.
pub(crate) fn ms_since(began: i64) -> u64 {
    u64::try_from(real_quit().saturating_sub(began)).unwrap_or(0) / 10_000
}

/// The machine a live process runs as, or `None` when it cannot be asked. The same reading as the
/// mechanism's (`chrono-mech`, `process_machine`), which `chrono-ctl` cannot host without depending on
/// `windows`: `IsWow64Process2` names the emulated machine, or UNKNOWN for a native process, whose
/// machine is then the native one.
///
/// # Safety
/// `process` must be a process handle with at least `PROCESS_QUERY_LIMITED_INFORMATION`, or the
/// pseudo-handle of this process.
pub(crate) unsafe fn process_machine(process: HANDLE) -> Option<u16> { unsafe {
    let (mut own, mut native) = (IMAGE_FILE_MACHINE(0), IMAGE_FILE_MACHINE(0));
    IsWow64Process2(process, &mut own, Some(&mut native)).ok()?;
    Some(if own == IMAGE_FILE_MACHINE_UNKNOWN { native.0 } else { own.0 })
}}

/// Whether a child runs on another machine than this process. Only two known, different answers say
/// so - a machine that could not be asked leaves the injection to be tried, as it always was.
pub(crate) fn bitness_differs(child: Option<u16>, own: Option<u16>) -> bool {
    matches!((child, own), (Some(c), Some(o)) if c != o)
}

/// When the process behind `handle` was created, as one FILETIME number, or `None` when the handle does
/// not allow the question (it needs `PROCESS_QUERY_LIMITED_INFORMATION`). The kernel's record of the
/// system time at creation, which no hook touches and a later change of the system clock does not move
/// (MS Learn, `GetProcessTimes`) - the same number the mechanism reads for the same process.
///
/// # Safety
/// `handle` must be a process handle, or the pseudo-handle of this process.
pub(crate) unsafe fn process_created(handle: HANDLE) -> Option<u64> { unsafe {
    let (mut created, mut exited, mut kernel, mut user) =
        (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user).ok()?;
    Some(ft_to_i64(created) as u64)
}}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Threading::GetCurrentThreadId;

    /// A child's park whose first call the thread refuses leaves no handle open, here or in the child: the
    /// two events, and the two handles to them put in the child, are all closed. The child is this process,
    /// so a handle left in it shows in its own count, and the thread a handle to this thread without the
    /// access to queue a call on it.
    #[test]
    fn a_childs_park_whose_first_call_is_refused_leaves_no_handle_open() {
        use windows::Win32::System::Threading::{GetProcessHandleCount, OpenThread, THREAD_QUERY_LIMITED_INFORMATION};
        const TRIES: u32 = 256;
        // SAFETY: the pseudo-handle of this process, and a handle to this thread that `put_on` cannot queue a
        // call on, so nothing is ever queued on it. Every handle that comes back is closed here.
        unsafe {
            let count = || {
                let mut n = 0u32;
                GetProcessHandleCount(GetCurrentProcess(), &mut n).expect("this process can count its handles");
                n
            };
            let thread = OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, GetCurrentThreadId())
                .expect("a handle to this thread");
            let before = count();
            for _ in 0..TRIES {
                for release in [Release::ByThisThread, Release::ByAnyThread] {
                    assert!(
                        ChildPark::put_on(GetCurrentProcess(), thread, release).is_none(),
                        "a call was queued on a thread handle without the access for it"
                    );
                }
            }
            // Other tests open and close handles meanwhile, so the bound is a quarter of what a leak would add.
            let grew = count().saturating_sub(before);
            let _ = CloseHandle(thread);
            assert!(grew < TRIES / 2, "{grew} handles stayed open after {TRIES} refused parks");
        }
    }

    /// Only two known, different machines skip the injection (R4-N9). One that could not be asked leaves
    /// it to be tried, as before.
    #[test]
    fn only_a_known_other_machine_skips_the_injection() {
        const AMD64: u16 = 0x8664;
        const I386: u16 = 0x014c;
        assert!(bitness_differs(Some(I386), Some(AMD64)));
        assert!(bitness_differs(Some(AMD64), Some(I386)));
        assert!(!bitness_differs(Some(AMD64), Some(AMD64)));
        assert!(!bitness_differs(None, Some(AMD64)));
        assert!(!bitness_differs(Some(I386), None));
    }

    /// This process can be asked what it runs as, and the answer is the bitness it was built for.
    #[test]
    fn this_process_runs_as_the_machine_it_was_built_for() {
        let own = unsafe { process_machine(GetCurrentProcess()) };
        let built = if cfg!(target_pointer_width = "64") { 0x8664 } else { 0x014c };
        assert_eq!(own, Some(built));
    }
}
