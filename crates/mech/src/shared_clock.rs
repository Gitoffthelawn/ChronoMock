//! The clock the processes of a session share, in the memory they read it from.
//!
//! It is made before any process is on it, because more than one can come: the program a tester starts, the
//! Windows services it talks to, or a program that was running already (ADR-40). What each of them covers, and
//! how long the session lasts for them, is the session's (`session`).

use chrono_core::SessionSpec;
use chrono_ctl::frame_stats::FrameStatsSite;
use chrono_ctl::names::Reach;
use chrono_ctl::{
    mark_ended, read_anchor, read_dur, rebase, tick_offset_catching_up, write_anchor, write_tick_offset, Ctl,
};

use windows::Win32::System::Memory::{SECTION_MAP_READ, SECTION_MAP_WRITE};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::{GetCurrentProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE};

use crate::access::{let_in, Account};
use crate::block::{take_block, write_session, Reclaimed, StartClocks};
use crate::change_events::ChangeEvents;
use crate::clocks::{qpc_now, quitp_now, real_system_filetime, sleep_bias_now};
use crate::coverage::Scaled;
use crate::engine::EngineAsk;
use crate::failure::PrepareError;
use crate::frame_stats::frame_stats_site;
use crate::held::ControlView;
use crate::lock::{take_session_lock, SessionLock};
use crate::zone_name::SessionZoneName;

/// Both clocks at one instant, in raw UTC FILETIME ticks. The core formats them.
pub struct SessionState {
    pub fake_ft: i64,
    pub real_ft: i64,
    pub multiplier: i64,
    pub tz_bias: i32,
    pub elapsed_fake_ms: i64,
    pub elapsed_real_ms: i64,
    /// How long the machine has slept since the session started, in milliseconds (R5-P1, R5-D1). The
    /// session clock stands still while the machine sleeps (ADR-5) - its real base is the unbiased
    /// interrupt time, which leaves sleep out - so this is the time the session did not count, and the
    /// core says so. Measured as the growth of the sleep bias (`chrono_ctl::sleep_bias`), which Windows
    /// moves only when the machine wakes, so it is exact rather than a difference of two clocks.
    pub host_slept_ms: i64,
    /// Whether the duration axes are standing at the end of their range - see
    /// [`SessionState::duration_at_range_end`]. Carried on the snapshot rather than recomputed by the
    /// reader, because it depends on the same `now_real` the rest of this snapshot was taken at.
    duration_saturated: bool,
}

/// The fake wall instant at `now_real`, from the anchor and the rate.
///
/// This is the SAME projection the hook computes inside the target (`chrono_hook::compute_fake`),
/// clamp included, and it has to stay that way: this one is what the session REPORTS about itself,
/// so a difference between them is the tool lying about its own clock. Wrapping here did exactly
/// that at the end of the range - measured at 30828-09-01 under the maximum multiplier, the target
/// held at the clamp while `state` announced the year -27627, a date no channel ever showed anyone,
/// in the event the panel and the evidence export are built from (R2-X2).
pub fn project_fake_ft(anchor_fake: i64, anchor_real: i64, now_real: i64, multiplier: i64) -> i64 {
    chrono_ctl::fake_wall_at(anchor_fake, anchor_real, now_real, multiplier)
}

/// Fake ticks elapsed since the session started: what was banked in earlier rate segments (`before`),
/// plus the current segment, which began at `segment_real0`, at the rate in force. Frozen (m = 0)
/// contributes nothing, which is correct - a frozen clock spends no fake time.
///
/// Saturating, and never below the banked amount (R5-P17). It wrapped until R5: at the maximum multiplier
/// the product passed the top of an i64 about 10.7 days in, and `state`, `ended` and the report announced a
/// NEGATIVE fake elapsed time of some nine hundred million seconds. Standing at the top is still not a true
/// number, which is why it never comes alone: the duration axis runs at a rate at least this one from a base
/// at zero or above, so it reaches the top first and `time.duration_axis_clamped` says so
/// (`chrono_ctl::dur_axis_at_range_end`).
fn fake_elapsed_ticks(before: i64, segment_real0: i64, now_real: i64, m: i64) -> i64 {
    let segment = now_real.saturating_sub(segment_real0).max(0).saturating_mul(m.max(0));
    before.saturating_add(segment)
}

// The session range is stated twice: in `chrono-core`, which admits a moment and depends on nothing,
// and in `chrono-ctl`, whose clamp the hook holds the clock to. This crate sees both, so it checks
// them when it compiles - the gate that lets a moment in and the clamp that keeps it cannot drift
// apart without the build failing (R4-S7, R4-S9).
const _: () = {
    assert!(
        chrono_core::FAKE_WALL_MAX == chrono_ctl::FAKE_WALL_MAX,
        "the last instant a session may start at must be the instant the hook clamps to"
    );
    assert!(
        (chronomock::ZONE_BIAS_MAX_MIN as i64) * 60 * 10_000_000 <= chrono_ctl::MAX_ZONE_BIAS_TICKS,
        "every zone the session accepts must fit the headroom the clamp leaves for the local-time channels"
    );
};

impl SessionState {
    /// Whether the fake wall clock is standing on the last instant this build can represent. The
    /// session is then doing less than it promised - the clock has stopped while fake time is still
    /// being counted - so the core says so rather than let the reader infer it from a still picture
    /// (untouchable rule 6, R2-X2).
    pub fn clock_at_range_end(&self) -> bool {
        self.fake_ft >= chrono_ctl::FAKE_WALL_MAX
    }

    /// Whether the monotonic DURATION axes have reached the end of their range and are standing.
    ///
    /// The wall clock has had `clock_at_range_end` since R2-X2. The three duration axes - the ones
    /// untouchable rule 3 is actually about - had nothing: they wrapped, which sent a clock the rule
    /// says never rewinds backwards by centuries in a single step, invisibly. They saturate now, and
    /// this is what makes the standing detectable, so the session can say it rather than let a reader
    /// discover a frozen elapsed counter on their own (rule 6).
    pub fn duration_at_range_end(&self) -> bool {
        self.duration_saturated
    }
}

/// The clock of one session, in the control block its processes map, and everything that keeps it the only one
/// under its name.
pub struct SharedClock {
    control: ControlView,
    started: StartClocks,
    /// Fake time elapsed BEFORE the current rate segment, in 100 ns ticks, plus the real instant that
    /// segment began. Together they make "how much fake time this session has run" an integral of the
    /// rate over real time - which is what the phrase means, and what the CDP clock already computed.
    /// Reading it off the wall anchor instead made a backward jump report NEGATIVE elapsed (the anchor
    /// moves, the start does not), and that number goes into `ended`, the session report and the
    /// exported evidence. A jump deliberately does not touch these: it moves the wall, it does not
    /// unspend time already spent.
    fake_elapsed_before: std::cell::Cell<i64>,
    rate_segment_real0: std::cell::Cell<i64>,
    tz_bias: i32,
    /// The key name the zone is handed out under, and whether a jump has left the period it holds in
    /// (ADR-26).
    zone: SessionZoneName,
    /// What the session's options speed up besides the date, which says what channels its coverage expects.
    scaled: Scaled,
    /// What every jump and change of speed is announced on, so the processes of the session set their timers
    /// again (ADR-36).
    changes: ChangeEvents,
    reclaimed: Reclaimed,
    /// The session lock, held for as long as the clock lives. Dropped last, so a second core cannot start
    /// until this one has released the control block it was using.
    _lock: SessionLock,
    /// The lock a session of one person takes, held beside its own by a session that reaches the whole
    /// machine: there is one session at a time for whoever starts it, whichever way they do.
    _user_lock: Option<SessionLock>,
}

impl SharedClock {
    /// Make the clock of a session, running at `rate` from the moment of `spec`. Nothing is on it yet.
    pub(crate) fn start(
        spec: &SessionSpec,
        rate: i64,
        reach: Reach,
        engine: EngineAsk,
    ) -> Result<SharedClock, PrepareError> {
        // The session gate, not the plain conversion: a zone the hook's local channels cannot carry, or an
        // instant outside the clock's range, is refused here as well as by the caller (R4-S7, R4-S9). The
        // zone comes back from the same check, so there is no default left to fall back on.
        let (a_fake, tz_bias) = chrono_core::session_instant(&spec.moment).map_err(PrepareError::Moment)?;
        let zone = SessionZoneName::choose(tz_bias, a_fake);
        // Asked for by a session that scales the counter, and by no other: it loads the graphics libraries.
        let frame_stats = if spec.scale_qpc { frame_stats_site() } else { FrameStatsSite::default() };
        // SAFETY: the lock is held from the first line to the last, as the two block calls ask.
        unsafe {
            // The session lock, before anything shared is touched. Everything below - the decision to
            // reclaim, the zeroing, the anchor writes - happens under it, so no second core can observe
            // a half-initialized session and mistake it for an orphan.
            let user_lock = (reach != Reach::User).then(|| take_session_lock(Reach::User)).transpose()?;
            let lock = take_session_lock(reach)?;
            let (control, reclaimed) = take_block(reach)?;
            let changes = ChangeEvents::make(reach);
            let started = write_session(control.ctl(), spec, rate, (a_fake, tz_bias, &zone), engine, frame_stats);
            Ok(SharedClock {
                control,
                started,
                fake_elapsed_before: std::cell::Cell::new(0),
                rate_segment_real0: std::cell::Cell::new(started.real),
                tz_bias,
                zone,
                scaled: Scaled::by(spec),
                changes,
                reclaimed,
                _lock: lock,
                _user_lock: user_lock,
            })
        }
    }

    /// Make the clock of a session with Windows services in it. It runs at the speed of the real one until the
    /// services are on it and have started ([`reach_speed_of`](Self::reach_speed_of)).
    pub fn for_services(spec: &SessionSpec, engine: EngineAsk) -> Result<SharedClock, PrepareError> {
        SharedClock::start(spec, 1, Reach::Machine, engine)
    }

    /// Give the clock the speed of `spec`, once whatever had to start at the speed of the real one has. A
    /// frozen clock then stands at the very moment that was asked for, and not where those starts took it.
    pub(crate) fn reach_speed_of(&self, spec: &SessionSpec) -> Result<(), PrepareError> {
        let rate = spec.mode.rate();
        if self.state().multiplier == rate {
            return Ok(());
        }
        self.set_multiplier(rate);
        if rate == 0 {
            let (moment, _) = chrono_core::session_instant(&spec.moment).map_err(PrepareError::Moment)?;
            self.jump(moment);
        }
        Ok(())
    }

    /// Bring the session's tick count up to the real one where the machine has slept since the session began,
    /// for a program that has been reading the real one and is about to join
    /// ([`chrono_ctl::tick_offset_catching_up`]). It never goes back, so nothing happens in a session that is
    /// ahead already.
    pub(crate) fn catch_up_with_sleep(&self) {
        let ctl = self.ctl();
        // SAFETY: the block of this session, mapped until it ends, whose only writer is this core.
        unsafe {
            let behind = tick_offset_catching_up(&read_dur(ctl), quitp_now(), sleep_bias_now(), GetTickCount64());
            if let Some(offset) = behind {
                write_tick_offset(ctl, offset);
            }
        }
    }

    /// Let the account of a process that will join this clock reach what its hook needs: the block, to read
    /// and to write its coverage into, the events that announce a change, and this core, to see it end.
    pub(crate) fn let_in(&self, account: &Account) -> Result<(), String> {
        // SAFETY: handles this value made and holds open, and the pseudo-handle of this process.
        unsafe {
            let_in(self.control.mapping(), account, (SECTION_MAP_READ | SECTION_MAP_WRITE).0)?;
            for &event in self.changes.handles() {
                let_in(event, account, PROCESS_SYNCHRONIZE.0)?;
            }
            let_in(GetCurrentProcess(), account, (PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION).0)
        }
    }

    /// The block, mapped for as long as this value lives.
    pub(crate) fn ctl(&self) -> *mut Ctl {
        self.control.ctl()
    }

    pub(crate) fn scaled(&self) -> Scaled {
        self.scaled
    }

    /// Whether the block of an earlier session was still there and was taken over.
    pub(crate) fn reclaimed(&self) -> Reclaimed {
        self.reclaimed
    }

    /// Read both clocks now. Fake = the anchor projected by the real elapsed time,
    /// real = the actual system time (the core is not hooked, so this is genuine).
    pub fn state(&self) -> SessionState {
        // SAFETY: this session's own block, mapped for as long as this value lives.
        let (a_fake, a_real, m) = unsafe { read_anchor(self.ctl()) };
        let now_real = quitp_now();
        let fake_ft = project_fake_ft(a_fake, a_real, now_real, m);
        // Read from the SAME anchor snapshot and the same `now_real` as the projection above, so the
        // flag describes the numbers beside it rather than a moment slightly later.
        let dur = unsafe { read_dur(self.ctl()) };
        SessionState {
            fake_ft,
            real_ft: real_system_filetime(),
            multiplier: m,
            tz_bias: self.tz_bias,
            elapsed_fake_ms: self.fake_elapsed_ticks(now_real, m) / 10_000,
            elapsed_real_ms: now_real.saturating_sub(self.started.real).max(0) / 10_000,
            host_slept_ms: sleep_bias_now().saturating_sub(self.started.sleep_bias).max(0) / 10_000,
            duration_saturated: chrono_ctl::dur_axis_at_range_end(dur.quit_c0, dur.q0, dur.m, now_real),
        }
    }

    /// Fake ticks elapsed since the session started - see [`fake_elapsed_ticks`].
    fn fake_elapsed_ticks(&self, now_real: i64, m: i64) -> i64 {
        fake_elapsed_ticks(self.fake_elapsed_before.get(), self.rate_segment_real0.get(), now_real, m)
    }

    /// End the current rate segment at `now_real`, banking its fake time.
    fn close_rate_segment(&self, now_real: i64, m: i64) {
        self.fake_elapsed_before.set(self.fake_elapsed_ticks(now_real, m));
        self.rate_segment_real0.set(now_real);
    }

    /// Change the multiplier in flight, re-anchoring from the current clock so the
    /// fake time is continuous across the change (ADR-5): the fake instant now becomes
    /// the new fake anchor and the real clock now the new real anchor.
    ///
    /// The duration axes are re-anchored the SAME way, in the same seqlock transaction. Without it, a
    /// smaller multiplier would retroactively rescale the whole `(real_now - dur_q0)` history and rewind
    /// GetTickCount64/QUIT (H-1) - a violation of untouchable rule 3. `chrono_ctl::rebase` freezes each
    /// axis where it stands under the OLD multiplier and re-bases it at `now`, so it continues from there
    /// at the new speed without ever going backward. It reads `now` and the QPC inside its own write
    /// (R4-S3, F3): read here, before the write opened, they left a reader of the old anchor room to take
    /// a later clock and answer above where the axis then carried on. The wall anchor goes through the
    /// same clamped projection the hook serves and `state` reports (R4-S7a).
    pub fn set_multiplier(&self, m: i64) {
        let ctl = self.ctl();
        // SAFETY: the block of this session, mapped until it ends, and one write.
        let done = unsafe { self.changes.announce(ctl, || rebase(ctl, m, quitp_now, qpc_now)) };
        // Bank the fake time spent at the OLD rate before the new one starts, so elapsed stays an
        // integral over the whole session instead of being rescaled by whatever the latest rate is.
        self.close_rate_segment(done.now, done.old_m);
    }

    /// Jump the wall clock to `to_ft` (UTC FILETIME), keeping the current multiplier.
    /// The duration axis anchors separately in the hook, so it is not affected - a
    /// backward jump never rewinds it (untouchable rule 3).
    pub fn jump(&self, to_ft: i64) {
        let now = quitp_now();
        let (_, _, cur_m) = unsafe { read_anchor(self.ctl()) };
        self.land(to_ft, now, cur_m);
    }

    /// Put the wall clock on `to_ft` at the real instant `now`, and tell the processes of the session.
    fn land(&self, to_ft: i64, now: i64, m: i64) {
        let ctl = self.ctl();
        // SAFETY: the block of this session, mapped until it ends, and one write.
        unsafe { self.changes.announce(ctl, || write_anchor(ctl, to_ft, now, m)) };
        self.zone.note_landing(to_ft);
    }

    /// The session zone bias in minutes (UTC = local + bias) - the zone a jump that names none is
    /// read in, like every other moment of this session (untouchable rule 2).
    pub fn tz_bias(&self) -> i32 {
        self.tz_bias
    }

    /// Whether the runtimes built on ICU find no zone for this session (ADR-26): its offset is neither a
    /// whole hour from -12:00 to +14:00, which ICU names from the bias, nor one a real Windows zone has kept
    /// since before the session's start, whose key name the zone would borrow. Such a runtime then shows
    /// the zone without a name, or shows UTC (measured 2026-11-12).
    pub fn zone_unnamed_for_icu(&self) -> bool {
        self.zone.unnamed_for_icu()
    }

    /// Whether a jump took the clock to before the period of the key name the zone borrowed (ADR-26). ICU
    /// reads the zone of that name with its whole history, so a program built on it can show the offset
    /// that zone had at the date jumped to: measured 2026-11-12 at +05:30 jumped to 1944, Node.js and Deno
    /// showed India's war time, +06:30, and Bun kept +05:30.
    pub fn jumped_before_zone_name(&self) -> bool {
        self.zone.left_period()
    }

    /// Jump the wall clock by ONE shift step from its CURRENT fake value, keeping the
    /// multiplier. Fixed-length units add a tick delta (sub-second precision preserved) -
    /// calendar units (months/quarters/years) fold through the civil date in the session
    /// zone. Computed under ONE anchor read so no real time leaks between reading the
    /// current fake and re-anchoring - a calendar jump is as race-free as a fixed one
    /// (ADR-5). Returns Err if the step is unsupported (business days) or overflows.
    pub fn jump_step(
        &self,
        step: &chronomock::calc::Step,
    ) -> Result<(), chronomock::calc::EvalError> {
        let now = quitp_now();
        let (a_fake, a_real, cur_m) = unsafe { read_anchor(self.ctl()) };
        // From the clock the target actually reads, clamp included - see `set_multiplier` (R4-S7a).
        let fake_now = project_fake_ft(a_fake, a_real, now, cur_m);
        let target = chrono_core::step_target(fake_now, self.tz_bias, step)?;
        self.land(target, now, cur_m);
        Ok(())
    }
}

impl Drop for SharedClock {
    fn drop(&mut self) {
        // Every ordered way out of a session passes here, so this is where the block learns the
        // session is over (R4-W2): a process of it that starts a child later does not hand that
        // child a clock nobody drives, and the next core can say what it took over. A core that is
        // killed never gets here, which the session's identity in the block covers instead.
        // SAFETY: the block is still mapped, since the view goes after this body.
        unsafe { mark_ended(self.ctl()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R2-X2. The projection the core reports has to be the one the target sees - the hook clamps at
    /// the end of the range, so this must clamp there too. Before it did, a session at the edge showed
    /// the tester a date fifty thousand years away from the one the app was reading.
    #[test]
    fn the_reported_clock_clamps_where_the_hook_clamps_and_never_wraps() {
        let max = chrono_ctl::FAKE_WALL_MAX;

        // Ordinary session: the anchor plus the elapsed real time times the rate, untouched.
        assert_eq!(project_fake_ft(1_000, 100, 160, 60), 1_000 + 60 * 60);
        // Frozen: the rate is zero, so the clock stands at the anchor.
        assert_eq!(project_fake_ft(1_000, 100, 10_000_000, 0), 1_000);

        // A rate big enough to run past the end of the range holds AT the edge - never a wrapped
        // number, and above all never a NEGATIVE one, which is what a wrapping multiply produced.
        let far = project_fake_ft(max - 10_000_000, 0, 1_000_000, chrono_core::MULTIPLIER_MAX);
        assert_eq!(far, max);
        assert!(far > 0, "a clock that wrapped past i64::MAX reads as a date before year one");

        // Starting ON the edge stays on it rather than stepping off the end.
        assert_eq!(project_fake_ft(max, 0, 10_000_000, 1), max);

        // And the clamp leaves room for the largest zone bias, so the local-time channels can express
        // the same instant without overflowing (R2-X7 - that overflow sent GetLocalTime back to the
        // REAL clock while the UTC channels stayed fake).
        assert!(i64::MAX - max >= chrono_ctl::MAX_ZONE_BIAS_TICKS);
    }

    /// R5-P17. The fake elapsed time stands at the top of its range instead of wrapping to a negative
    /// number, and a reading behind the segment's start adds nothing.
    #[test]
    fn the_fake_elapsed_time_saturates_and_never_goes_negative() {
        let m = chrono_core::MULTIPLIER_MAX;
        // Eleven days of real time at the maximum multiplier: the product passes the top of an i64.
        let eleven_days = 10_000_000i64 * 86_400 * 11;
        assert_eq!(fake_elapsed_ticks(0, 0, eleven_days, m), i64::MAX);
        // Banked time plus a segment that would carry it over the top.
        assert_eq!(fake_elapsed_ticks(i64::MAX - 5, 0, 10_000_000, 60), i64::MAX);
        // An ordinary segment.
        assert_eq!(fake_elapsed_ticks(1_000, 10_000_000, 20_000_000, 60), 1_000 + 10_000_000 * 60);
        // Frozen spends nothing, and a clock behind the segment's start adds nothing.
        assert_eq!(fake_elapsed_ticks(1_000, 0, 10_000_000, 0), 1_000);
        assert_eq!(fake_elapsed_ticks(1_000, 10_000_000, 9_000_000, 60), 1_000);
    }
}
