//! The settable timers (ADR-7 class C).
//!
//! SetWaitableTimer(Ex) ask the kernel to signal a timer after a delay or at an instant. Unlike the
//! object waits (class B, left real), a timer is pure time-keeping, so under scale_duration we SCALE
//! it like class A: a relative due-time and a periodic lPeriod divide by M (scale_timer_due /
//! scale_timer_period). The subtlety is the ABSOLUTE (positive) due-time: the app computed it from
//! the FAKE wall clock, but the kernel reads the REAL clock for absolute timers, so we convert it to
//! the real interval until the fake clock reaches it and forward it as a scaled RELATIVE due
//! (scale_timer_due). That conversion is needed by any session that moves the date, so these detours
//! stand in EVERY session and, without scale_duration, convert the absolute due alone (R5-D2,
//! `make_deadline_hooks`). One thread-local guard makes each app-level call scale exactly once and be
//! counted against the export the app called: SetWaitableTimer may internally reach
//! SetWaitableTimerEx, and double-scaling a due (due/M/M) would fire the timer far too early. This
//! guard is separate from class A's (Sleep) and class B's (object waits) - the three families never
//! cross-nest. Measured on Win11 26200 (psleep, x64+x86): SetWaitableTimer's coverage counts exactly
//! the app's calls (2 via SetWaitableTimer, 1 via SetWaitableTimerEx) and the real wait scales once
//! (~M, not ~M^2), so the internal path does NOT reach the exported ...Ex partner here - the guard is
//! correct policy, not yet load-bearing, protecting other Windows versions and direct ...Ex callers
//! (zasady/03 section 4: measured, not assumed). R4/10b measured it again with every guard off, on both
//! bitnesses: still no cascade. (This comment used to add "like Sleep -> SleepEx in class A" - that
//! one does cascade since the move to kernelbase.) Setting a timer runs no application code, so this
//! flag has nothing to lower: a completion routine runs later, in an alertable wait of its own.

use std::cell::Cell;
use std::ffi::c_void;

use chrono_ctl::armed::Clocks;
use chrono_ctl::{
    bump_timers_at_floor, IDX_SETCTIMER, IDX_SETTIMER, IDX_SWT, IDX_SWTEX, IDX_TIMESETEVENT, IDX_TPTIMER,
    IDX_TPTIMEREX, scale_timer_due, scale_timer_elapse, scale_timer_period, scale_timer_period_ms,
    timer_elapse_hit_floor, timer_period_hit_floor,
};
use windows::Win32::Foundation::{FILETIME, HANDLE};
use windows::Win32::System::Threading::GetCurrentThreadId;

use crate::block::{bump, live_cov};
use crate::clock::{ft_to_i64, i64_to_ft, session_clocks};
use crate::flags::{enter_detour, FlagRestore};
use crate::follow::{
    call_and_remember, close_group, forget, pool_timer, pool_timer_created, Remember, scaled_tolerance, waitable_timer,
    window_timer,
};
use crate::originals::{
    CallbackEnvironment, O_KILLTIMER, O_NTCANCEL, O_SETCTIMER, O_SETTIMER, O_SWT, O_SWTEX, O_TIMESETEVENT, O_TPALLOC,
    O_TPGROUP, O_TPRELEASE, O_TPTIMER, O_TPTIMEREX, STATUS_UNSUCCESSFUL,
};
use crate::table::{How, Key};

thread_local! {
    static SCALING_TIMER: Cell<bool> = const { Cell::new(false) };
}

/// Record that one timer could not be divided by the full multiplier (R5, D8) - the timer twin of
/// `note_wait_at_floor`, for the same reason: a timer held at a floor still runs faster, just not by M,
/// and rule 27 says that part is named rather than left silent.
pub(crate) fn note_timer_at_floor() {
    if let Some(p) = live_cov() {
        unsafe { bump_timers_at_floor(p) }
    }
}

/// A waitable or thread-pool timer period scaled by `scale`, counting the case where the 1 ms floor
/// had to hold it.
fn scaled_timer_period<P: Copy + Into<i64>>(period: P, m: i64, scale: fn(P, i64) -> P) -> P {
    if timer_period_hit_floor(period.into(), m) {
        note_timer_at_floor();
    }
    scale(period, m)
}

/// A waitable or thread-pool timer's due (100 ns, FILETIME convention) as the kernel gets it: a date turned
/// into the real time until the session's clock reaches it, a length of time divided by its rate.
fn timer_due(due: i64, now: &Clocks) -> i64 {
    scale_timer_due(due, now.wall, now.wall_m, now.length_m)
}

/// Decide whether this settable-timer call is the top-level app call we should scale. Returns the
/// duration multiplier and a guard (held across the original call, so an inner cascade to the Ex
/// partner sees the flag set and passes through) when it is - None on an internal cascade (pass
/// through, uncounted) or when the core has detached (real time). Mirrors try_enter_wait on its own
/// flag. Bumps coverage only for a top-level app call (rule 4).
fn try_enter_timer(idx: usize) -> Option<FlagRestore> {
    // None is an internal cascade: pass through, do not bump.
    let guard = enter_detour(&SCALING_TIMER)?;
    bump(idx);
    // The guard is raised whether or not the core is still there. Symmetric to try_enter_wait
    // (R2-S4): with the core gone an internal cascade (SetWaitableTimer -> SetWaitableTimerEx, should
    // a Windows version take that path) must still count as ONE application call rather than two
    // (rule 4). Nothing else is decided here - the caller asks `session_clocks` for the clock and
    // the rate together, and a detached session answers None there, so the arguments are forwarded
    // untouched. This used to return a multiplier of its own, read from a second snapshot of the
    // control block that nothing tied to the one the due date was measured against.
    Some(guard)
}

/// Set a kernel timer through `set`, which takes the due and the period Windows is to have, and remember it
/// for the next change of the session's clock (`follow`). A null due, which Windows refuses, and a session
/// that is over go through as they came.
///
/// # Safety
/// `due`, when it is not null, must point to a due, aligned or not.
unsafe fn set_kernel_timer(timer: HANDLE, due: *const i64, period: i32, how: How, set: impl Fn(*const i64, i32) -> i32) -> i32 { unsafe {
    if due.is_null() {
        return set(due, period);
    }
    call_and_remember(Key::Waitable { handle: timer.0 as usize }, || {
        let Some(now) = session_clocks() else {
            return (set(due, period), Remember::Nothing);
        };
        let asked = core::ptr::read_unaligned(due);
        let answer = set(&timer_due(asked, &now), scaled_timer_period(period, now.length_m, scale_timer_period));
        (answer, if answer == 0 { Remember::AsItWas } else { waitable_timer(asked, period, how, &now) })
    })
}}

pub(crate) unsafe extern "system" fn h_swt(
    timer: HANDLE,
    due: *const i64,
    period: i32,
    pfn: *const c_void,
    arg: *const c_void,
    resume: i32,
) -> i32 { unsafe {
    let o = match O_SWT.get() {
        Some(o) => o,
        None => return 0,
    };
    match try_enter_timer(IDX_SWT) {
        // _guard held across the whole original call, so an internal cascade to SetWaitableTimerEx
        // passes through uncounted and unscaled.
        Some(_guard) => {
            let how = How::Waitable { routine: !pfn.is_null(), resume: resume != 0, tolerable: 0 };
            set_kernel_timer(timer, due, period, how, |due, period| o(timer, due, period, pfn, arg, resume))
        }
        None => o(timer, due, period, pfn, arg, resume),
    }
}}

pub(crate) unsafe extern "system" fn h_swtex(
    timer: HANDLE,
    due: *const i64,
    period: i32,
    pfn: *const c_void,
    arg: *const c_void,
    wake_context: *const c_void,
    tolerable_delay: u32,
) -> i32 { unsafe {
    let o = match O_SWTEX.get() {
        Some(o) => o,
        None => return 0,
    };
    match try_enter_timer(IDX_SWTEX) {
        Some(_guard) => {
            // A context is what makes this call resume a sleeping machine (MS Learn, `SetWaitableTimerEx`).
            let how = How::Waitable { routine: !pfn.is_null(), resume: !wake_context.is_null(), tolerable: tolerable_delay };
            set_kernel_timer(timer, due, period, how, |due, period| {
                o(timer, due, period, pfn, arg, wake_context, tolerable_delay)
            })
        }
        None => o(timer, due, period, pfn, arg, wake_context, tolerable_delay),
    }
}}

/// Set a window timer through `set`, which takes the interval and the tolerance Windows is to have, and
/// remember it for the next change of the session's clock (`follow`). The window, the timer's number and its
/// procedure go through as they came, and a scaled interval under `USER_TIMER_MINIMUM` is Windows' to lift.
fn set_window_timer(
    hwnd: *mut c_void,
    id: usize,
    elapse: u32,
    timer_proc: *const c_void,
    tolerance: Option<u32>,
    set: impl Fn(u32, u32) -> usize,
) -> usize {
    let given = tolerance.unwrap_or(0);
    let set_on = |now: &Clocks| {
        // Windows lifts the scaled interval to its minimum, so this timer runs slower than the session.
        // Counted, because nothing else would say so (R5, D8).
        if timer_elapse_hit_floor(elapse, now.length_m) {
            note_timer_at_floor();
        }
        set(scale_timer_elapse(elapse, now.length_m), scaled_tolerance(given, now.length_m))
    };
    let remember = |key: Key, answer: usize, now: &Clocks| match answer {
        0 => Remember::AsItWas,
        _ => window_timer(key, timer_proc as usize, tolerance, elapse, now),
    };
    if hwnd.is_null() {
        // Windows gives a timer without a window its number, so it is remembered after the call. That is soon
        // enough: only this thread can set it, and the watcher leaves it alone.
        let Some(now) = session_clocks() else { return set(elapse, given) };
        let answer = set_on(&now);
        // SAFETY: reads this thread's own number.
        let key = Key::Thread { thread: unsafe { GetCurrentThreadId() }, id: answer };
        return call_and_remember(key, || (answer, remember(key, answer, &now)));
    }
    let key = Key::Window { window: hwnd as usize, id };
    call_and_remember(key, || {
        let Some(now) = session_clocks() else { return (set(elapse, given), Remember::Nothing) };
        let answer = set_on(&now);
        (answer, remember(key, answer, &now))
    })
}

// SetTimer and SetCoalescableTimer (user32, ADR-7 class C): scale the uElapse interval so WM_TIMER arrives in
// step with the session's clock. A relative interval only (no absolute form, no INFINITE). Neither reaches the
// other's export on Windows 11, and the guard they share with the other timers keeps it one call if a version
// of Windows ever does.
pub(crate) unsafe extern "system" fn h_settimer(
    hwnd: *mut c_void,
    id: usize,
    elapse: u32,
    timer_proc: *const c_void,
) -> usize { unsafe {
    let o = match O_SETTIMER.get() {
        Some(o) => o,
        None => return 0,
    };
    match try_enter_timer(IDX_SETTIMER) {
        Some(_guard) => set_window_timer(hwnd, id, elapse, timer_proc, None, |elapse, _| o(hwnd, id, elapse, timer_proc)),
        None => o(hwnd, id, elapse, timer_proc),
    }
}}

pub(crate) unsafe extern "system" fn h_setctimer(
    hwnd: *mut c_void,
    id: usize,
    elapse: u32,
    timer_proc: *const c_void,
    tolerance: u32,
) -> usize { unsafe {
    let o = match O_SETCTIMER.get() {
        Some(o) => o,
        None => return 0,
    };
    match try_enter_timer(IDX_SETCTIMER) {
        Some(_guard) => set_window_timer(hwnd, id, elapse, timer_proc, Some(tolerance), |elapse, tolerance| {
            o(hwnd, id, elapse, timer_proc, tolerance)
        }),
        None => o(hwnd, id, elapse, timer_proc, tolerance),
    }
}}

// KillTimer (user32), no channel: the application lets a window timer go, so the hook must not set it again.
// Also when Windows answers that there was none.
pub(crate) unsafe extern "system" fn h_killtimer(hwnd: *mut c_void, id: usize) -> i32 { unsafe {
    let o = match O_KILLTIMER.get() {
        Some(o) => o,
        None => return 0,
    };
    let key = if hwnd.is_null() {
        Key::Thread { thread: GetCurrentThreadId(), id }
    } else {
        Key::Window { window: hwnd as usize, id }
    };
    call_and_remember(key, || (o(hwnd, id), Remember::Nothing))
}}

// NtCancelTimer (ntdll), no channel: the same for a kernel timer. `CancelWaitableTimer` is this call. The hook
// also asks a timer whether it runs before it sets it again, but one cancelled between that question and the set
// would run once more, if the two did not wait for each other here.
pub(crate) unsafe extern "system" fn h_ntcancel(timer: HANDLE, was_signalled: *mut u8) -> i32 { unsafe {
    let o = match O_NTCANCEL.get() {
        Some(o) => o,
        None => return STATUS_UNSUCCESSFUL,
    };
    call_and_remember(Key::Waitable { handle: timer.0 as usize }, || {
        let status = o(timer, was_signalled);
        (status, if status < 0 { Remember::AsItWas } else { Remember::Nothing })
    })
}}

// timeSetEvent (winmm, ADR-7 class C, OBSERVED): count the multimedia timer but never scale its
// uDelay - scaling would shift audio/MIDI timing, the winmm cost ADR-2 avoids (like timeGetTime), so
// the audit warns instead (timer.multimedia_not_scaled). No re-entrancy guard (it does not cascade
// onto another hooked export) and no detached check (we never modify the call, so detached state is
// irrelevant, like the class-B object waits). Every argument is forwarded untouched.
pub(crate) unsafe extern "system" fn h_timesetevent(
    delay: u32,
    resolution: u32,
    time_proc: *const c_void,
    user: usize,
    event: u32,
) -> u32 { unsafe {
    let o = match O_TIMESETEVENT.get() {
        Some(o) => o,
        None => return 0,
    };
    bump(IDX_TIMESETEVENT);
    o(delay, resolution, time_proc, user, event)
}}

// Thread-pool timers (kernel32, ADR-7 class C): SetThreadpoolTimer / SetThreadpoolTimerEx share the
// time structure of SetWaitableTimer - a FILETIME due (absolute converted to a scaled relative
// interval, relative scaled), an msPeriod, and an msWindowLength - so they scale the same way. The timer
// queues of kernel32 set their timers through the second one as well. A callback on a worker thread may set
// its timer again while another thread closes it, which is why the table of `follow` is locked by timer. The
// class-C thread-local guard SCALING_TIMER counts each app-level call once and handles a Set -> ...Ex
// cascade - being thread-local, a call on a worker thread gets its own fresh guard.

/// Set a thread-pool timer through `set`, which takes the due, the period and the window Windows is to have,
/// and remember it for the next change of the session's clock (`follow`). A null due puts the timer out.
///
/// # Safety
/// `pft`, when non-null, must point to a valid FILETIME, aligned or not.
unsafe fn set_tp_timer<R>(
    timer: *mut c_void,
    pft: *const FILETIME,
    period: u32,
    window: u32,
    set: impl Fn(*const FILETIME, u32, u32) -> R,
) -> R { unsafe {
    call_and_remember(Key::Pool { timer: timer as usize }, || {
        let clocks = if pft.is_null() { None } else { session_clocks() };
        let Some(now) = clocks else {
            return (set(pft, period, window), Remember::Nothing);
        };
        let due = ft_to_i64(core::ptr::read_unaligned(pft));
        let scaled_period = scaled_timer_period(period, now.length_m, scale_timer_period_ms);
        let answer = set(&i64_to_ft(timer_due(due, &now)), scaled_period, scale_timer_elapse(window, now.length_m));
        (answer, pool_timer(due, period, window, &now))
    })
}}

pub(crate) unsafe extern "system" fn h_set_tp_timer(pti: *mut c_void, pft: *const FILETIME, period: u32, window: u32) { unsafe {
    let o = match O_TPTIMER.get() {
        Some(o) => o,
        None => return,
    };
    match try_enter_timer(IDX_TPTIMER) {
        // _guard held across the whole original call, so a Set -> ...Ex cascade passes through once.
        Some(_guard) => set_tp_timer(pti, pft, period, window, |pft, period, window| o(pti, pft, period, window)),
        None => o(pti, pft, period, window),
    }
}}

pub(crate) unsafe extern "system" fn h_set_tp_timer_ex(
    pti: *mut c_void,
    pft: *const FILETIME,
    period: u32,
    window: u32,
) -> i32 { unsafe {
    let o = match O_TPTIMEREX.get() {
        Some(o) => o,
        None => return 0,
    };
    match try_enter_timer(IDX_TPTIMEREX) {
        Some(_guard) => set_tp_timer(pti, pft, period, window, |pft, period, window| o(pti, pft, period, window)),
        None => o(pti, pft, period, window),
    }
}}

// The life of a thread-pool timer (ntdll), no channels: the hook sets such a timer again only while it knows
// the timer is there (`follow::pool_timer_created`). Every way of creating and closing one passes these three,
// the timer queues included (measured 2026-12-24 on both bitnesses, `tools/probes/ptpool`).
pub(crate) unsafe extern "system" fn h_tp_alloc(
    timer: *mut *mut c_void,
    callback: *const c_void,
    context: *const c_void,
    environment: *const CallbackEnvironment,
) -> i32 { unsafe {
    let o = match O_TPALLOC.get() {
        Some(o) => o,
        None => return STATUS_UNSUCCESSFUL,
    };
    let status = o(timer, callback, context, environment);
    if status >= 0 {
        // The environment is the caller's, and Windows has just read it.
        let group = if environment.is_null() { core::ptr::null_mut() } else { (*environment).cleanup_group };
        pool_timer_created(core::ptr::read_unaligned(timer) as usize, group as usize);
    }
    status
}}

pub(crate) unsafe extern "system" fn h_tp_release(timer: *mut c_void) { unsafe {
    forget(Key::Pool { timer: timer as usize });
    if let Some(o) = O_TPRELEASE.get() {
        o(timer);
    }
}}

pub(crate) unsafe extern "system" fn h_tp_group(group: *mut c_void, cancel: i32, context: *mut c_void) { unsafe {
    if let Some(o) = O_TPGROUP.get() {
        close_group(group as usize, || o(group, cancel, context));
    }
}}
