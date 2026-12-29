//! The wait axis (ADR-7): delays are scaled (class A), object waits are counted and left real unless the
//! session asks for their limits as well (class B, `limit`). The hook's own waits, which must not be counted,
//! go through here too.

use std::cell::Cell;
use std::ffi::c_void;

use chrono_ctl::{
    bump_waits_at_floor, delay_hit_floor, IDX_GQCS, IDX_GQCSEX, IDX_MWFMO, IDX_MWFMOEX, IDX_NTDELAY, IDX_SCVCS,
    IDX_SCVSRW, IDX_SLEEP, IDX_SLEEPEX, IDX_SOAW, IDX_WFMO, IDX_WFMOEX, IDX_WFSO, IDX_WFSOEX, IDX_WOA, IDX_WSAWFME,
    scale_delay_deadline, scale_delay_interval, scale_wait, wait_hit_floor,
};
use windows::Win32::Foundation::{ERROR_TIMEOUT, GetLastError, HANDLE, WAIT_FAILED};
use windows::Win32::System::Threading::{
    GetCurrentThread, INFINITE, SwitchToThread, WaitForMultipleObjects, WaitForSingleObject, WaitForSingleObjectEx,
};

use crate::block::{bump, live_cov};
use crate::clock::{fake_now_and_dur_m, relative_rate};
use crate::flags::{enter_detour, FlagRestore, set_flag, thread_has_tls, wait_runs_application};
use crate::limit::{Limit, wait_out};
use crate::originals::{
    O_GQCS, O_GQCSEX, O_MWFMO, O_MWFMOEX, O_NTDELAY, O_SCVCS, O_SCVSRW, O_SLEEP, O_SLEEPEX, O_SOAW, O_WFMO,
    O_WFMOEX, O_WFSO, O_WFSOEX, O_WOA, O_WSAWFME, STATUS_UNSUCCESSFUL,
};
use crate::sleep::{sleep_until, Slept};
use crate::watch::detached;

/// `WAIT_OBJECT_0` as the raw value the trampoline returns: the first handle waited on was signalled.
pub(crate) const WAIT_OBJECT_0_CODE: u32 = 0;

/// `WAIT_TIMEOUT` as the raw value the wait returns. Spelled out because the wait goes through the
/// `WaitForSingleObject` TRAMPOLINE (`O_WFSO`), which hands back a bare `u32`, not the typed
/// `WAIT_EVENT` the windows crate would.
pub(crate) const WAIT_TIMEOUT_CODE: u32 = 258;

/// Wait via the ORIGINAL WaitForSingleObject (trampoline) when it is hooked, so the hook's own
/// internal waits (the core watcher, child injection) are never counted as the target's
/// object-wait usage (ADR-7 class B - the audit must count the app's waits, not our machinery's,
/// rule 4). With WFSO unhooked (scale_duration off) the direct call is not counted either.
///
/// The trampoline alone stopped being enough when the waits moved into kernelbase: there, 64-bit
/// WaitForSingleObject is two instructions ending in a jump to the EXPORTED WaitForSingleObjectEx,
/// which is hooked too. Without the flag `unobserved` raises, the watcher's startup polling (a wait
/// every 20 ms while modules may still arrive) reached the audit as waits the application never made:
/// measured on a probe that waits on nothing, WaitForSingleObjectEx = 30.
///
/// # Safety
/// `h` must be a valid handle to wait on.
pub(crate) unsafe fn wait_raw(h: HANDLE, ms: u32) -> u32 { unsafe {
    unobserved(|| match O_WFSO.get() {
        Some(o) => o(h, ms),
        None => WaitForSingleObject(h, ms).0,
    })
}}

/// Wait on any of several objects through the original `WaitForMultipleObjects`, unseen by the audit - the
/// hook's own wait, as `wait_raw` is for one.
///
/// # Safety
/// They must be valid handles to wait on, one at least and no more than Windows takes in one wait (64).
pub(crate) unsafe fn wait_any_raw(handles: &[HANDLE], ms: u32) -> u32 { unsafe {
    unobserved(|| match O_WFMO.get() {
        Some(o) => o(handles.len() as u32, handles.as_ptr(), 0, ms),
        None => WaitForMultipleObjects(handles, false, ms).0,
    })
}}

/// Pause this thread for `ms` without a `Sleep`, which the hook counts and scales as the application's own under
/// `--scale-duration`. A wait on this thread's own handle cannot be signalled while the thread runs, so it
/// times out after `ms`, and `wait_raw` keeps it out of the audit.
pub(crate) fn pause(ms: u32) {
    // SAFETY: the handle that stands for the calling thread is always valid on it.
    unsafe {
        let _ = wait_raw(GetCurrentThread(), ms);
    }
}

/// Let another thread have the rest of this one's turn, as a call of the hook's own.
pub(crate) fn give_up_the_turn() {
    // SAFETY: takes no argument and touches nothing of this process.
    undelayed(|| unsafe {
        let _ = SwitchToThread();
    });
}

/// Run a call of the hook's OWN that may end in `NtDelayExecution`, with the flag raised, so that it passes
/// through as the end of a `Sleep` does: neither counted nor scaled. `SwitchToThread` ends there (kernelbase of
/// Windows 11 26300, measured 2026-12-29), and the report gave the application a call it had not made in 5 of
/// 180 sessions, whenever the watcher had to wait for a timer the application was just setting.
fn undelayed<R>(f: impl FnOnce() -> R) -> R {
    let _guard = set_flag(&SCALING_WAIT, true);
    f()
}

// Wait axis (ADR-7 class A): divide a blocking wait's timeout by the duration multiplier so
// a thread that blocks on time wakes in lockstep with the scaled clock it reads. INFINITE and
// 0 pass through (scale_wait). Unlike the absolute wall detours, a wait detour is RELATIVE - it
// calls the original with a modified argument, and the original may re-enter another hooked wait
// export on the same thread. A thread-local guard makes each app-level wait scale exactly once
// and be counted against the export the app actually called, never an internal cascade. Both
// Sleep and SleepEx bottom out on NtDelayExecution, so with that funnel hooked the guard is
// load-bearing: Sleep scales at h_sleep, then re-enters h_ntdelay, which the flag makes pass
// through unscaled. Since the two stand in kernelbase (2026-09-23) a Sleep crosses THREE detours:
// kernelbase's Sleep reaches the exported SleepEx, and SleepEx reaches NtDelayExecution. Measured on
// both bitnesses with every guard off (R4/10b, `tools/probes/pcascade`), Sleep(0) and SleepEx(0)
// included. Before the move, a Sleep through the api-set never met h_sleep: it was scaled at
// h_ntdelay and counted under that name - measured, scaled x57, NtDelayExecution +3.
//
// The flag is up only while the thread runs Windows' own code between two of these detours. An
// alertable wait is where Windows runs the application's APCs, and an APC is the application's code:
// a Sleep in it is an application call, to be scaled and counted. So the flag goes down for the
// kernel wait itself (`wait_runs_application`) and comes back up when the wait returns into Windows'
// code. Until R4/10b it stood through the whole call, and a Sleep(1200) inside an APC ran 1.2 s real
// at x60 and went uncounted (R4-N7, measured on x64 and x86). The same placement settles an exception
// that leaves an APC: it unwinds past every frame between the APC and its handler, and whether or
// not those frames put their flags back, the flag it leaves behind is the lowered one - the state of
// a thread outside any wait. Before, the flag stayed up and every later Sleep of that thread ran real.

thread_local! {
    pub(crate) static SCALING_WAIT: Cell<bool> = const { Cell::new(false) };
    /// What the `Sleep` this thread is in was asked for, in the form `NtDelayExecution` takes it (`asking`).
    static ASKED: Cell<i64> = const { Cell::new(0) };
}

/// Make the call of a `Sleep` or `SleepEx` for `ms` that the application itself has made, with what it asked for
/// put down for the `NtDelayExecution` the call ends in. That one is given the time already divided. Multiplying
/// it back by the speed of a moment later is not the same: with a change to x600 in between, a sleep of a minute
/// came out as ten hours.
///
/// Put back afterwards, because an alertable sleep can run code of the application that sleeps as well.
fn asking<R>(ms: u32, sleep: impl FnOnce() -> R) -> R {
    // The endless sleep is the longest delay there is, which `sleep_until` leaves alone.
    let due = if ms == INFINITE { i64::MIN } else { -i64::from(ms) * 10_000 };
    let outer = ASKED.replace(due);
    let slept = sleep();
    ASKED.set(outer);
    slept
}

/// Record that one wait could not be divided by the full multiplier, so the audit can say so.
///
/// Silent partial coverage is what rule 27 calls a breach rather than a compromise, and this is
/// exactly a partial: the wait is still shortened, just not by M. Counting it here, in the process
/// that made the call, keeps it attributable like every other piece of per-process evidence.
fn note_wait_at_floor() {
    if let Some(p) = live_cov() {
        unsafe { bump_waits_at_floor(p) }
    }
}

/// Count a timeout the floor has to hold at the rate `m` (`note_wait_at_floor`).
pub(crate) fn note_if_at_floor(ms: u32, m: i64) {
    if wait_hit_floor(ms, m) {
        note_wait_at_floor();
    }
}

/// The scaled timeout, counting the case where the floor had to hold it.
pub(crate) fn scaled_wait_ms(ms: u32, m: i64) -> u32 {
    note_if_at_floor(ms, m);
    scale_wait(ms, m)
}

/// Decide whether this wait call is the top-level app call we should scale. Returns the
/// duration multiplier and a guard (held across the original call, so an inner cascade sees the
/// flag set and passes through) when it is - None when this is an internal cascade (pass the
/// original through, uncounted). A detached core gives multiplier 1 (real time). Bumps coverage
/// only for a top-level app call, so the audit counts what the app called, not what Windows
/// re-entered.
fn try_enter_wait(idx: usize) -> Option<(i64, FlagRestore)> {
    // None is an internal cascade: pass through, do not bump.
    let guard = enter_detour(&SCALING_WAIT)?;
    bump(idx);
    if detached() {
        // The core is gone, so this wait runs real - but it still cascades internally (Sleep funnels
        // into NtDelayExecution), and without the guard the inner call counted as a second top-level
        // call. The guard is held here too, so one application wait is one tally either way (rule 4).
        return Some((1, guard)); // multiplier 1 = real time, unchanged
    }
    Some((relative_rate(), guard))
}

/// An absolute `NtDelayExecution` deadline - a wall-clock instant the application computed from the fake
/// clock - as the real relative delay until the fake clock reaches it (R5-D2), or as an instant long past
/// when it has already reached it (R5-D59), or `None` when the session is gone and the wall is real again.
/// Converted in every session: before R5 it went to the kernel as it was, under `--scale-duration` too,
/// and the kernel compares it with the real clock.
fn absolute_delay(deadline: i64) -> Option<i64> {
    let (fake_now, wall_m) = fake_now_and_dur_m()?;
    Some(scale_delay_deadline(deadline, fake_now, wall_m))
}

pub(crate) unsafe extern "system" fn h_sleep(ms: u32) { unsafe {
    let o = match O_SLEEP.get() {
        Some(o) => o,
        None => return,
    };
    match try_enter_wait(IDX_SLEEP) {
        // On this branch the thread has the storage `asking` needs: without it there is no guard.
        Some((m, _guard)) => asking(ms, || o(scaled_wait_ms(ms, m))),
        None => o(ms),
    }
}}

pub(crate) unsafe extern "system" fn h_sleepex(ms: u32, alertable: i32) -> u32 { unsafe {
    let o = match O_SLEEPEX.get() {
        Some(o) => o,
        None => return 0,
    };
    match try_enter_wait(IDX_SLEEPEX) {
        Some((m, _guard)) => asking(ms, || o(scaled_wait_ms(ms, m), alertable)),
        None => o(ms, alertable),
    }
}}

// NtDelayExecution is the shared funnel Sleep and SleepEx bottom out on, so hooking it makes the
// re-entrancy guard load-bearing (a scaled Sleep re-enters here and must pass through). It also
// catches callers that reach ntdll directly. The interval is signed 100 ns: a negative (relative) delay is
// scaled under scale_duration, a positive (absolute deadline) one is converted in every session (R5-D2),
// and a null passes through. It stands in every session for that reason, and without scale_duration every
// Sleep of the application reaches it unscaled (`relative_rate`). Its original is the kernel wait of every
// scaled wait, so this is where the flag goes down for an alertable one, whether the call came from the
// application or down a cascade (R4-N7), and where a long one is made to hear of a change of the session's
// clock (`sleep_until`, ADR-36).
pub(crate) unsafe extern "system" fn h_ntdelay(alertable: u8, interval: *const i64) -> i32 { unsafe {
    let o = match O_NTDELAY.get() {
        Some(o) => o,
        None => return STATUS_UNSUCCESSFUL, // no trampoline: no delay happened, so do not report success
    };
    let kernel_wait = |interval: *const i64| wait_runs_application(&SCALING_WAIT, alertable != 0, || o(alertable, interval));
    let entered = try_enter_wait(IDX_NTDELAY);
    if interval.is_null() {
        return kernel_wait(interval);
    }
    let asked = core::ptr::read_unaligned(interval);
    let (due, delay) = match entered {
        Some(_) if asked > 0 => (asked, absolute_delay(asked).unwrap_or(asked)),
        Some((m, _)) => {
            if delay_hit_floor(asked, m) {
                note_wait_at_floor();
            }
            (asked, scale_delay_interval(asked, m))
        }
        // Down from a `Sleep`, which has divided it already. On a thread without thread-local storage it is the
        // application's own delay, which goes on as it came.
        None if thread_has_tls() => (ASKED.get(), asked),
        None => return kernel_wait(interval),
    };
    match sleep_until(due, delay, alertable) {
        Slept::Over(status) => status,
        Slept::Left(left) => kernel_wait(&left),
    }
}}

// Wait axis class B (ADR-7, option b): object waits are COUNTED and NOT scaled, unless the session asks
// for it (`scale_waits`, ADR-37). Shortening a wait on a real I/O / hardware / IPC handle would fake a
// timeout, so each detour forwards the timeout untouched and the audit warns instead. With the option the
// limit runs on the session's clock (`limit`), and the audit warns of the timeouts. The subtlety is that an
// object-wait export may internally reach another hooked one (WaitForSingleObject -> ...Ex,
// WaitForMultipleObjects -> ...Ex), so a thread-local guard counts each app-level wait once,
// attributed to the export the app actually called - an internal cascade passes through uncounted.
// The same guard keeps a limit from being shortened again at every level of a cascade. It is separate from
// class A's scaling guard - the two wait families never cross-nest (Sleep/NtDelay do not call WaitForX and
// vice versa).
// Measured on Win11 26200 (guard on vs off, psleep) while these stood on kernel32's stubs: the
// cascades did not reach a hooked partner. Since they stand in kernelbase (2026-09-23) the guard
// is load-bearing: 64-bit WaitForSingleObject there is `xor r8d, r8d` and a jump to the exported
// WaitForSingleObjectEx, and 29 other places in kernelbase call that export directly, among them
// GetOverlappedResult and OutputDebugStringA. The hook's own waits go through `unobserved`.
//
// The cascades, measured with every guard off on both bitnesses (R4/10b, `tools/probes/pcascade`):
// WaitForSingleObject -> ...Ex, WaitForMultipleObjects -> ...Ex, WSAWaitForMultipleEvents ->
// WaitForMultipleObjectsEx, and on 32-bit only MsgWaitForMultipleObjects -> ...Ex. Nothing else
// reaches a hooked partner, the condition-variable waits included. So the alertable forms of
// ...Ex, SignalObjectAndWait and MsgWaitForMultipleObjectsEx make the kernel wait themselves, and
// they lower the flag for it the way h_ntdelay does for class A: a wait inside an APC is counted
// as the application's, and an exception leaving the APC leaves the flag down (R4-N7). The outer
// forms never lower it, or the cascade below them would count twice.

thread_local! {
    static OBSERVING_WAIT: Cell<bool> = const { Cell::new(false) };
}

/// Count an app-level object wait once, unless this is an internal cascade from another hooked
/// object-wait export (then the outer call already counted it, and settled its limit). Answers how long
/// the wait may last and, when this is the top-level call, a guard, held across the forwarded original so
/// the cascade sees the flag set.
fn enter_object_wait(idx: usize, ms: u32) -> (Limit, Option<FlagRestore>) {
    match enter_detour(&OBSERVING_WAIT) {
        Some(guard) => {
            bump(idx);
            (Limit::asked(ms), Some(guard))
        }
        None => (Limit::Real(ms), None),
    }
}

/// Whether a wait that answers with one of the `WAIT_*` values ran out of time.
fn timed_out(ended: &u32) -> bool {
    *ended == WAIT_TIMEOUT_CODE
}

/// Run a call of the hook's OWN that may end in an observed wait, with the flag raised and nothing
/// counted, so the wait it reaches passes through as a cascade would. The flag goes back to what it
/// was, so a nested use leaves an outer wait's flag alone.
pub(crate) fn unobserved<R>(f: impl FnOnce() -> R) -> R {
    let _guard = set_flag(&OBSERVING_WAIT, true);
    f()
}

pub(crate) unsafe extern "system" fn h_wfso(handle: HANDLE, ms: u32) -> u32 { unsafe {
    let o = match O_WFSO.get() {
        Some(o) => o,
        None => return WAIT_FAILED.0, // no trampoline: fail the wait, never claim it was signalled
    };
    let (limit, _g) = enter_object_wait(IDX_WFSO, ms);
    wait_out(limit, timed_out, |ms| o(handle, ms))
}}

pub(crate) unsafe extern "system" fn h_wfsoex(handle: HANDLE, ms: u32, alertable: i32) -> u32 { unsafe {
    let o = match O_WFSOEX.get() {
        Some(o) => o,
        None => return WAIT_FAILED.0, // no trampoline: fail the wait, never claim it was signalled
    };
    let (limit, _g) = enter_object_wait(IDX_WFSOEX, ms);
    wait_out(limit, timed_out, |ms| {
        wait_runs_application(&OBSERVING_WAIT, alertable != 0, || o(handle, ms, alertable))
    })
}}

pub(crate) unsafe extern "system" fn h_wfmo(count: u32, handles: *const HANDLE, wait_all: i32, ms: u32) -> u32 { unsafe {
    let o = match O_WFMO.get() {
        Some(o) => o,
        None => return WAIT_FAILED.0, // no trampoline: fail the wait, never claim it was signalled
    };
    let (limit, _g) = enter_object_wait(IDX_WFMO, ms);
    wait_out(limit, timed_out, |ms| o(count, handles, wait_all, ms))
}}

pub(crate) unsafe extern "system" fn h_wfmoex(
    count: u32,
    handles: *const HANDLE,
    wait_all: i32,
    ms: u32,
    alertable: i32,
) -> u32 { unsafe {
    let o = match O_WFMOEX.get() {
        Some(o) => o,
        None => return WAIT_FAILED.0, // no trampoline: fail the wait, never claim it was signalled
    };
    let (limit, _g) = enter_object_wait(IDX_WFMOEX, ms);
    wait_out(limit, timed_out, |ms| {
        wait_runs_application(&OBSERVING_WAIT, alertable != 0, || o(count, handles, wait_all, ms, alertable))
    })
}}

pub(crate) unsafe extern "system" fn h_soaw(signal: HANDLE, wait: HANDLE, ms: u32, alertable: i32) -> u32 { unsafe {
    let o = match O_SOAW.get() {
        Some(o) => o,
        None => return WAIT_FAILED.0, // no trampoline: fail the wait, never claim it was signalled
    };
    let (limit, _g) = enter_object_wait(IDX_SOAW, ms);
    let mut signalled = false;
    wait_out(limit, timed_out, |ms| {
        wait_runs_application(&OBSERVING_WAIT, alertable != 0, || {
            // The object is signalled once, with the first part of the wait. The rest only wait.
            if std::mem::replace(&mut signalled, true) { wait_on(wait, ms, alertable) } else { o(signal, wait, ms, alertable) }
        })
    })
}}

/// `WaitForSingleObjectEx` under the detours, for a part of a wait that is counted already.
///
/// # Safety
/// As the API itself.
unsafe fn wait_on(handle: HANDLE, ms: u32, alertable: i32) -> u32 { unsafe {
    match O_WFSOEX.get() {
        Some(o) => o(handle, ms, alertable),
        None => WaitForSingleObjectEx(handle, ms, alertable != 0).0,
    }
}}

// The message waits live in user32. Same class-B story, and
// the same counting guard - MsgWaitForMultipleObjects reaches ...Ex on 32-bit (measured, R4/10b), not
// on 64-bit. The Ex form drops fWaitAll and reorders its args (see the fn types), and takes its
// alertable switch as the MWMO_ALERTABLE bit of its flags.

/// MWMO_ALERTABLE in MsgWaitForMultipleObjectsEx's flags (winuser.h).
const MWMO_ALERTABLE_FLAG: u32 = 0x0002;
pub(crate) unsafe extern "system" fn h_mwfmo(
    count: u32,
    handles: *const HANDLE,
    wait_all: i32,
    ms: u32,
    wake_mask: u32,
) -> u32 { unsafe {
    let o = match O_MWFMO.get() {
        Some(o) => o,
        None => return WAIT_FAILED.0, // no trampoline: fail the wait, never claim it was signalled
    };
    let (limit, _g) = enter_object_wait(IDX_MWFMO, ms);
    wait_out(limit, timed_out, |ms| o(count, handles, wait_all, ms, wake_mask))
}}

pub(crate) unsafe extern "system" fn h_mwfmoex(
    count: u32,
    handles: *const HANDLE,
    ms: u32,
    wake_mask: u32,
    flags: u32,
) -> u32 { unsafe {
    let o = match O_MWFMOEX.get() {
        Some(o) => o,
        None => return WAIT_FAILED.0, // no trampoline: fail the wait, never claim it was signalled
    };
    let (limit, _g) = enter_object_wait(IDX_MWFMOEX, ms);
    let alertable = flags & MWMO_ALERTABLE_FLAG != 0;
    wait_out(limit, timed_out, |ms| {
        wait_runs_application(&OBSERVING_WAIT, alertable, || o(count, handles, ms, wake_mask, flags))
    })
}}

// The four waits added on 2026-09-08. Same shape as the family above and for the same reason: a
// timeout on a condition variable, an address or a socket event can be a real one. What changes is that
// a target which blocks on one of these is no longer invisible to the audit.
//
// The two waits on a condition variable are the ones not made in parts: the thread is not on the variable
// between two parts, so a wake-up that comes then would be lost. They get their whole limit at the speed they
// start at and hear of no change. A wait on an address compares the value again before it waits, so nothing
// is lost there.
//
// The guard of `enter_object_wait` matters for WSAWaitForMultipleEvents, which reaches WaitForMultipleObjectsEx
// (the documentation says so and R4/10b measured it on both bitnesses) - without the guard one blocked
// thread would be counted twice. This comment used to say the condition-variable waits reach the
// address wait underneath as well. Measured with every guard off, they reach no hooked wait at all:
// WaitOnAddress is a kernelbase export and they wait below it.

pub(crate) unsafe extern "system" fn h_scvsrw(cv: *mut c_void, lock: *mut c_void, ms: u32, flags: u32) -> i32 { unsafe {
    let o = match O_SCVSRW.get() {
        Some(o) => o,
        None => return 0, // no trampoline: report the failure, never claim the sleep succeeded
    };
    let (limit, _g) = enter_object_wait(IDX_SCVSRW, ms);
    o(cv, lock, limit.at_this_speed(), flags)
}}

pub(crate) unsafe extern "system" fn h_scvcs(cv: *mut c_void, cs: *mut c_void, ms: u32) -> i32 { unsafe {
    let o = match O_SCVCS.get() {
        Some(o) => o,
        None => return 0, // no trampoline: report the failure, never claim the sleep succeeded
    };
    let (limit, _g) = enter_object_wait(IDX_SCVCS, ms);
    o(cv, cs, limit.at_this_speed())
}}

pub(crate) unsafe extern "system" fn h_woa(
    address: *const c_void,
    compare: *const c_void,
    size: usize,
    ms: u32,
) -> i32 { unsafe {
    let o = match O_WOA.get() {
        Some(o) => o,
        None => return 0, // no trampoline: report the failure, never claim the wait succeeded
    };
    let (limit, _g) = enter_object_wait(IDX_WOA, ms);
    let ran_out = |ended: &i32| *ended == 0 && GetLastError() == ERROR_TIMEOUT;
    wait_out(limit, ran_out, |ms| o(address, compare, size, ms))
}}

pub(crate) unsafe extern "system" fn h_wsawfme(
    count: u32,
    events: *const HANDLE,
    wait_all: i32,
    ms: u32,
    alertable: i32,
) -> u32 { unsafe {
    let o = match O_WSAWFME.get() {
        Some(o) => o,
        // WSA_WAIT_FAILED is WAIT_FAILED (0xFFFFFFFF) - fail the wait, never claim it was signalled.
        None => return WAIT_FAILED.0,
    };
    let (limit, _g) = enter_object_wait(IDX_WSAWFME, ms);
    wait_out(limit, timed_out, |ms| o(count, events, wait_all, ms, alertable))
}}

// The waits on a completion port, where a program waits for its files and sockets and, in Node.js and Python's
// asyncio, for its next timer as well. Neither reaches another hooked export: they end in
// NtRemoveIoCompletion and its Ex form, and only the Ex form can be alertable.

pub(crate) unsafe extern "system" fn h_gqcs(
    port: HANDLE,
    bytes: *mut u32,
    key: *mut usize,
    overlapped: *mut *mut c_void,
    ms: u32,
) -> i32 { unsafe {
    let o = match O_GQCS.get() {
        Some(o) => o,
        None => return 0, // no trampoline: report the failure, never claim a packet came
    };
    let (limit, _g) = enter_object_wait(IDX_GQCS, ms);
    // The packet of an operation that failed answers 0 as well, with the operation it belongs to beside it.
    let no_packet = || overlapped.is_null() || core::ptr::read_unaligned(overlapped).is_null();
    let ran_out = |ended: &i32| port_wait_ran_out(ended) && no_packet();
    wait_out(limit, ran_out, |ms| o(port, bytes, key, overlapped, ms))
}}

pub(crate) unsafe extern "system" fn h_gqcsex(
    port: HANDLE,
    entries: *mut c_void,
    count: u32,
    removed: *mut u32,
    ms: u32,
    alertable: i32,
) -> i32 { unsafe {
    let o = match O_GQCSEX.get() {
        Some(o) => o,
        None => return 0, // no trampoline: report the failure, never claim a packet came
    };
    let (limit, _g) = enter_object_wait(IDX_GQCSEX, ms);
    wait_out(limit, port_wait_ran_out, |ms| {
        wait_runs_application(&OBSERVING_WAIT, alertable != 0, || o(port, entries, count, removed, ms, alertable))
    })
}}

/// Whether a wait on a completion port that has just answered `ended` says that its time ran out.
fn port_wait_ran_out(ended: &i32) -> bool {
    // SAFETY: reads this thread's own last error.
    *ended == 0 && unsafe { GetLastError() }.0 == WAIT_TIMEOUT_CODE
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the hook does for itself reaches the detours as the inside of a call, and leaves the thread as it
    /// was: the next delay of the application is the application's again.
    #[test]
    fn a_delay_of_the_hook_is_not_one_of_the_application() {
        let counted = || enter_detour(&SCALING_WAIT).is_some();
        assert!(counted());
        assert!(!undelayed(counted), "the hook's own delay was taken for the application's");
        assert!(counted(), "the flag stayed up, and the application's delays went on uncounted");
        let sleep = enter_detour(&SCALING_WAIT);
        undelayed(|| ());
        assert!(!counted(), "a delay of the hook inside a Sleep opened the Sleep to be counted twice");
        drop(sleep);
    }
}
