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

use chrono_core::{Verdict, verdict_from_coverage};
use chrono_proto::{Command, Event, FollowedProcess, PROTOCOL_VERSION, TargetConsole};

use crate::cdp;
use crate::cdp_attach::ShimOrigin;
use crate::cdp_clock::shim_origin_from_state;
use crate::cdp_session::cdp_session;
use crate::cli::{CORE_VERSION, this_bitness};
use crate::embedded_bridge::{EmbeddedBridge, Launch};
use crate::events::{
    emit, emit_coverage, ended_clean, error_event, jump_error_key, named_process, state_event, state_event_from,
};
use crate::fingerprint::detect_runtime_warnings;
use crate::ledger::SessionLedger;
use crate::output::diag;
use crate::pe::is_windowed_program;
use crate::policy_session::PolicySession;
use crate::session_commands::{apply_command, JumpTo, SessionClock};
use crate::session_end::close_session;
use crate::start::{
    build_spec, hook_dll_path, map_prepare_error, moment_at, past_starter, read_start, reclaim_notice, startable,
    Start, target_environment, with_zone_warning,
};
use crate::vanish::{vanish_reason_key, with_target_exit};
use crate::wire::spawn_command_reader;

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
    let Start { id: start_id, target, time, force } = match read_start(&mut reader) {
        Ok(start) => start,
        Err(refusal) => {
            emit(&error_event(refusal.id, 1, refusal.key, "core"));
            if refusal.needs_ended {
                emit(&ended_clean());
            }
            return 1;
        }
    };
    let (target, starter) = past_starter(target);

    // A Chromium/Electron target takes the CDP mechanism (ADR-8/ADR-9): its time-dependent logic runs
    // in a sandboxed renderer the native hook cannot reach, and Chromium timers are QPC-based which
    // ADR-2 leaves real. We drive its own JS engine over the DevTools protocol instead, speaking this
    // same machine protocol, so the GUI and CLI consume it identically. `ready` was already emitted
    // (its bitness is this core's own - the driver skips the bitness gate for a Chromium target).
    if cdp::is_chromium_target(&target.path) {
        return cdp_session(start_id, target, starter.is_some(), time, reader);
    }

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

    let spec = match startable(&target).and_then(|()| build_spec(&time)) {
        Ok(s) => s,
        Err((code, key)) => {
            emit(&error_event(Some(start_id), code, key, "core"));
            emit(&ended_clean());
            return code;
        }
    };

    // The embedded-engine channel (docs/09): what makes an engine inside the application open a local
    // debugging port - a variable for Qt, the browser's own command line for WebView2 (ADR-33) - and the
    // discovery that uses it, never one without the other. Off under `--no-embedded`, and then the
    // environment is inherited untouched and nothing is written.
    // The core's own token decides two things: whether the application it starts is elevated too (it
    // inherits the token), and whether the tester's request to reach its pages through the machine
    // registry can be met (docs/09 section 12.19). The value is written HERE, before the launch, because
    // an engine reads it the moment it is created - and `policy` takes it away again on every way out.
    let elevated = chrono_mech::process_elevated(std::process::id()) == Some(true);
    let mut policy = PolicySession::start(&target, elevated);
    let mut launch = Launch::for_target(&target, elevated);
    launch.note_policy(&policy);

    // Detect the target's runtime up front (static, no QPC hook, no process inspection) so the first
    // coverage can warn that its monotonic/elapsed clocks stand on QPC and do not scale - the failure a
    // Python/.NET/Java timer hits under a fast clock (B1, ADR-2). When --scale-qpc is on, this instead
    // cautions about render distortion (A2), since the QPC axis now scales.
    let mut runtime_warnings = detect_runtime_warnings(std::path::Path::new(&target.path), spec.scale_qpc);
    // The Gecko sandbox (ADR-28), said from the same function the dry run asks, after the starter skipped.
    let gecko = crate::gecko::warning(std::path::Path::new(&target.path), target.gecko_sandbox, crate::gecko::pages_unsandboxed_by_tester());
    let restarts_without_admin = crate::gecko::restarts_without_admin(std::path::Path::new(&target.path), &target.args, elevated);
    let admin = restarts_without_admin.then_some(crate::gecko::KEY_RESTARTS_WITHOUT_ADMIN);
    let script = crate::powershell::warning(std::path::Path::new(&target.path), spec.scale_duration);
    runtime_warnings.extend(starter.into_iter().chain(gecko).chain(admin).chain(script).map(str::to_string));
    let env = target_environment(&launch, &target.path, spec.moment.tz_bias_min, target.gecko_sandbox, &mut runtime_warnings);
    let m_target = chrono_mech::Target {
        path: &target.path,
        args: &target.args,
        cwd: target.cwd.as_deref(),
        env: &env,
        stdio: chrono_mech::TargetStdio::choose(
            target.console == TargetConsole::New,
            is_windowed_program(std::path::Path::new(&target.path)),
        ),
        script: crate::powershell::script_start(&target),
    };

    // What the registry step already knows, and the tester is owed before the application runs.
    runtime_warnings.extend(policy.start_keys().iter().cloned());

    // Asked while nothing runs yet: what stands between the start and `run_session` holds back the first
    // look at the processes the application starts.
    let folder = crate::own_path::real_folder(std::path::Path::new(&target.path));
    let folders = chrono_mech::ApplicationFolders::of(folder.as_deref());

    match chrono_mech::prepare(&spec, &m_target, launch.engine, &hook) {
        Ok(mut prepared) => {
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
            emit_coverage(prepared.session.pid, &prepared.coverage, &with_zone_warning(runtime_warnings, prepared.session.zone_unnamed_for_icu()));
            let mut ledger = SessionLedger::new(verdict);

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
                prepared.session.end();
                emit(&with_target_exit(policy.ended_before_running(), target_exit));
                return 12;
            }

            let reason_key = match verdict {
                Verdict::Works => "coverage.time_channels_covered",
                Verdict::Partial => "coverage.time_channels_partial",
                Verdict::Fails => "coverage.time_channels_uncovered",
                Verdict::Undetermined => "coverage.undetermined",
            };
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
                reason_key: reason_key.into(),
                left_running,
                family_search_incomplete,
            });
            if refuse {
                prepared.session.end();
                emit(&policy.ended_before_running());
                return verdict.exit_code();
            }
            ledger.outside = Some(prepared.session.outside_starts(folders));
            // Enter the running session: heartbeat, answer queries, end on command,
            // EOF, or target exit.
            run_session(prepared.session, ledger, reader, &launch, spec.scale_duration, policy)
        }
        Err(e) => {
            let (code, key, origin, detail) = map_prepare_error(e);
            emit(&error_event(Some(start_id), code, key, origin));
            // Human-side detail on stderr (never on the protocol stdout).
            diag!("chrono core: {detail}");
            emit(&policy.ended_before_running());
            code
        }
    }
}

/// The host's clock now, as the origin a page is shimmed from.
fn host_origin(session: &chrono_mech::Session, scale_duration: bool) -> ShimOrigin {
    shim_origin_from_state(&session.state(), scale_duration)
}

/// Drive a running session: emit a ~1 s `state` heartbeat, answer `query`, and stop
/// on `end`, on stdin EOF, or when the target exits. Returns the verdict's exit code.
///
/// `ledger` starts from the launched process's verdict, holding the children the guard window already
/// named: the hook's ring names each child once.
pub(crate) fn run_session(
    mut session: chrono_mech::Session,
    mut ledger: SessionLedger,
    reader: BufReader<std::io::Stdin>,
    launch: &Launch,
    scale_duration: bool,
    policy: PolicySession,
) -> i32 {
    // A reader thread turns stdin lines into commands so the main thread can beat the
    // heartbeat and watch the target without blocking on read_line.
    let rx = spawn_command_reader(reader);

    // Report any child that already joined during the guard window, before the first
    // heartbeat, so a fast child does not wait a whole second to appear.
    ledger.poll(&mut session);
    // The bridge to the pages inside the application (docs/09 section 12): looks for an engine's
    // debugging port in the family from here on, inert when the channel is off. Its pages go on the
    // session's zone, the one the hook hands the rest of the application.
    let mut bridge = EmbeddedBridge::start(launch, ledger.family(session.pid), scale_duration, session.state().tz_bias);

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
        match rx.recv_timeout(wait) {
            Ok(Command::End { .. }) => break,
            Ok(cmd) => {
                if apply_command(&mut NativeClock { session: &mut session, bridge: &mut bridge }, cmd) {
                    ledger.note_clock_moved(session.absolute_dues_total());
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {} // the tick below handles it
            Err(mpsc::RecvTimeoutError::Disconnected) => break, // stdin closed
        }

        let now = Instant::now();
        if now >= child_deadline {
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
            let st = session.state();
            ledger.sample(&st);
            if let Some(slept) = ledger.host_slept_news(&st) {
                emit(&slept);
            }
            emit(&state_event_from(&st));
            // The session lasts for the family on its clock, not for the process it launched: a
            // launcher ends on purpose and leaves the application running (ADR-16). Asked before the
            // window, because asking refreshes the watch the window question reads its members from.
            let family_alive = session.family_alive();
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
    // and left a helper running - and a crash is what the tester has to hear. `None` while it still runs.
    let target_exit = session.exit_code();
    close_session(session, ledger, bridge, policy, target_exit)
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
        self.session.set_multiplier(multiplier);
        // The host first (it is the source of truth), then its new clock to the pages.
        self.bridge.set_multiplier(host_origin(self.session, self.bridge.scale_duration()));
        true
    }

    /// A step resolves in the mechanism, which re-anchors under one clock read. A moment goes through
    /// the gate a start goes through.
    fn jump(&mut self, to: &JumpTo<'_>) -> Result<bool, &'static str> {
        match to {
            JumpTo::Step(step) => self.session.jump_step(step).map_err(jump_error_key)?,
            JumpTo::At { local, bias } => {
                let at = moment_at(local, *bias, self.session.tz_bias())?;
                self.session.jump(at);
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
        let body = &rest[..rest.find("\n}\n").expect("the function ends at a closing brace in column 0")];
        assert!(
            !body.contains("ended_clean()"),
            "an end after the registry step said ended_clean(): use policy.ended_before_running(), which says a value that is still set"
        );
        assert_eq!(
            body.matches("policy.ended_before_running()").count(),
            3,
            "the vanished, refused and unprepared ends each ask the registry step for the account"
        );
    }

    /// The folders are named before the application is started. The first look at the processes it starts is
    /// in `run_session`, and a short one is gone by the time a late look comes. That shows on a busy machine
    /// only, which no test can order, so this reads the source.
    #[test]
    fn the_folders_are_named_before_the_application_is_started() {
        let named_first = |code: &str| {
            let named = code.find("ApplicationFolders::of(");
            named.zip(code.find("chrono_mech::prepare(")).is_some_and(|(named, start)| named < start)
        };
        let source = include_str!("core.rs");
        let code = &source[..source.find("#[cfg(test)]").expect("the tests follow the code")];
        assert!(named_first(code), "the folders are asked for after the start, where they hold back the first look at the children");
        assert!(!named_first("chrono_mech::prepare(); ApplicationFolders::of()"), "the canary: the order this is here for");
    }
}
