//! A sleep long enough for the session's clock to change under it (ADR-36).
//!
//! `Sleep` and `NtDelayExecution` hand Windows a real delay and hear nothing until it is over, so a thread that
//! went to sleep for half an hour at x1 slept that long whatever the session did next. Here the thread waits
//! for the same time on the event the core announces its next change with (`change`), and works out how much is
//! left when it is woken by it.

use std::sync::OnceLock;
use std::sync::atomic::Ordering;

use chrono_ctl::armed::{Armed, Plan};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::GetProcAddress;
use windows::core::s;

use crate::change::{change_now, event_after};
use crate::clock::{real_quit, SCALE_DUR, session_clocks};
use crate::flags::wait_runs_application;
use crate::originals::NtWaitFn;
use crate::waits::SCALING_WAIT;

/// `NtWaitForSingleObject`, looked up once in `install`.
static WAIT: OnceLock<NtWaitFn> = OnceLock::new();

/// A sleep is followed from this real delay on (100 ns). A shorter one is over before a person could notice that
/// it did not hear of a change, and it is the one a program takes thousands of times a second.
const WORTH_FOLLOWING: i64 = 50 * 10_000;

const STATUS_SUCCESS: i32 = 0;
/// `STATUS_TIMEOUT` (ntstatus.h): the time ran out before the event was put up.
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
    if let Some(wait) = GetProcAddress(ntdll, s!("NtWaitForSingleObject")) {
        let _ = WAIT.set(std::mem::transmute::<unsafe extern "system" fn() -> isize, NtWaitFn>(wait));
    }
}}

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
    loop {
        let left = -armed.left(now.real);
        // The kernel wait of this call, in which Windows may run the application's own code (R4-N7).
        // SAFETY: an event this process holds open, and a time that lives through the call.
        match wait_runs_application(&SCALING_WAIT, alertable != 0, || unsafe { wait(event, alertable, &left) }) {
            STATUS_TIMEOUT => return Slept::Over(STATUS_SUCCESS),
            ended @ (STATUS_USER_APC | STATUS_ALERTED) => return Slept::Over(ended),
            _ => {}
        }
        // Woken by a change, unless the wait failed, or the event is one that another session uses by now.
        let changed = change_now().filter(|&change| change != seen);
        let (Some(change), Some(clocks)) = (changed, session_clocks()) else {
            return Slept::Left(-armed.left(real_quit()));
        };
        (seen, now) = (change, clocks);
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
