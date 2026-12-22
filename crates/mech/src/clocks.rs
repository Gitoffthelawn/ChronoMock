//! The machine's real clocks, as a session's anchors read them, and its time zone as it stands now.

use chrono_ctl::clock_fence;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
use windows::Win32::System::WindowsProgramming::{
    QueryInterruptTime, QueryUnbiasedInterruptTime, QueryUnbiasedInterruptTimePrecise,
};

pub(crate) fn real_system_filetime() -> i64 {
    // The windows crate's GetSystemTimeAsFileTime takes no argument and returns the FILETIME.
    let ft = unsafe { GetSystemTimeAsFileTime() };
    (((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64) as i64
}

/// The real clock every anchor of the session is read from: `QueryUnbiasedInterruptTimePrecise`, the
/// unbiased interrupt time read from the timer hardware (R5-P2, R5-D31, ADR-24).
///
/// The same epoch and the same sleep semantics as `QueryUnbiasedInterruptTime` - disassembled on both
/// bitnesses (2026-10-14), it is the precise interrupt time minus the same sleep bias - so ADR-5 holds. What
/// changes is the resolution: the plain one stands on the last timer interrupt, up to 15.6 ms at the default
/// timer and multiplied by the speed in the fake clock, and a fake `GetSystemTimePreciseAsFileTime` that
/// projected from it stood still for 47 ms at a time at x60 (measured). The precise channels in the hook read
/// this clock too, the others the plain one, which is never ahead of it - `chrono_ctl::fake_wall_at` holds
/// those at the anchor until their clock catches up.
///
/// Between two fences because the clock may come from the processor's time-stamp counter, which is ordered
/// with nothing around it (`chrono_ctl::clock_fence`). The core is never hooked, so the call goes straight
/// to the system.
pub(crate) fn quitp_now() -> i64 {
    clock_fence();
    let t = unsafe { QueryUnbiasedInterruptTimePrecise() } as i64;
    clock_fence();
    t
}

/// The clock a session with no hook of its own runs on (R5-F6, R5-D42): the same unbiased interrupt time
/// the native anchors read ([`quitp_now`]), in 100 ns. It stands still while the machine sleeps and takes no
/// correction of the system clock, so a Chromium session's fake clock stands still across a sleep as the
/// native one does (ADR-5, docs/01 3.0a).
pub fn unbiased_interrupt_time() -> i64 {
    quitp_now()
}

/// How long the machine has slept since it started (100 ns) - what the native session announces as
/// `host_slept`, for a session that reads it without a `Session` (R5-F6).
pub fn slept_since_boot() -> i64 {
    sleep_bias_now()
}

/// How long the machine has slept since it started (100 ns), read as `chrono_ctl::sleep_bias` describes.
pub(crate) fn sleep_bias_now() -> i64 {
    chrono_ctl::sleep_bias(
        || {
            let mut t: u64 = 0;
            unsafe {
                let _ = QueryUnbiasedInterruptTime(&mut t);
            }
            t as i64
        },
        || unsafe { QueryInterruptTime() } as i64,
    )
}

/// Current raw QueryPerformanceCounter value. QPC is a system-wide counter, so the core reads the same
/// value the target's hook does - the QPC axis anchor (ADR-2 reversal) rides on that.
pub(crate) fn qpc_now() -> i64 {
    let mut t: i64 = 0;
    // SAFETY: the call writes one counter value into a local that lives through it.
    unsafe {
        let _ = QueryPerformanceCounter(&mut t);
    }
    t
}

/// The `QueryPerformanceCounter` frequency, fixed at boot. 0 when it cannot be read, which
/// `chrono_ctl::qpc_span_ms` turns into a span of 0 rather than a division by zero.
pub(crate) fn qpc_frequency() -> i64 {
    let mut f: i64 = 0;
    // SAFETY: the call writes one frequency value into a local that lives through it.
    unsafe {
        let _ = QueryPerformanceFrequency(&mut f);
    }
    f
}

/// The host's CURRENT effective UTC offset, in the Win32 sense (UTC = local + bias), daylight saving
/// included as it stands right now. Used for the one case where the session must not shift anything:
/// a `run` with no moment asked for, where the session clock is meant to be the real one - reading the
/// moment as UTC there would hand the target a local time off by the host's own offset, the silent
/// "wrong by N hours" untouchable rule 2 exists to prevent. An entered moment is unaffected: it stays
/// in the session zone the caller names.
pub fn host_tz_bias_min() -> i32 {
    // 0 = TIME_ZONE_ID_UNKNOWN (the zone has no DST rules), 1 = STANDARD, 2 = DAYLIGHT,
    // TIME_ZONE_ID_INVALID (u32::MAX) on failure. Anything but DAYLIGHT/STANDARD leaves the base bias,
    // which is the honest answer when the season is unknown and 0 when the call failed - never a guess.
    const TZ_STANDARD: u32 = 1;
    const TZ_DAYLIGHT: u32 = 2;
    let mut tzi = TIME_ZONE_INFORMATION::default();
    unsafe {
        match GetTimeZoneInformation(&mut tzi) {
            TZ_DAYLIGHT => tzi.Bias + tzi.DaylightBias,
            TZ_STANDARD => tzi.Bias + tzi.StandardBias,
            _ => tzi.Bias,
        }
    }
}
