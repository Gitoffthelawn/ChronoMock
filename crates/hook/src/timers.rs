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

use chrono_ctl::{
    bump_absolute_dues, bump_timers_at_floor, IDX_SETTIMER, IDX_SWT, IDX_SWTEX, IDX_TIMESETEVENT,
    IDX_TPTIMER, IDX_TPTIMEREX, scale_timer_due, scale_timer_elapse, scale_timer_period,
    scale_timer_period_ms, timer_elapse_hit_floor, timer_period_hit_floor,
};
use windows::Win32::Foundation::{FILETIME, HANDLE};

use crate::block::{bump, live_cov};
use crate::clock::{dur_multiplier, fake_now_and_dur_m, ft_to_i64, i64_to_ft, relative_of};
use crate::flags::{enter_detour, FlagRestore};
use crate::originals::{O_SETTIMER, O_SWT, O_SWTEX, O_TIMESETEVENT, O_TPTIMER, O_TPTIMEREX};
use crate::watch::detached;

thread_local! {
    static SCALING_TIMER: Cell<bool> = const { Cell::new(false) };
}

/// Record that one timer could not be divided by the full multiplier (R5, D8) - the timer twin of
/// `note_wait_at_floor`, for the same reason: a timer held at a floor still runs faster, just not by M,
/// and rule 27 says that part is named rather than left silent.
fn note_timer_at_floor() {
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

/// A waitable or thread-pool timer's due (100 ns, FILETIME convention) as the kernel gets it: an absolute
/// due converted on the wall's speed, counted (`note_absolute_due`), a relative one divided by `rel_m`.
fn timer_due(due: i64, fake_now: i64, wall_m: i64, rel_m: i64) -> i64 {
    if due >= 0 {
        note_absolute_due();
    }
    scale_timer_due(due, fake_now, wall_m, rel_m)
}

/// Count one absolute deadline this process had converted (R5-D2), so the core can tell whether one was
/// pending when the session jumped or changed speed.
pub(crate) fn note_absolute_due() {
    if let Some(p) = live_cov() {
        unsafe { bump_absolute_dues(p) }
    }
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
    // (rule 4). Nothing else is decided here - the caller asks `fake_now_and_dur_m` for the clock and
    // the rate together, and a detached session answers None there, so the arguments are forwarded
    // untouched. This used to return a multiplier of its own, read from a second snapshot of the
    // control block that nothing tied to the one the due date was measured against.
    Some(guard)
}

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
        // passes through uncounted and unscaled. A null due (the API would reject it) or a detach
        // mid-call falls through to the original untouched.
        Some(_guard) => match (due.is_null(), fake_now_and_dur_m()) {
            (false, Some((fake_now, m))) => {
                let rel_m = relative_of(m);
                let scaled_due = timer_due(core::ptr::read_unaligned(due), fake_now, m, rel_m);
                let scaled_period = scaled_timer_period(period, rel_m, scale_timer_period);
                o(timer, &scaled_due as *const i64, scaled_period, pfn, arg, resume)
            }
            _ => o(timer, due, period, pfn, arg, resume),
        },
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
        Some(_guard) => match (due.is_null(), fake_now_and_dur_m()) {
            (false, Some((fake_now, m))) => {
                let rel_m = relative_of(m);
                let scaled_due = timer_due(core::ptr::read_unaligned(due), fake_now, m, rel_m);
                let scaled_period = scaled_timer_period(period, rel_m, scale_timer_period);
                o(timer, &scaled_due as *const i64, scaled_period, pfn, arg, wake_context, tolerable_delay)
            }
            _ => o(timer, due, period, pfn, arg, wake_context, tolerable_delay),
        },
        None => o(timer, due, period, pfn, arg, wake_context, tolerable_delay),
    }
}}

// SetTimer (user32, ADR-7 class C): scale the uElapse interval so WM_TIMER arrives in step with the
// fake clock. A relative interval only (no absolute form, no INFINITE), and no cross-channel cascade
// (SetTimer bottoms out on the NtUserSetTimer syscall, not another hooked export), so no re-entrancy
// guard - just count and scale. Detached -> pass the real interval through. The HWND, timer id, and
// TIMERPROC are forwarded untouched - the scaled interval below USER_TIMER_MINIMUM is Windows' clamp.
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
    bump(IDX_SETTIMER);
    if detached() {
        return o(hwnd, id, elapse, timer_proc);
    }
    let m = dur_multiplier();
    // Windows lifts the scaled interval to its minimum, so this timer runs slower than the session.
    // Counted, because nothing else would say so (R5, D8).
    if timer_elapse_hit_floor(elapse, m) {
        note_timer_at_floor();
    }
    o(hwnd, id, scale_timer_elapse(elapse, m), timer_proc)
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
// interval, relative scaled), an msPeriod, and an msWindowLength - so they scale the same way. The
// detour is STATELESS (no per-timer state), which is what makes it safe under the thread pool's
// concurrency: SetThreadpoolTimer may be called from many threads, and a callback (running on a
// worker thread) may re-arm the timer, but each call just reads the shared anchor (seqlock) and
// scales. The class-C thread-local guard SCALING_TIMER counts each app-level call once and handles a
// Set -> ...Ex cascade - being thread-local, a worker-thread re-arm gets its own fresh guard.

/// Scale a thread-pool timer's FILETIME due, msPeriod, and msWindowLength for a top-level app call.
/// Returns the scaled `(due_ft, period, window)` to forward, or None to forward the originals
/// unchanged (NULL due = cancel, or the core detached mid-call). Shared by both detours.
///
/// # Safety
/// `pft`, when non-null, must point to a valid FILETIME, aligned or not.
unsafe fn scale_tp_timer(pft: *const FILETIME, period: u32, window: u32) -> Option<(FILETIME, u32, u32)> { unsafe {
    if pft.is_null() {
        return None; // NULL = cancel: forward untouched
    }
    // One snapshot for both halves: the due date is absolute, so the rate it is divided by has to be
    // the rate that belongs to this `fake_now` and not to whatever the block said a moment earlier.
    let (fake_now, m) = fake_now_and_dur_m()?; // detached: forward untouched
    let rel_m = relative_of(m);
    let scaled_due = timer_due(ft_to_i64(core::ptr::read_unaligned(pft)), fake_now, m, rel_m);
    let scaled_period = scaled_timer_period(period, rel_m, scale_timer_period_ms);
    Some((i64_to_ft(scaled_due), scaled_period, scale_timer_elapse(window, rel_m)))
}}

pub(crate) unsafe extern "system" fn h_set_tp_timer(pti: *mut c_void, pft: *const FILETIME, period: u32, window: u32) { unsafe {
    let o = match O_TPTIMER.get() {
        Some(o) => o,
        None => return,
    };
    match try_enter_timer(IDX_TPTIMER) {
        // _guard held across the whole original call, so a Set -> ...Ex cascade passes through once.
        Some(_guard) => match scale_tp_timer(pft, period, window) {
            Some((ft, p, w)) => o(pti, &ft as *const FILETIME, p, w),
            None => o(pti, pft, period, window),
        },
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
        Some(_guard) => match scale_tp_timer(pft, period, window) {
            Some((ft, p, w)) => o(pti, &ft as *const FILETIME, p, w),
            None => o(pti, pft, period, window),
        },
        None => o(pti, pft, period, window),
    }
}}
