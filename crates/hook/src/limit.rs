//! The time limit of a wait for an object, run on the session's clock when the session asks (`scale_waits`,
//! ADR-37).
//!
//! The timers of .NET, Python and Java are a thread that waits for "something new, or the next timer is due",
//! so a session that leaves every such limit real leaves those timers at x1. A limit cannot be told from the
//! timeout of a disk or of another program, which is why it takes an option of its own.
//!
//! A limit follows the clock while it runs, not only when it starts: a program sets a timer for a quarter of an
//! hour at x1, and the session is turned to x60 a minute later. A wait hears nothing until it is over, so a
//! long one is made in parts, and after each part the session's clock says how much is left. For the handles, the
//! ports and the addresses waited on here that is the same wait: a part that ran out has taken nothing, and
//! what is signalled between two parts is found by the next. The exception is `PulseEvent`, which Windows itself
//! calls unreliable for that reason.

use std::sync::atomic::{AtomicBool, Ordering};

use chrono_ctl::wait_left_ms;

use crate::clock::relative_rate;
use crate::duration::elapsed_now;
use crate::waits::{note_if_at_floor, scaled_wait_ms};
use crate::watch::detached;

/// Whether this session runs the limits of object waits on its own clock, read once in `install`.
pub(crate) static SCALE_WAITS: AtomicBool = AtomicBool::new(false);

/// The longest real part of a wait: how late, at most, a running wait hears that the speed changed. Below what a
/// person who changes it notices, and four wake-ups a second of a thread that waits for a long time.
const PART_MS: u32 = 250;

/// How long an object wait may last.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Limit {
    /// What the application asked for, in real time: a session that leaves waits real, a wait without a limit, a
    /// look that does not wait at all, and Windows' own wait inside one of these.
    Real(u32),
    /// Milliseconds on the session's clock.
    Session(u32),
}

impl Limit {
    /// The limit of a wait the application itself made for `ms`.
    pub(crate) fn asked(ms: u32) -> Limit {
        const INFINITE_MS: u32 = 0xFFFF_FFFF;
        if ms == 0 || ms == INFINITE_MS || !SCALE_WAITS.load(Ordering::Relaxed) || detached() {
            Limit::Real(ms)
        } else {
            Limit::Session(ms)
        }
    }

    /// The limit in real time at the speed of now, for a wait that cannot be made in parts.
    pub(crate) fn at_this_speed(self) -> u32 {
        match self {
            Limit::Real(ms) => ms,
            Limit::Session(ms) => scaled_wait_ms(ms, rate()),
        }
    }
}

/// How fast a limit runs now: at the session's speed, and at the real one once the session is over.
fn rate() -> i64 {
    if detached() { 1 } else { relative_rate() }
}

/// Wait with `wait`, which takes a real limit in milliseconds, until it ends by itself or `limit` runs out.
/// `ran_out` tells from what it returned that its time ran out.
pub(crate) fn wait_out<R>(limit: Limit, ran_out: impl Fn(&R) -> bool, mut wait: impl FnMut(u32) -> R) -> R {
    let ms = match limit {
        Limit::Real(ms) => return wait(ms),
        Limit::Session(ms) => ms,
    };
    let end = elapsed_now().saturating_add(i64::from(ms) * 10_000);
    // Counts a limit too short for the speed, once for the wait and not for each of its parts.
    note_if_at_floor(ms, rate());
    loop {
        let ended = wait(wait_left_ms(end.saturating_sub(elapsed_now()), rate()).min(PART_MS));
        if !ran_out(&ended) || elapsed_now() >= end {
            return ended;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::waits::WAIT_TIMEOUT_CODE;
    use std::time::{Duration, Instant};

    /// The parts a wait was made in, each slept for real, and the one it is signalled in, if any.
    fn parts_of(limit: Limit, signalled_in: Option<usize>) -> (u32, Vec<u32>) {
        let mut parts = Vec::new();
        let ended = wait_out(limit, |r| *r == WAIT_TIMEOUT_CODE, |ms| {
            parts.push(ms);
            if Some(parts.len()) == signalled_in {
                return 0;
            }
            std::thread::sleep(Duration::from_millis(ms.min(1_000).into()));
            WAIT_TIMEOUT_CODE
        });
        (ended, parts)
    }

    /// What the application asked for in real time goes to Windows once and as it came, the endless wait
    /// and the look that does not wait included - and every wait does in a session without the option.
    #[test]
    fn a_real_limit_is_one_wait_as_asked() {
        for ms in [0, 5, u32::MAX] {
            assert_eq!(Limit::asked(ms), Limit::Real(ms), "without the option");
            assert_eq!(parts_of(Limit::Real(ms), Some(1)), (0, vec![ms]));
        }
        SCALE_WAITS.store(true, Ordering::Relaxed);
        let asked = [0, u32::MAX, 5].map(Limit::asked);
        SCALE_WAITS.store(false, Ordering::Relaxed);
        assert_eq!(asked, [Limit::Real(0), Limit::Real(u32::MAX), Limit::Session(5)]);
    }

    /// A long wait is made in parts, lasts as long as asked and no shorter, and ends with the wait that is
    /// signalled. This process joined no session, so its clock runs at the real speed.
    #[test]
    fn a_long_limit_is_waited_out_in_parts_and_no_shorter() {
        let start = Instant::now();
        let (ended, parts) = parts_of(Limit::Session(600), None);
        assert_eq!(ended, WAIT_TIMEOUT_CODE);
        // A tick of the clock the limit is kept on is up to 16 ms, and the wait may start just before one.
        assert!(start.elapsed() >= Duration::from_millis(580), "ran out after {:?}", start.elapsed());
        assert!(parts.len() >= 3, "one wait hears of no change: {parts:?}");
        // The last look may find the time over already, and then it is one that does not wait.
        assert!(parts.iter().all(|&ms| ms <= PART_MS), "{parts:?}");

        let (ended, parts) = parts_of(Limit::Session(60_000), Some(2));
        assert_eq!((ended, parts), (0, vec![PART_MS, PART_MS]), "signalled in its second part");
    }

    /// A wait that failed is not one that ran out, so it goes back to the application at once.
    #[test]
    fn a_wait_that_failed_is_not_made_again() {
        let mut calls = 0;
        let failed = wait_out(Limit::Session(60_000), |r: &u32| *r == WAIT_TIMEOUT_CODE, |_| {
            calls += 1;
            u32::MAX
        });
        assert_eq!((failed, calls), (u32::MAX, 1));
    }

    /// The wait that cannot be made in parts gets the whole of its limit in one.
    #[test]
    fn a_limit_can_be_taken_whole() {
        assert_eq!(Limit::Real(u32::MAX).at_this_speed(), u32::MAX);
        assert_eq!(Limit::Session(60_000).at_this_speed(), 60_000, "at the real speed of a process in no session");
    }
}
