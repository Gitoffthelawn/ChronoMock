//! What a process's slot in the control block says: the channels covered, the ones missed, and the warnings.

use chrono_core::{ChannelCoverage, Coverage, SessionSpec};
use chrono_ctl::{
    calls_capped, read_calls, read_calls_without_storage, read_engine_already_running, read_failed_channels, read_joined_as,
    read_late_installed,
    read_timers_at_floor, read_uninjected_children, read_waits_at_floor, read_zone_not_read_again, ChannelCategory, ChannelDef, Cov,
    CHANNELS, CH_GTC, CH_GTC64, DEADLINE_CHANNELS, IDX_TIMEGETTIME, MAX_COV_PIDS, SUBSYSTEM_CONSOLE,
};

/// What a session speeds up besides the date, each an option of its own: what its coverage expects of the
/// channels that follow one of them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Scaled {
    /// The elapsed-time clocks, with the waits and timers that ride them.
    duration: bool,
    /// `QueryPerformanceCounter` (R2-S3).
    qpc: bool,
    /// The time limits of object waits, only ever beside `duration` (ADR-37).
    waits: bool,
}

impl Scaled {
    pub(crate) fn by(spec: &SessionSpec) -> Scaled {
        Scaled { duration: spec.scale_duration, qpc: spec.scale_qpc, waits: spec.scale_waits }
    }
}

/// Whether the audit should say that network timeouts inside this process follow the session speed.
///
/// Since the tick count is detoured in kernelbase as well (2026-09-23), a network library that measures
/// its own timeout from it runs that timeout on the session's duration axis, while the socket wait
/// underneath stays real (ADR-7 class B). Measured on WinHTTP at x60: a 60 s receive timeout against a
/// server answering after 4 s gave up after 1.06 s real with ERROR_WINHTTP_TIMEOUT, where the build
/// before the move got the response. Without this line the report would say, one row above, that an
/// I/O timeout is not shortened.
///
/// The signal is a connection counted by this process. The connection observer sees every Winsock
/// path, WinHTTP's `ConnectEx` included, so the count is the one the warning needs. It used to be
/// "ws2_32 loaded", read off the observer's install bit while the observer sat on ws2_32 and missed
/// WinHTTP - which also made a failed hook in a loaded ws2_32 look like no network stack at all. A
/// connection is the narrower signal on purpose: plenty of applications load ws2_32 through another
/// library and never open a socket, and their timeouts have nothing to follow.
///
/// A tick count channel has to be installed as well, because that is what the timeout follows: with
/// both of them failed the tick count stays real, and the sentence would describe a session that did
/// not happen. One of the two is enough for the caution to be true for a library reading that one, and
/// the one that failed is listed as uncovered already.
fn network_timeouts_follow_session(installed: u64, connected: bool, scale_duration: bool) -> bool {
    scale_duration && connected && installed & (CH_GTC64 | CH_GTC) != 0
}

/// Where one channel goes in a process's report.
enum Row {
    /// Substituted, with its count.
    Covered,
    /// Counted and left real on purpose, with its count. Never an input to the verdict.
    Observed,
    /// Asked for, and the hook could not switch it on: a gap, which the verdict counts.
    Uncovered,
    /// An observer the hook could not switch on. It used to leave no line at all, so a watch the session
    /// promised was quietly not running while the report read as complete. Apart from `Uncovered`, because
    /// that is a verdict input and a failed observer must not turn the session into a partial one.
    Unobserved,
    /// Nothing to report: the session did not ask for it, or this process cannot call it.
    Absent,
}

/// Where channel `ch` goes in the report of a process whose hook says these channels stand (`installed`) and
/// these could not be switched on (`failed`). Pure, so every kind of channel is tested without a session.
fn row_of(ch: &ChannelDef, installed: u64, failed: u64, scaled: Scaled) -> Row {
    let stands = installed & ch.bit != 0;
    // The deadline channels stand in EVERY session (R5-D2), but without scale_duration they convert only
    // an absolute deadline: their calls are mostly relative waits and timers the session leaves real, so
    // listing them as substituted would claim every `Sleep` was. One that does not stand is a gap in any
    // session, whose absolute deadlines then ran on the real clock.
    if !scaled.duration && DEADLINE_CHANNELS & ch.bit != 0 {
        return if stands { Row::Absent } else { Row::Uncovered };
    }
    let asked_for = match ch.category {
        ChannelCategory::Wall | ChannelCategory::Zone => true,
        // Watched in every session, whatever it scales.
        ChannelCategory::SpawnObserved | ChannelCategory::SourceObserved => true,
        ChannelCategory::Duration | ChannelCategory::ObjectWait | ChannelCategory::TimerObserved => scaled.duration,
        // Its OWN opt-in, because the two carry different risks. Off, it is left real on purpose, which is
        // the ADR-2 default and no gap.
        ChannelCategory::Qpc => scaled.qpc,
    };
    // Left real, unless the session asked for the limits of object waits as well (ADR-37).
    let observed = ch.category.observed() && !(scaled.waits && ch.category == ChannelCategory::ObjectWait);
    // A channel that does not stand is the hook's failure when its module is in every process (kernelbase
    // included, since kernel32 is built on it), or when the hook found an optional module loaded and could
    // not detour it. An optional module with no failure recorded is simply not loaded in this process (a
    // console app never loads user32), so the app cannot call the channel at all, and naming it would fake
    // a partial verdict (rule 4: never claim a gap the target could not hit). One that arrives after
    // startup is the late scan's to find (ADR-10), and a detour that fails there is recorded the same way.
    let hook_failed = !stands && (ch.module.in_every_process() || failed & ch.bit != 0);
    match (asked_for, observed) {
        (true, false) if stands => Row::Covered,
        (true, true) if stands => Row::Observed,
        (true, false) if hook_failed => Row::Uncovered,
        (true, true) if hook_failed => Row::Unobserved,
        _ => Row::Absent,
    }
}

/// Build one process's coverage from its `Cov` section: the install bitmask and the
/// live per-channel call counters. Iterates the single-source `CHANNELS` table so the
/// report names exactly what the hook installs.
///
/// # Safety
/// `cov` must point to a live, correctly aligned `Cov`.
pub(crate) unsafe fn gather_coverage(cov: *const Cov, installed: u64, scaled: Scaled) -> Coverage { unsafe {
    let mut out = Coverage::default();
    // The kinds of channel this process really called, some of which have a warning of their own.
    let mut called = Vec::new();
    let failed = read_failed_channels(cov);
    let mut counted = |idx: usize, ch: &ChannelDef| {
        let calls = read_calls(cov, idx);
        if calls > 0 {
            called.push(ch.category);
        }
        ChannelCoverage { channel: ch.name.to_string(), calls, capped: calls_capped(calls) }
    };
    for (idx, ch) in CHANNELS.iter().enumerate() {
        match row_of(ch, installed, failed, scaled) {
            Row::Covered => out.covered.push(counted(idx, ch)),
            Row::Observed => out.observed.push(counted(idx, ch)),
            Row::Uncovered => out.uncovered.push(ch.name.to_string()),
            Row::Unobserved => out.unobserved.push(ch.name.to_string()),
            Row::Absent => {}
        }
    }
    // The INTERSECTION, not the late mask alone. The hook writes the two masks in sequence and this is
    // what makes any order of those two stores safe to read: a channel counts as late only once it is
    // also installed, so a half-written pair can under-report for one sample but can never warn about
    // a channel the report does not list.
    let late = read_late_installed(cov) & installed;
    out.installed_late = CHANNELS.iter().filter(|ch| late & ch.bit != 0).map(|ch| ch.name.to_string()).collect();
    out.joined_running = read_joined_as(cov).running;
    out.warning_keys = warning_keys(cov, installed, scaled, &called, late != 0);
    out
}}

/// What the report of one process has to warn about, in the order the report lists it. `called` holds the
/// kinds of channel the process called, `any_late` says that a channel was hooked only after its
/// module turned up.
///
/// # Safety
/// `cov` must point to a live, correctly aligned `Cov`.
unsafe fn warning_keys(
    cov: *const Cov,
    installed: u64,
    scaled: Scaled,
    called: &[ChannelCategory],
    any_late: bool,
) -> Vec<String> { unsafe {
    let connected = called.contains(&ChannelCategory::SourceObserved);
    let waited = called.contains(&ChannelCategory::ObjectWait);
    let joined = read_joined_as(cov);
    let warnings = [
        // An object wait ran with its real timeout (class B), or with one kept on the session's clock because
        // the session asked for it (ADR-37) - and then an answer that comes in its normal time can be late.
        (waited && !scaled.waits, "wait.object_waits_not_scaled"),
        (waited && scaled.waits, "wait.time_limits_scaled"),
        // Waits and timers that could not be divided by the full multiplier and ran at a floor instead, so
        // part of this application did NOT accelerate: a wait at this tool's 1 ms, a timer at Windows'
        // 10 ms window-timer minimum or at the 1 ms period floor (R5 D8). Said out loud rather than left as
        // an unexplained difference in behaviour - the honest half of the floors themselves, which exist
        // because an interval truncated to zero turned a polling loop into a spin and a periodic timer into
        // a one-shot (rule 27, rule 4).
        (read_waits_at_floor(cov) > 0, "wait.timeout_collapsed"),
        (read_timers_at_floor(cov) > 0, "timer.interval_floored"),
        // The same kind of leftover from another cause: waits and timers on a thread without thread-local
        // storage, which the hook passes through unscaled because it cannot tell a cascade there (2026-10-28).
        (read_calls_without_storage(cov) > 0, "wait.thread_without_storage"),
        // The hook could not have the shared C runtimes read the zone again (ADR-27): a library that asked
        // for the time while the process started may have left them with this machine's zone.
        (read_zone_not_read_again(cov), "session.c_runtime_zone_kept"),
        // Its WebView2 page opened in a browser another copy of the application was already running, which the
        // session cannot reach (ADR-33): why its pages kept the real clock, and what to do about it.
        (read_engine_already_running(cov), "embedded.engine_already_running"),
        // A multimedia timer ran unscaled (class C, winmm and audio, ADR-2).
        (called.contains(&ChannelCategory::TimerObserved), "timer.multimedia_not_scaled"),
        // The target READ the winmm millisecond clock and we SCALED it (partial ADR-2 reversal). Named for
        // the same reason the QPC opt-in is named: the coverage has a cost. winmm is also the audio path, and
        // a media application that positions its buffers from this clock can shift under acceleration. The
        // scheduler timeSetEvent is untouched, so this is about reading, not about when sound is queued.
        (scaled.duration && read_calls(cov, IDX_TIMEGETTIME) > 0, "clock.timegettime_scaled_audio_may_shift"),
        // A child this process spawned through the COVERED CreateProcess* path could not be followed into
        // (R2-S2): one process of this family really did run on the real clock, and the family count is one
        // short of the truth.
        (read_uninjected_children(cov) > 0, "inheritance.child_not_injected"),
        // A direct NtCreateUserProcess ran, a spawn path we deliberately do not inject through (ADR-3), so
        // its child may run on the real clock.
        (called.contains(&ChannelCategory::SpawnObserved), "inheritance.ntcreateuserprocess_child_maybe_uncovered"),
        // A network connection ran: the target may read time from a SERVER, which no local hook covers, while
        // the local verdict says `works`.
        (connected, "source.network_at_start"),
        (network_timeouts_follow_session(installed, connected, scaled.duration), "wait.network_timeouts_scaled"),
        // At least one channel was hooked only after its module turned up, which for a runtime that pulls in
        // winmm or ws2_32 during startup is the ordinary case - measured on four of nine processes across six
        // real targets. Warned even when the counter is zero, and that is the point: calls made before the
        // hook landed were never counted, so an idle channel cannot be told from one that was busy then.
        (any_late, "coverage.channel_installed_late"),
        // It was running before it joined (ADR-40): what it read or began on the real clock is still there. A
        // service got there while Windows started it, and what its tester can do about that is another thing.
        (joined.running && !joined.service, "attach.joined_running"),
        (joined.running && joined.service, "service.joined_late"),
    ];
    warnings.into_iter().filter(|(on, _)| *on).map(|(_, key)| key.to_string()).collect()
}}

/// How many slot claims went unserved, given the number of claims made. Pure, so the arithmetic is
/// testable without a live session: the registry counter only ever increases and counts ATTEMPTS, so
/// everything past its capacity is a process that ran with nowhere to report coverage into (R2-S9).
pub(crate) fn uncovered_from_attempts(attempts: u32) -> u32 {
    attempts.saturating_sub(MAX_COV_PIDS as u32)
}

/// Whether a family is console programs only, from the number of slot claims made and what each claimed
/// slot says: `None` for a slot whose pid was never published, otherwise the subsystem its hook recorded.
/// The claims of Windows services are among those made, and `services` says how many. Their slots are not
/// here, because a service hands its work to nobody.
/// Every doubt answers no, which keeps the hand-off suspicion: no claim at all (the launched process never
/// signed in), a claim past the registry's capacity (a process with nowhere to say what it was), a slot
/// never published (a hook that failed, or one still inside `DllMain`), and a slot with no subsystem
/// recorded. Pure, so each of those is tested without a session.
pub(crate) fn only_console(claims: u32, services: usize, slots: &[Option<u32>]) -> bool {
    !slots.is_empty()
        && uncovered_from_attempts(claims) == 0
        && slots.len() + services == claims as usize
        && slots.iter().all(|s| *s == Some(SUBSYSTEM_CONSOLE))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono_ctl::{bump_calls, CH_QPC, CH_TIMEGETTIME, CH_TIMESETEVENT, IDX_CONNECT, set_late_installed};

    fn zeroed_cov() -> Cov {
        Cov::ZEROED
    }

    /// The options of a session, as they come: none, the elapsed-time clocks, the counter, both.
    const NONE: Scaled = Scaled { duration: false, qpc: false, waits: false };
    const DURATION: Scaled = Scaled { duration: true, ..NONE };
    const QPC: Scaled = Scaled { qpc: true, ..NONE };
    const BOTH: Scaled = Scaled { duration: true, qpc: true, waits: false };
    const WAITS: Scaled = Scaled { waits: true, ..DURATION };

    /// ADR-37. An object wait is left real and counted apart, unless the session asks for its limit too: then
    /// it is covered like a `Sleep`, a wait the hook could not switch on is a gap the verdict counts, and the
    /// audit warns of the timeouts instead of saying the wait was left alone.
    #[test]
    fn an_object_wait_is_covered_only_when_its_limit_is_asked_for() {
        let all = CHANNELS.iter().fold(0u64, |acc, ch| acc | ch.bit);
        let mut cov = zeroed_cov();
        unsafe { bump_calls(&mut cov as *mut Cov, chrono_ctl::IDX_GQCSEX) };
        let is_port = |name: &str| name == "GetQueuedCompletionStatusEx";
        let warned = |c: &Coverage, key: &str| c.warning_keys.iter().any(|k| k == key);

        let left = unsafe { gather_coverage(&cov as *const Cov, all, DURATION) };
        assert!(left.observed.iter().any(|c| is_port(&c.channel) && c.calls == 1));
        assert!(!left.covered.iter().any(|c| is_port(&c.channel)), "a wait left real was reported as substituted");
        assert!(warned(&left, "wait.object_waits_not_scaled") && !warned(&left, "wait.time_limits_scaled"));

        let asked = unsafe { gather_coverage(&cov as *const Cov, all, WAITS) };
        assert!(asked.covered.iter().any(|c| is_port(&c.channel) && c.calls == 1));
        assert!(!asked.observed.iter().any(|c| is_port(&c.channel)));
        assert!(warned(&asked, "wait.time_limits_scaled") && !warned(&asked, "wait.object_waits_not_scaled"));
        // The other kinds left real stay where they were.
        assert!(asked.observed.iter().any(|c| c.channel == "timeSetEvent"));

        let installed = all & !chrono_ctl::CH_GQCSEX;
        let gap = unsafe { gather_coverage(&cov as *const Cov, installed, WAITS) };
        assert_eq!(chrono_core::verdict_from_coverage(&gap), chrono_core::Verdict::Partial);
        let watched = unsafe { gather_coverage(&cov as *const Cov, installed, DURATION) };
        assert_eq!(chrono_core::verdict_from_coverage(&watched), chrono_core::Verdict::Works);

        // Without the elapsed-time clocks there is no wait to speak of, whatever else was asked.
        let alone = unsafe { gather_coverage(&cov as *const Cov, all, Scaled { waits: true, ..NONE }) };
        assert!(!alone.covered.iter().any(|c| is_port(&c.channel)));
        assert!(!warned(&alone, "wait.time_limits_scaled"));
        // A process that waited on nothing has nothing to be warned of.
        let quiet = zeroed_cov();
        let idle = unsafe { gather_coverage(&quiet as *const Cov, all, WAITS) };
        assert!(!warned(&idle, "wait.time_limits_scaled"));
    }

    /// S-2 regression. A hook that PREPARED its detours but never enabled them (an AV blocking
    /// the code-section write, a CFG conflict) publishes an empty mask. That must read as a
    /// failing verdict - never as a session reported "works" while nothing was substituted.
    /// The old order set the bits at `create_hook` time, so this exact case produced a full
    /// covered list with zero calls and a Works verdict (untouchable rule 4).
    #[test]
    fn empty_install_mask_reads_as_a_failing_verdict() {
        let cov = zeroed_cov();
        let gathered = unsafe { gather_coverage(&cov as *const Cov, 0, NONE) };
        assert!(gathered.covered.is_empty(), "nothing may be claimed as covered");
        assert!(!gathered.uncovered.is_empty(), "always-present channels are a real gap");
        assert_eq!(chrono_core::verdict_from_coverage(&gathered), chrono_core::Verdict::Fails);
    }

    /// R2-S2. A child the hook could not follow into is a process of this family running on the REAL
    /// clock. It leaves no slot of its own, so without the parent counting it the audit reports a
    /// smaller family and a `works` that never mentions it (untouchable rule 4).
    #[test]
    fn an_uninjected_child_warns_and_does_not_touch_the_verdict() {
        let all = CHANNELS.iter().fold(0u64, |acc, ch| acc | ch.bit);

        let mut cov = zeroed_cov();
        cov.uninjected_children = 1;
        let gathered = unsafe { gather_coverage(&cov as *const Cov, all, NONE) };
        assert!(gathered.warning_keys.iter().any(|k| k == "inheritance.child_not_injected"));
        // The parent's OWN coverage is untouched: this says something about a different process, and
        // the two are never merged (rule 4). The family count is what shrinks, and the warning says so.
        assert_eq!(chrono_core::verdict_from_coverage(&gathered), chrono_core::Verdict::Works);

        // And silence when every child was followed - the warning must mean something.
        let quiet = zeroed_cov();
        let gathered = unsafe { gather_coverage(&quiet as *const Cov, all, NONE) };
        assert!(!gathered.warning_keys.iter().any(|k| k == "inheritance.child_not_injected"));
    }

    /// R2-S9. Everything past the registry's capacity is a process the audit could not see. Exactly at
    /// capacity is not an overflow - the 256th process got the last slot - and the saturating subtraction
    /// is what keeps an ordinary session from reporting a negative-turned-huge count.
    #[test]
    fn only_claims_past_the_registrys_capacity_count_as_uncovered() {
        assert_eq!(uncovered_from_attempts(0), 0);
        assert_eq!(uncovered_from_attempts(1), 0);
        assert_eq!(uncovered_from_attempts(MAX_COV_PIDS as u32), 0, "the last slot is still a slot");
        assert_eq!(uncovered_from_attempts(MAX_COV_PIDS as u32 + 1), 1);
        assert_eq!(uncovered_from_attempts(MAX_COV_PIDS as u32 + 44), 44);
        assert_eq!(uncovered_from_attempts(u32::MAX), u32::MAX - MAX_COV_PIDS as u32);
    }

    /// ADR-4, 2026-10-27. Only a family every member of which said it is a console program loses the
    /// hand-off suspicion. One windowed member, or one whose kind is not known, keeps it.
    #[test]
    fn only_a_family_of_known_console_programs_is_not_a_suspected_hand_off() {
        const CONSOLE: Option<u32> = Some(chrono_ctl::SUBSYSTEM_CONSOLE);
        const WINDOWED: Option<u32> = Some(chrono_ctl::SUBSYSTEM_WINDOWS);
        assert!(only_console(1, 0, &[CONSOLE]));
        assert!(only_console(3, 0, &[CONSOLE, CONSOLE, CONSOLE]));
        assert!(!only_console(1, 0, &[WINDOWED]), "the second instance of a windowed application");
        assert!(!only_console(2, 0, &[CONSOLE, WINDOWED]), "a console starter of a windowed application");
        assert!(!only_console(2, 0, &[CONSOLE, None]), "a member whose hook never published");
        assert!(!only_console(1, 0, &[Some(0)]), "a member that could not read its own headers");
        assert!(!only_console(0, 0, &[]), "a launched process that never signed in");
        assert!(only_console(3, 2, &[CONSOLE]), "a console program beside two services");
        assert!(!only_console(3, 2, &[WINDOWED]), "a windowed program beside two services");
        assert!(!only_console(2, 2, &[]), "a launched process that never signed in beside two services");
        let full = vec![CONSOLE; MAX_COV_PIDS];
        assert!(only_console(MAX_COV_PIDS as u32, 0, &full), "the last slot is still a slot");
        assert!(!only_console(MAX_COV_PIDS as u32 + 1, 0, &full), "a process with nowhere to say what it was");
        assert!(!only_console(MAX_COV_PIDS as u32 + 1, 1, &full), "the same, with a service among them");
    }

    /// R2-S3. The QPC channel rides its OWN opt-in. Off, it is not a gap - leaving QPC real is the
    /// ADR-2 default, and reporting it as missing would make every ordinary session look partial. On,
    /// it must be reported both ways: covered when the detour is live, and an honest gap when it is
    /// not, because "did the QPC axis actually scale" is the only question the person who turned that
    /// flag on is asking (untouchable rule 4).
    #[test]
    fn the_qpc_channel_is_reported_only_under_its_own_opt_in() {
        let cov = zeroed_cov();
        let all = CHANNELS.iter().fold(0u64, |acc, ch| acc | ch.bit);
        let is_qpc = |name: &String| name == "QueryPerformanceCounter";

        // scale_qpc off: absent from every bucket, whether or not the detour happened to install.
        let off = unsafe { gather_coverage(&cov as *const Cov, all, NONE) };
        assert!(!off.covered.iter().any(|c| is_qpc(&c.channel)));
        assert!(!off.uncovered.iter().any(is_qpc));

        // scale_qpc on and installed: a covered channel like any other.
        let on = unsafe { gather_coverage(&cov as *const Cov, all, QPC) };
        assert!(on.covered.iter().any(|c| is_qpc(&c.channel)), "the scaled axis must be reported");

        // scale_qpc on and NOT installed: a real gap, and one that moves the verdict off `works` -
        // the session was asked to scale QPC and did not (it used to say nothing at all).
        let failed = unsafe { gather_coverage(&cov as *const Cov, all & !CH_QPC, QPC) };
        assert!(failed.uncovered.iter().any(is_qpc), "a QPC detour that did not install is a gap");
        assert_eq!(chrono_core::verdict_from_coverage(&failed), chrono_core::Verdict::Partial);
    }

    /// `timeGetTime` rides the DURATION axis (partial ADR-2 reversal, 2026-09-07): covered like
    /// GetTickCount when the session asked for a scaled duration, absent entirely when it did not - the
    /// same shape as every other member of that axis, because it is the same quantity. The warning is what
    /// the coverage costs, so it fires only when the target actually read the clock: a caution about audio
    /// drift on a target that never touched winmm would be noise.
    #[test]
    fn the_winmm_clock_rides_the_duration_axis_and_warns_about_what_that_costs() {
        let all = CHANNELS.iter().fold(0u64, |acc, ch| acc | ch.bit);
        let is_tgt = |name: &String| name == "timeGetTime";
        let warned =
            |c: &Coverage| c.warning_keys.iter().any(|k| k == "clock.timegettime_scaled_audio_may_shift");

        // Installed but never called: covered with a zero count, and NO warning.
        let quiet = zeroed_cov();
        let idle = unsafe { gather_coverage(&quiet as *const Cov, all, DURATION) };
        let seen = idle.covered.iter().find(|c| is_tgt(&c.channel)).expect("must be covered, not observed");
        assert_eq!(seen.calls, 0);
        assert!(!idle.observed.iter().any(|c| is_tgt(&c.channel)), "it is scaled now, not observed");
        assert!(!warned(&idle), "a clock nobody read costs nothing");

        // Called: same bucket, real count, and the caution about what scaling it can shift.
        let mut busy = zeroed_cov();
        unsafe { bump_calls(&mut busy as *mut Cov, IDX_TIMEGETTIME) };
        let hot = unsafe { gather_coverage(&busy as *const Cov, all, DURATION) };
        assert_eq!(hot.covered.iter().find(|c| is_tgt(&c.channel)).map(|c| c.calls), Some(1));
        assert!(warned(&hot), "scaling the winmm clock has a cost and the audit names it");
        assert_eq!(chrono_core::verdict_from_coverage(&hot), chrono_core::Verdict::Works);

        // A winmm channel that did not install, with no failure recorded by the hook, is still not a gap -
        // a target without winmm loaded cannot call it, so it goes nowhere rather than faking a partial
        // verdict (the User32/Winmm rule).
        let absent = unsafe { gather_coverage(&busy as *const Cov, all & !CH_TIMEGETTIME, DURATION) };
        assert!(!absent.uncovered.iter().any(is_tgt), "winmm absent is not a coverage gap");

        // Without the duration opt-in the whole axis is left real on purpose, so this channel is not
        // reported at all - exactly like GetTickCount, which is the same quantity.
        let off = unsafe { gather_coverage(&busy as *const Cov, all, NONE) };
        assert!(!off.covered.iter().any(|c| is_tgt(&c.channel)));
        assert!(!off.observed.iter().any(|c| is_tgt(&c.channel)));
        assert!(!warned(&off));
    }

    /// A detour the hook could not switch on in an optional module it found loaded is a failed hook,
    /// not a module the application never loaded, and the report has to say so the way it does for
    /// kernel32 (untouchable rule 4). A scaled channel is a gap that moves the verdict, an observed one
    /// goes to `unobserved`, and one that failed and then went live on the late scan is covered.
    #[test]
    fn a_detour_that_failed_in_a_loaded_optional_module_is_reported() {
        let all = CHANNELS.iter().fold(0u64, |acc, ch| acc | ch.bit);
        let both = CH_TIMEGETTIME | CH_TIMESETEVENT;
        let named = |list: &[String], name: &str| list.iter().any(|n| n == name);

        // Nothing recorded: the module was not loaded, so neither channel is a gap and the verdict holds.
        let absent = zeroed_cov();
        let quiet = unsafe { gather_coverage(&absent as *const Cov, all & !both, DURATION) };
        assert!(!named(&quiet.uncovered, "timeGetTime"));
        assert!(!named(&quiet.unobserved, "timeSetEvent"));
        assert_eq!(chrono_core::verdict_from_coverage(&quiet), chrono_core::Verdict::Works);

        // The hook recorded both as failed: the scaled clock is uncovered, the observed timer unobserved.
        let mut failed = zeroed_cov();
        failed.failed_channels = both;
        let gap = unsafe { gather_coverage(&failed as *const Cov, all & !both, DURATION) };
        assert!(named(&gap.uncovered, "timeGetTime"), "a failed scaled detour is a gap");
        assert!(named(&gap.unobserved, "timeSetEvent"), "a failed observer is not running");
        assert!(!named(&gap.uncovered, "timeSetEvent"), "an observer never moves the verdict");
        assert_eq!(chrono_core::verdict_from_coverage(&gap), chrono_core::Verdict::Partial);

        // Failed at startup, live after the late scan: covered, and no gap left behind.
        let retried = unsafe { gather_coverage(&failed as *const Cov, all, DURATION) };
        assert!(retried.covered.iter().any(|c| c.channel == "timeGetTime"));
        assert!(retried.uncovered.is_empty() && retried.unobserved.is_empty());
        assert_eq!(chrono_core::verdict_from_coverage(&retried), chrono_core::Verdict::Works);

        // Without the duration opt-in these channels are not wanted, so a stale bit says nothing.
        let off = unsafe { gather_coverage(&failed as *const Cov, all & !both, NONE) };
        assert!(!named(&off.uncovered, "timeGetTime") && !named(&off.unobserved, "timeSetEvent"));
    }

    /// Network timeouts follow the session once the tick count is detoured in kernelbase, and the audit
    /// says so when the process opened a connection under a scaled duration axis. The connection is
    /// counted, not inferred from the observer being installed: the observer sits in ntdll and is
    /// installed in every process, network or not.
    #[test]
    fn a_connection_under_a_scaled_duration_axis_warns_that_network_timeouts_follow_the_session() {
        let all = CHANNELS.iter().fold(0u64, |acc, ch| acc | ch.bit);
        let warned = |c: &Coverage| c.warning_keys.iter().any(|k| k == "wait.network_timeouts_scaled");
        let quiet = zeroed_cov();
        let mut connected = zeroed_cov();
        unsafe { bump_calls(&mut connected as *mut Cov, IDX_CONNECT) };

        let with_connection = unsafe { gather_coverage(&connected as *const Cov, all, DURATION) };
        assert!(warned(&with_connection), "a connection counted and the axis scaled");
        assert_eq!(chrono_core::verdict_from_coverage(&with_connection), chrono_core::Verdict::Works, "a caution, never a verdict");

        let no_connection = unsafe { gather_coverage(&quiet as *const Cov, all, DURATION) };
        assert!(!warned(&no_connection), "the observer is installed everywhere, so no connection means nothing to time out");

        let axis_real = unsafe { gather_coverage(&connected as *const Cov, all, NONE) };
        assert!(!warned(&axis_real), "without the duration opt-in the tick count stays real");

        // The timeout follows the tick count, so the tick count has to be on the session's axis.
        let no_tick = unsafe { gather_coverage(&connected as *const Cov, all & !(CH_GTC64 | CH_GTC), DURATION) };
        assert!(!warned(&no_tick), "both tick count channels failed, so the timeouts stay real");
        let one_tick = unsafe { gather_coverage(&connected as *const Cov, all & !CH_GTC, DURATION) };
        assert!(warned(&one_tick), "a library reading the installed tick count still follows the session");
    }

    /// A wait held at the scaling floor is reported, because it is partial coverage.
    ///
    /// The floor exists so a sub-multiplier timeout does not truncate to zero and turn a polling loop
    /// into a spin - but a wait at the floor did NOT accelerate by the session's multiplier, and a
    /// difference in behaviour the tester cannot account for is what rule 27 forbids leaving silent.
    #[test]
    fn a_wait_held_at_the_scaling_floor_is_reported() {
        let says_collapsed =
            |c: &Coverage| c.warning_keys.iter().any(|k| k == "wait.timeout_collapsed");

        let mut cov = zeroed_cov();
        cov.waits_at_floor = 4;
        let gathered = unsafe { gather_coverage(&cov as *const Cov, 0, DURATION) };
        assert!(says_collapsed(&gathered), "four waits ran at the floor and nothing said so");

        // No such wait, no warning - a warning on every session would say nothing at all.
        let quiet = zeroed_cov();
        let gathered = unsafe { gather_coverage(&quiet as *const Cov, 0, DURATION) };
        assert!(!says_collapsed(&gathered));
    }

    /// A timer held at a floor is reported under its own key, and a wait at the floor does not stand
    /// in for it: the two name different parts of the application and different floors (R5, D8).
    #[test]
    fn a_timer_held_at_a_floor_is_reported_apart_from_the_waits() {
        let says = |c: &Coverage, key: &str| c.warning_keys.iter().any(|k| k == key);

        let mut timers = zeroed_cov();
        timers.timers_at_floor = 3;
        let gathered = unsafe { gather_coverage(&timers as *const Cov, 0, DURATION) };
        assert!(says(&gathered, "timer.interval_floored"), "three timers ran at a floor and nothing said so");
        assert!(!says(&gathered, "wait.timeout_collapsed"), "no wait was held, yet the wait warning came");

        let mut waits = zeroed_cov();
        waits.waits_at_floor = 3;
        let gathered = unsafe { gather_coverage(&waits as *const Cov, 0, DURATION) };
        assert!(!says(&gathered, "timer.interval_floored"), "no timer was held, yet the timer warning came");

        let quiet = zeroed_cov();
        let gathered = unsafe { gather_coverage(&quiet as *const Cov, 0, DURATION) };
        assert!(!says(&gathered, "timer.interval_floored"));
    }

    /// 2026-10-28: a wait or timer on a thread without thread-local storage runs unscaled, because the
    /// hook cannot tell a cascade there. The report names it, under its own key, and only when it happened.
    #[test]
    fn a_call_on_a_thread_without_storage_is_reported() {
        let says = |c: &Coverage, key: &str| c.warning_keys.iter().any(|k| k == key);

        let mut cov = zeroed_cov();
        cov.calls_without_storage = 2;
        let gathered = unsafe { gather_coverage(&cov as *const Cov, 0, DURATION) };
        assert!(says(&gathered, "wait.thread_without_storage"), "two calls ran unscaled and nothing said so");
        assert!(!says(&gathered, "wait.timeout_collapsed"), "no wait was held at the floor");

        let quiet = zeroed_cov();
        let gathered = unsafe { gather_coverage(&quiet as *const Cov, 0, DURATION) };
        assert!(!says(&gathered, "wait.thread_without_storage"), "no such call, yet the warning came");
    }

    /// ADR-27: a process whose C runtimes the hook could not have read the zone again may show this
    /// machine's zone, and the report says so under its own key, only for such a process.
    #[test]
    fn a_zone_the_c_runtimes_could_not_read_again_is_reported() {
        let says = |c: &Coverage| c.warning_keys.iter().any(|k| k == "session.c_runtime_zone_kept");

        let mut cov = zeroed_cov();
        cov.zone_not_read_again = 1;
        let gathered = unsafe { gather_coverage(&cov as *const Cov, 0, DURATION) };
        assert!(says(&gathered), "the runtimes may keep this machine's zone and nothing said so");

        let quiet = zeroed_cov();
        let gathered = unsafe { gather_coverage(&quiet as *const Cov, 0, DURATION) };
        assert!(!says(&gathered), "the runtimes read the zone again, yet the warning came");
    }

    /// ADR-33: a page opened in a browser another copy of the application was already running keeps the real
    /// clock, and the process that opened it says why - no other process does.
    #[test]
    fn a_page_opened_in_a_browser_already_running_is_reported() {
        let says = |c: &Coverage| c.warning_keys.iter().any(|k| k == "embedded.engine_already_running");
        for (mark, said) in [(1, true), (0, false)] {
            let mut cov = zeroed_cov();
            cov.engine_already_running = mark;
            let gathered = unsafe { gather_coverage(&cov as *const Cov, 0, DURATION) };
            assert_eq!(says(&gathered), said, "marked {mark}");
        }
    }

    /// A channel hooked late is covered, and the audit says the count is a floor.
    ///
    /// The interesting case is the third one. The hook writes `late_installed` and
    /// `installed_channels` as two separate stores, so a reader can catch the pair half-written -
    /// and the intersection is what makes either order safe. Without it, a late bit arriving first
    /// would warn about a channel the report does not list, which is the audit describing something
    /// that is not there (untouchable rule 4).
    #[test]
    fn a_channel_installed_late_is_covered_and_the_count_is_called_a_floor() {
        let all = CHANNELS.iter().fold(0u64, |acc, ch| acc | ch.bit);
        let warned =
            |c: &Coverage| c.warning_keys.iter().any(|k| k == "coverage.channel_installed_late");

        // Nothing late: the ordinary session, and no warning to make the reader doubt the counts.
        let plain = zeroed_cov();
        let early = unsafe { gather_coverage(&plain as *const Cov, all, BOTH) };
        assert!(!warned(&early), "a session with nothing late must not carry the caution");
        assert!(early.installed_late.is_empty(), "and names no channel as late");

        // Late AND installed: covered like any other channel, plus the warning. The channel keeps its
        // place in `covered` on purpose - it WAS substituted, just not for the whole session.
        let mut late = zeroed_cov();
        unsafe { set_late_installed(&mut late as *mut Cov, CH_TIMEGETTIME) };
        let hooked_late = unsafe { gather_coverage(&late as *const Cov, all, BOTH) };
        assert!(warned(&hooked_late), "a late channel makes its call count a floor, and that is said");
        assert!(
            hooked_late.covered.iter().any(|c| c.channel == "timeGetTime"),
            "late is still covered - it is not a gap"
        );
        assert_eq!(
            hooked_late.installed_late,
            vec!["timeGetTime".to_string()],
            "the warning is not enough on its own - the channel it is about is named"
        );

        // Late but NOT in the installed mask: the half-written pair. Silence, because the report does
        // not list this channel at all and a warning about it would point at nothing.
        let torn = unsafe { gather_coverage(&late as *const Cov, all & !CH_TIMEGETTIME, BOTH) };
        assert!(
            !warned(&torn),
            "the masks are read as an intersection - a late bit alone must never warn"
        );
        assert!(torn.installed_late.is_empty(), "nor name a channel the report does not list");
    }

    /// The paired direction, so the guard above cannot pass by reporting nothing at all: a full
    /// mask still yields covered channels and a Works verdict.
    #[test]
    fn full_install_mask_reads_as_works() {
        let cov = zeroed_cov();
        let all = CHANNELS.iter().fold(0u64, |acc, ch| acc | ch.bit);
        let gathered = unsafe { gather_coverage(&cov as *const Cov, all, NONE) };
        assert!(!gathered.covered.is_empty(), "a live mask must report covered channels");
        assert!(gathered.uncovered.is_empty(), "nothing is missing when every bit is set");
        assert_eq!(chrono_core::verdict_from_coverage(&gathered), chrono_core::Verdict::Works);
    }

    /// R5-D2. The deadline channels stand in every session. Without `--scale-duration` they convert only
    /// an absolute deadline, so they are not listed as substituted (their calls are mostly waits the
    /// session leaves real) - but a deadline channel that did NOT stand is a gap in any session.
    #[test]
    fn the_deadline_channels_are_expected_in_every_session_and_listed_only_when_they_scale() {
        let cov = zeroed_cov();
        let all = CHANNELS.iter().fold(0u64, |acc, ch| acc | ch.bit);
        let names = |list: &[chrono_core::ChannelCoverage]| list.iter().map(|c| c.channel.clone()).collect::<Vec<_>>();

        let plain = unsafe { gather_coverage(&cov as *const Cov, all, NONE) };
        for name in ["SetWaitableTimer", "SetWaitableTimerEx", "SetThreadpoolTimer", "SetThreadpoolTimerEx", "NtDelayExecution"] {
            assert!(!names(&plain.covered).contains(&name.to_string()), "{name} listed as substituted without the duration axis");
            assert!(!plain.uncovered.contains(&name.to_string()), "{name} called a gap while it stood");
        }

        let failed = unsafe { gather_coverage(&cov as *const Cov, all & !chrono_ctl::CH_SWT, NONE) };
        assert_eq!(failed.uncovered, vec!["SetWaitableTimer".to_string()], "a deadline channel that did not stand is a gap");

        let scaled = unsafe { gather_coverage(&cov as *const Cov, all, DURATION) };
        assert!(names(&scaled.covered).contains(&"NtDelayExecution".to_string()), "under the duration axis it is listed");
    }

    /// R5-WY11. A count that stopped at the hook's ceiling travels as "at least", covered and observed alike.
    #[test]
    fn a_count_at_the_ceiling_is_marked_as_a_floor() {
        let mut cov = zeroed_cov();
        cov.calls[chrono_ctl::IDX_GSTAFT] = chrono_ctl::CALLS_CAP;
        cov.calls[chrono_ctl::IDX_GST] = chrono_ctl::CALLS_CAP - 1;
        cov.calls[chrono_ctl::IDX_WFSO] = chrono_ctl::CALLS_CAP;
        let all = CHANNELS.iter().fold(0u64, |acc, ch| acc | ch.bit);
        let gathered = unsafe { gather_coverage(&cov as *const Cov, all, DURATION) };
        let find = |list: &[chrono_core::ChannelCoverage], name: &str| {
            list.iter().find(|c| c.channel == name).cloned().expect("channel listed")
        };
        assert!(find(&gathered.covered, "GetSystemTimeAsFileTime").capped);
        assert!(!find(&gathered.covered, "GetSystemTime").capped, "one under the ceiling is exact");
        assert!(find(&gathered.observed, "WaitForSingleObject").capped);
    }
}
