//! `chrono __core`: the hidden core mode, which starts a native session and drives it.
//!
//! Reads commands off stdin, drives the session, emits protocol events. With the modules it is made
//! of (`start`, `ledger`, `vanish`, `session_end`) it is the part of this crate that can crash someone
//! else's process - the driver, the calculator and the report never touch the target.
//!
//! The verdict it emits comes from the logical core, not from here: the mechanism collects the
//! evidence and `chrono_core` judges it, which is what keeps untouchable rule 4 checkable.

use std::io::BufReader;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use chrono_core::{Coverage, SessionSpec, Verdict, verdict_from_coverage};
use chrono_mech::services::ServicesInSession;
use chrono_mech::{PrepareError, Prepared, SharedClock};
use chrono_proto::{Command, Event, FollowedProcess, PROTOCOL_VERSION, TargetConsole, TargetSpec};

use crate::attached;
use crate::cdp;
use crate::cdp_attach::ShimOrigin;
use crate::cdp_clock::shim_origin_from_state;
use crate::cdp_session::cdp_session;
use crate::cli::{CORE_VERSION, this_bitness};
use crate::embedded_bridge::{EmbeddedBridge, Launch};
use crate::events::{
    emit, emit_coverage, ended_after_launch, ended_clean, error_event, jump_error_key, named_process, state_event,
    state_event_from, with_residue,
};
use crate::fingerprint::detect_runtime_warnings;
use crate::ledger::SessionLedger;
use crate::output::diag;
use crate::pe::is_windowed_program;
use crate::policy_session::PolicySession;
use crate::session_commands::{apply_command, JumpTo, SessionClock};
use crate::services::SessionServices;
use crate::session_end::close_session;
use crate::start::{
    build_spec, hook_dll_path, map_prepare_error, moment_at, past_starter, read_start, reclaim_notice, startable,
    Start, target_environment, with_zone_warning,
};
use crate::vanish::{vanish_reason_key, with_target_exit};
use crate::wire::Commands;

pub(crate) fn core_mode() -> i32 {
    // Handshake first - before reading any command - so a client can verify `protocol` and
    // `bitness` before it sends `start` (docs/08 section 3). Emitting `ready` ahead of the read also
    // makes the protocol deadlock-proof: a client may gate on `ready` or send `start` first, both work.
    emit(&Event::Ready {
        v: PROTOCOL_VERSION,
        protocol: PROTOCOL_VERSION,
        core_version: CORE_VERSION.into(),
        bitness: this_bitness().into(),
        capabilities: vec![],
    });

    // Read the first command (`start`) from a reader we hand to the session loop
    // afterwards, so it can keep reading subsequent commands (query, end).
    let mut reader = BufReader::new(std::io::stdin());
    let mut start = match read_start(&mut reader) {
        Ok(start) => start,
        Err(refusal) => {
            emit(&error_event(refusal.id, 1, refusal.key, "core"));
            if refusal.needs_ended {
                emit(&ended_clean());
            }
            return 1;
        }
    };
    let starter = match start.target.running {
        Some(running) => {
            attached::as_it_runs(&mut start.target, running);
            None
        }
        None => past_starter(&mut start.target),
    };

    // A Chromium/Electron target takes the CDP mechanism (ADR-8/ADR-9): its time-dependent logic runs
    // in a sandboxed renderer the native hook cannot reach, and Chromium timers are QPC-based which
    // ADR-2 leaves real. We drive its own JS engine over the DevTools protocol instead, speaking this
    // same machine protocol, so the GUI and CLI consume it identically. `ready` was already emitted
    // (its bitness is this core's own - the driver skips the bitness gate for a Chromium target).
    if cdp::is_chromium_target(&start.target.path) {
        if start.target.running.is_some() {
            return refused(start.id, 2, attached::KEY_CHROMIUM);
        }
        if start.services.is_some() {
            return refused(start.id, 2, crate::service_keys::KEY_CHROMIUM);
        }
        return cdp_session(start.id, start.target, starter.is_some(), start.time, reader);
    }
    native_session(start, starter, reader)
}

/// The answer to a start that no session came of: why, and that nothing is left running. Returns `code`.
fn refused(start_id: u64, code: i32, key: &'static str) -> i32 {
    emit(&error_event(Some(start_id), code, key, "core"));
    emit(&ended_clean());
    code
}

/// What is known of a native session before its clock starts, and what it needs once it runs.
struct Opening {
    start_id: u64,
    force: bool,
    spec: SessionSpec,
    launch: Launch,
    policy: PolicySession,
    /// What is known about the target already, said in the first coverage.
    warnings: Vec<String>,
    folders: chrono_mech::ApplicationFolders,
    restarts_without_admin: bool,
    services: SessionServices,
}

/// Start a session of the hook, on a program it starts or on one that is running, and drive it to its end.
/// `starter` says that the target is started in the place of an installer's starter.
fn native_session(start: Start, starter: Option<&'static str>, reader: BufReader<std::io::Stdin>) -> i32 {
    let services_alone = start.of_services_alone();
    let Start { id: start_id, target, time, force, services } = start;
    // Prepare and start the session (Stage 2: real injection of one wall channel).
    let hook = match hook_dll_path() {
        Some(p) => p,
        None => {
            emit(&error_event(Some(start_id), 3, "core.hook_dll_missing", "core"));
            // Human-side detail on stderr (never on the protocol stdout), naming the folder we looked
            // in. For a portable tool unpacked anywhere, WHERE we looked is the actionable half.
            let looked_in = crate::own_path::own_exe()
                .ok()
                .and_then(|e| e.parent().map(|d| d.display().to_string()))
                .unwrap_or_else(|| "the folder holding chrono.exe".into());
            diag!("chrono core: chrono_hook.dll not found in {looked_in} - this installation is incomplete");
            emit(&ended_clean());
            return 3;
        }
    };

    let startable = if services_alone { Ok(()) } else { startable(&target) };
    let spec = match startable.and_then(|()| build_spec(&time)) {
        Ok(s) => s,
        Err((code, key)) => return refused(start_id, code, key),
    };
    let mut commands = Commands::of(reader);

    // The embedded-engine channel (docs/09): what makes an engine inside the application open a local
    // debugging port - a variable for Qt, the browser's own command line for WebView2 (ADR-33) - and the
    // discovery that uses it, never one without the other. Off under `--no-embedded`, and then the
    // environment is inherited untouched and nothing is written.
    // The core's own token decides two things: whether the application it starts is elevated too (it
    // inherits the token), and whether the tester's request to reach its pages through the machine
    // registry can be met (docs/09 section 12.19). The value is written HERE, before the launch, because
    // an engine reads it the moment it is created - and `policy` takes it away again on every way out.
    // A program that is running already has a token of its own.
    let whose_token = target.running.map_or_else(std::process::id, |running| running.pid);
    let elevated = chrono_mech::process_elevated(whose_token) == Some(true);
    let mut launch = Launch::for_target(&target, elevated);
    // The services go in first: the program beside them may ask them for something as soon as it runs
    // (ADR-40). They are given back on every way out from here on.
    let taken = services.map(|asked| SessionServices::take_in(&asked, (&spec, launch.engine), &hook, &mut commands));
    let (clock, services) = match taken.transpose() {
        Ok(taken) => taken.unzip(),
        Err(why) => {
            emit(&error_event(Some(start_id), why.code, why.key, "core"));
            emit(&ended_after_launch(why.residue));
            return why.code;
        }
    };
    let services = services.unwrap_or_default();
    let policy = PolicySession::start(&target, elevated);
    launch.note_policy(&policy);

    let program = std::path::Path::new(&target.path);
    let restarts_without_admin =
        target.running.is_none() && crate::gecko::restarts_without_admin(program, &target.args, elevated);
    let mut warnings = if services_alone { Vec::new() } else { known_of_program(&target, &spec, starter) };
    warnings.extend(restarts_without_admin.then(|| crate::gecko::KEY_RESTARTS_WITHOUT_ADMIN.to_string()));
    // What the registry step already knows, and the tester is owed before the application runs.
    warnings.extend(policy.start_keys().iter().cloned());

    // Asked while nothing runs yet: what stands between the start and `run_session` holds back the first
    // look at the processes the application starts.
    let folder = crate::own_path::real_folder(program);
    let folders = chrono_mech::ApplicationFolders::of(folder.as_deref());

    let begun = begin(&target, &spec, &launch, &hook, clock.zip(services.inside()), &mut warnings);
    let mut opening = Opening { start_id, force, spec, launch, policy, warnings, folders, restarts_without_admin, services };
    match begun {
        Ok(prepared) => opened(opening, prepared, commands),
        Err(e) => {
            let (code, key, origin, detail) = map_prepare_error(e);
            emit(&error_event(Some(start_id), code, key, origin));
            // Human-side detail on stderr (never on the protocol stdout).
            diag!("chrono core: {detail}");
            let not_back = opening.services.give_back(None);
            emit(&with_residue(opening.policy.ended_before_running(), not_back));
            code
        }
    }
}

/// What can be told of a program from its file, said in the first coverage.
fn known_of_program(target: &TargetSpec, spec: &SessionSpec, starter: Option<&'static str>) -> Vec<String> {
    let program = std::path::Path::new(&target.path);
    // Detect the target's runtime up front (static, no QPC hook, no process inspection) so the first
    // coverage can warn that its monotonic/elapsed clocks stand on QPC and do not scale - the failure a
    // Python/.NET/Java timer hits under a fast clock (B1, ADR-2). When --scale-qpc is on, this instead
    // cautions about render distortion (A2), since the QPC axis now scales.
    let mut warnings = detect_runtime_warnings(program, spec.scale_qpc);
    // The Gecko sandbox (ADR-28), said from the same function the dry run asks, after the starter skipped.
    let gecko = crate::gecko::warning(program, target.gecko_sandbox, crate::gecko::pages_unsandboxed_by_tester());
    let script = crate::powershell::warning(program, spec.scale_duration, spec.scale_waits);
    warnings.extend(starter.into_iter().chain(gecko).chain(script).map(str::to_string));
    warnings
}

/// Put the target on the session's clock: start it, or join it when it runs already. `beside` is the clock
/// the services of the session are on, and the services. Without a target the session is of them alone.
fn begin(
    target: &TargetSpec,
    spec: &SessionSpec,
    launch: &Launch,
    hook: &std::path::Path,
    beside: Option<(SharedClock, &ServicesInSession)>,
    warnings: &mut Vec<String>,
) -> Result<Prepared, PrepareError> {
    if let Some(running) = target.running {
        let who = chrono_mech::Running { pid: running.pid, created: running.created };
        return match beside {
            Some((clock, _)) => chrono_mech::attach_on(clock, spec, who, hook),
            None => chrono_mech::attach(spec, who, launch.engine, hook),
        };
    }
    let beside = match beside {
        Some((clock, services)) if target.path.is_empty() => {
            return chrono_mech::services::of_services_alone(clock, spec, services);
        }
        other => other,
    };
    let env = target_environment(launch, &target.path, spec.moment.tz_bias_min, target.gecko_sandbox, warnings);
    let target = chrono_mech::Target {
        path: &target.path,
        args: &target.args,
        cwd: target.cwd.as_deref(),
        env: &env,
        stdio: chrono_mech::TargetStdio::choose(
            target.console == TargetConsole::New,
            is_windowed_program(std::path::Path::new(&target.path)),
        ),
        script: crate::powershell::script_start(target),
    };
    match beside {
        Some((clock, _)) => chrono_mech::prepare_on(clock, spec, &target, hook),
        None => chrono_mech::prepare(spec, &target, launch.engine, hook),
    }
}

/// Give the opening verdict on a target that is on the clock, and go on with the session, unless the target
/// is gone already or the verdict refuses it.
fn opened(opening: Opening, mut prepared: Prepared, commands: Commands) -> i32 {
    let Opening { start_id, force, spec, launch, mut policy, warnings, folders, restarts_without_admin, mut services } = opening;
    // Surface a takeover of a previous session's control block so it is not silent, saying how
    // that session had ended (R4-D19). Human diagnostic on stderr, never on the protocol stdout.
    if let Some(notice) = reclaim_notice(prepared.reclaimed) {
        diag!("{notice}");
    }
    // The job the target was started in, when something about it went wrong (R4-S1).
    if let Some(note) = &prepared.start_job_note {
        diag!("chrono core: {note}");
    }
    let verdict = verdict_from_coverage(&prepared.coverage);
    // The parent's own coverage (its pid). Children that join later report
    // separately from run_session, each with its own pid and counts.
    emit_coverage(prepared.session.pid, &prepared.coverage, &with_zone_warning(warnings, prepared.session.clock().zone_unnamed_for_icu()));
    let mut ledger = SessionLedger::new(verdict);
    ledger.uncovered_children.append(&mut prepared.running_before);

    // Single-instance vanish (ADR-4): the target exited within the guard
    // window right after injection. Report it honestly with exit 12 rather
    // than trusting the install bits into a false verdict. A target that exited leaving a
    // process on the session clock running is a launcher, not a vanish: the session goes on
    // for that process (ADR-16). A family of console programs that ended there did its work
    // quickly, and its session ends the way any other does (2026-10-27).
    if let Some(lived_ms) = prepared.vanished_lived_ms
        && !prepared.session.family_alive()
        && let Some(reason_key) = vanish_reason_key(&mut prepared.session, &mut ledger, restarts_without_admin)
    {
        emit(&Event::Vanished {
            v: PROTOCOL_VERSION,
            pid: prepared.session.pid,
            reason_key: reason_key.into(),
            lived_ms,
        });
        // The target ended on its own, so `ended` carries its code, as it does for a session that
        // ran: a crash said without the code it ended with cannot be looked up.
        let target_exit = prepared.session.exit_code();
        let not_back = services.give_back(Some(prepared.session.clock()));
        prepared.session.end();
        emit(&with_residue(with_target_exit(policy.ended_before_running(), target_exit), not_back));
        return 12;
    }

    // The refusal the README promises: a verdict of `fails` means the target read time and saw
    // the REAL clock, so leaving it running produces evidence about a session that never
    // happened - worse than not launching at all. The verdict cannot precede the launch (the
    // only source of truth is a reading from inside the running process), so what is guaranteed
    // is that the tester learns the truth before working in that application, not that a doomed
    // launch never happens. `force` overrides and keeps the session, which every surface then
    // marks unreliable through the verdict it carries.
    let refuse = verdict == Verdict::Fails && !force;
    // The family is ended BEFORE the verdict goes out, so the verdict can name what is still
    // running, and say when it could not look for all of it (R4-S5).
    let (left_running, family_search_incomplete) =
        if refuse { end_refused_family(&prepared.session) } else { (Vec::new(), false) };
    if refuse {
        // The session is over, so the value goes now. How that went is kept, and `ended` below says
        // a value that could not be taken away: it is still on the machine.
        let _ = policy.finish();
    }
    emit(&Event::Verdict {
        v: PROTOCOL_VERSION,
        id: Some(start_id),
        verdict: verdict.wire().into(),
        refuse_start: refuse,
        reason_key: opening_reason_key(verdict, &prepared.coverage).into(),
        left_running,
        family_search_incomplete,
    });
    if refuse {
        let not_back = services.give_back(Some(prepared.session.clock()));
        prepared.session.end();
        emit(&with_residue(policy.ended_before_running(), not_back));
        return verdict.exit_code();
    }
    ledger.outside = Some(prepared.session.outside_starts(folders));
    // Enter the running session: heartbeat, answer queries, end on command,
    // EOF, or target exit.
    run_session(prepared.session, ledger, commands, &launch, spec.scale_duration, policy, services)
}

/// Why the opening verdict on the target is what it is.
fn opening_reason_key(verdict: Verdict, coverage: &Coverage) -> &'static str {
    match verdict {
        Verdict::Works => "coverage.time_channels_covered",
        Verdict::Partial if coverage.covered_since_joined() => attached::KEY_COVERED_SINCE_JOINED,
        Verdict::Partial => "coverage.time_channels_partial",
        Verdict::Fails => "coverage.time_channels_uncovered",
        Verdict::Undetermined => "coverage.undetermined",
    }
}

/// The host's clock now, as the origin a page is shimmed from.
fn host_origin(session: &chrono_mech::Session, scale_duration: bool) -> ShimOrigin {
    shim_origin_from_state(&session.clock().state(), scale_duration)
}

/// Drive a running session: emit a ~1 s `state` heartbeat, answer `query`, and stop
/// on `end`, on stdin EOF, or when the target exits. Returns the verdict's exit code.
///
/// `ledger` starts from the launched process's verdict, holding the children the guard window already
/// named: the hook's ring names each child once.
pub(crate) fn run_session(
    mut session: chrono_mech::Session,
    mut ledger: SessionLedger,
    // Read by a thread of their own, so this one can beat the heartbeat and watch the target.
    mut commands: Commands,
    launch: &Launch,
    scale_duration: bool,
    policy: PolicySession,
    mut services: SessionServices,
) -> i32 {
    // Report any child that already joined during the guard window, before the first
    // heartbeat, so a fast child does not wait a whole second to appear.
    ledger.poll(&mut session);
    // The bridge to the pages inside the application (docs/09 section 12): looks for an engine's
    // debugging port in the family from here on, inert when the channel is off. Its pages go on the
    // session's zone, the one the hook hands the rest of the application.
    let mut bridge = EmbeddedBridge::start(launch, ledger.family(session.pid), scale_duration, session.clock().state().tz_bias);

    let heartbeat = Duration::from_secs(1);
    // Children are polled faster than the heartbeat. A child publishes its evidence in a section
    // that only its own handle keeps alive, so a child shorter-lived than the poll interval takes
    // that evidence with it - and installers, the case ADR-3 exists for, spawn exactly such short
    // helpers. A tenth of a second narrows the window without touching the protocol's once-a-second
    // heartbeat (the section walk is a few memory reads, not I/O).
    let child_poll = Duration::from_millis(100);
    let mut deadline = Instant::now() + heartbeat;
    let mut child_deadline = Instant::now() + child_poll;

    loop {
        // Both deadlines are also checked after handling a command, not only when the wait times out.
        // With commands arriving back to back, `wait` is zero and recv_timeout keeps returning a command
        // rather than a timeout - so `state` stopped being emitted for as long as the client kept
        // talking, and the GUI's idle watchdog would call a perfectly healthy core unresponsive.
        let wait = deadline.min(child_deadline).saturating_duration_since(Instant::now());
        match commands.next(wait) {
            Ok(Command::End { .. }) => break,
            Ok(cmd) => {
                apply_command(&mut NativeClock { session: &mut session, bridge: &mut bridge }, cmd);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {} // the tick below handles it
            Err(mpsc::RecvTimeoutError::Disconnected) => break, // stdin closed
        }

        let now = Instant::now();
        if now >= child_deadline {
            services.look(session.clock());
            ledger.poll(&mut session);
            let family = ledger.family(session.pid);
            bridge.family(family.iter().copied());
            bridge.look_for_webview2(&ledger.hosts(session.pid));
            bridge.look_for_webview2_beyond_the_hook(&ledger.uncovered_children, session.gave_engine_switches());
            // The engine of an elevated host is started by a service, so the hook never sees it: the
            // process tree is where it shows (docs/09 section 12.19).
            let named = bridge.follow_host_tree(&family);
            ledger.adopt_unhooked(named, bridge.tree_pids());
            child_deadline = now + child_poll;
        }
        // Every turn, from the host's clock as it stands now - a page shimmed this turn starts on
        // the same clock as the host. Bounded by the bridge's own budgets (10 ms per engine socket).
        if bridge.is_active() {
            bridge.pump(host_origin(&session, scale_duration));
        }
        // The heartbeat keeps its own once-a-second cadence: `state` and the liveness check stay
        // exactly as often as the protocol says, whatever else the loop is doing.
        if now >= deadline {
            let st = session.clock().state();
            ledger.sample(&st);
            if let Some(slept) = ledger.host_slept_news(&st) {
                emit(&slept);
            }
            emit(&state_event_from(&st));
            // The session lasts for the family on its clock, not for the process it launched: a
            // launcher ends on purpose and leaves the application running (ADR-16). Asked before the
            // window, because asking refreshes the watch the window question reads its members from.
            // Services alone are no family: one that stops may be started again, and is waited for.
            let family_alive = session.family_alive() || (session.is_of_services() && services.may_go_on());
            ledger.look_for_window(&session);
            ledger.look_outside(&session);
            if !family_alive {
                ledger.note_family_ended(&session);
                break;
            }
            bridge.request_counts();
            bridge.resync(shim_origin_from_state(&st, scale_duration));

            deadline = now + heartbeat;
        }
    }

    // The exit code is the launched process's, the one the tester named, read whatever ended the session:
    // the family's end, a Stop or a closed stdin. A launched process that ended while a process it started
    // kept the session going ended on its own all the same - a launcher, or an application that crashed
    // and left a helper running - and a crash is what the tester has to hear. `None` while it still runs,
    // and for services alone, whose own news say how each of them ended.
    let target_exit = if session.is_of_services() { None } else { session.exit_code() };
    close_session(session, ledger, bridge, policy, services, target_exit)
}

/// The native session's clock, as the commands see it (R5-A3): the hooked family's clock, with the
/// pages of an engine inside the application put on it after every move (docs/09 section 12). Every
/// applied move is noted, for the timers that were pending when the clock moved (R5-D2).
struct NativeClock<'a> {
    session: &'a mut chrono_mech::Session,
    bridge: &'a mut EmbeddedBridge,
}

impl SessionClock for NativeClock<'_> {
    fn state_event(&self) -> Event {
        state_event(self.session)
    }

    fn set_multiplier(&mut self, multiplier: i64) -> bool {
        self.session.clock().set_multiplier(multiplier);
        // The host first (it is the source of truth), then its new clock to the pages.
        self.bridge.set_multiplier(host_origin(self.session, self.bridge.scale_duration()));
        true
    }

    /// A step resolves in the mechanism, which re-anchors under one clock read. A moment goes through
    /// the gate a start goes through.
    fn jump(&mut self, to: &JumpTo<'_>) -> Result<bool, &'static str> {
        match to {
            JumpTo::Step(step) => self.session.clock().jump_step(step).map_err(jump_error_key)?,
            JumpTo::At { local, bias } => {
                let at = moment_at(local, *bias, self.session.clock().tz_bias())?;
                self.session.clock().jump(at);
            }
        }
        self.bridge.jump(host_origin(self.session, self.bridge.scale_duration()));
        Ok(true)
    }
}

/// End the application a refusal will not let run, with everything it started (R4-S5), and name what
/// is still running afterwards for the verdict, with whether the family could be looked for in full. Why
/// it could not goes to stderr, where the other human-side details of a start go - the verdict carries
/// the fact, so the report and the window cannot claim the whole application was ended.
fn end_refused_family(session: &chrono_mech::Session) -> (Vec<FollowedProcess>, bool) {
    let end = session.terminate_family();
    if let Some(why) = &end.incomplete {
        diag!("chrono core: {why}");
    }
    let left = end.left_running.iter().map(|m| named_process(m.pid, m.image.as_deref())).collect();
    (left, end.incomplete.is_some())
}

#[cfg(test)]
mod tests {
    /// Every way a start can end once the registry step has run says what became of the value it wrote. The
    /// three ends that follow it - a vanished target, a refusal, a start that could not be prepared - are one
    /// line each, and a line that said `ended_clean()` would let a value that could not be removed go
    /// without a word. The unit tests cover the account itself and not that each end asks for it, and
    /// reaching an end with a value that cannot be removed takes a real elevated session, so this reads
    /// the source. The count is a canary: a body that lost its ends would pass the first assertion alone.
    #[test]
    fn no_start_ends_clean_once_the_registry_step_has_run() {
        let source = include_str!("core.rs");
        let from = source.find("PolicySession::start(&target").expect("the registry step is where the guard starts");
        let rest = &source[from..];
        let body = &rest[..rest.find("fn run_session(").expect("the session runs once the start is over")];
        assert!(
            !body.contains("ended_clean()"),
            "an end after the registry step said ended_clean(): use policy.ended_before_running(), which says a value that is still set"
        );
        assert_eq!(
            body.matches("policy.ended_before_running()").count(),
            3,
            "the vanished, refused and unprepared ends each ask the registry step for the account"
        );
        // And the same three say what could not be put back of the services (ADR-40).
        assert_eq!(body.matches("services.give_back(").count(), 3, "each of the three gives the services back");
        assert_eq!(body.matches("emit(&with_residue(").count(), 3, "and says what is not as it was");
    }

    /// The folders are named before the application is started. The first look at the processes it starts is
    /// in `run_session`, and a short one is gone by the time a late look comes. That shows on a busy machine
    /// only, which no test can order, so this reads the source.
    #[test]
    fn the_folders_are_named_before_the_application_is_started() {
        let named_first = |code: &str| {
            let named = code.find("ApplicationFolders::of(");
            named.zip(code.find("= begin(")).is_some_and(|(named, start)| named < start)
        };
        let source = include_str!("core.rs");
        let code = &source[..source.find("#[cfg(test)]").expect("the tests follow the code")];
        assert_eq!(code.matches("= begin(").count(), 1, "the target is started in one place");
        assert!(named_first(code), "the folders are asked for after the start, where they hold back the first look at the children");
        assert!(!named_first("let begun = begin(); ApplicationFolders::of()"), "the canary: the order this is here for");
    }
}
