//! Chrono Mock injected hook (Stage 6): substitute the full set of wall-clock
//! channels, report the session zone, and optionally scale the duration axis.
//!
//! On `DLL_PROCESS_ATTACH` this opens the session control memory (`Local\ChronoCtl`),
//! installs a MinHook detour on every time export listed in `chrono_ctl::CHANNELS`,
//! and records each covered channel in the control block. The wall detours return
//! `a_fake + (quit_now - a_real) * multiplier` (multiplier from the anchor), anchored
//! on `QueryUnbiasedInterruptTime` (ADR-5). The UTC channels return that instant
//! directly, `GetLocalTime` shifts it back into the session zone by `tz_bias`, and
//! the zone detours report the session zone (`Bias = tz_bias`, no DST) so a target
//! that asks its offset agrees with `GetLocalTime`.
//!
//! The duration axis (`GetTickCount`, `GetTickCount64`, `QueryUnbiasedInterruptTime`) is
//! scaled by the multiplier only when scale_duration is set, and never below real speed - so the
//! monotonic clock keeps advancing even when the wall clock is frozen (untouchable
//! rule 3). `QueryPerformanceCounter` and `timeGetTime` are deliberately left real
//! (ADR-2) only as far as QPC goes, and QPC scales under its own opt-in. `timeGetTime` LEFT
//! that exception on 2026-09-07: it returns the same milliseconds-since-boot as `GetTickCount`,
//! so it rides the duration axis with it. Once QUIT is hooked, the anchor math reads it through
//! the trampoline so the scaled output never feeds back.
//!
//! Under the SAME scale_duration flag the wait axis is scaled too (ADR-7): a wait's
//! timeout is divided by the multiplier (real wait = requested / M), so a thread that
//! blocks on time wakes in lockstep with the scaled clock it reads. `INFINITE` and 0 pass
//! through untouched. `Sleep`, `SleepEx`, and the shared funnel `NtDelayExecution` are covered
//! (ADR-7 class A) - a thread-local guard scales an internal cascade (Sleep or SleepEx bottoming
//! out on NtDelayExecution) exactly once. The kernel32 object waits (`WaitForSingleObject(Ex)`,
//! `WaitForMultipleObjects(Ex)`, `SignalObjectAndWait`, ADR-7 class B) are COUNTED and NOT scaled unless
//! the session asks (`limit`, ADR-37) - shortening a wait on real I/O would fake a timeout, so they ride
//! their own `observed` bucket with an audit warning, and a separate thread-local guard counts each
//! app-level wait once. So are the waits on a completion port (`GetQueuedCompletionStatus(Ex)`).
//! The user32 message waits (`MsgWaitForMultipleObjects(Ex)`) join them on the same guard when the
//! target has user32 loaded (resolved lazily, honest partial if absent). The settable waitable timers
//! (`SetWaitableTimer(Ex)`, ADR-7 class C) ARE scaled - a relative due-time and a periodic lPeriod
//! divide by M, and an absolute due-time is converted to a scaled relative interval - on their own
//! thread-local guard. `SetTimer` and `SetCoalescableTimer` (user32, ADR-7 class C) scale their uElapse
//! interval so WM_TIMER keeps step with the fake clock, on the same guard.
//! `timeSetEvent` (winmm, ADR-7 class C) is OBSERVED, not scaled - counted with its own audit warning
//! but left real, because scaling it would shift audio/MIDI timing (the winmm cost ADR-2 avoids). The
//! thread-pool timers `SetThreadpoolTimer` / `SetThreadpoolTimerEx` (kernel32, ADR-7 class C) scale
//! like `SetWaitableTimer` (FILETIME due + msPeriod + msWindowLength by M).
//!
//! A jump or a change of speed reaches what was set before it (ADR-36): the timers are remembered as they
//! are set (`table`) and set again by the watcher (`follow`), a long sleep is woken to work out how much of
//! it is left (`sleep`), and the program's windows are told of a jump (`change`).
//!
//! ABSOLUTE, not delta: a detour computes the fake instant from the anchor and never
//! calls another channel's original. So there is no cross-channel re-entrancy and no
//! double-shift, and hence no thread-local re-entrancy guard - the spike's E2 guard
//! was an artifact of an earlier delta design (`original + delta`) and does not apply.
//! The one wall exception is `NtQuerySystemInformation(SystemTimeOfDayInformation)`: a syscall
//! stub returns the real time from the kernel, so its detour wraps its OWN original and patches
//! only the CurrentTime field (the other fields stay real). It still calls no other channel's
//! original, so the invariant holds.
//!
//! Child processes inherit the session via `CreateProcessW` / `CreateProcessA` detours on kernel32 and
//! the `CreateProcessInternalW` funnel in kernelbase under them (ADR-3, R4/11), under a user token
//! (`CreateProcessAsUserW`) when it is the same account and not a sandbox (`token`). A spawn that is left
//! out there, or calls `NtCreateUserProcess` straight, is OBSERVED, not injected:
//! counted and warned (its child may be uncovered), never self-injected - that would mean
//! manipulating undocumented native structures for near-zero real value. A thread-local guard keeps
//! the CreateProcess* funnel to NtCreateUserProcess from counting as a direct spawn.

#![allow(non_snake_case)]

mod block;
mod change;
mod children;
mod clock;
mod connections;
mod detour;
mod duration;
mod engine;
mod flags;
mod follow;
mod install;
mod late;
mod limit;
mod load;
mod notify;
mod originals;
mod sleep;
mod starts;
mod table;
mod threads;
mod timers;
mod token;
mod waits;
mod wall;
mod watch;
mod zone;

use std::ffi::c_void;
use std::sync::atomic::Ordering;

use chrono_ctl::{cov_at_mut, mark_exit_began, MAX_COV_PIDS, read_pid};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::Diagnostics::Debug::OutputDebugStringA;
use windows::Win32::System::SystemServices::{DLL_PROCESS_ATTACH, DLL_PROCESS_DETACH};
use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
use windows::core::PCSTR;

use crate::block::{COV_SLOT, ctl_ptr};
use crate::clock::real_counter;
use crate::flags::LOADER_THREAD;
use crate::install::{attach_answer, install, InstallError};
use crate::load::SELF_HMOD;
use crate::waits::unobserved;

/// Write one line to the debugger's log. Diagnostics only (stderr-equivalent for an injected DLL) - it
/// never affects coverage, and that needs `unobserved`: with a debug monitor listening, OutputDebugStringA
/// waits on its buffer inside kernelbase through the exported WaitForSingleObjectEx, which the hook
/// observes. A line of ours must not reach the audit as a wait of the target's.
///
/// From a buffer on the stack, not a `CString`: a detour reaches
/// this on its cold paths - a watcher that could not start, axes released from a half-written anchor, a
/// child the target starts - and a detour does not allocate (H4, R5-A11). A message past the buffer is
/// cut there, and one with a NUL in it ends at the NUL.
pub(crate) fn log(msg: &str) {
    let mut line = [0u8; 512];
    let len = msg.bytes().take(line.len() - 1).take_while(|b| *b != 0).count();
    line[..len].copy_from_slice(&msg.as_bytes()[..len]);
    unobserved(|| unsafe { OutputDebugStringA(PCSTR(line.as_ptr())) })
}

/// Whether a detach is this process's own exit, which the hook marks for the core (ADR-4, 2026-11-12): the
/// loader passes a `reserved` that is not null when the process is ending and null for a `FreeLibrary`, and
/// only a slot that still names this process is this process's to mark - a block a new session reclaimed
/// may have given the slot to another.
fn marks_exit(reserved_is_null: bool, slot_pid: u32, own_pid: u32) -> bool {
    !reserved_is_null && own_pid != 0 && slot_pid == own_pid
}

/// Mark the moment this process began to exit in its slot, for the core's guard window (ADR-4). Runs under
/// the loader lock as the process ends, so it allocates nothing, touches no thread-local storage, logs
/// nothing and takes no lock: two reads of the block and one atomic store. The core reads the mark only
/// for the process it launched and only while it waits on the window, so a mark nobody reads costs one
/// counter read at the end of a process.
///
/// # Safety
/// Called from `DllMain` for `DLL_PROCESS_DETACH`, with whether its `reserved` was null.
unsafe fn mark_own_exit(reserved_is_null: bool) { unsafe {
    let (Some(ctl), Some(&slot)) = (ctl_ptr(), COV_SLOT.get()) else {
        return;
    };
    if slot >= MAX_COV_PIDS || !marks_exit(reserved_is_null, read_pid(ctl, slot), GetCurrentProcessId()) {
        return;
    }
    mark_exit_began(cov_at_mut(ctl, slot), real_counter());
}}

#[unsafe(no_mangle)]
pub extern "system" fn DllMain(hinst: HMODULE, reason: u32, reserved: *mut c_void) -> i32 {
    if reason == DLL_PROCESS_DETACH {
        // SAFETY: this is `DllMain` for `DLL_PROCESS_DETACH`.
        unsafe { mark_own_exit(reserved.is_null()) };
        return 1;
    }
    if reason != DLL_PROCESS_ATTACH {
        return 1; // the answer is ignored for every other reason (MS Learn, `DllMain`)
    }
    // Remember our own module so we can inject the same DLL into children (ADR-3).
    let _ = SELF_HMOD.set(hinst.0 as usize);
    // And the thread that loads it, which is the injector's, before any detour stands.
    // SAFETY: GetCurrentThreadId reads this thread's TEB and takes no argument.
    LOADER_THREAD.store(unsafe { GetCurrentThreadId() }, Ordering::Relaxed);
    let installed = unsafe { install() };
    match &installed {
        Ok(()) => {}
        Err(InstallError::Refused(why)) => log(&format!("[chrono_hook] not joining this session: {why}")),
        Err(InstallError::Failed(why)) => log(&format!("[chrono_hook] install failed: {why}")),
    }
    attach_answer(&installed)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The exit is marked only for the process's own end, never for an unload, and only in a slot that
    /// still names this process - a reclaimed block may have given it to another (ADR-4).
    #[test]
    fn only_the_process_s_own_end_in_its_own_slot_is_marked() {
        assert!(marks_exit(false, 42, 42), "the process ends, its slot names it");
        assert!(!marks_exit(true, 42, 42), "a FreeLibrary is not the end of the process");
        assert!(!marks_exit(false, 43, 42), "the slot names another process now");
        assert!(!marks_exit(false, 0, 42), "the slot was never published");
        assert!(!marks_exit(false, 0, 0), "no pid to compare is no mark");
    }
}
