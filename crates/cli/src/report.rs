//! What a finished session looks like to a person: the report on the terminal.
//!
//! Every branch here answers to untouchable rule 4 - the report never claims coverage it did not
//! measure, and a session that never started says so instead of showing a verdict. The words for each key
//! are in `describe`, and the file a tester hands on in `evidence`.

use crate::describe::{
    describe_error, describe_reason, describe_residue, describe_warning, vanish_detail, verdict_headline,
};
use crate::exit_status::{ended_by_crash, exit_code_label};

/// Which namespace a coverage row's number lives in: an operating-system pid the hook is inside,
/// the index of a JS context reached over the DevTools protocol (`coverage.kind` on the wire), or a
/// kind this build does not know - a core newer than this driver may name one, and calling its rows
/// processes would be a claim the core never made. Processes sort first, so the parent still leads a
/// report that holds all three.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Unit {
    Process,
    Context,
    Unknown,
}

/// A coverage unit as the report names it: `pid 1234` or `context 1`. Two namespaces that a reader
/// must not confuse, and the family of one session can hold both (docs/09 section 12.4), so the
/// number never travels without its kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct UnitId {
    pub(crate) unit: Unit,
    pub(crate) id: u32,
}

impl UnitId {
    /// From a `coverage` event's `kind` and `pid`. The two tokens this build knows name their unit,
    /// and the token an older core never wrote defaults to a process on the wire itself. Anything
    /// else is kept as unknown rather than folded into either: the row stays in the report with its
    /// evidence, labelled as a unit this driver could not name, instead of being called a pid.
    pub(crate) fn from_wire(kind: &str, pid: u32) -> UnitId {
        let unit = match kind {
            chrono_proto::UNIT_PROCESS => Unit::Process,
            chrono_proto::UNIT_CONTEXT => Unit::Context,
            _ => Unit::Unknown,
        };
        UnitId { unit, id: pid }
    }
}

impl std::fmt::Display for UnitId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.unit {
            Unit::Process => write!(f, "pid {}", self.id),
            Unit::Context => write!(f, "context {}", self.id),
            Unit::Unknown => write!(f, "unit {} (of a kind this build does not know)", self.id),
        }
    }
}

/// One process's channel coverage as of the latest `coverage` event for its pid. Kept per process
/// and replaced rather than appended, because the core reports a process more than once: a first
/// snapshot when it is discovered, and a final one when the session ends (R2-X8).
pub(crate) struct ProcessCoverage {
    pub(crate) covered: Vec<chrono_proto::CoveredChannel>,
    pub(crate) observed: Vec<chrono_proto::CoveredChannel>,
    pub(crate) uncovered: Vec<String>,
    pub(crate) unobserved: Vec<String>,
    pub(crate) installed_late: Vec<String>,
}

/// Why a run ended before the session closed by itself (R5-A9). Each one has its own line in the report,
/// and every match on it names all three - while it was a string, a misspelt one read as the idle limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CutShort {
    /// `--timeout` ran out and the driver stopped the core.
    Timeout,
    /// The core sent no event for the idle limit and the driver stopped it.
    Idle,
    /// The core died or was killed before it sent `ended` (R4-W3).
    CoreLost,
}

/// The captured outcome of a `chrono run` session, rendered as a human report in the
/// non-json path. The core emits stable KEYS - this consumer renders English prose (rule 15:
/// the CLI is English-only, so the key->text table lives here, never in the core - rule 16).
/// The Stage 2 verifier is exactly this: a view over what the core already emits, one that
/// makes a NON-effect as legible as an effect.
pub(crate) struct SessionReport {
    pub(crate) target: String,
    /// Family verdict (verdict token, reason key, process count) - the headline.
    pub(crate) session_verdict: Option<(String, String, u32)>,
    /// Parent/start verdict, used only if no session_verdict arrived (e.g. an older core).
    pub(crate) parent_verdict: Option<(String, String)>,
    /// The target vanished right after injection - an honest non-effect (ADR-4).
    pub(crate) vanished: Option<(String, u64)>,
    /// Error events the core emitted, as (key, origin). The `--json` surface always carried these -
    /// the human report used to drop them on the floor and print `<no verdict emitted>`, so a session
    /// that never started said nothing about WHY (untouchable rule 6). A start failure becomes the
    /// headline - anything the core rejected mid-session (an out-of-range `set_multiplier`, which does
    /// not end the session) is listed below the verdict instead of vanishing.
    pub(crate) errors: Vec<(String, String)>,
    pub(crate) warnings: Vec<String>,
    /// Channels queried but not covered, tagged with the unit that queried them (never summed
    /// across units - untouchable rule 4).
    pub(crate) uncovered: Vec<(UnitId, String)>,
    /// Channels this session meant to WATCH and could not hook, tagged with the unit. Separate from
    /// `uncovered` because it is not a verdict input: a watch that did not start says nothing about
    /// whether the substitution took effect. It is here because the alternative was no line at all.
    pub(crate) unobserved: Vec<(UnitId, String)>,
    /// Channels hooked only once their module loaded, tagged with the unit. Every one is also listed
    /// above with its count, and this is what says that count is a floor - named, because the warning
    /// alone said "a time channel" and left the reader to guess which.
    pub(crate) installed_late: Vec<(UnitId, String)>,
    /// Channels covered (substituted), tagged with the unit and the call count. Per unit, never
    /// summed across units (untouchable rule 4).
    pub(crate) covered: Vec<(UnitId, String, u64)>,
    /// Channels hooked but deliberately left real (waits, network, multimedia timers) - their own
    /// bucket so a reader never reads them as substituted.
    pub(crate) observed: Vec<(UnitId, String, u64)>,
    /// The covered and observed rows whose count stopped at the hook's ceiling, by unit and channel -
    /// their count is a floor, and the report says "at least" (R5-WY11).
    pub(crate) capped: Vec<(UnitId, String)>,
    /// How long the machine slept during the session, from `session_verdict.host_slept_ms` - 0 when it
    /// did not, or the core did not say (R5-P1).
    pub(crate) host_slept_ms: u64,
    /// What the browser of a Chromium session calls itself, from `session_verdict.browser` - which
    /// engine the evidence is about (R5-D44). `None` for a native session.
    pub(crate) browser: Option<String>,
    /// JS contexts the session covered beside its processes, from `session_verdict.context_count`.
    /// Zero for a native session that reached no embedded engine, and for a Chromium session, whose
    /// contexts already ride `process_count` (docs/08 9b).
    pub(crate) context_count: u32,
    /// The DevTools endpoints the session reached inside the application, one per engine.
    pub(crate) engines: Vec<chrono_proto::ReachedEngine>,
    /// The processes the session went on for after the target closed, from `session_verdict.followed`
    /// (ADR-16). Empty when nothing outlived the target.
    pub(crate) followed: Vec<chrono_proto::FollowedProcess>,
    /// The copies outside the session the target most likely handed its work to, from
    /// `session_verdict.copies_outside` (ADR-4, 2026-11-11). Empty for every other session.
    pub(crate) copies_outside: Vec<chrono_proto::FollowedProcess>,
    /// What came of the Windows services of the session, a line each (ADR-40).
    pub(crate) services: Vec<String>,
    /// Set when the opening verdict refused the session and the core ended the application, with the
    /// processes of it that could not be ended, from `verdict.left_running` (R4-S5). `None` for every
    /// session that was not refused.
    pub(crate) refused: Option<Vec<chrono_proto::FollowedProcess>>,
    /// With `refused`, whether the core could not look for all of the application's processes, from
    /// `verdict.family_search_incomplete`. The line that says the application was ended then says that some
    /// of it may still run.
    pub(crate) refusal_incomplete: bool,
    /// Session duration as the core states it in `ended`: (fake wall reached, real ms elapsed,
    /// fake ms elapsed), or None when `ended` carried no end wall (a session that never started).
    /// Authoritative, not sampled from the heartbeats - one source of truth (3d35a79).
    pub(crate) timing: Option<(String, i64, i64)>,
    /// The target's own exit code from `ended.target_exit_code` - present only when the app exited
    /// on its own. None for a `--ticks` cutoff (the target is still running), for a CDP session (we
    /// close our own instance), and for a session that never started. Informational: it is NOT this
    /// tool's exit code, which is the session verdict (docs/08 section 8).
    pub(crate) target_exit: Option<i32>,
    /// What teardown could not remove, from `ended.residue_keys`. Empty on a native session (its
    /// hooks unhook themselves) - today the only key is a Chromium temp profile that stayed locked.
    pub(crate) residue: Vec<String>,
    /// Processes the family spawned and the hook did not follow into - each ran on the real clock
    /// (SLOWNIK `uncoveredChild`). Named up to the wire cap, with the true total beside them.
    pub(crate) uncovered_children: Vec<chrono_proto::UncoveredChild>,
    pub(crate) uncovered_children_total: u32,
    /// Set when the session did not end by itself: the driver stopped the core at a limit, or the core
    /// stopped before it closed the session ([`CutShort`]). Everything else in this report is
    /// then the LAST SNAPSHOT the core managed to send, not a final account, and the difference is
    /// not small - a real run cut at 30 s reported `QueryPerformanceCounter (634)` for a target that
    /// went on to make more than a million calls. Counts read as totals unless something says
    /// otherwise, so this makes the report say it rather than leaving it to be inferred from an exit
    /// code (untouchable rules 4 and 6).
    pub(crate) stopped_early: Option<CutShort>,
    /// Whether this was a Chromium (CDP) session: its coverage unit is a JS context, not an OS
    /// process, so the report says "context" instead of "pid".
    pub(crate) cdp: bool,
}

/// "1 call" vs "N calls" - a bare plural reads wrong in a report a user pastes into a bug ticket.
pub(crate) fn calls_label(n: u64) -> String {
    if n == 1 {
        "1 call".to_string()
    } else {
        format!("{n} calls")
    }
}

/// Render the session outcome as a human report (English). Failure and non-effect are the
/// point: the Stage 2 gate is recognising when substitution did NOT take effect.
/// The caveat that has to stand above a cut-short run's numbers, or nothing at all. Its own function
/// because `render_report` is pinned at the shape ceiling and the next branch in it needs a decision
/// rather than a line - which is what the ceiling is for.
fn render_cut_short(stopped_early: Option<CutShort>) -> String {
    let Some(which) = stopped_early else {
        return String::new();
    };
    let why = match which {
        CutShort::Timeout => "the --timeout ceiling was reached",
        CutShort::Idle => "the core went quiet and was stopped",
        // The core died or was killed before it sent `ended` (R4-W3). The driver did not stop it, so
        // this is said apart from the two limits the driver enforces itself.
        CutShort::CoreLost => "the core stopped before it closed the session",
    };
    format!(
        "  stopped:  CUT SHORT - {why}\n\
         \x20           everything below is the last snapshot the core sent before that, so the\n\
         \x20           call counts are a FLOOR, not a total, and channels the target had not\n\
         \x20           reached yet are missing rather than absent\n"
    )
}

/// The line for the target's own exit code. A crash is said as one: "closed itself" read as a program
/// that ended the way it meant to, under a verdict of works, for one stopped by an access violation.
fn render_target_exit(code: i32) -> String {
    if ended_by_crash(code) {
        format!(
            "  exited:   the target CRASHED - it ended with code {}, the code Windows gives a program stopped by an error it did not handle\n",
            exit_code_label(code)
        )
    } else {
        format!("  exited:   the target closed itself with code {}\n", exit_code_label(code))
    }
}

/// The processes the session went on for after the target closed (ADR-16), or nothing. Under the
/// line that says the target closed, because that line alone reads as the end of the session.
fn render_followed(followed: &[chrono_proto::FollowedProcess]) -> String {
    if followed.is_empty() {
        return String::new();
    }
    // "went on for", not "until they closed": a Stop or `--ticks` can end the session while one of them
    // still runs, and `session.left_running` says so on its own line.
    let mut out = String::from("  followed: the target had started these, and the session went on for them:\n");
    push_processes(&mut out, followed);
    out
}

/// What came of the services of the session, or nothing for a session without them.
fn render_services(services: &[String]) -> String {
    let lines = services.iter().map(|line| format!("            - {line}\n"));
    if services.is_empty() { String::new() } else { std::iter::once("  services:\n".to_string()).chain(lines).collect() }
}

/// The copies outside the session the target most likely handed its work to (ADR-4, 2026-11-11), or
/// nothing. They are why the verdict is not `works`, and the line under the verdict says so in its reason.
fn render_copies(copies: &[chrono_proto::FollowedProcess]) -> String {
    if copies.is_empty() {
        return String::new();
    }
    let mut out = String::from(
        "  copies:   the target most likely handed its work to these copies of it, running outside the session on the REAL clock:\n",
    );
    push_processes(&mut out, copies);
    out
}

/// One line per process under a heading, by name and pid, or by pid alone when the list had no name.
fn push_processes(out: &mut String, processes: &[chrono_proto::FollowedProcess]) {
    for p in processes {
        match &p.image {
            Some(image) => out.push_str(&format!("            - {image} (pid {})\n", p.pid)),
            None => out.push_str(&format!("            - pid {}\n", p.pid)),
        }
    }
}

/// Whether the application was running before the session, which then never ends it (ADR-40).
fn joined_running(r: &SessionReport) -> bool {
    r.warnings.iter().any(|key| key == "attach.joined_running")
}

/// What a refusal did to the application, or nothing when the session was not refused (R4-S5). The
/// verdict above it says the substitution did not take effect, and this is what followed from that:
/// the application was ended, except the processes named here, which could not be. The report used to
/// say nothing of it, so a reader could not tell a refused run from one that went on.
fn render_refusal(refused: Option<&[chrono_proto::FollowedProcess]>, incomplete: bool, joined: bool) -> String {
    let Some(left) = refused else {
        return String::new();
    };
    if joined {
        return "  refused:  the substitution did not take effect, so the session let the application go - it runs on, on the REAL clock\n".into();
    }
    let mut out = String::from("  refused:  the substitution did not take effect, so the session ended the application\n");
    if incomplete {
        out.push_str("            not every process the application started could be looked for - some may still run on the REAL clock\n");
    }
    if !left.is_empty() {
        out.push_str("            except these, which it could not end - they run on the REAL clock:\n");
    }
    push_processes(&mut out, left);
    // The way past the refusal, said where the refusal is (R5, D4-1). The window has the same choice as
    // a box on its start screen, with its own explanation there.
    out.push_str("            to run it anyway, start it again with --force - the report then marks the session unreliable\n");
    out
}

/// One heading plus its pid-tagged channel names, or nothing when the list is empty. Shared by the
/// two name-only buckets so `render_report` stays under its pinned complexity ceiling - the ceiling
/// asked for this, and lifting a repeated shape out is the cheaper of its two answers.
/// What the headline adds after the covered count when some of the family was never reached:
/// ", plus N not covered". Empty when there is nothing to add, so the headline of a clean session
/// reads exactly as it always did.
fn uncovered_children_suffix(total: u32) -> String {
    if total == 0 {
        String::new()
    } else {
        format!(", plus {total} not covered")
    }
}

/// The processes the family spawned and the hook did not follow into, one line each with the
/// image name when the child was still alive to be asked, and the parent that spawned it - so a
/// reader can see WHICH part of the application ran on the real clock, not just that some did.
/// Empty when there were none. A total above the named list is said in words rather than left as
/// a mismatch for the reader to notice.
fn render_uncovered_children(children: &[chrono_proto::UncoveredChild], total: u32) -> String {
    if children.is_empty() && total == 0 {
        return String::new();
    }
    let mut out = String::new();
    out.push_str("  processes this app spawned that the hook could not follow (they ran on the REAL clock):\n");
    for c in children {
        let image = c.image.as_deref().unwrap_or("(exited before it could be named)");
        let role = c.role.as_deref().map(|r| format!("{r}, ")).unwrap_or_default();
        out.push_str(&format!("            - pid {} {image} ({role}spawned by pid {})\n", c.pid, c.parent_pid));
    }
    let named = children.len() as u32;
    if total > named {
        out.push_str(&format!("            - and {} more not named\n", total - named));
    }
    out
}

fn render_channel_names(heading: &str, rows: &[(UnitId, String)]) -> String {
    if rows.is_empty() {
        return String::new();
    }
    let mut out = format!("{heading}\n");
    for (unit, ch) in rows {
        out.push_str(&format!("            - {unit}: {ch}\n"));
    }
    out
}

/// The DevTools endpoints the session reached inside the application, one line each, or nothing.
/// The port is the actionable half: a debugging port stands open in the application for as long as
/// its engine runs, and a tester who wants their own DevTools on those pages attaches to this one.
///
/// The heading says what the session's page count says (R5, P15). It used to say that their pages ran
/// on the session clock whenever an engine was reached, also when no page was put on it - the session
/// attached to an engine whose pages it then could not shim, or found them all on the clock already
/// through the hook (their rows are under their process then). The count is one for every engine, so
/// the heading never claims every page.
fn render_engines(engines: &[chrono_proto::ReachedEngine], context_count: u32) -> String {
    if engines.is_empty() {
        return String::new();
    }
    let mut out = String::from(if context_count > 0 {
        "  web engines reached inside the app (pages put on the session clock through them are the context rows above):\n"
    } else {
        "  web engines reached inside the app (none of their pages was put on the session clock through the debugging port):\n"
    });
    for e in engines {
        let name = if e.browser.is_empty() { "engine" } else { e.browser.as_str() };
        out.push_str(&format!("            - {name} on port {} (pid {})\n", e.port, e.pid));
    }
    out
}

/// What the headline adds after the process count when the session covered JS contexts beside its
/// processes: ", contexts: N". Empty otherwise, so a report without an embedded engine reads exactly
/// as it always did, and a Chromium report - whose count IS contexts - does not say it twice.
fn contexts_suffix(cdp: bool, context_count: u32) -> String {
    if cdp || context_count == 0 {
        String::new()
    } else {
        format!(", contexts: {context_count}")
    }
}

/// The covered and the observed channels with their call counts. A count that stopped at the hook's
/// ceiling reads "at least" (R5-WY11), and so does the total above the covered rows when one of them
/// did - the audit never states more calls than there were, and never a ceiling as if it were a count.
fn render_counted_channels(r: &SessionReport) -> String {
    let mut out = String::new();
    let count = |unit: &UnitId, ch: &str, calls: u64| {
        if r.capped.iter().any(|(u, c)| u == unit && c == ch) {
            format!("at least {}", calls_label(calls))
        } else {
            calls_label(calls)
        }
    };
    if !r.covered.is_empty() {
        // The total belongs in the heading, not under the rows. There are dozens of these and the one
        // number a reader needs first is whether the application asked for the time at all - a wall of
        // "(0 calls)" says it too, but only to whoever reads every line. Saturating because a long
        // session at speed can count high and a wrapped total would read as silence.
        let total = r.covered.iter().fold(0u64, |sum, (_, _, calls)| sum.saturating_add(*calls));
        let floor = r.covered.iter().any(|(unit, ch, _)| r.capped.iter().any(|(u, c)| u == unit && c == ch));
        out.push_str(&format!(
            "  covered channels (substituted, with call counts, {}{} in all):\n",
            if floor { "at least " } else { "" },
            calls_label(total)
        ));
        for (unit, ch, calls) in &r.covered {
            out.push_str(&format!("            - {unit}: {ch} ({})\n", count(unit, ch, *calls)));
        }
    }
    if !r.observed.is_empty() {
        out.push_str("  observed channels (hooked but left real):\n");
        for (unit, ch, calls) in &r.observed {
            out.push_str(&format!("            - {unit}: {ch} ({})\n", count(unit, ch, *calls)));
        }
    }
    out
}

/// A warning as the report prints it: `describe_warning`, except the sleep, which also says how long
/// the machine slept when the session verdict carried the number (R5-P1, R5-D34).
fn warning_line(key: &str, host_slept_ms: u64) -> String {
    if key == "time.host_slept" && host_slept_ms > 0 {
        return format!(
            "the computer slept for {} during the session - the session clock stood still while it slept, \
             as during a pause (sleep is never multiplied by the speed factor) ({key})",
            sleep_label(host_slept_ms)
        );
    }
    describe_warning(key)
}

/// A length of sleep as a reader takes it in: hours and minutes from an hour up, minutes and seconds from
/// a minute up, seconds below that.
pub(crate) fn sleep_label(ms: u64) -> String {
    let s = ms / 1_000;
    match (s / 3_600, s % 3_600 / 60, s % 60) {
        (0, 0, sec) => format!("{sec} s"),
        (0, min, sec) => format!("{min} min {sec} s"),
        (h, min, _) => format!("{h} h {min} min"),
    }
}

/// The line under the target that names the browser a Chromium session drove (R5-D44), empty for a
/// session that drove none. The version is part of the evidence: a page behaves by its engine.
fn render_browser(browser: Option<&str>) -> String {
    browser.map(|b| format!("  browser:  {b}\n")).unwrap_or_default()
}

pub(crate) fn render_report(r: &SessionReport) -> String {
    let mut out = String::from("Chrono Mock - session report\n");
    out.push_str(&format!("  target:   {}\n", r.target));
    out.push_str(&render_browser(r.browser.as_deref()));
    // A Chromium session's coverage unit is a JS context, not an OS process (rule 4 - never sum
    // across units either way). Each row names its own unit - a native session can hold both kinds.
    let units = if r.cdp { "contexts" } else { "processes" };

    // Before the verdict, not after the channel lists: a caveat that arrives once the reader has
    // already read the numbers as totals has arrived too late.
    out.push_str(&render_cut_short(r.stopped_early));

    // Headline priority: a vanish is an honest non-effect, then the family verdict, then the
    // parent verdict as a fallback for an older core, then nothing.
    if let Some((reason_key, lived_ms)) = &r.vanished {
        out.push_str("  verdict:  DID NOT TAKE EFFECT - the target vanished right after injection\n");
        out.push_str(&format!("            ({}, lived {lived_ms} ms)\n", vanish_detail(reason_key)));
    } else if let Some((verdict, reason_key, count)) = &r.session_verdict {
        out.push_str(&format!(
            "  verdict:  {}  ({units}: {count}{}{})\n",
            verdict_headline(verdict),
            uncovered_children_suffix(r.uncovered_children_total),
            contexts_suffix(r.cdp, r.context_count)
        ));
        let why = describe_reason(reason_key);
        if why.is_empty() {
            out.push_str(&format!("            reason: {reason_key}\n"));
        } else {
            out.push_str(&format!("            {why}\n"));
        }
    } else if let Some((verdict, reason_key)) = &r.parent_verdict {
        out.push_str(&format!("  verdict:  {}\n", verdict_headline(verdict)));
        out.push_str(&format!("            reason: {reason_key}\n"));
    } else if let Some((key, origin)) = r.errors.first() {
        // No verdict at all AND an error: the session never started. Say why, and say whose side it
        // came from - `<no verdict emitted>` alone left the tester to guess between a broken install,
        // a target that would not launch, and a tool that did nothing (untouchable rule 6).
        out.push_str("  verdict:  DID NOT START - the session never began\n");
        let why = describe_error(key);
        if why.is_empty() {
            out.push_str(&format!("            reason: {key} (from {origin})\n"));
        } else {
            out.push_str(&format!("            {why} [{key}]\n"));
        }
    } else {
        out.push_str("  verdict:  <no verdict emitted>\n");
    }
    // Right under the verdict it follows from.
    out.push_str(&render_refusal(r.refused.as_deref(), r.refusal_incomplete, joined_running(r)));

    // Errors the headline did not consume: a session that DID start and then had a command rejected
    // (an out-of-range set_multiplier, which by design does not end the session). Those used to be
    // visible only under --json.
    let trailing = if r.session_verdict.is_some() || r.parent_verdict.is_some() || r.vanished.is_some()
    {
        &r.errors[..]
    } else {
        r.errors.get(1..).unwrap_or(&[])
    };
    if !trailing.is_empty() {
        out.push_str("  errors:\n");
        for (key, origin) in trailing {
            let why = describe_error(key);
            if why.is_empty() {
                out.push_str(&format!("            - {key} (from {origin})\n"));
            } else {
                out.push_str(&format!("            - {why} [{key}]\n"));
            }
        }
    }

    if let Some((fake_wall, real_ms, fake_ms)) = &r.timing {
        out.push_str(&format!("  session:  fake clock reached {fake_wall}\n"));
        out.push_str(&format!(
            "            real elapsed {:.1}s, fake elapsed {:.1}s\n",
            *real_ms as f64 / 1000.0,
            *fake_ms as f64 / 1000.0
        ));
    }

    // The target's own exit code, when the app closed itself. Spelled out rather than printed bare,
    // because the report already carries a second number that means something else entirely: this
    // tool's exit code is the verdict (docs/08 section 8), never the target's.
    if let Some(code) = r.target_exit {
        out.push_str(&render_target_exit(code));
    }
    out.push_str(&render_followed(&r.followed));
    out.push_str(&render_copies(&r.copies_outside));
    out.push_str(&render_services(&r.services));

    out.push_str(&render_counted_channels(r));

    out.push_str(&render_channel_names(
        "  uncovered channels (queried but not covered):",
        &r.uncovered,
    ));
    // Its own heading, and the wording is the point: this is not a gap in the substitution, it is a
    // watch that did not start. Reading it as an uncovered channel would suggest the session missed
    // time the target asked for, which it did not.
    out.push_str(&render_channel_names(
        "  channels we meant to watch and could not hook:",
        &r.unobserved,
    ));
    // Named, and above the warning that explains them: each is also listed with its count, and this is
    // the line that says which of those counts are floors.
    out.push_str(&render_channel_names(
        "  channels hooked only once their module loaded (their counts are floors):",
        &r.installed_late,
    ));
    out.push_str(&render_uncovered_children(&r.uncovered_children, r.uncovered_children_total));
    out.push_str(&render_engines(&r.engines, r.context_count));

    if !r.warnings.is_empty() {
        out.push_str("  warnings:\n");
        for w in &r.warnings {
            out.push_str(&format!("            - {}\n", warning_line(w, r.host_slept_ms)));
        }
    }

    // Mess the session left behind. A run that could not clean up after itself says so rather than
    // ending on a tidy-looking report (rule 6) - the same list the GUI panel shows.
    if !r.residue.is_empty() {
        out.push_str("  not fully cleaned up:\n");
        for key in &r.residue {
            out.push_str(&format!("            - {}\n", describe_residue(key)));
        }
    }

    out
}

/// Human label for the requested time mode.
pub(crate) fn mode_label(mode: chrono_proto::TimeModeKind, multiplier: Option<i64>) -> String {
    match mode {
        chrono_proto::TimeModeKind::Multiplier => format!("x{}", multiplier.unwrap_or(1)),
        chrono_proto::TimeModeKind::Flow => "flow".to_string(),
        chrono_proto::TimeModeKind::Frozen => "frozen".to_string(),
        chrono_proto::TimeModeKind::Unknown => "unknown".to_string(),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::start::map_prepare_error;
    use crate::evidence::{EvidenceParams, render_evidence, session_is_reliable};

    pub(crate) fn pid(n: u32) -> UnitId {
        UnitId { unit: Unit::Process, id: n }
    }

    fn context(n: u32) -> UnitId {
        UnitId { unit: Unit::Context, id: n }
    }

    pub(crate) fn empty_report() -> SessionReport {
        SessionReport {
            target: "app.exe".into(),
            session_verdict: None,
            parent_verdict: None,
            vanished: None,
            errors: vec![],
            warnings: vec![],
            context_count: 0,
            engines: vec![],
            followed: vec![],
            copies_outside: vec![],
            services: vec![],
            refused: None,
            refusal_incomplete: false,
            uncovered: vec![],
            unobserved: vec![],
            installed_late: vec![],
            covered: vec![],
            observed: vec![],
            capped: vec![],
            host_slept_ms: 0,
            browser: None,
            timing: None,
            target_exit: None,
            residue: vec![],
            uncovered_children: vec![],
            uncovered_children_total: 0,
            cdp: false,
            stopped_early: None,
        }
    }

    /// R5-D44: the browser a Chromium session drove is named under the target, and a session that
    /// drove none has no such line.
    #[test]
    fn the_browser_a_chromium_session_drove_is_named_under_the_target() {
        let r = SessionReport { cdp: true, browser: Some("Chrome/152.0.7977.149".into()), ..empty_report() };
        let text = render_report(&r);
        assert!(text.contains("  target:   app.exe\n  browser:  Chrome/152.0.7977.149\n"), "{text}");
        assert!(!render_report(&empty_report()).contains("browser:"));
    }

    /// The processes the hook never got into have their own heading, each named with its role when
    /// the command line gave one, its parent, and a stated absence of a name when the child was gone
    /// before it could be asked. The headline carries the count beside the covered one, and a total
    /// above the named list is said in words.
    #[test]
    fn uncovered_children_are_listed_by_name_role_and_parent() {
        let r = SessionReport {
            session_verdict: Some(("partial".into(), "session.family_partial_children".into(), 3)),
            uncovered_children: vec![
                chrono_proto::UncoveredChild {
                    pid: 8072,
                    parent_pid: 28016,
                    image: Some("engine.exe".into()),
                    role: Some("renderer".into()),
                },
                chrono_proto::UncoveredChild { pid: 8073, parent_pid: 28016, image: None, role: None },
            ],
            uncovered_children_total: 5,
            ..empty_report()
        };
        let text = render_report(&r);
        assert!(text.contains("PARTIAL - time substitution took effect only in part  (processes: 3, plus 5 not covered)"), "{text}");
        assert!(text.contains("processes this app spawned that the hook could not follow (they ran on the REAL clock):"), "{text}");
        assert!(text.contains("- pid 8072 engine.exe (renderer, spawned by pid 28016)"), "{text}");
        assert!(text.contains("- pid 8073 (exited before it could be named) (spawned by pid 28016)"), "{text}");
        assert!(text.contains("- and 3 more not named"), "{text}");

        let clean = render_report(&empty_report());
        assert!(!clean.contains("could not follow"), "a clean session has no such heading");
    }

    #[test]
    fn cdp_report_labels_the_unit_as_context() {
        let r = SessionReport {
            session_verdict: Some(("works".into(), "chromium.contexts_covered".into(), 2)),
            covered: vec![(context(1), "page setInterval".into(), 5)],
            warnings: vec!["chromium.launched_with_debug_port".into()],
            cdp: true,
            context_count: 2,
            ..empty_report()
        };
        let out = render_report(&r);
        assert!(out.contains("contexts: 2"), "got:\n{out}");
        assert!(!out.contains("contexts: 2, contexts"), "a Chromium report does not say its count twice: {out}");
        assert!(out.contains("- context 1: page setInterval"), "got:\n{out}");
        assert!(out.contains("JS context ran on the session clock"), "got:\n{out}");
        assert!(out.contains("remote-debugging port"), "got:\n{out}");
    }

    /// A native session that reached an embedded web engine holds both kinds of unit, and the same
    /// number in the two namespaces is two rows: `pid 4` is a process the hook is inside, `context 4`
    /// is a page reached over the DevTools protocol (docs/09 section 12.4). The headline says how many
    /// contexts stood beside the processes, and the engines block names the port the pages were
    /// reached through - the actionable half for a tester who wants their own DevTools on them.
    #[test]
    fn a_native_report_names_each_row_by_its_own_unit() {
        let r = SessionReport {
            session_verdict: Some(("partial".into(), "session.family_partial_children".into(), 3)),
            covered: vec![
                (pid(4), "GetSystemTimeAsFileTime".into(), 9),
                (context(4), "page Date.now".into(), 12),
            ],
            context_count: 2,
            engines: vec![chrono_proto::ReachedEngine {
                pid: 8072,
                port: 51234,
                browser: "Engine/1.0".into(),
                context_count: 2,
            }],
            ..empty_report()
        };
        let out = render_report(&r);
        assert!(out.contains("processes: 3, contexts: 2"), "got:\n{out}");
        assert!(out.contains("- pid 4: GetSystemTimeAsFileTime (9 calls)"), "got:\n{out}");
        assert!(out.contains("- context 4: page Date.now (12 calls)"), "got:\n{out}");
        assert!(out.contains("- Engine/1.0 on port 51234 (pid 8072)"), "got:\n{out}");

        // No engine reached, no contexts: the report reads exactly as it always did.
        let plain = render_report(&SessionReport {
            session_verdict: Some(("works".into(), "session.family_covered".into(), 1)),
            ..empty_report()
        });
        assert!(plain.contains("(processes: 1)"), "got:\n{plain}");
        assert!(!plain.contains("web engines"), "got:\n{plain}");
    }

    /// The engines heading says only what the page count says (R5, P15): pages put on the session clock
    /// when there are some, and that none was when an engine was reached but no page was shimmed. It
    /// used to say their pages ran on the session clock in both cases.
    #[test]
    fn the_engines_heading_claims_pages_only_when_some_were_put_on_the_clock() {
        let reached = |contexts: u32| SessionReport {
            session_verdict: Some(("works".into(), "session.family_covered".into(), 1)),
            context_count: contexts,
            engines: vec![chrono_proto::ReachedEngine {
                pid: 8072,
                port: 51234,
                browser: "Engine/1.0".into(),
                context_count: contexts,
            }],
            ..empty_report()
        };
        let with_pages = render_report(&reached(2));
        assert!(with_pages.contains("(pages put on the session clock through them are the context rows above):"), "got:\n{with_pages}");
        let without = render_report(&reached(0));
        assert!(
            without.contains("(none of their pages was put on the session clock through the debugging port):"),
            "got:\n{without}"
        );
        for out in [&with_pages, &without] {
            assert!(!out.contains("their pages ran on the session clock"), "the old claim is back, got:\n{out}");
            assert!(out.contains("- Engine/1.0 on port 51234 (pid 8072)"), "got:\n{out}");
        }
    }

    /// A kind this build does not know - a newer core naming a unit this driver has never heard of -
    /// is neither a process nor a context. Folding it into `pid N` would put a claim in the report
    /// the core never made, and dropping it would lose evidence, so the row stays and says what it is.
    #[test]
    fn a_coverage_kind_this_build_does_not_know_is_not_called_a_pid() {
        assert_eq!(UnitId::from_wire("process", 8).unit, Unit::Process);
        assert_eq!(UnitId::from_wire("context", 8).unit, Unit::Context);
        assert_eq!(UnitId::from_wire("thread", 8).unit, Unit::Unknown);
        let text = UnitId::from_wire("thread", 8).to_string();
        assert!(!text.starts_with("pid"), "{text}");
        assert!(text.contains("does not know"), "{text}");

        let r = SessionReport {
            covered: vec![(UnitId::from_wire("thread", 8), "SomeChannel".into(), 3)],
            ..empty_report()
        };
        let out = render_report(&r);
        assert!(out.contains("- unit 8 (of a kind this build does not know): SomeChannel (3 calls)"), "got:\n{out}");
    }

    #[test]
    fn works_headline_is_scannable() {
        let r = SessionReport {
            session_verdict: Some(("works".into(), "session.family_covered".into(), 2)),
            ..empty_report()
        };
        let out = render_report(&r);
        assert!(out.contains("WORKS"), "got:\n{out}");
        assert!(out.contains("processes: 2"), "got:\n{out}");
        assert!(out.contains("saw the session clock"), "got:\n{out}");
    }

    #[test]
    fn vanish_reads_as_not_taking_effect() {
        let r = SessionReport {
            vanished: Some(("target.single_instance_suspected".into(), 1500)),
            ..empty_report()
        };
        let out = render_report(&r);
        assert!(out.contains("DID NOT TAKE EFFECT"), "got:\n{out}");
        assert!(out.contains("vanished"), "got:\n{out}");
        assert!(out.contains("suspected single-instance app"), "got:\n{out}");
    }

    /// A target that started a program the hook could not enter and closed is a hand-off. The line
    /// said "suspected single-instance app" for every vanish, this one included (ADR-16).
    #[test]
    fn a_hand_off_to_an_uncovered_program_is_not_called_single_instance() {
        let r = SessionReport {
            vanished: Some(("target.handed_off_uncovered".into(), 15)),
            ..empty_report()
        };
        let out = render_report(&r);
        assert!(out.contains("DID NOT TAKE EFFECT"), "got:\n{out}");
        assert!(out.contains("could not enter"), "got:\n{out}");
        assert!(!out.contains("single-instance"), "got:\n{out}");
    }

    /// A reason this driver does not know is shown as the key alone. The fallback used to be the
    /// single-instance suspicion, which put an explanation the core never sent over a newer core's
    /// reason (the contract of every gloss here is "unknown key, no invented prose").
    #[test]
    fn an_unknown_vanish_reason_is_shown_without_an_invented_cause() {
        let r = SessionReport {
            vanished: Some(("target.some_future_reason".into(), 40)),
            ..empty_report()
        };
        let out = render_report(&r);
        assert!(out.contains("DID NOT TAKE EFFECT"), "got:\n{out}");
        assert!(out.contains("(target.some_future_reason, lived 40 ms)"), "got:\n{out}");
        assert!(!out.contains("single-instance"), "got:\n{out}");
    }

    /// Every error key a running session can send is explained rather than printed raw, and the two
    /// halves the reader needs are there: a dropped command left the session running, a broken
    /// command stream is why it stopped.
    #[test]
    fn a_refused_command_and_a_broken_command_stream_are_told_apart() {
        for key in ["protocol.bad_command_ignored", "protocol.unsupported_command"] {
            assert!(describe_error(key).contains("the session went on"), "{key}");
        }
        for key in ["protocol.line_too_long", "protocol.stream_unreadable"] {
            assert!(describe_error(key).contains("the session ended"), "{key}");
        }
        for key in ["moment.needs_calendar", "moment.unsupported_kind"] {
            assert!(describe_error(key).contains("not made"), "{key}");
        }
        // The line sent in place of an event that could not be written says what is missing.
        assert!(describe_error("proto.serialize_failed").contains("may be missing"));
    }

    /// A target the loader ended is named with what to try next (R4-S6), the step the GUI gives for the
    /// same key: Windows's error window is kept off while the target loads, so the report is all there is.
    #[test]
    fn a_target_the_loader_ended_is_told_what_to_try_next() {
        for key in ["target.loader_dll_not_found", "target.loader_entry_missing"] {
            assert!(describe_error(key).contains("run it once without chrono and Windows names"), "{key}");
        }
        for key in ["target.loader_bad_image", "target.loader_init_failed"] {
            assert!(describe_error(key).contains("check that it starts without chrono"), "{key}");
        }
        assert!(describe_error("target.loader_bad_image").contains("from the same working directory"));
    }

    /// The processes the session went on for stand under the line that says the target closed, named
    /// when the process list had a name and by pid when it did not (ADR-16).
    #[test]
    fn the_processes_a_session_went_on_for_are_listed_under_the_exit() {
        let r = SessionReport {
            target_exit: Some(0),
            followed: vec![
                chrono_proto::FollowedProcess { pid: 5150, image: Some("app.exe".into()) },
                chrono_proto::FollowedProcess { pid: 5151, image: None },
            ],
            ..empty_report()
        };
        let out = render_report(&r);
        let exited = out.find("exited:").expect("the exit line");
        let followed = out.find("followed:").expect("the followed line");
        assert!(exited < followed, "got:\n{out}");
        assert!(out.contains("- app.exe (pid 5150)"), "got:\n{out}");
        assert!(out.contains("- pid 5151\n"), "got:\n{out}");
        // A Stop can end the session while one of them still runs, so the heading never says they closed.
        assert!(!out.contains("closed:"), "got:\n{out}");
        // Nothing followed, no line.
        assert!(!render_report(&empty_report()).contains("followed:"));
    }

    /// ADR-4, 2026-11-11. The copies a single-instance application most likely handed its work to stand
    /// under the processes the session went on for, each named, and say they ran on the real clock. The
    /// reason and the warning are glossed, so the report never shows a bare key.
    #[test]
    fn the_copies_outside_the_session_are_listed_and_their_keys_explained() {
        let r = SessionReport {
            target_exit: Some(0),
            copies_outside: vec![
                chrono_proto::FollowedProcess { pid: 4600, image: Some("app.exe".into()) },
                chrono_proto::FollowedProcess { pid: 4601, image: None },
            ],
            ..empty_report()
        };
        let out = render_report(&r);
        let exited = out.find("exited:").expect("the exit line");
        let copies = out.find("  copies:   ").expect("the copies line");
        assert!(exited < copies, "got:\n{out}");
        assert!(out[copies..].contains("REAL clock"), "got:\n{out}");
        assert!(out[copies..].contains("- app.exe (pid 4600)\n            - pid 4601\n"), "got:\n{out}");
        assert!(!render_report(&empty_report()).contains("copies:"));
        assert!(!describe_reason("session.family_handed_to_copy").is_empty());
        assert!(describe_warning("session.handed_to_copy").contains("start the session again"));
        assert!(describe_warning("session.copy_search_failed").contains("could not be read"));
    }

    /// R4-S5: a refused session says the application was ended, right under the verdict, and names what
    /// could not be ended. A session that was not refused says nothing of the kind.
    #[test]
    fn a_refusal_says_the_application_was_ended_and_names_what_was_not() {
        let refused = |left: Vec<chrono_proto::FollowedProcess>| SessionReport {
            parent_verdict: Some(("fails".into(), "coverage.time_channels_uncovered".into())),
            refused: Some(left),
            ..empty_report()
        };
        let out = render_report(&refused(Vec::new()));
        let verdict = out.find("verdict:").expect("the verdict line");
        let line = out.find("refused:  the substitution did not take effect, so the session ended the application\n");
        assert!(line.is_some_and(|at| verdict < at), "got:\n{out}");
        assert!(!out.contains("except these"), "got:\n{out}");

        let out = render_report(&refused(vec![
            chrono_proto::FollowedProcess { pid: 5150, image: Some("helper.exe".into()) },
            chrono_proto::FollowedProcess { pid: 5151, image: None },
        ]));
        assert!(out.contains("except these, which it could not end - they run on the REAL clock:\n"), "got:\n{out}");
        assert!(out.contains("            - helper.exe (pid 5150)\n"), "got:\n{out}");
        assert!(out.contains("            - pid 5151\n"), "got:\n{out}");
        assert!(!out.contains("could be looked for"), "a complete search was reported as incomplete:\n{out}");

        // A search that could not look for everything says so right under the line that says the
        // application was ended, so that line never stands alone as a claim of a full cleanup.
        let incomplete = SessionReport { refusal_incomplete: true, ..refused(Vec::new()) };
        let out = render_report(&incomplete);
        let ended = out.find("so the session ended the application\n").expect("the refused line");
        let caveat = out
            .find("            not every process the application started could be looked for - some may still run on the REAL clock\n")
            .expect("the incomplete search is not in the report");
        assert!(ended < caveat, "got:\n{out}");

        assert!(!render_report(&empty_report()).contains("refused:"));
    }

    /// A refusal names the way past it, after everything it says about what was ended - with or without
    /// processes left behind - and a session that was not refused does not (R5, D4-1).
    #[test]
    fn a_refusal_names_force_as_the_way_to_run_anyway() {
        const FORCE: &str = "            to run it anyway, start it again with --force - the report then marks the session unreliable\n";
        let refused = |left: Vec<chrono_proto::FollowedProcess>| SessionReport {
            parent_verdict: Some(("fails".into(), "coverage.time_channels_uncovered".into())),
            refused: Some(left),
            ..empty_report()
        };
        for left in [Vec::new(), vec![chrono_proto::FollowedProcess { pid: 5150, image: Some("helper.exe".into()) }]] {
            let named = !left.is_empty();
            let out = render_report(&refused(left));
            let force = out.find(FORCE).unwrap_or_else(|| panic!("no --force line, got:\n{out}"));
            assert!(out.find("refused:").is_some_and(|at| at < force), "got:\n{out}");
            if named {
                assert!(out.find("helper.exe").is_some_and(|at| at < force), "the way past comes after the list, got:\n{out}");
            }
        }
        assert!(!render_report(&empty_report()).contains("--force"));
    }

    #[test]
    fn a_bitness_mismatch_is_a_usage_error_and_names_both_sides() {
        // R2-S1: exit 1, not 2. Nothing is wrong with the application - the copy of the tool of its
        // bitness is missing or was not picked, and the message has to say which one the session needs.
        let (code, key, origin, detail) =
            map_prepare_error(chrono_mech::PrepareError::BitnessMismatch("x86", "x64"));
        assert_eq!(code, 1);
        assert_eq!(key, "target.bitness_mismatch");
        assert_eq!(origin, "mechanism");
        assert!(detail.contains("runs as x86"), "got: {detail}");
        assert!(detail.contains("this copy of chrono.exe is x64"), "got: {detail}");
        assert!(detail.contains("only the x86 copy of chrono.exe"), "got: {detail}");
        // The driver already picks the core by the target's file, so the report sends the reader
        // to what can be wrong when it still says this, not to a command of its own to run.
        assert!(describe_error(key).contains("both copies are in place"), "got: {}", describe_error(key));
        // And it reads as its own thing in the report, not as an injection failure.
        assert_ne!(describe_error(key), describe_error("target.inject_failed"));
        assert!(!describe_error(key).is_empty());
    }

    #[test]
    fn a_session_that_never_started_says_why_not_no_verdict_emitted() {
        // R2-W3, second half. A broken install now reaches `core.hook_dll_missing` instead of being
        // called `target.inject_failed` - but the human report used to drop every error event, so the
        // reachable diagnosis would still have arrived only under --json.
        let r = SessionReport {
            errors: vec![("core.hook_dll_missing".into(), "core".into())],
            ..empty_report()
        };
        let out = render_report(&r);
        assert!(out.contains("DID NOT START"), "got:\n{out}");
        assert!(out.contains("installation is incomplete"), "got:\n{out}");
        assert!(out.contains("[core.hook_dll_missing]"), "got:\n{out}");
        assert!(!out.contains("<no verdict emitted>"), "got:\n{out}");
        // The headline consumed the only error, so no duplicate list underneath it.
        assert!(!out.contains("  errors:"), "got:\n{out}");
    }

    #[test]
    fn an_unknown_error_key_is_shown_verbatim_with_its_origin() {
        // Same contract as the reason and warning tables: a core newer than this driver says something
        // true rather than something invented.
        let r = SessionReport {
            errors: vec![("some.future_key".into(), "mechanism".into())],
            ..empty_report()
        };
        let out = render_report(&r);
        assert!(out.contains("some.future_key (from mechanism)"), "got:\n{out}");
    }

    #[test]
    fn an_error_after_the_session_started_is_listed_not_swallowed() {
        // A rejected in-flight command (an out-of-range set_multiplier) deliberately does not end the
        // session, so it must not become the headline - but it must not disappear either.
        let r = SessionReport {
            session_verdict: Some(("works".into(), "session.family_covered".into(), 1)),
            errors: vec![("time.bad_multiplier".into(), "core".into())],
            ..empty_report()
        };
        let out = render_report(&r);
        assert!(out.contains("WORKS"), "got:\n{out}");
        assert!(out.contains("  errors:"), "got:\n{out}");
        assert!(out.contains("outside the range"), "got:\n{out}");
    }

    #[test]
    fn uncovered_and_warnings_are_surfaced_unknown_key_verbatim() {
        let r = SessionReport {
            session_verdict: Some(("partial".into(), "session.family_partial".into(), 1)),
            uncovered: vec![(pid(1234), "KUSER_SHARED_DATA".into())],
            warnings: vec!["wait.object_waits_not_scaled".into(), "some.unknown_key".into()],
            ..empty_report()
        };
        let out = render_report(&r);
        assert!(out.contains("PARTIAL"), "got:\n{out}");
        assert!(out.contains("pid 1234: KUSER_SHARED_DATA"), "got:\n{out}");
        assert!(out.contains("waits on system objects are left real"), "got:\n{out}");
        // An unknown warning key is shown verbatim - we never invent an explanation.
        assert!(out.contains("some.unknown_key"), "got:\n{out}");
    }

    #[test]
    fn covered_and_observed_channels_are_shown_with_counts_per_pid() {
        let r = SessionReport {
            session_verdict: Some(("works".into(), "session.family_covered".into(), 1)),
            covered: vec![(pid(1234), "GetSystemTime".into(), 7)],
            observed: vec![(pid(1234), "WaitForSingleObject".into(), 1)],
            ..empty_report()
        };
        let out = render_report(&r);
        assert!(out.contains("covered channels"), "got:\n{out}");
        assert!(out.contains("pid 1234: GetSystemTime (7 calls)"), "got:\n{out}");
        assert!(out.contains("observed channels (hooked but left real)"), "got:\n{out}");
        // Singular reads correctly (1 call, not "1 calls").
        assert!(out.contains("pid 1234: WaitForSingleObject (1 call)"), "got:\n{out}");
    }

    #[test]
    fn target_exit_code_is_shown_as_the_apps_own() {
        // The wire has carried `ended.target_exit_code` all along and the GUI panel has shown it
        // since 7446a59 - the CLI report dropped it, so a plain run could not tell "the app failed
        // with code 3" from "we ended the session" (rule 6). Spelled out, because this report also
        // carries a verdict whose code means something else entirely (docs/08 section 8).
        let r = SessionReport {
            session_verdict: Some(("works".into(), "session.family_covered".into(), 1)),
            target_exit: Some(3),
            ..empty_report()
        };
        let out = render_report(&r);
        assert!(out.contains("the target closed itself with code 3"), "got:\n{out}");
    }

    #[test]
    fn a_target_that_did_not_close_itself_gets_no_exit_line() {
        // No exit code means the app did not close itself: a --ticks cutoff (it is still running),
        // a CDP session (we close our own instance), or a session that never started. Printing 0
        // there would state a result the session never observed (untouchable rule 4).
        let r = SessionReport {
            session_verdict: Some(("works".into(), "session.family_covered".into(), 1)),
            target_exit: None,
            ..empty_report()
        };
        let out = render_report(&r);
        assert!(!out.contains("closed itself"), "got:\n{out}");
        assert!(!out.contains("exited:"), "got:\n{out}");
    }

    #[test]
    fn a_crash_exit_code_carries_the_hex_form() {
        // GetExitCodeProcess yields a u32 the wire carries as an i32, so an access violation arrives
        // as -1073741819 - a number nobody recognises until it is written 0xC0000005.
        let r = SessionReport {
            session_verdict: Some(("works".into(), "session.family_covered".into(), 1)),
            target_exit: Some(-1073741819),
            ..empty_report()
        };
        let out = render_report(&r);
        assert!(out.contains("-1073741819 (0xC0000005)"), "got:\n{out}");
        assert!(out.contains("the target CRASHED"), "an access violation read as a program that closed itself:\n{out}");
        assert!(!out.contains("closed itself"), "got:\n{out}");
    }

    /// The codes a crash ends a program with, and the ones that only look like one (measured: a program
    /// stopped by an access violation under a session ended with 0xC0000005 and a verdict of works).
    #[test]
    fn a_crash_is_told_from_an_ordinary_exit_by_its_code() {
        for crash in [0xC000_0005u32, 0xC000_0409, 0xC000_00FD, 0xC000_0374, 0xC000_0142, 0xE06D_7363, 0xE043_4352, 0x8000_0003] {
            assert!(ended_by_crash(crash as i32), "0x{crash:08X} is a crash");
        }
        // Ctrl+C or a closed console, a program's own -1 and -2, and the ordinary codes.
        for exit in [0xC000_013Au32, 0xFFFF_FFFF, 0xFFFF_FFFE, 0, 1, 2, 259, 0x8000_0004, 0x4001_0004] {
            assert!(!ended_by_crash(exit as i32), "0x{exit:08X} is not a crash");
        }
        let ordinary = render_target_exit(1);
        assert!(ordinary.contains("closed itself with code 1"), "{ordinary}");
        let said = describe_warning("session.target_crashed");
        assert!(said.starts_with("the application crashed") && said.contains("without Chrono Mock"), "{said}");
        assert!(vanish_detail("target.crashed").starts_with("it crashed"));
    }

    #[test]
    fn cleanup_residue_is_reported_unknown_key_verbatim() {
        let r = SessionReport {
            session_verdict: Some(("works".into(), "chromium.contexts_covered".into(), 1)),
            residue: vec![
                "cleanup.chromium_profile_left".into(),
                "cleanup.chromium_process_left".into(),
                "cleanup.something_new".into(),
            ],
            cdp: true,
            ..empty_report()
        };
        let out = render_report(&r);
        assert!(out.contains("not fully cleaned up"), "got:\n{out}");
        assert!(out.contains("temporary Chromium profile"), "got:\n{out}");
        assert!(out.contains("cleanup.chromium_profile_left"), "got:\n{out}");
        assert!(out.contains("could not confirm that the browser it started had closed"), "got:\n{out}");
        assert!(out.contains("end it in Task Manager (cleanup.chromium_process_left)"), "got:\n{out}");
        // Same rule as warnings: a key we cannot name is still shown, never swallowed.
        assert!(out.contains("cleanup.something_new"), "got:\n{out}");
    }

    /// A registry value a start that never ran could not take away comes as residue, and the report says
    /// what it is where it would otherwise print the bare key.
    #[test]
    fn a_registry_value_left_by_a_start_that_never_ran_is_explained_as_residue() {
        let text = describe_residue("embedded.policy_value_left");
        assert!(text.contains("could not remove the WebView2 option"), "got: {text}");
        assert!(text.ends_with("(embedded.policy_value_left)"), "got: {text}");
        assert_eq!(text, describe_warning("embedded.policy_value_left"), "one account of it, wherever it is said");
    }

    #[test]
    fn a_watch_that_never_started_gets_its_own_line_and_leaves_the_verdict_alone() {
        // What this closes: an observed channel whose hook failed used to produce NO line at all -
        // not covered, not uncovered, absent - so the report read as complete while a watch it had
        // promised was simply not running. Proved by taking the install out and watching the channel
        // vanish from the report rather than appear as a gap.
        //
        // It must NOT land in `uncovered`, which is a verdict input: a watch that did not start says
        // nothing about whether the substitution took effect, and folding the two together would turn
        // a failed observer into a PARTIAL session. Hence the separate bucket and this fixture's WORKS
        // verdict, which has to survive.
        let r = SessionReport {
            session_verdict: Some(("works".into(), "session.family_covered".into(), 1)),
            covered: vec![(pid(7), "GetSystemTime".into(), 4)],
            unobserved: vec![(pid(7), "WaitOnAddress".into())],
            ..empty_report()
        };

        let text = render_report(&r);
        assert!(text.contains("WaitOnAddress"), "the channel must be named, got:\n{text}");
        assert!(text.contains("meant to watch"), "and named as a watch, not a gap, got:\n{text}");
        assert!(
            !text.contains("uncovered channels"),
            "it must not be reported as an uncovered channel, got:\n{text}"
        );
        assert!(text.contains("WORKS"), "the verdict is untouched by it, got:\n{text}");
        assert!(session_is_reliable(&r), "a failed watch is not an unreliable session");
    }

    #[test]
    fn channels_hooked_late_are_named_above_the_warning_that_explains_them() {
        // What this closes: the warning said "a time channel was only hooked once its module loaded" and
        // named none, while a runtime that loads winmm or ws2_32 brings several channels at once - so the
        // reader had every row of the report to guess from. The names come from the core, and the report
        // prints them under their own heading, before the warning that says what they cost.
        let r = SessionReport {
            session_verdict: Some(("works".into(), "session.family_covered".into(), 1)),
            covered: vec![(pid(7), "timeGetTime".into(), 12)],
            installed_late: vec![(pid(7), "timeGetTime".into())],
            warnings: vec!["coverage.channel_installed_late".into()],
            ..empty_report()
        };

        let text = render_report(&r);
        let heading = text.find("hooked only once their module loaded").expect("the heading must be printed");
        let named = text[heading..].find("timeGetTime").expect("and the channel named under it");
        let warning = text.find("(coverage.channel_installed_late)").expect("and the warning itself");
        assert!(heading + named < warning, "the names come before the warning that explains them, got:\n{text}");
        assert!(text.contains("floors"), "and say what they cost, got:\n{text}");
    }

    /// R5-WY11. A count that stopped at the hook's ceiling reads "at least", on its row and in the total of
    /// the heading, covered and observed alike - and an exact count beside it stays exact.
    #[test]
    fn a_count_at_the_ceiling_reads_at_least_on_its_row_and_in_the_total() {
        let r = SessionReport {
            session_verdict: Some(("works".into(), "session.family_covered".into(), 1)),
            covered: vec![(pid(1), "GetSystemTimeAsFileTime".into(), 1_048_576), (pid(1), "GetSystemTime".into(), 3)],
            observed: vec![(pid(1), "WaitForSingleObject".into(), 1_048_576)],
            capped: vec![(pid(1), "GetSystemTimeAsFileTime".into()), (pid(1), "WaitForSingleObject".into())],
            ..empty_report()
        };
        let text = render_report(&r);
        assert!(text.contains("GetSystemTimeAsFileTime (at least 1048576 calls)"), "got:\n{text}");
        assert!(text.contains("GetSystemTime (3 calls)"), "an exact count beside it stays exact, got:\n{text}");
        assert!(text.contains("WaitForSingleObject (at least 1048576 calls)"), "got:\n{text}");
        assert!(text.contains("with call counts, at least 1048579 calls in all"), "got:\n{text}");

        // No row at the ceiling, no "at least" anywhere.
        let exact = SessionReport { capped: vec![], ..r };
        let text = render_report(&exact);
        assert!(!text.contains("at least"), "got:\n{text}");
    }

    /// R5-P1, R5-D34. The sleep warning says how long the machine slept when the verdict carried it.
    #[test]
    fn the_sleep_warning_says_how_long_the_machine_slept() {
        let r = SessionReport {
            session_verdict: Some(("works".into(), "session.family_covered".into(), 1)),
            warnings: vec!["time.host_slept".into()],
            host_slept_ms: 28_800_000,
            ..empty_report()
        };
        let text = render_report(&r);
        assert!(text.contains("the computer slept for 8 h 0 min during the session"), "got:\n{text}");
        assert!(text.contains("(time.host_slept)"), "got:\n{text}");
        assert_eq!(sleep_label(45_000), "45 s");
        assert_eq!(sleep_label(125_000), "2 min 5 s");
        assert_eq!(sleep_label(3_660_000), "1 h 1 min");
        // Without the number the warning still explains itself.
        let bare = SessionReport { host_slept_ms: 0, ..r };
        assert!(render_report(&bare).contains("the computer slept during the session"));
    }

    /// R5-A9: each way a run is cut short has a line of its own - the idle limit too, which no test read
    /// while it was the catch-all of a match on strings - and a run that ended by itself has none.
    #[test]
    fn each_way_a_run_is_cut_short_says_its_own_why() {
        let lines = [CutShort::Timeout, CutShort::Idle, CutShort::CoreLost].map(|why| render_cut_short(Some(why)));
        assert!(lines[0].contains("the --timeout ceiling was reached"), "{}", lines[0]);
        assert!(lines[1].contains("the core went quiet and was stopped"), "{}", lines[1]);
        assert!(lines[2].contains("the core stopped before it closed the session"), "{}", lines[2]);
        assert_eq!(render_cut_short(None), "");
    }

    #[test]
    fn a_run_cut_short_says_so_above_its_numbers_and_is_never_cited_as_proof() {
        // The failure this closes, measured on a real target: a 30 s --timeout printed
        // `QueryPerformanceCounter (634)` for an application that went on to make more than a million
        // calls, and the report gave the reader nothing to distinguish that from a total. Worse, the
        // core emits the parent's verdict EARLY, so the cut run can carry a WORKS line - which is why
        // this fixture has one. Without the caveat the evidence file would have printed a clean WORKS
        // report over a sample from the session's first blink.
        let r = SessionReport {
            session_verdict: Some(("works".into(), "session.family_covered".into(), 1)),
            covered: vec![(pid(1), "QueryPerformanceCounter".into(), 634)],
            stopped_early: Some(CutShort::Timeout),
            ..empty_report()
        };

        let text = render_report(&r);
        assert!(text.contains("CUT SHORT"), "got:\n{text}");
        assert!(text.contains("FLOOR"), "the counts must be named as a floor, got:\n{text}");
        // Ahead of the numbers, not after them: a caveat read once the reader has taken the counts for
        // totals has arrived too late.
        let caveat = text.find("CUT SHORT").expect("caveat");
        let count = text.find("QueryPerformanceCounter").expect("count");
        assert!(caveat < count, "the caveat must come before the counts, got:\n{text}");

        let p = EvidenceParams {
            moment: "2038-01-19T03:14:07".into(),
            zone: "+00:00".into(),
            mode: "x60".into(),
            ..Default::default()
        };
        let out = render_evidence(&r, &p);
        assert!(
            out.starts_with("!! UNRELIABLE EVIDENCE"),
            "a cut run is not proof of anything, whatever verdict arrived first, got:\n{out}"
        );
        assert!(!session_is_reliable(&r));
    }

    /// R4-W3, the fixture shaped like the measured run: the core was killed two seconds in, so the only
    /// verdict is the parent's from the guard window and the counts are from that window too. The report
    /// said WORKS over them and the evidence file carried it with no banner.
    #[test]
    fn a_run_whose_core_stopped_before_it_closed_the_session_says_so_and_is_never_cited_as_proof() {
        let r = SessionReport {
            parent_verdict: Some(("works".into(), "coverage.time_channels_covered".into())),
            covered: vec![(pid(1), "GetSystemTimeAsFileTime".into(), 7)],
            stopped_early: Some(CutShort::CoreLost),
            ..empty_report()
        };

        let text = render_report(&r);
        assert!(text.contains("CUT SHORT - the core stopped before it closed the session"), "got:\n{text}");
        let caveat = text.find("CUT SHORT").expect("caveat");
        let verdict = text.find("WORKS").expect("verdict");
        assert!(caveat < verdict, "the caveat must come before the verdict it qualifies, got:\n{text}");

        let p = EvidenceParams {
            moment: "2030-06-15T12:00:00".into(),
            zone: "+00:00".into(),
            mode: "flow".into(),
            ..Default::default()
        };
        let out = render_evidence(&r, &p);
        assert!(out.starts_with("!! UNRELIABLE EVIDENCE"), "a session the core never closed is not proof, got:\n{out}");
    }

    #[test]
    fn session_timing_section_shows_reached_clock_and_elapsed() {
        let r = SessionReport {
            session_verdict: Some(("works".into(), "session.family_covered".into(), 1)),
            timing: Some(("2038-01-19 03:15:07".into(), 1500, 90000)),
            ..empty_report()
        };
        let out = render_report(&r);
        assert!(out.contains("session:  fake clock reached 2038-01-19 03:15:07"), "got:\n{out}");
        // 1.5s real mapped to 90s fake - the x60 acceleration is visible in the report.
        assert!(out.contains("real elapsed 1.5s, fake elapsed 90.0s"), "got:\n{out}");
    }
}
