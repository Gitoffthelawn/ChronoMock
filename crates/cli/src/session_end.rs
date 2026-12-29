//! The end of a native session: the pages and the application are let go, every process states the coverage it ended
//! with, and one verdict speaks for the whole family, with the warnings that say what it does not cover.

use std::collections::HashSet;
use std::time::Instant;

use chrono_core::{Coverage, Verdict};
use chrono_mech::{RunningCopy, StartedOutside, UncoveredChild};
use chrono_proto::{Event, FollowedProcess, PROTOCOL_VERSION, ReachedEngine, UNCOVERED_CHILDREN_WIRE_MAX};
use chronomock::filetime_utc_to_wall;

use crate::cdp_attach::END_WAIT;
use crate::cdp_audit::{coverage_events, covered_channels, embedded_verdict};
use crate::cdp_clock::shim_origin_from_state;
use crate::embedded::{is_renderer_role, is_web_engine_subprocess, role_from_command_line};
use crate::embedded_bridge::{EmbeddedBridge, LeftBehind, KEY_WEB_ENGINE_UNCOVERED, Outcome, reconcile_engine_warnings};
use crate::events::{
    emit, emit_coverage, KEY_HOST_SLEPT, named_process, reported_sleep_ms, sleep_to_announce, SLEPT_REPORTED_MS,
    with_residue,
};
use crate::ledger::SessionLedger;
use crate::policy_session::{KEY_LEFT, PolicySession};
use crate::services::SessionServices;

/// How many times this whole family read a clock the session actually substituted.
///
/// `None` when the question cannot be asked at all: no process reported coverage, or not one
/// channel was substituted. Those are separate facts carrying their own verdicts - a session whose
/// hooks never installed is `uncovered`, not a session the application ignored - and folding them
/// in here would answer a question nobody asked.
///
/// Only `covered` counts. The observed buckets (object waits, the multimedia timer, a direct spawn,
/// a network connect) are hooked and deliberately left REAL, so a target that touched only those
/// read no substituted clock at all - counting them would let a plain `Sleep` silence the one line
/// saying the fake date was never looked at.
///
/// Summed across the family rather than per process, because a parent that reads nothing while its
/// child reads the fake date is a session that WORKED. Per-process counts are already on each
/// `coverage` event for whoever wants them.
///
/// 🔴 The pages inside the application count too, and leaving them out was a real bug. A hybrid
/// session substitutes the clock twice over - natively in the host, and in the host's embedded web
/// engine through its debugging port - and those two halves are tallied in different places
/// (`read_all_coverage` against `pages.counts`). An application whose time logic lives in its web UI
/// can have a host that never reads a substituted export while its pages read `Date.now` all
/// session: native-only, that is `Some(0)`, and the report would have carried
/// `embedded.web_engine_reached` and "no process ever read a clock the session substitutes" side by
/// side. `page_reads` arrives already filtered to counts above zero (CDP coverage means CALLED, not
/// merely hooked), so an empty slice really does mean the pages read nothing.
///
/// The native counters are read with a volatile 64-bit load, which on x86 is two 32-bit loads and
/// can tear while the target runs. That cannot produce a false zero here: a torn read of a non-zero
/// count still carries its low word, and the low word of anything from one upward is not zero.
pub(crate) fn substituted_reads(
    coverage: &[(u32, Coverage)],
    page_reads: &[(u32, String, u64)],
) -> Option<u64> {
    let mut any_channel = !page_reads.is_empty();
    let mut total: u64 = page_reads.iter().fold(0u64, |sum, (_, _, calls)| sum.saturating_add(*calls));
    for (_, cov) in coverage {
        for channel in &cov.covered {
            any_channel = true;
            total = total.saturating_add(channel.calls);
        }
    }
    any_channel.then_some(total)
}

/// The warnings a finished native session carries beside its verdict, each said only when it
/// happened.
///
/// A full PID registry means processes of this family ran with nowhere to report coverage into, so
/// the process count and the channel lists are both short. No per-process event can carry that,
/// because those processes have no pid here (R2-S9), so it rides the session verdict instead - the
/// one event that speaks for the whole family.
///
/// The clock reaching the end of the representable range and standing there means the session did
/// less than it promised: the wall stopped while fake time kept being counted, and a still picture
/// is not an explanation (R2-X2, rule 6).
pub(crate) fn native_session_warnings(
    uncovered_processes: u32,
    clamped: bool,
    duration_clamped: bool,
    substituted_reads: Option<u64>,
) -> Vec<String> {
    let mut warnings = Vec::new();
    // First, because it is the one line that changes what the verdict above it MEANS to a reader.
    //
    // Measured on the shared-page probe: it reads the clock straight out of KUSER_SHARED_DATA and
    // never touches a substituted export, so all 41 channels install, nothing lands in `uncovered`,
    // and the session reports `works` over an application that saw the REAL date from start to
    // finish. The verdict is not wrong about the MECHANISM - the hooks are in and they substitute -
    // but "time substitution took effect" is read as "my application ran on the fake clock", and
    // there it did not. This says so without moving the verdict or the exit code, because what the
    // mechanism achieved and what the application consumed are two different answers and the tester
    // needs both (untouchable rule 4).
    if substituted_reads == Some(0) {
        warnings.push("coverage.session_clock_never_read".to_string());
    }
    if uncovered_processes > 0 {
        warnings.push("coverage.pid_registry_full".to_string());
    }
    if clamped {
        warnings.push("time.fake_clock_clamped".to_string());
    }
    // The monotonic axes standing is a SEPARATE fact from the wall clock standing, and the two do not
    // arrive together: the wall stops at the end of the FILETIME range, the duration axes when their
    // elapsed term fills an i64. A session can meet either without the other, and a reader who is
    // told about one and not the other is told the session did more than it did (rule 6).
    if duration_clamped {
        warnings.push("time.duration_axis_clamped".to_string());
    }
    warnings
}

/// A timer was running when the session jumped or changed speed, and the hook could not set it again (ADR-36).
const KEY_TIMER_LEFT_BEHIND: &str = "timer.left_behind";

/// The warnings about what the session's own clock meant for the application, each said only when it
/// happened: the machine slept while the session clock stood still (R5-P1, R5-D34), a timer kept the speed
/// it was set at when the clock moved (ADR-36), and a jump took the clock to before the period of the key
/// name the session zone borrowed (ADR-26).
fn session_clock_warnings(host_slept_ms: i64, timers_left_behind: u64, jumped_before_zone_name: bool) -> Vec<String> {
    let mut warnings = Vec::new();
    if host_slept_ms >= SLEPT_REPORTED_MS {
        warnings.push(KEY_HOST_SLEPT.to_string());
    }
    if timers_left_behind > 0 {
        warnings.push(KEY_TIMER_LEFT_BEHIND.to_string());
    }
    if jumped_before_zone_name {
        warnings.push(KEY_JUMP_BEFORE_ZONE_NAME.to_string());
    }
    warnings
}

/// The application was still running when the session ended: it is back on the real date, and its
/// timers and elapsed-time counters carry on at normal speed from where the session left them.
const KEY_LEFT_RUNNING: &str = "session.left_running";

/// The target closed while processes it had started were still running on the session clock, and
/// the session went on for them (ADR-16). Said because a session that outlives the program the
/// tester named is a surprise unless it is explained, and a helper that never ends keeps it open.
/// It says the session went on for them, never that it lasted until they closed: a Stop or `--ticks`
/// can end it while one still runs, and `session.left_running` then says that beside it.
const KEY_FOLLOWED_FAMILY: &str = "session.followed_family";

/// Windows started a program of the application for it - through the desktop shell, as administrator, as a
/// scheduled task or through WMI - so no hook is in it (`chrono_mech::OutsideStarts`). Says why the list of
/// uncovered processes holds one the application did not start itself.
const KEY_STARTED_OUTSIDE: &str = "session.started_outside";

/// The process list could not be read at the session's last look for such programs, so one may be missing
/// from the report. The verdict stays what the family earned, as for `session.copy_search_failed`.
const KEY_OUTSIDE_SEARCH_FAILED: &str = "session.outside_search_failed";

/// A process that signed in to the session would not let the core wait on it, so the session could
/// not see it close and may have ended while it still ran (R5-D3). It used to count as ended, silently.
const KEY_MEMBER_UNWATCHABLE: &str = "session.member_unwatchable";

/// The family ended on its own without ever showing a window, while a copy of one of its windowed
/// programs ran outside the session: a single-instance application most likely handed its work to that
/// copy after the guard window, and the copy runs on the real clock (ADR-4, 2026-11-11). "Most likely",
/// because no process says what it handed on - the situation is what is read.
const KEY_HANDED_TO_COPY: &str = "session.handed_to_copy";

/// The reason of a family verdict whose application most likely handed its work to a copy outside the
/// session - before every other reason, because it is why the session may have tested nothing.
const KEY_FAMILY_HANDED_TO_COPY: &str = "session.family_handed_to_copy";

/// The family ended on its own without ever showing a window, and the process list could not be read,
/// so whether its work went to a copy outside the session is not known (ADR-4, 2026-11-11). Said apart
/// from `session.handed_to_copy`: nothing was found, and the verdict stays what the family earned.
const KEY_COPY_SEARCH_FAILED: &str = "session.copy_search_failed";

/// The target ended with the exit code of a crash after the guard window. The verdict is about the clock
/// it read until then and stays what the family earned, but under a verdict of works the crash read as a
/// session that went well, and the session may be its cause.
const KEY_SESSION_TARGET_CRASHED: &str = "session.target_crashed";

/// A jump took the clock to before the period of the key name the session zone borrowed (ADR-26), where
/// the runtimes built on ICU can show the offset the real zone of that name had at the date. Said with the
/// verdict, because any jump of the session can be the one.
const KEY_JUMP_BEFORE_ZONE_NAME: &str = "session.jump_before_zone_name";

/// Whether any process of the family the hook reached is still running as the session ends - the
/// application the tester is left with. A recycled pid reads as alive, which errs toward saying so
/// once too often, never toward keeping quiet about a process left behind.
///
/// A Windows service of the session is not one of them: it is stopped before the session is over, and runs
/// afterwards as a new process on the real clock (ADR-40).
fn family_left_running(session: &chrono_mech::Session, family_pids: &HashSet<u32>) -> bool {
    let left = |&pid: &u32| chrono_mech::process_is_alive(pid) && !session.is_service_process(pid);
    (session.is_alive() && !session.is_of_services()) || family_pids.iter().any(left)
}

/// How many processes ran uncovered that nobody reported through the hook's own ring or could name: the
/// ring's own count, plus the processes the process tree under an elevated host turned up that the ring
/// never held, less the ones both named. The list can never be longer than the number it is a list of.
fn uncovered_total(ring_total: u32, tree_found: u32, duplicated: u32, listed: usize) -> u32 {
    ring_total.saturating_add(tree_found).saturating_sub(duplicated).max(listed as u32)
}

/// Put what the registry step has to say about the end of the session among the session warnings. A
/// value that could not be taken away goes FIRST: the panel shows the list through a window shorter than
/// the list, and that is the one line that says something is still set on this machine. The account of a
/// value that was removed goes last, with the other plain facts.
fn place_policy_keys(warnings: &mut Vec<String>, keys: Vec<String>) {
    if keys.iter().any(|k| k == KEY_LEFT) {
        warnings.splice(0..0, keys);
    } else {
        warnings.extend(keys);
    }
}

/// What the end of a native session knows, for the warnings its verdict carries.
struct EndFacts<'a> {
    /// Processes that ran with no slot left to report coverage into.
    uncovered_processes: u32,
    /// Processes the session could not wait on.
    unwatchable_members: u32,
    clock_clamped: bool,
    duration_clamped: bool,
    substituted_reads: Option<u64>,
    host_slept_ms: i64,
    /// Timers a jump or a change of speed did not reach, over the whole family and session.
    timers_left_behind: u64,
    jumped_before_zone_name: bool,
    uncovered_children: &'a [UncoveredChild],
    uncovered_children_total: u32,
    /// Among them is a program Windows started for the application.
    any_started_outside: bool,
    /// Whether there was one could not be looked for at the end.
    outside_unread: bool,
    engines: &'a [ReachedEngine],
    /// What the pages inside the application have to say for themselves.
    page_warnings: Vec<String>,
    target_crashed: bool,
    /// What there is to say of the services of the session.
    service_keys: Vec<String>,
    /// What became of the value the session wrote to the registry.
    policy_keys: Vec<String>,
    hand_off_key: Option<&'static str>,
    followed_family: bool,
    left_running: bool,
}

/// The warnings of a finished native session, each said only when it happened, in the order the report and
/// the window list them.
///
/// The order is part of what they say: the window shows the list through a view shorter than the list. A
/// registry value still set on this machine comes before everything (`place_policy_keys`), then a crash,
/// which the tester has to read before anything about the clock.
fn session_warnings(facts: EndFacts) -> Vec<String> {
    let mut warnings = Vec::new();
    if facts.target_crashed {
        warnings.push(KEY_SESSION_TARGET_CRASHED.to_string());
    }
    warnings.extend(facts.service_keys);
    warnings.extend(native_session_warnings(
        facts.uncovered_processes,
        facts.clock_clamped,
        facts.duration_clamped,
        facts.substituted_reads,
    ));
    warnings.extend(session_clock_warnings(facts.host_slept_ms, facts.timers_left_behind, facts.jumped_before_zone_name));
    let mut children = uncovered_children_warnings(facts.uncovered_children, facts.uncovered_children_total);
    reconcile_engine_warnings(&mut children, every_renderer_reached(facts.uncovered_children, facts.engines));
    warnings.extend(children);
    warnings.extend(facts.page_warnings);
    place_policy_keys(&mut warnings, facts.policy_keys);
    let last = [
        (facts.any_started_outside, KEY_STARTED_OUTSIDE),
        (facts.outside_unread, KEY_OUTSIDE_SEARCH_FAILED),
        (facts.followed_family, KEY_FOLLOWED_FAMILY),
        (facts.unwatchable_members > 0, KEY_MEMBER_UNWATCHABLE),
        (facts.left_running, KEY_LEFT_RUNNING),
    ];
    let last = last.iter().filter_map(|&(happened, key)| happened.then_some(key));
    warnings.extend(facts.hand_off_key.into_iter().chain(last).map(str::to_string));
    warnings
}

/// The children the hook did not follow into, as the wire names them: the first
/// `UNCOVERED_CHILDREN_WIRE_MAX`, with the true total beside them in the event.
fn uncovered_children_on_wire(children: &[UncoveredChild]) -> Vec<chrono_proto::UncoveredChild> {
    children
        .iter()
        .take(UNCOVERED_CHILDREN_WIRE_MAX)
        .map(|c| {
            let named = named_process(c.pid, c.image.as_deref());
            chrono_proto::UncoveredChild {
                pid: named.pid,
                parent_pid: c.parent_pid,
                image: named.image,
                role: c.command_line.as_deref().and_then(role_from_command_line),
            }
        })
        .collect()
}

/// The counts every process ENDED with. The first event for a process is emitted inside the ADR-4
/// guard window, so its call counts are the first 300 ms of the session and never move again -
/// measured, a probe that read the clock 25 times was reported as "2 calls" (R2-X8). The audit
/// promises "which channels, and how many times", so the last word on a pid has to be the true
/// one: a later `coverage` for the same pid supersedes the earlier one (docs/08).
fn emit_final_coverage(session: &chrono_mech::Session, pages: &Outcome, page_rows: &[(u32, String, u64)]) -> Vec<(u32, Coverage)> {
    let coverage = session.read_all_coverage();
    for (pid, cov) in &coverage {
        emit_coverage(*pid, cov, &[]);
    }
    // One `coverage` per page context reached, under `kind: context` - never when there was none,
    // because the bare event a Chromium session emits for an empty audit would claim a context here.
    if !pages.seen.is_empty() {
        for event in coverage_events(&pages.seen, page_rows, Vec::new()) {
            emit(&event);
        }
    }
    coverage
}

/// End the session and state what it did: one last fold so a late child still counts, the coverage
/// every process ENDED with, the family verdict and `ended`. Returns the family's exit code.
pub(crate) fn close_session(
    mut session: chrono_mech::Session,
    mut ledger: SessionLedger,
    mut bridge: EmbeddedBridge,
    mut policy: PolicySession,
    mut services: SessionServices,
    target_exit: Option<i32>,
) -> i32 {
    // Final fold so a child that joined since the last heartbeat still counts in the family, and the last
    // look for a program Windows started for the application.
    ledger.poll(&mut session);
    ledger.look_outside(&session);
    let SessionLedger {
        mut family,
        family_pids,
        mut uncovered_children,
        clock_clamped,
        duration_clamped,
        followed,
        duplicated,
        unhooked_pids: _,
        slept_announced_ms,
        window_seen: _,
        copies_outside,
        copy_search_failed,
        outside,
        outside_unread,
    } = ledger;
    let followed = followed.unwrap_or_default();
    // The application may outlive the session - a `--ticks` cutoff, a Stop in the panel - and the
    // session does not stop it (docs/01 section 8.4). It lets it go instead, and the pages have to be
    // let go while their connections are still open, so this comes before `finish`.
    let left_running = family_left_running(&session, &family_pids);
    // One deadline for everything the pages are still asked at the end - the release and the last
    // counts - because a GUI gives the core two seconds after `end` (ADR-20).
    let end_by = Instant::now() + END_WAIT;
    let origin = shim_origin_from_state(&session.clock().state(), bridge.scale_duration());
    if left_running {
        bridge.release_pages(origin, end_by);
    }
    // What the pages inside the application did, folded into the family like any process: a page
    // shimmed and reading time is covered, one refused or failed is not, and none at all judges
    // nothing (docs/09 section 12.7).
    let hosts: Vec<u32> = std::iter::once(session.pid).chain(family_pids.iter().copied()).collect();
    bridge.look_for_webview2_last(&hosts);
    // One last look at the tree under an elevated host, for what appeared in the final second.
    let known = |children: &[UncoveredChild]| -> Vec<u32> {
        hosts.iter().copied().chain(children.iter().map(|child| child.pid)).collect()
    };
    uncovered_children.extend(bridge.follow_host_tree_last(&known(&uncovered_children)));
    let left_behind = if left_running {
        bridge.left_behind(&known(&uncovered_children), session.gave_engine_switches())
    } else {
        LeftBehind::default()
    };
    let pages = bridge.finish(origin, end_by);
    let pages_missed = pages.failed > 0 || pages.engine_missed();
    // The engine is let go of, so the registry value that let the session reach it goes too - before
    // the verdict, so the verdict can say how that went.
    let policy_keys = policy.finish();
    let page_rows = covered_channels(pages.counts.clone());
    // Pooled pages ran on the session clock (R5-P20), so only the ones the shim did not reach count
    // against the verdict.
    family = family.combine(embedded_verdict(pages.reached, pages.contexts, !page_rows.is_empty(), pages.failed));
    // An application that loaded WebView2 while no engine of it was reached: its pages may have run on
    // the real clock, and nothing the hook saw says otherwise - for an elevated host the engine is
    // started by a system service, so the hook never sees it at all. The family cannot be `works`.
    if pages.engine_missed() {
        family = family.combine(Verdict::Partial);
    }
    let mut uncovered_children_total = uncovered_total(
        session.uncovered_children_total(),
        pages.tree_found,
        duplicated,
        uncovered_children.len(),
    );
    // The programs Windows started for the application ran on the real clock like a child nobody reached,
    // and are listed with them.
    let every_child_named = uncovered_children.len() as u32 == uncovered_children_total;
    let accounted_for = |pid, created, image: Option<&str>| {
        session.signed_in(pid, created) || listed_already(&uncovered_children, &copies_outside, pid, image)
    };
    let started_outside = outside.map_or_else(StartedOutside::default, |watch| watch.finish(every_child_named, accounted_for));
    let any_started_outside = started_outside.total > 0;
    uncovered_children_total = uncovered_children_total.saturating_add(started_outside.total);
    uncovered_children.extend(started_outside.named);
    // A process nobody reached ran on the real clock: that is "something uncovered" for the family,
    // so the family cannot be `works` (untouchable rule 4 at the session level - the verdict model
    // already says so, this is the fact it was never fed). Folded as a verdict rather than a flag so
    // the same `combine` rule that rolls up channels rolls up processes.
    let any_uncovered_children = uncovered_children_total > 0 || !uncovered_children.is_empty();
    if any_uncovered_children {
        family = family.combine(Verdict::Fails);
    }
    // The copy a single-instance application most likely handed its work to runs on the real clock, so
    // it counts like a process nobody reached (ADR-4, 2026-11-11).
    // A service that was started again and could not be joined ran on the real clock.
    if services.went_off_clock() {
        family = family.combine(Verdict::Fails);
    }
    let (copies, hand_off_key) = hand_off_findings(copies_outside, copy_search_failed);
    let handed_to_copy = !copies.is_empty();
    if handed_to_copy {
        family = family.combine(Verdict::Fails);
    }
    // Capture the session clocks before ending so `ended` can state the duration and the fake wall
    // clock reached - reliably, even for a session too short to have emitted a heartbeat.
    let final_state = session.clock().state();
    // A wake-up after the last heartbeat is announced here, before the verdict that sums it up.
    if let Some(slept) = sleep_to_announce(slept_announced_ms, final_state.host_slept_ms) {
        emit(&Event::HostSlept {
            v: PROTOCOL_VERSION,
            slept_ms: slept as u64,
            total_slept_ms: final_state.host_slept_ms as u64,
        });
    }
    // Read BEFORE `end` unmaps the control block. A full PID registry means some processes of this
    // family ran with nowhere to report coverage into, so both the count below and the channel lists
    // are short - and no per-process event can carry that, because those processes have no pid here
    // (R2-S9). It rides the session verdict, which is the one event that speaks for the whole family.
    let uncovered_processes = session.uncovered_process_count();
    let unwatchable_members = session.unwatchable_member_count();
    let jumped_before_zone_name = session.clock().jumped_before_zone_name();
    // Before the rate goes back to 1 below: a timer that cannot follow that is not the session's to report.
    let timers_left_behind = session.timers_left_behind_total();

    let final_coverage = emit_final_coverage(&session, &pages, &page_rows);
    let covered_since_joined = !pages_missed && !services.went_off_clock() && all_covered_since_joined(&final_coverage);
    // Rate 1 before the core leaves, after everything `ended` reports has been read. Each process of
    // the family freezes its duration axes when its hook sees the core gone (`release_duration_axes`),
    // and at rate 1 every one of them freezes on the same line whenever its watcher happens to wake -
    // at the session rate they would disagree by the rate times the gap between two wake-ups.
    if left_running {
        session.clock().set_multiplier(1);
    }
    let service_keys = services.warnings();
    let warning_keys = session_warnings(EndFacts {
        uncovered_processes,
        unwatchable_members,
        // The sticky flag OR the final sample, so a session too short to have emitted a heartbeat still
        // reports a clamped clock.
        clock_clamped: clock_clamped || final_state.clock_at_range_end(),
        duration_clamped: duration_clamped || final_state.duration_at_range_end(),
        substituted_reads: substituted_reads(&final_coverage, &page_rows),
        host_slept_ms: final_state.host_slept_ms,
        timers_left_behind,
        jumped_before_zone_name,
        uncovered_children: &uncovered_children,
        uncovered_children_total,
        any_started_outside,
        outside_unread,
        engines: &pages.engines,
        page_warnings: pages.session_warnings(left_behind),
        target_crashed: target_exit.is_some_and(crate::exit_status::ended_by_crash),
        service_keys,
        policy_keys,
        hand_off_key,
        followed_family: !followed.is_empty(),
        left_running,
    });
    emit(&Event::SessionVerdict {
        v: PROTOCOL_VERSION,
        verdict: family.wire().into(),
        reason_key: session_reason_key(family, any_uncovered_children, handed_to_copy, covered_since_joined).into(),
        process_count: 1 + family_pids.len() as u32,
        warning_keys,
        uncovered_children: uncovered_children_on_wire(&uncovered_children),
        uncovered_children_total,
        context_count: u32::try_from(pages.contexts).unwrap_or(u32::MAX),
        engines: pages.engines,
        followed: followed.iter().map(|m| named_process(m.pid, m.image.as_deref())).collect(),
        copies_outside: copies,
        host_slept_ms: reported_sleep_ms(final_state.host_slept_ms),
        // A native session drives no browser of its own - the engines it reached say what they are.
        browser: None,
    });
    // After the verdict, because it can take minutes, and before the clock is let go of: a service is
    // stopped on the clock it has been reading.
    let not_back = services.give_back(Some(session.clock()));
    session.end();
    let ended = Event::Ended {
        v: PROTOCOL_VERSION,
        clean: true,
        residue_keys: vec![],
        target_exit_code: target_exit,
        elapsed_real_ms: final_state.elapsed_real_ms,
        elapsed_fake_ms: final_state.elapsed_fake_ms,
        fake_end_wall: Some(filetime_utc_to_wall(final_state.fake_ft, final_state.tz_bias)),
    };
    emit(&with_residue(ended, not_back));
    family.exit_code()
}

/// Whether the report lists the process `pid` that runs `image` already, among the children the hook never
/// entered or the copies outside the session. Those carry no creation time, so a process that came to have
/// the pid of one gone since is told apart by its file, where both files are known.
fn listed_already(children: &[UncoveredChild], copies: &[RunningCopy], pid: u32, image: Option<&str>) -> bool {
    let same = |other_pid: u32, other: Option<&str>| {
        other_pid == pid && image.zip(other).is_none_or(|(image, other)| image.eq_ignore_ascii_case(other))
    };
    children.iter().any(|child| same(child.pid, child.image.as_deref())) || copies.iter().any(|copy| same(copy.pid, Some(&copy.image)))
}

/// What the family's end says about a hand-off to a copy outside the session (ADR-4, 2026-11-11): the
/// copies the verdict names, as the wire carries them, with the image name through the sieve every text
/// from the target's world goes through, and the warning that goes with them. A search that could not
/// read the process list names nothing and has a warning of its own. The copies are already the ones
/// outside the session: the mechanism left out every process it could tell was the session's own,
/// a child the hook never entered included.
fn hand_off_findings(copies: Vec<RunningCopy>, search_failed: bool) -> (Vec<FollowedProcess>, Option<&'static str>) {
    let named: Vec<FollowedProcess> = copies
        .into_iter()
        .map(|copy| named_process(copy.pid, Some(&copy.image)))
        .collect();
    let key = if named.is_empty() { search_failed.then_some(KEY_COPY_SEARCH_FAILED) } else { Some(KEY_HANDED_TO_COPY) };
    (named, key)
}

/// Stable reason key for the family (session) verdict, scoped to the whole family.
///
/// With uncovered children the family is `partial` or `fails` by construction (`close_session`
/// folds a `Fails` in), and the reason has to say WHY in words a tester can act on: not "some
/// channels were queried but not covered" - which is about what a hooked process read - but that a
/// process of this application ran with no hook in it at all.
///
/// A hand-off to a copy outside the session comes first (ADR-4, 2026-11-11): it is why the session may
/// have tested nothing at all, which no other reason says.
///
/// `covered_since_joined` says that nothing kept the family from `works` but a program that was running
/// before the session ([`all_covered_since_joined`]).
pub(crate) fn session_reason_key(
    v: Verdict,
    uncovered_children: bool,
    handed_to_copy: bool,
    covered_since_joined: bool,
) -> &'static str {
    if handed_to_copy {
        return KEY_FAMILY_HANDED_TO_COPY;
    }
    match (v, uncovered_children) {
        (Verdict::Works | Verdict::Partial, true) => "session.family_partial_children",
        (Verdict::Fails | Verdict::Undetermined, true) => "session.family_uncovered_children",
        (Verdict::Works, false) => "session.family_covered",
        (Verdict::Partial, false) if covered_since_joined => crate::attached::KEY_COVERED_SINCE_JOINED,
        (Verdict::Partial, false) => "session.family_partial",
        (Verdict::Fails, false) => "session.family_uncovered",
        (Verdict::Undetermined, false) => "session.family_undetermined",
    }
}

/// Whether every process of the family read the session's clock for all it asked since it was on it, and one
/// of them was running before that (ADR-40).
fn all_covered_since_joined(coverage: &[(u32, Coverage)]) -> bool {
    coverage.iter().any(|(_, cov)| cov.covered_since_joined()) && coverage.iter().all(|(_, cov)| cov.uncovered.is_empty())
}

/// The session-level warnings that uncovered children raise, each said only when it happened and
/// each claiming exactly what the evidence supports:
/// - that some were spawned at all (`total` rather than the list's length, because a parent's ring
///   can overflow and the count is the number the audit owes),
/// - that one of them is a Chromium RENDERER, by the role on its command line - the process the
///   application's pages run in, so every page read the real clock (the strong claim),
/// - or, failing that, that an embedded web engine's processes are among them by image name - an
///   engine is in this application and part of it ran real, but what its pages read is not
///   established, because the same image name belongs to the GPU and utility processes and a
///   renderer that exited before it could be asked leaves no role behind (the weak claim).
///
/// The strong claim subsumes the weak one. Both are floors: a child gone before the poll has no name
/// and no role.
pub(crate) fn uncovered_children_warnings(children: &[UncoveredChild], total: u32) -> Vec<String> {
    let mut warnings = Vec::new();
    if total > 0 || !children.is_empty() {
        warnings.push("inheritance.children_uncovered".to_string());
    }
    let renderer = children.iter().any(is_renderer_child);
    let engine = children.iter().any(|c| c.image.as_deref().is_some_and(is_web_engine_subprocess));
    if renderer {
        warnings.push(KEY_WEB_ENGINE_UNCOVERED.to_string());
    } else if engine {
        warnings.push("embedded.web_engine_processes_uncovered".to_string());
    }
    warnings
}

/// A child whose command line names the role web pages run in.
fn is_renderer_child(child: &UncoveredChild) -> bool {
    child.command_line.as_deref().and_then(role_from_command_line).is_some_and(|r| is_renderer_role(&r))
}

/// Whether every renderer among the uncovered children had pages put on the session clock: its parent is
/// an engine the session reached and shimmed at least one page or worker through (R5, P15). A renderer is
/// spawned by the browser process that holds the debugging port, so its parent is that engine's pid - the
/// relation the window's process table reads too. The session's total used to decide this for every
/// renderer at once, so with two engines reached and pages in one, the renderer of the other lost the
/// warning that its pages read the real clock. A renderer whose parent is no engine keeps the warning.
pub(crate) fn every_renderer_reached(children: &[UncoveredChild], engines: &[ReachedEngine]) -> bool {
    children
        .iter()
        .filter(|c| is_renderer_child(c))
        .all(|c| engines.iter().any(|e| e.pid == c.parent_pid && e.context_count > 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R5-P1, ADR-36 and ADR-26: each warning only when it happened.
    #[test]
    fn the_session_clock_warnings_say_only_what_happened() {
        assert!(session_clock_warnings(0, 0, false).is_empty());
        assert!(session_clock_warnings(999, 0, false).is_empty());
        assert_eq!(session_clock_warnings(5_000, 0, false), vec![KEY_HOST_SLEPT]);
        assert_eq!(session_clock_warnings(0, 1, false), vec![KEY_TIMER_LEFT_BEHIND]);
        assert_eq!(session_clock_warnings(0, 0, true), vec![KEY_JUMP_BEFORE_ZONE_NAME]);
        assert_eq!(
            session_clock_warnings(5_000, 3, true),
            vec![KEY_HOST_SLEPT, KEY_TIMER_LEFT_BEHIND, KEY_JUMP_BEFORE_ZONE_NAME]
        );
    }

    /// A value left in the registry is said first, because the panel shows the warnings through a window
    /// shorter than the list and it is the one line that says something is still set. A value that was
    /// removed is a plain fact and goes last, and nothing to say changes nothing.
    #[test]
    fn a_registry_value_left_behind_is_the_first_warning_and_a_removed_one_the_last() {
        use crate::policy_session::KEY_REMOVED;
        let base = || vec!["a".to_string(), "b".to_string()];

        let mut warnings = base();
        place_policy_keys(&mut warnings, vec![KEY_LEFT.to_string()]);
        assert_eq!(warnings, [KEY_LEFT, "a", "b"]);

        let mut warnings = base();
        place_policy_keys(&mut warnings, vec![KEY_REMOVED.to_string()]);
        assert_eq!(warnings, ["a", "b", KEY_REMOVED]);

        let mut warnings = base();
        place_policy_keys(&mut warnings, Vec::new());
        assert_eq!(warnings, ["a", "b"]);
    }

    /// The total is the ring's count plus what the tree found, less what both named, and never less than
    /// the list it counts.
    #[test]
    fn the_uncovered_total_adds_the_tree_to_the_ring_and_gives_back_what_both_named() {
        assert_eq!(uncovered_total(3, 0, 0, 3), 3, "no tree: the ring's own count");
        assert_eq!(uncovered_total(0, 6, 0, 6), 6, "an elevated host: the tree alone");
        assert_eq!(uncovered_total(3, 6, 1, 8), 8, "one process named by both is counted once");
        assert_eq!(uncovered_total(0, 0, 0, 5), 5, "never fewer than the list");
        assert_eq!(uncovered_total(1, 0, 4, 0), 0, "a count cannot go below zero");
    }

    /// Each caveat is said only when it happened, and all of them together keep the order the report
    /// prints them in. A session that ran cleanly says nothing extra, which is what makes the ones
    /// that do appear worth reading.
    #[test]
    fn the_native_session_warnings_say_only_what_happened() {
        assert!(native_session_warnings(0, false, false, None).is_empty());
        assert_eq!(native_session_warnings(2, false, false, None), vec!["coverage.pid_registry_full"]);
        assert_eq!(native_session_warnings(0, true, false, None), vec!["time.fake_clock_clamped"]);
        assert_eq!(
            native_session_warnings(1, true, false, None),
            vec!["coverage.pid_registry_full", "time.fake_clock_clamped"]
        );
    }

    /// One process as a fixture spells it: its pid, its substituted channels, its observed ones,
    /// each channel with the call count the session ended on.
    type ProcessFixture<'a> = (u32, &'a [(&'a str, u64)], &'a [(&'a str, u64)]);

    /// A family's coverage, spelled the way `read_all_coverage` hands it over: one entry per pid.
    fn family(processes: &[ProcessFixture]) -> Vec<(u32, Coverage)> {
        processes
            .iter()
            .map(|(pid, covered, observed)| {
                let channels = |cs: &[(&str, u64)]| {
                    cs.iter()
                        .map(|(channel, calls)| chrono_core::ChannelCoverage {
                            channel: (*channel).to_string(),
                            calls: *calls,
                            capped: false,
                        })
                        .collect()
                };
                (
                    *pid,
                    Coverage {
                        covered: channels(covered),
                        observed: channels(observed),
                        ..Coverage::default()
                    },
                )
            })
            .collect()
    }

    /// Zero reads is a FACT, and no reads to speak of is an ABSENCE of one. The warning rides the
    /// first and has to stay silent on the second, because a session whose hooks never installed is
    /// already `uncovered` and saying "the application never read the clock" over it would name the
    /// wrong cause.
    #[test]
    fn a_family_that_never_read_is_told_apart_from_one_we_know_nothing_about() {
        assert_eq!(substituted_reads(&[], &[]), None, "no process reported at all");
        assert_eq!(
            substituted_reads(&family(&[(10, &[], &[])]), &[]),
            None,
            "a process with not one substituted channel is a failed install, not a quiet target"
        );
        assert_eq!(
            substituted_reads(&family(&[(10, &[("GetSystemTime", 0), ("NtQuerySystemTime", 0)], &[])]), &[]),
            Some(0),
            "channels substituted and never called is the fact this exists for"
        );
    }

    /// Summed across the family, because the question is about the SESSION. A parent that reads
    /// nothing while its child reads the fake date is a session that worked, and warning there would
    /// tell the tester to distrust a result that is sound.
    #[test]
    fn one_child_reading_the_fake_clock_speaks_for_the_whole_family() {
        let quiet_parent_busy_child = family(&[
            (10, &[("GetSystemTime", 0)], &[]),
            (11, &[("GetSystemTime", 4)], &[]),
        ]);
        assert_eq!(substituted_reads(&quiet_parent_busy_child, &[]), Some(4));
        assert!(
            native_session_warnings(0, false, false, substituted_reads(&quiet_parent_busy_child, &[]))
                .is_empty(),
            "the family read the session clock, so there is nothing to caution about"
        );
    }

    /// The observed buckets are hooked and deliberately left REAL (ADR-7), so calls into them are not
    /// reads of a substituted clock. Counting them would let a plain `Sleep` or a `WaitForSingleObject`
    /// silence the one line saying the fake date was never looked at - the target would have blocked
    /// on the real clock and the report would call that engagement.
    #[test]
    fn a_wait_left_real_is_not_a_read_of_the_session_clock() {
        let only_waits = family(&[(
            10,
            &[("GetSystemTimeAsFileTime", 0)],
            &[("WaitForSingleObject", 37), ("Sleep", 12)],
        )]);
        assert_eq!(substituted_reads(&only_waits, &[]), Some(0));
        assert_eq!(
            native_session_warnings(0, false, false, substituted_reads(&only_waits, &[])),
            vec!["coverage.session_clock_never_read"],
            "thirty-seven object waits are not one look at the fake date"
        );
    }

    /// 🔴 The pages inside the application are half the session, and counting only the native half
    /// was a real bug (caught in review on PR #40, before it shipped).
    ///
    /// A hybrid session substitutes the clock twice over - natively in the host, and in the host's
    /// embedded web engine through its debugging port - and the two halves are tallied in different
    /// places. An application whose time logic lives in its web UI can have a host that never touches
    /// a substituted export while its pages read `Date.now` all session. Native-only, that is
    /// `Some(0)`, and the verdict would have carried `embedded.web_engine_reached` and "no process
    /// ever read a clock the session substitutes" on the same screen.
    #[test]
    fn pages_reading_the_fake_clock_count_as_much_as_the_host_does() {
        let silent_host = family(&[(10, &[("GetSystemTimeAsFileTime", 0)], &[])]);
        let pages_read = [(0u32, "page Date.now".to_string(), 9u64)];
        assert_eq!(
            substituted_reads(&silent_host, &pages_read),
            Some(9),
            "the host read nothing and the pages read nine - the session substituted for both"
        );
        assert!(
            native_session_warnings(0, false, false, substituted_reads(&silent_host, &pages_read))
                .is_empty(),
            "warning here would contradict embedded.web_engine_reached on the same verdict"
        );
        // The paired direction, so the line above cannot pass by never firing: the same host with
        // pages that were reached and stayed silent is still a session nobody read the clock in.
        assert_eq!(
            native_session_warnings(0, false, false, substituted_reads(&silent_host, &[])),
            vec!["coverage.session_clock_never_read"]
        );
    }

    /// Pages alone can carry the answer. A session whose native side established no substituted
    /// channel at all is `None` on its own - but if the engine inside it read the fake date, the
    /// question WAS answerable and the answer is not zero.
    #[test]
    fn pages_alone_make_the_question_answerable() {
        assert_eq!(substituted_reads(&[], &[(0, "page Date.now".to_string(), 3)]), Some(3));
        assert_eq!(
            substituted_reads(&[], &[]),
            None,
            "no native channel and no page read is still nothing to go on"
        );
    }

    /// The reversal probe for the warning itself, in both directions and against the ABSENCE case -
    /// a guard that only ever fires, or only ever stays quiet, proves nothing.
    #[test]
    fn the_never_read_caution_fires_on_zero_and_on_nothing_else() {
        assert_eq!(
            native_session_warnings(0, false, false, Some(0)),
            vec!["coverage.session_clock_never_read"]
        );
        assert!(native_session_warnings(0, false, false, Some(1)).is_empty(), "one read is engagement");
        assert!(
            native_session_warnings(0, false, false, None).is_empty(),
            "not knowing is not the same as knowing it was zero"
        );
        assert_eq!(
            native_session_warnings(1, true, false, Some(0)),
            vec![
                "coverage.session_clock_never_read",
                "coverage.pid_registry_full",
                "time.fake_clock_clamped"
            ],
            "it leads, because it changes what the verdict above it means to a reader"
        );
    }

    /// The monotonic axes standing is its OWN caveat, separate from the wall clock standing.
    ///
    /// The two do not arrive together and neither implies the other: the wall stops at the end of the
    /// FILETIME range, the duration axes when their elapsed term fills an i64. Reporting one for the
    /// other would tell the reader the session did something it did not (rule 6).
    #[test]
    fn a_standing_duration_axis_is_its_own_caveat() {
        assert_eq!(
            native_session_warnings(0, false, true, None),
            vec!["time.duration_axis_clamped"],
            "the duration axes can stand while the wall clock is nowhere near its end"
        );
        assert_eq!(
            native_session_warnings(0, true, true, None),
            vec!["time.fake_clock_clamped", "time.duration_axis_clamped"],
            "and both can be true at once"
        );
    }

    fn child(pid: u32, image: Option<&str>, command_line: Option<&str>) -> UncoveredChild {
        UncoveredChild {
            pid,
            parent_pid: 1,
            image: image.map(str::to_string),
            command_line: command_line.map(str::to_string),
        }
    }

    /// The facts of a session in which nothing happened that is worth a warning.
    fn nothing_happened() -> EndFacts<'static> {
        EndFacts {
            uncovered_processes: 0,
            unwatchable_members: 0,
            clock_clamped: false,
            duration_clamped: false,
            substituted_reads: Some(1),
            host_slept_ms: 0,
            timers_left_behind: 0,
            jumped_before_zone_name: false,
            uncovered_children: &[],
            uncovered_children_total: 0,
            any_started_outside: false,
            outside_unread: false,
            engines: &[],
            page_warnings: Vec::new(),
            target_crashed: false,
            service_keys: Vec::new(),
            policy_keys: Vec::new(),
            hand_off_key: None,
            followed_family: false,
            left_running: false,
        }
    }

    /// The whole list at once, because its order is what the window's short view of it depends on: the value
    /// still in the registry, then the crash, then what the session did not do, then the plain facts.
    #[test]
    fn the_warnings_of_a_session_come_in_one_order_and_only_when_they_happened() {
        use crate::policy_session::KEY_REMOVED;
        assert!(session_warnings(nothing_happened()).is_empty());

        let children = [child(4300, Some("helper.exe"), None)];
        let everything = |policy_key: &str| EndFacts {
            uncovered_processes: 1,
            unwatchable_members: 1,
            clock_clamped: true,
            duration_clamped: true,
            substituted_reads: Some(0),
            host_slept_ms: 5_000,
            timers_left_behind: 2,
            jumped_before_zone_name: true,
            uncovered_children: &children,
            uncovered_children_total: 1,
            any_started_outside: true,
            outside_unread: true,
            engines: &[],
            page_warnings: vec!["page.said".to_string()],
            target_crashed: true,
            service_keys: vec!["service.said".to_string()],
            policy_keys: vec![policy_key.to_string()],
            hand_off_key: Some(KEY_HANDED_TO_COPY),
            followed_family: true,
            left_running: true,
        };
        let said = [
            KEY_SESSION_TARGET_CRASHED,
            "service.said",
            "coverage.session_clock_never_read",
            "coverage.pid_registry_full",
            "time.fake_clock_clamped",
            "time.duration_axis_clamped",
            KEY_HOST_SLEPT,
            KEY_TIMER_LEFT_BEHIND,
            KEY_JUMP_BEFORE_ZONE_NAME,
            "inheritance.children_uncovered",
            "page.said",
        ];
        let closing =
            [KEY_HANDED_TO_COPY, KEY_STARTED_OUTSIDE, KEY_OUTSIDE_SEARCH_FAILED, KEY_FOLLOWED_FAMILY, KEY_MEMBER_UNWATCHABLE, KEY_LEFT_RUNNING];
        assert_eq!(session_warnings(everything(KEY_LEFT)), [&[KEY_LEFT], &said[..], &closing[..]].concat());
        assert_eq!(session_warnings(everything(KEY_REMOVED)), [&said[..], &[KEY_REMOVED], &closing[..]].concat());
    }

    /// The strong claim - every page read the real clock - needs a renderer, and the renderer is
    /// known by its role, not by the image name the GPU and utility processes share with it. An
    /// engine image without a renderer among the named children gets the weak claim, and a plain
    /// helper gets neither. The count alone (a ring that overflowed with nothing named) still says
    /// that children were uncovered.
    #[test]
    fn a_web_engine_warning_claims_only_what_the_role_proves() {
        assert!(uncovered_children_warnings(&[], 0).is_empty());
        assert_eq!(uncovered_children_warnings(&[], 3), vec!["inheritance.children_uncovered"]);
        let helper = child(10, Some("helper.exe"), Some("helper.exe --quiet"));
        assert_eq!(uncovered_children_warnings(&[helper], 1), vec!["inheritance.children_uncovered"]);

        let gpu = child(11, Some("msedgewebview2.exe"), Some("x.exe --type=gpu-process"));
        assert_eq!(
            uncovered_children_warnings(std::slice::from_ref(&gpu), 1),
            vec!["inheritance.children_uncovered", "embedded.web_engine_processes_uncovered"],
            "an engine image without a renderer is the weak claim"
        );
        let nameless = child(12, Some("QtWebEngineProcess.exe"), None);
        assert_eq!(
            uncovered_children_warnings(&[nameless], 1),
            vec!["inheritance.children_uncovered", "embedded.web_engine_processes_uncovered"],
            "a command line that could not be read leaves the weak claim"
        );

        let renderer = child(13, Some("msedgewebview2.exe"), Some("x.exe --type=renderer --lang=en"));
        assert_eq!(
            uncovered_children_warnings(&[gpu, renderer], 2),
            vec!["inheritance.children_uncovered", "embedded.web_engine_uncovered"],
            "a renderer makes the strong claim, and it subsumes the weak one"
        );
        // The role decides, not the image: a CEF subprocess is the application's own executable.
        let cef = child(14, Some("someapp.exe"), Some("someapp.exe --type=renderer"));
        assert_eq!(
            uncovered_children_warnings(&[cef], 1),
            vec!["inheritance.children_uncovered", "embedded.web_engine_uncovered"]
        );
    }

    /// The renderer warning gives way only for a renderer whose OWN engine had pages put on the session
    /// clock (R5, P15). With two engines reached and pages in one, the session's total used to soften the
    /// warning for both, and the renderer of the engine with none read the real clock all the same.
    #[test]
    fn a_renderer_counts_as_reached_only_through_an_engine_that_had_pages() {
        let renderer_of = |pid, parent_pid| UncoveredChild {
            pid,
            parent_pid,
            image: Some("engine.exe".into()),
            command_line: Some("engine.exe --type=renderer".into()),
        };
        let engine = |pid, context_count| ReachedEngine { pid, port: 9000, browser: "Engine/1.0".into(), context_count };
        let both = [engine(100, 3), engine(200, 0)];

        assert!(every_renderer_reached(&[renderer_of(1, 100)], &both), "its engine had pages");
        assert!(!every_renderer_reached(&[renderer_of(2, 200)], &both), "its engine had none, the other's do not count");
        assert!(!every_renderer_reached(&[renderer_of(1, 100), renderer_of(2, 200)], &both), "one without is enough");
        assert!(!every_renderer_reached(&[renderer_of(3, 300)], &both), "a renderer under no engine reached");
        // A helper of the engine without pages hosts no page, so it does not hold the warning.
        let gpu = UncoveredChild {
            pid: 4,
            parent_pid: 200,
            image: Some("engine.exe".into()),
            command_line: Some("engine.exe --type=gpu-process".into()),
        };
        assert!(every_renderer_reached(&[renderer_of(1, 100), gpu], &both));

        // Through the reconcile, as the session runs it: the strong warning stays while one renderer's
        // engine had no page, and gives way when every renderer's engine had some.
        let children = [renderer_of(1, 100), renderer_of(2, 200)];
        let mut kept = uncovered_children_warnings(&children, 2);
        reconcile_engine_warnings(&mut kept, every_renderer_reached(&children, &both));
        assert_eq!(kept, vec!["inheritance.children_uncovered", "embedded.web_engine_uncovered"]);
        let mut softened = uncovered_children_warnings(&children[..1], 1);
        reconcile_engine_warnings(&mut softened, every_renderer_reached(&children[..1], &both));
        assert_eq!(softened, vec!["inheritance.children_uncovered", "embedded.web_engine_reached"]);
    }

    /// The reason key names processes when children were uncovered, in the verdict the fold makes
    /// unreachable otherwise: a family with such a child is partial or fails, never works.
    #[test]
    fn the_family_reason_names_the_uncovered_children() {
        assert_eq!(session_reason_key(Verdict::Works, false, false, false), "session.family_covered");
        assert_eq!(session_reason_key(Verdict::Partial, true, false, true), "session.family_partial_children");
        assert_eq!(session_reason_key(Verdict::Fails, true, false, false), "session.family_uncovered_children");
        assert_eq!(session_reason_key(Verdict::Partial, false, false, false), "session.family_partial");
        assert_eq!(session_reason_key(Verdict::Partial, false, false, true), crate::attached::KEY_COVERED_SINCE_JOINED);
        assert_eq!(Verdict::Works.combine(Verdict::Fails), Verdict::Partial);
        assert_eq!(Verdict::Undetermined.combine(Verdict::Fails), Verdict::Fails);
    }

    /// A program found outside is the listed one by its pid and its file, and by the pid alone where a file is
    /// not known: a child the hook could not enter may have gone before it was named.
    #[test]
    fn a_program_found_outside_is_matched_with_the_listed_ones_by_pid_and_file() {
        let child = |image: Option<&str>| UncoveredChild { pid: 7, parent_pid: 1, image: image.map(str::to_string), command_line: None };
        let copy = [RunningCopy { pid: 9, image: "App.exe".into() }];
        assert!(listed_already(&[child(Some("Helper.EXE"))], &[], 7, Some("helper.exe")));
        assert!(!listed_already(&[child(Some("old.exe"))], &[], 7, Some("helper.exe")), "another program had the pid before");
        assert!(listed_already(&[child(None)], &[], 7, Some("helper.exe")) && listed_already(&[child(Some("old.exe"))], &[], 7, None));
        assert!(!listed_already(&[child(None)], &copy, 8, None), "another pid");
        assert!(listed_already(&[], &copy, 9, Some("app.exe")));
    }

    /// ADR-4, 2026-11-11. A hand-off to a copy outside the session is the reason whatever else the family
    /// did, because it is why the session may have tested nothing - uncovered children included.
    #[test]
    fn a_hand_off_to_a_copy_is_the_reason_before_every_other() {
        for verdict in [Verdict::Partial, Verdict::Fails] {
            for children in [false, true] {
                assert_eq!(session_reason_key(verdict, children, true, true), "session.family_handed_to_copy");
            }
        }
    }

    /// Copies found are named with the image through the sieve, under the warning that says what to do.
    /// A search that could not read the process list names nothing and says so under a key of its own, and
    /// a search that found nothing says nothing.
    #[test]
    fn the_hand_off_findings_name_the_copies_or_say_the_search_failed() {
        let copies = vec![
            RunningCopy { pid: 4600, image: "app.exe".into() },
            RunningCopy { pid: 4700, image: "app\u{1b}[2J.exe".into() },
        ];
        let (named, key) = hand_off_findings(copies, false);
        assert_eq!(named.iter().map(|c| c.pid).collect::<Vec<_>>(), vec![4600, 4700]);
        assert!(named.iter().all(|c| c.image.as_deref().is_some_and(|i| !i.contains('\u{1b}'))), "{named:?}");
        assert_eq!(key, Some("session.handed_to_copy"));
        assert_eq!(hand_off_findings(Vec::new(), true), (Vec::new(), Some("session.copy_search_failed")));
        assert_eq!(hand_off_findings(Vec::new(), false), (Vec::new(), None));
    }
}
