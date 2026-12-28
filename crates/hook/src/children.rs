//! Child processes: the detours of process creation, and what a child's load came to.
//!
//! Detour CreateProcessW so children join the session: create suspended, let the child's own
//! main thread start it and park before its entry point (ADR-25), inject the same DLL, then
//! let it go (handed back suspended when the caller wanted it so). The child opens the
//! shared Ctl and hooks itself, so it sees the same wall clock as the parent. The process does not exit
//! while one of its threads is at it (`starts`).

use std::cell::Cell;
use std::ffi::c_void;

use chrono_ctl::{
    bump_uninjected_children, Ctl, find_pid_slot, IDX_NTCUP, MAX_COV_PIDS, read_pid_count,
    record_uncovered_child,
};
use chrono_ctl::inject::{self as remote_load};
use windows::Win32::Foundation::{CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE};
use windows::Win32::System::Threading::{
    CREATE_SUSPENDED, CreateThread, DEBUG_ONLY_THIS_PROCESS, DEBUG_PROCESS, GetCurrentProcess, GetProcessId,
    PROCESS_INFORMATION, ResumeThread, SuspendThread, THREAD_CREATION_FLAGS,
};

use crate::log;
use crate::block::{bump, ctl_ptr, live_cov};
use crate::clock::real_quit;
use crate::engine::webview2_line;
use crate::flags::{read_flag, thread_has_tls};
use crate::load::{bitness_differs, ChildPark, load_into_parked, process_created, process_machine, Release};
use crate::originals::{O_CPA, O_CPIW, O_CPW, O_NTCUP, STATUS_UNSUCCESSFUL};
use crate::starts::StartUnderWay;
use crate::watch::session_over;

/// Whether a child the parent tried to inject ran on the real clock, from what the parent can see once
/// the remote load has returned (R4-S2).
///
/// A load that failed is the old answer. A load that succeeded is not enough on its own: the child's
/// install can fail after the library loaded (MinHook could not enable its detours), and the library
/// then stays, answers the load, and never publishes the child's pid. The child publishes it before
/// the load returns, so a missing pid means it is not covered - unless the registry was full, when it
/// may simply have had no slot to publish into, which `coverage.pid_registry_full` already reports.
fn child_ran_uncovered(loaded: bool, signed_in: bool, slot_claims: u32) -> bool {
    !loaded || (!signed_in && slot_claims <= MAX_COV_PIDS as u32)
}

/// The creation flags that make the caller the debugger of the child it starts.
const DEBUG_FLAGS: u32 = DEBUG_PROCESS.0 | DEBUG_ONLY_THIS_PROCESS.0;

/// After a create call we forced to CREATE_SUSPENDED returns, have the new child join the session: its own
/// main thread starts it and parks before its entry point, the hook is loaded into it, and it is let go -
/// handed back suspended when the caller originally asked for a suspended child (ADR-25). `flags` are the
/// caller's own, before CREATE_SUSPENDED was added. Shared by the three CreateProcess detours.
///
/// # Safety
/// `pi`, when non-null, must point to a PROCESS_INFORMATION filled by a successful create, aligned or
/// not.
unsafe fn inherit_into_child(r: i32, pi: *mut PROCESS_INFORMATION, flags: u32) { unsafe {
    if r == 0 || pi.is_null() {
        return;
    }
    let info = core::ptr::read_unaligned(pi);
    // Hand the child back the way it was asked for. The parent is the application under test and it asked
    // for this child - holding it or killing it would change the behaviour we were asked to observe.
    let resume = (flags & CREATE_SUSPENDED.0) == 0;
    // A child of the other bitness cannot load this library, and the park's calls are this process's
    // addresses, which mean nothing in its half of the machine: nothing is put into it (R4-N9).
    if bitness_differs(process_machine(info.hProcess), process_machine(GetCurrentProcess())) {
        log("[chrono_hook] child of the other bitness - not injected, it runs on the real clock");
        account_child(info.hProcess, info.dwProcessId, remote_load::Outcome::LibraryNotLoaded);
        if resume {
            let _ = ResumeThread(info.hThread);
        }
        return;
    }
    if flags & DEBUG_FLAGS != 0 {
        inherit_into_debugged_child(&info, resume);
        return;
    }
    // The caller stays in this call until it returns, so nothing else touches the child's thread meanwhile:
    // it is resumed for its start, and suspended again before it is let go when the caller asked for that.
    let Some(park) = ChildPark::put_on(info.hProcess, info.hThread, Release::ByThisThread) else {
        log("[chrono_hook] could not hold the child's start - not injected, it runs uncovered");
        account_child(info.hProcess, info.dwProcessId, remote_load::Outcome::LibraryNotLoaded);
        if resume {
            let _ = ResumeThread(info.hThread);
        }
        return;
    };
    let began = real_quit();
    if ResumeThread(info.hThread) == u32::MAX {
        log("[chrono_hook] could not resume the child for its start - not injected");
        account_child(info.hProcess, info.dwProcessId, remote_load::Outcome::LibraryNotLoaded);
        return;
    }
    let outcome = load_into_parked(info.hProcess, &park, Some(began));
    account_child(info.hProcess, info.dwProcessId, outcome);
    if !resume && SuspendThread(info.hThread) == u32::MAX {
        log("[chrono_hook] could not hand the child back suspended - it runs");
    }
    drop(park);
}}

/// A child the caller debugs, followed from a thread of its own (R5-P25, R5-D38, ADR-25).
///
/// A child's first thread raises its first debug events and stands until the debugger answers them - and
/// the debugger is the very thread that called CreateProcess, waiting in this detour. Measured on both
/// bitnesses (`tools/probes/r5/fala4/p25.ps1`) when that first thread was the remote thread loading the
/// hook: the call stood the whole ten-second limit, the child was then resumed before the hook had loaded,
/// its program read the real clock, and the report named it uncovered while the hook did load a moment
/// later. The child's own main thread starts it now and raises the same events, so the wait for its park
/// and the load stay on a thread of their own. The detour puts the park on, resumes the child when its
/// caller wanted it running, and returns. The caller goes back to answering the child's events, and the
/// new thread waits for the park, loads the hook, counts the child and lets it go - so its program starts
/// on the session clock. A caller that asked for the child suspended as well resumes it itself, and the park
/// comes once it does - however long the debugger holds it, so the wait for that park has no limit and ends
/// with the park or with the child.
///
/// Without a second handle to the child, or a thread for the wait, the child is let go uncovered and
/// counted so: waiting in the caller would stand the whole limit for a park that cannot come.
///
/// # Safety
/// `info` is the PROCESS_INFORMATION of a child just created suspended, its handles still open, of this
/// process's bitness.
unsafe fn inherit_into_debugged_child(info: &PROCESS_INFORMATION, resume: bool) { unsafe {
    // The caller owns `info`'s handles and may close them as soon as CreateProcess returns, so the
    // waiting thread needs a handle of its own. Taken before anything starts in the child.
    let Some(process) = own_handle(info.hProcess) else {
        log("[chrono_hook] no second handle to a debugged child - not injected, it runs uncovered");
        account_child(info.hProcess, info.dwProcessId, remote_load::Outcome::LibraryNotLoaded);
        if resume {
            let _ = ResumeThread(info.hThread);
        }
        return;
    };
    let park = ChildPark::put_on(process, info.hThread, Release::ByAnyThread);
    // The child's start is under way from here when it is resumed here, so the budget a start and a load
    // share counts from here. One its caller holds starts whenever the caller resumes it.
    let began = resume.then(real_quit);
    if resume {
        let _ = ResumeThread(info.hThread);
    }
    let Some(park) = park else {
        log("[chrono_hook] could not hold a debugged child's start - not injected, it runs uncovered");
        account_child(process, info.dwProcessId, remote_load::Outcome::LibraryNotLoaded);
        let _ = CloseHandle(process);
        return;
    };
    let pending = Box::into_raw(Box::new(DebuggedChild { process, pid: info.dwProcessId, park, began }));
    match CreateThread(None, 0, Some(debugged_child_proc), Some(pending as *const c_void), THREAD_CREATION_FLAGS(0), None) {
        Ok(waiter) => {
            let _ = CloseHandle(waiter);
        }
        Err(_) => {
            log("[chrono_hook] could not start a thread for a debugged child - not injected, it runs uncovered");
            let child = Box::from_raw(pending);
            account_child(child.process, child.pid, remote_load::Outcome::LibraryNotLoaded);
        }
    }
}}

/// What the thread that follows a debugged child needs: its own handle to the child, the park put on the
/// child's main thread, and when its start began (`load_into_parked`). Dropped, the handle is closed and
/// the park lets the child go.
struct DebuggedChild {
    process: HANDLE,
    pid: u32,
    park: ChildPark,
    began: Option<i64>,
}

impl Drop for DebuggedChild {
    fn drop(&mut self) {
        // SAFETY: the handle is this value's own, taken by `own_handle`, and closed once, here. The park is
        // dropped after this body, as a field, and its events are its own.
        unsafe {
            let _ = CloseHandle(self.process);
        }
    }
}

/// Wait for a debugged child's park, load the hook, count the child, and let it go.
///
/// # Safety
/// `param` must be the `DebuggedChild` that `inherit_into_debugged_child` boxed for this thread alone, which
/// this thread then owns.
unsafe extern "system" fn debugged_child_proc(param: *mut c_void) -> u32 { unsafe {
    let child = Box::from_raw(param as *mut DebuggedChild);
    let outcome = load_into_parked(child.process, &child.park, child.began);
    account_child(child.process, child.pid, outcome);
    0
}}

/// A second handle to `handle`, with the same access, owned by the caller.
unsafe fn own_handle(handle: HANDLE) -> Option<HANDLE> { unsafe {
    let mut own = HANDLE::default();
    DuplicateHandle(GetCurrentProcess(), handle, GetCurrentProcess(), &mut own, 0, false, DUPLICATE_SAME_ACCESS)
        .ok()
        .map(|()| own)
}}

/// Count a child the hook tried to follow into, once its load has ended: nothing when it signed in,
/// or when its loader ended it before it ran (R5-F8), and an uncovered child in this process's slot
/// otherwise.
///
/// # Safety
/// `hproc` must be the child's process handle, still open.
unsafe fn account_child(hproc: HANDLE, pid: u32, outcome: remote_load::Outcome) { unsafe {
    if matches!(outcome, remote_load::Outcome::TargetEnded(_) | remote_load::Outcome::TargetEndedUnread) {
        return;
    }
    let loaded = outcome.hook_loaded();
    // Asked of the registry only after the load returned or the child signed in, which is after the
    // child's install ended.
    let (signed_in, slot_claims) = match ctl_ptr() {
        Some(p) if loaded => (
            find_pid_slot(p as *const Ctl, pid, process_created(hproc)).is_some(),
            read_pid_count(p as *const Ctl),
        ),
        _ => (false, 0),
    };
    if child_ran_uncovered(loaded, signed_in, slot_claims) {
        if loaded {
            log("[chrono_hook] child loaded the hook but did not sign in - its install failed, it runs uncovered");
        }
        // Record it in OUR slot: the child never reserved one and never will, so without this the
        // process simply would not appear anywhere in the audit (R2-S2). The mechanism turns a
        // non-zero count into `inheritance.child_not_injected`, and the pid lets it NAME the
        // process that ran on the real clock (the 32-bit child of a 64-bit parent, typically).
        // Asked again rather than trusted from the caller's check: the injection can take seconds,
        // and a session that ended meanwhile must not have a child written into its slot.
        if let Some(c) = live_cov() {
            bump_uninjected_children(c);
            record_uncovered_child(c, pid);
        }
    }
}}

/// Start a child through `create`, which gets the flags to start it with, and bring it into the session. The
/// one body of `h_cpw` and `h_cpa`, whose calls differ in the kind of string alone.
///
/// # Safety
/// `create` must be the application's own call of a CreateProcess original, with `flags` as the application gave
/// them and `pi` as its last argument.
unsafe fn create_followed(pi: *mut PROCESS_INFORMATION, flags: u32, create: impl Fn(u32) -> i32) -> i32 { unsafe {
    if session_over() {
        // The session let this process go, so its children are the application's business: started
        // with the caller's own flags and nothing injected (R4-W2). Following them used to put a child
        // started after the end on the session's date for good, or on the next session's.
        return create(flags);
    }
    let _start = StartUnderWay::begin();
    // SPAWNING held across the original: the NtCreateUserProcess it funnels into is not counted as a
    // direct spawn (this child is already being inherited below). Cleared before inherit_into_child.
    let r = {
        let _g = enter_spawning();
        create(flags | CREATE_SUSPENDED.0)
    };
    inherit_into_child(r, pi, flags);
    r
}}

#[allow(clippy::too_many_arguments)]
pub(crate) unsafe extern "system" fn h_cpw(
    app: *const u16,
    cmd: *mut u16,
    pa: *const c_void,
    ta: *const c_void,
    inherit: i32,
    flags: u32,
    env: *const c_void,
    cwd: *const u16,
    si: *const c_void,
    pi: *mut PROCESS_INFORMATION,
) -> i32 { unsafe {
    let Some(o) = O_CPW.get() else {
        return 0;
    };
    create_followed(pi, flags, |flags| o(app, cmd, pa, ta, inherit, flags, env, cwd, si, pi))
}}

// CreateProcessA bypasses the CreateProcessW export (it funnels through the internal
// CreateProcessInternalW), so a parent spawning with the ANSI API would escape the
// session unless we hook A too.
#[allow(clippy::too_many_arguments)]
pub(crate) unsafe extern "system" fn h_cpa(
    app: *const u8,
    cmd: *mut u8,
    pa: *const c_void,
    ta: *const c_void,
    inherit: i32,
    flags: u32,
    env: *const c_void,
    cwd: *const u8,
    si: *const c_void,
    pi: *mut PROCESS_INFORMATION,
) -> i32 { unsafe {
    let Some(o) = O_CPA.get() else {
        return 0;
    };
    create_followed(pi, flags, |flags| o(app, cmd, pa, ta, inherit, flags, env, cwd, si, pi))
}}

// CreateProcessInternalW in kernelbase is where every CreateProcess path meets, and the detours above
// stand on kernel32's exports only. Measured on both bitnesses (R4/11, `tools/probes/pspawnpaths`): a
// child started through kernelbase's own CreateProcessW/A (code that imports through the api-set),
// through WinExec, or through CreateProcessInternalW itself ran on the real clock - the session saw
// it only as a direct NtCreateUserProcess. This detour catches those. A call that already went through
// h_cpw or h_cpa finds SPAWNING raised and passes through, so a child is inherited once.
//
// A call with a user token (CreateProcessAsUserW and the like) is left as it was: observed, counted by
// h_ntcup and named as uncovered. That is how a sandbox broker starts its restricted children, and
// injecting into a process under a restricted token is its own question, not part of this change.
#[allow(clippy::too_many_arguments)]
pub(crate) unsafe extern "system" fn h_cpiw(
    token: HANDLE,
    app: *const u16,
    cmd: *mut u16,
    pa: *const c_void,
    ta: *const c_void,
    inherit: i32,
    flags: u32,
    env: *const c_void,
    cwd: *const u16,
    si: *const c_void,
    pi: *mut PROCESS_INFORMATION,
    new_token: *mut HANDLE,
) -> i32 { unsafe {
    let o = match O_CPIW.get() {
        Some(o) => o,
        None => return 0,
    };
    // Every start this process makes passes here, whatever it was called through and with whatever token,
    // so this is where a WebView2 browser gets a session's switches (ADR-33). The buffer lives until the
    // process is created, which is as long as the call reads it.
    let mut browser = webview2_line(app, cmd);
    let cmd = browser.as_mut().map_or(cmd, |browser| browser.line(cmd));
    let passed_on = session_over() || spawning() || !token.0.is_null() || pi.is_null();
    let _start = (!passed_on).then(StartUnderWay::begin);
    let r = if passed_on {
        o(token, app, cmd, pa, ta, inherit, flags, env, cwd, si, pi, new_token)
    } else {
        let _g = enter_spawning();
        o(token, app, cmd, pa, ta, inherit, flags | CREATE_SUSPENDED.0, env, cwd, si, pi, new_token)
    };
    if let Some(browser) = browser.filter(|_| r != 0) {
        browser.succeeded();
    }
    if !passed_on {
        inherit_into_child(r, pi, flags);
    }
    r
}}

// --- Direct process creation (ADR-3, observed) ---------------------------------
// NtCreateUserProcess is the funnel under CreateProcessInternalW, so a hooked CreateProcessW/A reaches
// it. We count only one that no CreateProcess detour started - since R4/11 that is a spawn with a user
// token (h_cpiw leaves those alone) or NtCreateUserProcess called straight - because the CreateProcess
// detours already inherit the session into their child. SPAWNING is a thread-local
// flag those detours raise around their original call (which funnels here on the same thread) - when it
// is set, this detour just forwards, uncounted. A direct call finds it clear, counts, and warns - we
// deliberately do NOT self-inject (that means manipulating undocumented native structures, a crash
// risk for near-zero value, since real targets spawn through the covered CreateProcess*).


thread_local! {
    static SPAWNING: Cell<bool> = const { Cell::new(false) };
}

/// Raised for the duration of a CreateProcess* original call, so the NtCreateUserProcess it funnels
/// into is not counted as a direct spawn. Cleared on drop, even if the original unwinds. A thread without
/// thread-local storage (`thread_has_tls`) reads it down: its child is still inherited, and its funnel
/// call counts as a direct one, an observed channel counted once too often rather than a child let go.
struct SpawningGuard;
impl Drop for SpawningGuard {
    fn drop(&mut self) {
        if thread_has_tls() {
            SPAWNING.set(false);
        }
    }
}
fn enter_spawning() -> SpawningGuard {
    if thread_has_tls() {
        SPAWNING.set(true);
    }
    SpawningGuard
}

/// Whether this thread is inside a CreateProcess* original call (`SpawningGuard`).
fn spawning() -> bool {
    read_flag(&SPAWNING).unwrap_or(false)
}

#[allow(clippy::too_many_arguments)]
pub(crate) unsafe extern "system" fn h_ntcup(
    process_handle: *mut c_void,
    thread_handle: *mut c_void,
    process_access: u32,
    thread_access: u32,
    process_obj_attr: *mut c_void,
    thread_obj_attr: *mut c_void,
    process_flags: u32,
    thread_flags: u32,
    process_params: *mut c_void,
    create_info: *mut c_void,
    attr_list: *mut c_void,
) -> i32 { unsafe {
    let o = match O_NTCUP.get() {
        Some(o) => o,
        // Unreachable (O_NTCUP is set before enable_all_hooks), but unlike a wait detour, returning
        // STATUS_SUCCESS (0) here would be a FAKE spawn success - the caller would use uninitialized
        // handles and crash. Fail loudly with STATUS_UNSUCCESSFUL instead.
        None => return STATUS_UNSUCCESSFUL,
    };
    // Count only a direct call, not the CreateProcess* funnel (already inherited). Never inject.
    let direct = !spawning();
    if direct {
        bump(IDX_NTCUP);
    }
    let status = o(
        process_handle,
        thread_handle,
        process_access,
        thread_access,
        process_obj_attr,
        thread_obj_attr,
        process_flags,
        thread_flags,
        process_params,
        create_info,
        attr_list,
    );
    // A direct spawn that succeeded is a child nobody will inject into - name it in our own slot so
    // the family verdict can count a process that runs on the real clock (rule 4). This is the ONE
    // place this detour looks through a parameter: the first one is the out `PHANDLE` in every
    // published layout of this call (phnt, ReactOS, and the kernel's own prototype agree on it), and
    // the original has just written it. Read only on NT_SUCCESS (status >= 0) and only when non-null,
    // so a failed create never dereferences anything. A bad handle makes `GetProcessId` return 0,
    // which `record_uncovered_child` ignores - the failure mode is an unnamed child, not a fault.
    if direct && status >= 0 && !process_handle.is_null() {
        let child = HANDLE(core::ptr::read_unaligned(process_handle as *const *mut c_void));
        let pid = GetProcessId(child);
        if let Some(c) = live_cov() {
            record_uncovered_child(c, pid);
        }
    }
    status
}}

#[cfg(test)]
mod tests {
    use super::*;

    /// A child is counted as uncovered when its load failed, and when it loaded but never signed in while
    /// the registry still had room - its install failed after the library loaded (R4-S2). Past the end
    /// of the registry a missing pid proves nothing, and `coverage.pid_registry_full` speaks for it.
    #[test]
    fn a_child_that_loaded_but_never_signed_in_ran_uncovered() {
        let room = MAX_COV_PIDS as u32;
        assert!(child_ran_uncovered(false, false, 3), "the load failed");
        assert!(!child_ran_uncovered(true, true, 3), "loaded and signed in");
        assert!(child_ran_uncovered(true, false, 3), "loaded, no pid, room left");
        assert!(child_ran_uncovered(true, false, room), "the last slot was still a slot");
        assert!(!child_ran_uncovered(true, false, room + 1), "the registry was full");
    }
}
