//! What a timer the application has already set owes after the session changed speed or jumped (ADR-36).
//!
//! A timer is given to Windows as a real delay, worked out from the session's clock when it was set. Windows
//! knows nothing of the session, so until 2026-12-24 a timer kept that delay whatever the session did next: a
//! one-second timer set at x1 went on once a second at x60, and one set at x60 went on sixty times a second
//! after a return to x1. This is the arithmetic of working the delay out again. It touches no Windows API, so
//! all of it can be tried without a timer, and the hook does the setting.

/// The session's clocks and rates, read at one instant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clocks {
    /// The real clock everything is measured on (the unbiased interrupt time, 100 ns).
    pub real: i64,
    /// The session's elapsed-time clock (its unbiased interrupt time, 100 ns).
    pub session: i64,
    /// The session's date and time (UTC FILETIME, 100 ns).
    pub wall: i64,
    /// How fast the date runs, never below 1: a frozen date does not hold a timer (rule 3).
    pub wall_m: i64,
    /// How fast a length of time runs: `wall_m` when the session speeds timers up, 1 when it does not.
    pub length_m: i64,
}

impl Clocks {
    /// These clocks at the real instant `real_now`, for as long as nothing has changed them since.
    pub fn run_on(self, real_now: i64) -> Clocks {
        let since = real_now.saturating_sub(self.real).max(0);
        Clocks {
            real: self.real.max(real_now),
            session: self.session.saturating_add(since.saturating_mul(self.length_m)),
            wall: self.wall.saturating_add(since.saturating_mul(self.wall_m)),
            ..self
        }
    }

    /// These clocks at the real instant `real_now`, for a program its session let go when they were read:
    /// everything runs at real speed from there on. A timer for a date keeps the time that was left to it on
    /// the session's clock.
    pub fn let_go(self, real_now: i64) -> Clocks {
        let since = real_now.saturating_sub(self.real).max(0);
        Clocks {
            real: self.real.max(real_now),
            session: self.session.saturating_add(since),
            wall: self.wall.saturating_add(since),
            wall_m: 1,
            length_m: 1,
        }
    }
}

/// What a timer waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Due {
    /// A length of time, kept as the instant of the session's elapsed-time clock it ends at.
    Session(i64),
    /// A date and time on the session's clock.
    Wall(i64),
}

/// One timer as it was last given to Windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Armed {
    /// What it waits for first.
    pub due: Due,
    /// The period the application asked for in milliseconds, 0 for a timer that fires once.
    pub period_ms: i64,
    /// The real clock when Windows fires it first.
    pub real_due: i64,
    /// The rate its period was divided by.
    pub length_m: i64,
}

/// What is to be done with a timer after a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plan {
    /// It stands where it should.
    Keep,
    /// It fired once and is over.
    Over,
    /// It is to be given to Windows again, to fire first after `real_left` (100 ns, 0 means at once).
    Move { real_left: i64, armed: Armed },
}

/// How far a timer may stand from where it should before it is set again (100 ns). Setting one again has a
/// price, and the clock moves between the moment the timer was set and the moment it is looked at.
const SLACK: i64 = 50_000;

/// 100 ns ticks in a millisecond.
const MS: i64 = 10_000;

impl Armed {
    /// A timer set with `due` in the form both timer APIs take it (100 ns, negative for a length of time,
    /// otherwise a date and time) and a period in milliseconds.
    pub fn new(due: i64, period_ms: i64, at: &Clocks) -> Armed {
        let due = if due < 0 { Due::Session(at.session.saturating_sub(due)) } else { Due::Wall(due) };
        Armed { due, period_ms, real_due: at.real.saturating_add(real_left(due, at)), length_m: at.length_m.max(1) }
    }

    /// What the timer owes with the clocks at `now`.
    pub fn plan(&self, now: &Clocks) -> Plan {
        let length_m = now.length_m.max(1);
        let mut armed = Armed { length_m, ..*self };
        let left = if now.real < self.real_due {
            real_left(self.due, now)
        } else if self.period_ms <= 0 {
            return Plan::Over;
        } else if length_m == self.length_m {
            // Its first time is behind it and the period it runs on now is the right one.
            return Plan::Keep;
        } else {
            let period = self.period_ms.saturating_mul(MS);
            let left = period - self.since_last(now).saturating_mul(self.length_m.max(1)) % period;
            armed.due = Due::Session(now.session.saturating_add(left));
            left / length_m
        };
        armed.real_due = now.real.saturating_add(left);
        if length_m == self.length_m && armed.real_due.abs_diff(self.real_due) <= SLACK as u64 {
            return Plan::Keep;
        }
        Plan::Move { real_left: left, armed }
    }

    /// The real time until it fires first, 0 once that has come.
    pub fn left(&self, real_now: i64) -> i64 {
        self.real_due.saturating_sub(real_now).max(0)
    }

    /// How long ago, in real time, a periodic timer last fired. 0 before its first time.
    fn since_last(&self, now: &Clocks) -> i64 {
        let real_period = (self.period_ms.max(1).saturating_mul(MS) / self.length_m.max(1)).max(1);
        now.real.saturating_sub(self.real_due).max(0) % real_period
    }
}

/// The real time until `due`, 0 when it has come.
fn real_left(due: Due, at: &Clocks) -> i64 {
    let (left, rate) = match due {
        Due::Session(end) => (end.saturating_sub(at.session), at.length_m),
        Due::Wall(moment) => (moment.saturating_sub(at.wall), at.wall_m),
    };
    left.max(0) / rate.max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: i64 = 10_000_000;

    /// A session that has run `seconds` of real time at `m`, from a date far from the elapsed-time clock.
    fn at(seconds: i64, m: i64) -> Clocks {
        Clocks {
            real: 1_000 * SECOND + seconds * SECOND,
            session: 1_000 * SECOND + seconds * SECOND * m.max(1),
            wall: 100_000 * SECOND + seconds * SECOND * m,
            wall_m: m.max(1),
            length_m: m.max(1),
        }
    }

    /// The same instant after a change of speed to `m`.
    fn sped(now: Clocks, m: i64) -> Clocks {
        Clocks { wall_m: m.max(1), length_m: m.max(1), ..now }
    }

    fn moved(plan: Plan) -> (i64, Armed) {
        match plan {
            Plan::Move { real_left, armed } => (real_left, armed),
            other => panic!("the timer was to be set again, and it was {other:?}"),
        }
    }

    /// A one-second timer that has been going at x1 for a while goes on sixty times a second after a change
    /// to x60, and back once a second after a return to x1.
    #[test]
    fn a_periodic_timer_takes_the_new_speed_and_the_old_one_back() {
        let set = Armed::new(-SECOND, 1_000, &at(0, 1));
        let half_past_ten = Clocks { real: at(10, 1).real + SECOND / 2, session: at(10, 1).session + SECOND / 2, ..at(10, 1) };
        let (left, fast) = moved(set.plan(&sped(half_past_ten, 60)));
        assert_eq!(left, SECOND / 2 / 60, "half a second of the period was left");
        assert_eq!(fast.length_m, 60);

        let later = Clocks { real: half_past_ten.real + SECOND, session: half_past_ten.session + 60 * SECOND, ..half_past_ten };
        let (left, slow) = moved(fast.plan(&sped(later, 1)));
        assert!(left <= SECOND, "no more than a period is ever left, and {left} was");
        assert_eq!(slow.length_m, 1);
    }

    /// A timer for a length of time counts what has passed at the speed it passed at.
    #[test]
    fn a_long_timer_counts_the_time_that_has_passed() {
        let set = Armed::new(-900 * SECOND, 0, &at(0, 1));
        let ten_minutes_in = at(600, 1);
        let (left, fast) = moved(set.plan(&sped(ten_minutes_in, 60)));
        assert_eq!(left, 5 * SECOND, "five minutes of the session at x60 are five seconds");
        // Two seconds later the speed goes back to x1: three minutes of the session are left.
        let later = Clocks { real: ten_minutes_in.real + 2 * SECOND, session: ten_minutes_in.session + 120 * SECOND, ..ten_minutes_in };
        assert_eq!(moved(fast.plan(&sped(later, 1))).0, 180 * SECOND);
    }

    /// A timer for a date moves with a jump, and one the jump went past fires at once.
    #[test]
    fn a_timer_for_a_date_moves_with_a_jump_and_a_length_of_time_does_not() {
        let now = at(0, 1);
        let date = Armed::new(now.wall + 3_600 * SECOND, 0, &now);
        let length = Armed::new(-3_600 * SECOND, 0, &now);
        let jumped = |by: i64| Clocks { wall: now.wall + by * SECOND, ..now };
        assert_eq!(moved(date.plan(&jumped(3_000))).0, 600 * SECOND);
        assert_eq!(moved(date.plan(&jumped(7_200))).0, 0, "the date is past, so it fires at once");
        assert_eq!(moved(date.plan(&jumped(-600))).0, 4_200 * SECOND);
        assert_eq!(length.plan(&jumped(3_000)), Plan::Keep);
    }

    /// Without the option for timers a length of time stays as it is, and only the date is followed.
    #[test]
    fn without_the_timers_option_only_a_date_is_followed() {
        let now = Clocks { length_m: 1, ..at(0, 1) };
        let date = Armed::new(now.wall + 600 * SECOND, 1_000, &now);
        let (left, fast) = moved(date.plan(&Clocks { wall_m: 60, ..now }));
        assert_eq!((left, fast.length_m), (10 * SECOND, 1), "the date comes sooner and the period stays");
        // Once the date has come, the period runs as it was set.
        let after = Clocks { real: fast.real_due + SECOND, wall_m: 1, ..now };
        assert_eq!(fast.plan(&after), Plan::Keep);
    }

    /// An hour set at x60 whose session is gone ten seconds later has fifty minutes left, and nothing but the
    /// clocks of the last look is needed to say so: by then the block can be another session's.
    #[test]
    fn what_is_left_when_the_session_is_gone_is_left_in_real_time() {
        let set_at = at(0, 60);
        let gone = set_at.real + 10 * SECOND;
        assert_eq!(set_at.run_on(gone), at(10, 60));
        let hour = Armed::new(-3_600 * SECOND, 0, &set_at);
        let (left, _) = moved(hour.plan(&set_at.run_on(gone).let_go(gone)));
        assert_eq!(left, 3_000 * SECOND);
        assert_eq!(hour.left(gone), 50 * SECOND, "the time it was to take at x60, which is not what is left of an hour");
    }

    /// A timer that fires once and has fired is over, however late anyone looks.
    #[test]
    fn a_timer_that_fired_once_is_over() {
        let set = Armed::new(-SECOND, 0, &at(0, 1));
        assert_eq!(set.plan(&sped(at(1, 1), 60)), Plan::Over);
        assert_eq!(Armed::new(0, 0, &at(0, 1)).plan(&at(0, 1)), Plan::Over, "a date long past fires at once");
    }

    /// Nothing changed, so nothing is set again: a wake-up for no reason must not touch a timer.
    #[test]
    fn a_timer_that_stands_right_is_left_alone() {
        for m in [0, 1, 60] {
            let set = Armed::new(-20 * SECOND, 5_000, &at(0, m));
            let later = Clocks { real: at(0, m).real + SECOND / 10, session: at(0, m).session + SECOND / 10 * m.max(1), ..at(0, m) };
            assert_eq!(set.plan(&later), Plan::Keep, "x{m}");
        }
    }

    /// When a timer last fired, which says whether that firing may still wait for the application.
    #[test]
    fn the_last_firing_is_counted_in_real_time() {
        let set = Armed::new(-SECOND, 1_000, &at(0, 60));
        assert_eq!(set.since_last(&Clocks { real: set.real_due - 1, ..at(0, 60) }), 0);
        assert_eq!(set.since_last(&Clocks { real: set.real_due + 3 * (SECOND / 60) + 7, ..at(0, 60) }), 7 + 3 * (SECOND / 60) % (SECOND / 60));
    }

    mod properties {
        use super::*;
        use proptest::prelude::*;

        fn any_clocks() -> impl Strategy<Value = Clocks> {
            any::<[i64; 5]>().prop_map(|[real, session, wall, wall_m, length_m]| Clocks { real, session, wall, wall_m, length_m })
        }

        proptest! {
            /// The hook asks this inside the application's own process, where a panic is the end of it. So every
            /// value is answered, also one no session has: clocks from two readings, a rate below 1, a due of
            /// another age.
            #[test]
            fn any_value_is_answered(
                now in any_clocks(),
                due in any::<i64>(),
                for_a_date in any::<bool>(),
                rest in any::<[i64; 3]>(),
                real in any::<i64>(),
            ) {
                let [period_ms, real_due, length_m] = rest;
                let due = if for_a_date { Due::Wall(due) } else { Due::Session(due) };
                let armed = Armed { due, period_ms, real_due, length_m };
                if let Plan::Move { real_left, .. } = armed.plan(&now) {
                    prop_assert!(real_left >= 0);
                }
                prop_assert!(armed.left(real) >= 0);
                let later = now.let_go(real);
                prop_assert_eq!((later.real, later.wall_m, later.length_m), (now.real.max(real), 1, 1));
                let _ = Armed::new(real, period_ms, &later).plan(&now.run_on(real));
            }

            /// Whatever the application asked for and whatever the session does, a plan never waits a negative
            /// time, never waits longer than what was left at x1, and is settled: looked at again at the same
            /// instant, it stands.
            #[test]
            fn a_plan_is_bounded_and_settled(
                due in prop_oneof![any::<i64>(), -1_000_000_000_000i64..1_000_000_000_000],
                period_ms in 0i64..=i64::from(u32::MAX),
                set_at in 0i64..1_000_000,
                passed in 0i64..1_000_000_000_000,
                from in 0i64..=1_440,
                to in 0i64..=1_440,
                jump in -1_000_000_000_000i64..1_000_000_000_000,
                timers in any::<bool>(),
            ) {
                let length = |m: i64| if timers { m.max(1) } else { 1 };
                let start = Clocks { length_m: length(from), ..at(set_at, from) };
                let set = Armed::new(due, period_ms, &start);
                let now = Clocks {
                    real: start.real + passed,
                    session: start.session.saturating_add(passed.saturating_mul(from.max(1))),
                    wall: start.wall.saturating_add(passed.saturating_mul(from)).saturating_add(jump),
                    wall_m: to.max(1),
                    length_m: length(to),
                };
                match set.plan(&now) {
                    Plan::Over => prop_assert!(period_ms == 0 && now.real >= set.real_due),
                    Plan::Keep => {}
                    Plan::Move { real_left, armed } => {
                        prop_assert!(real_left >= 0);
                        prop_assert!(armed.real_due >= now.real);
                        prop_assert_eq!(armed.length_m, now.length_m);
                        prop_assert!(!matches!(armed.plan(&now), Plan::Move { .. }), "not settled: {:?}", armed.plan(&now));
                    }
                }
            }
        }
    }
}
