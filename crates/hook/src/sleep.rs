//! A sleep long enough for the session's clock to change under it (ADR-36).
//!
//! `Sleep` and `NtDelayExecution` hand Windows a real delay and hear nothing until it is over, so a thread that
//! went to sleep for half an hour at x1 slept that long whatever the session did next. Here the thread waits
//! for the same time on the event the core announces its next change with (`change`) and on the core itself,
//! and works out how much is left when it is woken by either.

use std::sync::OnceLock;
use std::sync::atomic::Ordering;

use chrono_ctl::armed::{Armed, Clocks, Plan};
use windows::Win32::Foundation::{HANDLE, HMODULE};
use windows::Win32::System::LibraryLoader::GetProcAddress;
use windows::core::s;

use crate::change::{change_now, event_after, LOOK_ANYWAY_MS};
use crate::clock::{real_quit, SCALE_DUR, session_clocks};
use crate::flags::wait_runs_application;
use crate::originals::NtWaitAnyFn;
use crate::waits::SCALING_WAIT;
use crate::watch::core_handle;

/// `NtWaitForMultipleObjects`, looked up once in `install`.
static WAIT: OnceLock<NtWaitAnyFn> = OnceLock::new();

/// A sleep is followed from this real delay on (100 ns). A shorter one is over before a person could notice that
/// it did not hear of a change, and it is the one a program takes thousands of times a second.
const WORTH_FOLLOWING: i64 = 50 * 10_000;

const STATUS_SUCCESS: i32 = 0;
/// `STATUS_WAIT_1` (ntstatus.h): the second of the objects waited on is signalled, which is the core.
const CORE_IS_GONE: i32 = 1;
/// `STATUS_TIMEOUT` (ntstatus.h): the time ran out before either was signalled.
const STATUS_TIMEOUT: i32 = 0x102;
/// `STATUS_USER_APC` and `STATUS_ALERTED` (ntstatus.h): an alertable wait ended early, and so does the sleep.
const STATUS_USER_APC: i32 = 0xC0;
const STATUS_ALERTED: i32 = 0x101;

/// Look up what a followed sleep waits with.
///
/// # Safety
/// Called from `install` only, with the handle of ntdll.
pub(crate) unsafe fn find_wait(ntdll: HMODULE) { unsafe {
    // SAFETY: the export has the signature its type gives it, and ntdll is never unloaded.
    if let Some(wait) = GetProcAddress(ntdll, s!("NtWaitForMultipleObjects")) {
        let _ = WAIT.set(std::mem::transmute::<unsafe extern "system" fn() -> isize, NtWaitAnyFn>(wait));
    }
}}

/// Wait `time` (100 ns) for the change `event` announces and for the core to go.
fn wait_for_either(wait: NtWaitAnyFn, event: HANDLE, alertable: u8, time: i64) -> i32 {
    /// `WaitAny` of `WAIT_TYPE` (ntdef.h).
    const WAIT_ANY: i32 = 1;
    let core = core_handle();
    let objects = [event, core.unwrap_or_default()];
    let count = 1 + u32::from(core.is_some());
    // The kernel wait of this call, in which Windows may run the application's own code (R4-N7).
    // SAFETY: handles this process holds open, as many as are counted, and a time that lives through the call.
    wait_runs_application(&SCALING_WAIT, alertable != 0, || unsafe { wait(count, objects.as_ptr(), WAIT_ANY, alertable, &-time) })
}

/// What is left of a sleep once its session is over: the rest of the time asked for, as real time. `now` is what
/// the session's clocks said at the last look, and `real` the real one at this moment. A core that was killed has
/// not taken the speed back to x1 first, so the time the wait still had would be the rest divided by it.
fn let_go(armed: &Armed, now: Clocks, real: i64) -> Slept {
    match armed.plan(&now.run_on(real).let_go(real)) {
        Plan::Keep => Slept::Left(-armed.left(real)),
        Plan::Over => Slept::Over(STATUS_SUCCESS),
        Plan::Move { real_left, .. } => Slept::Left(-real_left),
    }
}

/// How far a sleep came.
pub(crate) enum Slept {
    /// To its end, with this status.
    Over(i32),
    /// This much is still to be slept, as `NtDelayExecution` takes it: all of it when nobody has to follow the
    /// sleep, the rest when it could not be followed any further.
    Left(i64),
}

/// Whether a sleep that takes the real `delay` (100 ns, negative) and was asked for as `due` is to be followed.
///
/// A date moves in every session, a length of time only in one that speeds waiting up. The endless sleep has
/// nothing to work out.
fn worth_following(due: i64, delay: i64) -> bool {
    delay <= -WORTH_FOLLOWING && due != i64::MIN && (due > 0 || SCALE_DUR.load(Ordering::Relaxed))
}

/// Sleep until `due`, a length of time on the session's clock (100 ns, negative) or a date on it, and hear of
/// every change of that clock on the way. `delay` is the real delay it comes to now.
pub(crate) fn sleep_until(due: i64, delay: i64, alertable: u8) -> Slept {
    if !worth_following(due, delay) {
        return Slept::Left(delay);
    }
    // The change first and the clock after it: one made between the two has its event up already.
    let (Some(wait), Some(mut seen)) = (WAIT.get(), change_now()) else {
        return Slept::Left(delay);
    };
    let (Some(mut event), Some(mut now)) = (event_after(seen), session_clocks()) else {
        return Slept::Left(delay);
    };
    let mut armed = Armed::new(due, 0, &now);
    let mut real = now.real;
    loop {
        let left = armed.left(real);
        // In parts, for the reason the watcher looks by itself now and then.
        let part = left.min(i64::from(LOOK_ANYWAY_MS) * 10_000);
        let woken = wait_for_either(*wait, event, alertable, part);
        real = real_quit();
        match woken {
            STATUS_TIMEOUT if part == left => return Slept::Over(STATUS_SUCCESS),
            STATUS_USER_APC | STATUS_ALERTED => return Slept::Over(woken),
            CORE_IS_GONE => return let_go(&armed, now, real),
            _ => {}
        }
        let (Some(change), Some(clocks)) = (change_now(), session_clocks()) else {
            return let_go(&armed, now, real);
        };
        if change == seen {
            if woken == STATUS_TIMEOUT {
                continue;
            }
            // The wait failed, or the event is one that another session uses by now.
            return Slept::Left(-armed.left(real));
        }
        (seen, now, real) = (change, clocks, clocks.real);
        event = event_after(seen).unwrap_or(event);
        match armed.plan(&now) {
            Plan::Keep => {}
            Plan::Over => return Slept::Over(STATUS_SUCCESS),
            Plan::Move { armed: moved, .. } => armed = moved,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An hour of the session at x60, whose core is killed ten seconds in: fifty minutes are left, and not the
    /// fifty seconds they would have taken. One that is over by then is not slept again.
    #[test]
    fn a_sleep_whose_session_is_gone_goes_on_in_real_time() {
        const SECOND: i64 = 10_000_000;
        let now = Clocks { real: 7 * SECOND, session: 900 * SECOND, wall: 0, wall_m: 60, length_m: 60 };
        let hour = Armed::new(-3_600 * SECOND, 0, &now);
        let left_at = |real: i64| match let_go(&hour, now, real) {
            Slept::Left(left) => -left / SECOND,
            Slept::Over(status) => i64::from(status) - 1,
        };
        assert_eq!([left_at(17 * SECOND), left_at(67 * SECOND)], [3_000, -1]);
        let at_x1 = Clocks { wall_m: 1, length_m: 1, ..now };
        let hour = Armed::new(-3_600 * SECOND, 0, &at_x1);
        assert!(matches!(let_go(&hour, at_x1, 17 * SECOND), Slept::Left(left) if left == -3_590 * SECOND), "it ran at x1 already");
    }

    /// What is not followed is slept as it was, all of it: a short sleep, a yield, the endless sleep and a date
    /// that has passed already. The hook of a test has joined no session, so a long one is not followed either.
    #[test]
    fn a_sleep_nobody_follows_is_left_whole() {
        let second = -10_000_000;
        SCALE_DUR.store(true, Ordering::Relaxed);
        for (due, delay) in [(second, second / 60), (0, 0), (i64::MIN, i64::MIN / 60), (5, 1), (60 * second, second)] {
            assert!(matches!(sleep_until(due, delay, 0), Slept::Left(left) if left == delay), "{due} at {delay}");
        }
        assert!(worth_following(60 * second, second), "a second of real time is worth following");
        assert!(worth_following(132_000_000_000_000_000, second), "a date is worth following");
        assert!(!worth_following(i64::MIN, second), "the endless sleep has no end to move");
        assert!(!worth_following(second, second / 60), "a sixtieth of a second is not");
        SCALE_DUR.store(false, Ordering::Relaxed);
        assert!(!worth_following(60 * second, second), "a length of time stays real without scale_duration");
        assert!(worth_following(132_000_000_000_000_000, second), "a date moves in every session");
    }
}
