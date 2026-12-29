//! What the opening `start` asks for, turned into what the mechanism layer takes: the command read and refused,
//! the program behind a starter, the session's moment and zone, the target's environment, the hook's file, and the
//! exit code and key of a start that could not be prepared.

use std::io::BufRead;

use chrono_core::{Moment, SessionSpec};
use chrono_proto::{Command, parse_command, PROTOCOL_VERSION, ServicesSpec, TargetSpec, TimeSpec};

use crate::embedded_bridge::Launch;
use crate::events::{moment_error_key, start_time_mode};
use crate::output::diag;
use crate::wire::read_protocol_line;

/// The exit code of a start refused because another session is running (`session.already_active`,
/// docs/08 section 8, R5-D15). The driver passes it through like every other code in its table.
pub(crate) const SESSION_BUSY_EXIT: i32 = 7;

/// The keys of the refusals that owe no `ended`, because no session was begun - the only answers a core
/// gives without an `ended` after them. The driver reads a missing `ended` after any other error as a
/// session the core left open (`run::collect`), so this list is what tells the two apart, and
/// `the_refusals_that_owe_no_ended_are_exactly_the_listed_ones` holds it to `read_start` both ways.
pub(crate) const REFUSALS_WITHOUT_ENDED: [&str; 4] =
    ["protocol.no_command", "protocol.bad_command", "protocol.version_mismatch", "protocol.expected_start"];

/// The opening `start` as the session takes it. Its id is what every answer to it carries - the verdict
/// and an error before the session runs - where the core used to answer `1` whatever the client sent
/// (R5-P18). Both built-in clients send 1, so neither saw it.
#[derive(Debug)]
pub(crate) struct Start {
    pub(crate) id: u64,
    pub(crate) target: TargetSpec,
    pub(crate) time: TimeSpec,
    pub(crate) force: bool,
    pub(crate) services: Option<ServicesSpec>,
}

impl Start {
    /// Whether the session is of Windows services with no program beside them.
    pub(crate) fn of_services_alone(&self) -> bool {
        self.services.is_some() && self.target.path.is_empty() && self.target.running.is_none()
    }
}

/// Why an opening `start` was refused.
///
/// Every one of these is exit code 1 and an error event. What differs is the key, the id it answers
/// (a refusal that arrives before a valid `start` has no id to answer), and whether a session had
/// begun far enough to owe an `ended` before the process leaves.
#[derive(Debug)]
pub(crate) struct StartRefusal {
    pub(crate) key: &'static str,
    pub(crate) id: Option<u64>,
    pub(crate) needs_ended: bool,
}

/// Read and validate the one command that opens a session.
///
/// This is the protocol's front door: the first line any client sends is judged here, and while it
/// lived inside `core_mode` not one of its five refusals had a test, because reaching them meant
/// running the process. The reader is handed back afterwards, so the session loop keeps reading
/// `query`, `set_multiplier`, `jump` and `end` off the same stream.
///
/// The refusal travels as a value rather than an event, which keeps this a pure function of its
/// input and leaves what to emit, and in what order, with the caller.
pub(crate) fn read_start<R: BufRead>(reader: &mut R) -> Result<Start, StartRefusal> {
    let mut line = String::new();
    // A line past the cap reads as "no command": the stream has stopped making sense, and the honest
    // answer is the refusal below rather than a guess at what the first megabyte meant.
    let n = read_protocol_line(reader, &mut line).unwrap_or(0);
    if n == 0 {
        return Err(StartRefusal { key: "protocol.no_command", id: None, needs_ended: false });
    }
    let Ok(cmd) = parse_command(line.trim_end()) else {
        return Err(StartRefusal { key: "protocol.bad_command", id: None, needs_ended: false });
    };
    match cmd {
        Command::Start { v, id, target, time, force, services } => {
            // The version field is in every message BECAUSE the receiver is meant to check it. Nobody
            // did on this side, so it was a field the contract promised and the code ignored (R2-K3) -
            // a client speaking a version this core does not would have been served silently, with
            // whatever its fields happened to mean here. Checked once, at the only command that opens
            // a session: refuse before anything is launched, and say so.
            if v != PROTOCOL_VERSION {
                return Err(StartRefusal {
                    key: "protocol.version_mismatch",
                    id: None,
                    needs_ended: false,
                });
            }
            // A working directory that does not exist. Checked here, before either mechanism starts,
            // because both of them would otherwise report it as a failure of the TARGET: the native
            // path surfaces a bare CreateProcessW error as `target.launch_failed` ("the target
            // application could not be started"), which is true and useless - the target is fine, the
            // folder is not. Checked in the core rather than in the argument parser so it covers the
            // panel as well, which sends the same field over the wire (rule 6).
            // A program that is running already has a folder of its own, and this one is not used.
            if let Some(dir) = target.cwd.as_deref()
                && target.running.is_none()
                && !std::path::Path::new(dir).is_dir()
            {
                return Err(StartRefusal {
                    key: "target.cwd_missing",
                    id: Some(id),
                    needs_ended: true,
                });
            }
            Ok(Start { id, target, time, force, services: services.filter(|services| !services.chosen.is_empty()) })
        }
        _ => Err(StartRefusal { key: "protocol.expected_start", id: None, needs_ended: false }),
    }
}

/// Make the target the one the session starts: the program a Squirrel starter would start in its place, said
/// on stderr with both paths and in the report by the key handed back, or the target as it came. Decided
/// before the mechanism, so a starter of an Electron application takes the Chromium path its program takes,
/// and a native program is started at its own bitness, not the starter's.
pub(crate) fn past_starter(target: &mut TargetSpec) -> Option<&'static str> {
    let starter = target.path.clone();
    if !crate::squirrel::skip_starter(target) {
        return None;
    }
    diag!("chrono core: {starter} only starts the newest version of the application kept beside it, so the session starts {} in its place", target.path);
    Some(crate::squirrel::KEY_STARTER_SKIPPED)
}

/// The tester's environment set `TZ`, and the session did not hand that value on to the target, because
/// the runtimes that read it would take their zone from it instead of the session's (`session_zone_change`).
/// Said once, in the first coverage: the CLI driver and the window union warnings over every event.
const KEY_TZ_VARIABLE_REMOVED: &str = "session.tz_variable_removed";

/// The runtimes built on ICU find no zone for this session (`Session::zone_unnamed_for_icu`, ADR-26), so
/// they show it without a name or show UTC. Known when the session starts, and said in the first coverage
/// beside the warnings known before the launch.
const KEY_ZONE_UNNAMED: &str = "session.zone_unnamed";

/// The warnings known before the launch, and then whether ICU can name the session zone, which is known
/// once the session has chosen the zone's name.
pub(crate) fn with_zone_warning(mut warnings: Vec<String>, zone_unnamed_for_icu: bool) -> Vec<String> {
    if zone_unnamed_for_icu {
        warnings.push(KEY_ZONE_UNNAMED.to_string());
    }
    warnings
}

/// What a native session changes in the environment its target inherits: the variables of the
/// embedded-engine channel, the ones that switch the Gecko sandbox off when the tester asked for that
/// (ADR-28, said by `gecko::warning`), then `TZ` for the session zone (`session_zone_change`). A `TZ` of
/// the tester's own that this takes away is said twice - its value on stderr, the fact in the report,
/// among the warnings that are known before the launch.
pub(crate) fn target_environment(
    launch: &Launch,
    target_path: &str,
    bias: Option<i32>,
    gecko_sandbox: bool,
    warnings: &mut Vec<String>,
) -> Vec<chrono_mech::EnvChange> {
    let mut env = chrono_mech::EnvChange::set_each(&launch.env);
    if !gecko_sandbox {
        env.extend(crate::gecko::sandbox_off());
    }
    let Some(bias) = bias else {
        return env;
    };
    let jiff = crate::pe::links_jiff(std::path::Path::new(target_path));
    let (change, taken) = session_zone_change(jiff, bias, std::env::var_os("TZ"));
    if let Some(own) = taken {
        match &change {
            Some(chrono_mech::EnvChange::Set(_, value)) => {
                diag!("chrono core: TZ={} replaced by TZ={value} for this program, which reads its zone from TZ", own.to_string_lossy());
            }
            _ => diag!(
                "chrono core: TZ={} left out of this program's environment, so the session zone reaches the runtimes that read TZ first",
                own.to_string_lossy()
            ),
        }
        warnings.push(KEY_TZ_VARIABLE_REMOVED.to_string());
    }
    env.extend(change);
    env
}

/// What a session does to `TZ` in its target's environment, and the tester's own value it takes away.
///
/// A `TZ` of the tester's own never reaches the target, because the session zone is the point of the
/// session and the runtimes that read `TZ` take it before the zone the system answers with - the C
/// runtime, and so Python, MSYS2 and Node (measured 2026-10-27 at +05:30 under `TZ` set to UTC+2: Python
/// showed +02:00, Node +00:00). A program built on the Rust `jiff` crate gets the session zone there
/// instead (`pe::links_jiff`): jiff finds the local zone by a name, the session zone's name is in no table
/// it carries, and `TZ` is the one thing it reads first. Only such a program, because Node reads a POSIX
/// value as an unknown zone at +00:00. A `TZ` the same as the one the session gives is not taken away.
fn session_zone_change(
    jiff: bool,
    bias: i32,
    own: Option<std::ffi::OsString>,
) -> (Option<chrono_mech::EnvChange>, Option<std::ffi::OsString>) {
    if jiff {
        let value = crate::zone::posix_tz(bias);
        let taken = own.filter(|own| *own != *value);
        return (Some(chrono_mech::EnvChange::Set("TZ".to_string(), value)), taken);
    }
    let change = own.is_some().then(|| chrono_mech::EnvChange::Remove("TZ".to_string()));
    (change, own)
}

/// Resolve a jump's moment to a UTC FILETIME, through the same gate a start goes through.
///
/// A target that names no zone is read in the SESSION zone (`session_bias`), like every other moment
/// of the session. It was read as UTC, against the documentation of `Moment`, so a client that left
/// the field out landed the clock an offset away from the time it asked for (R4-S9) - the error the
/// driver's own `--jump-after` had been fixed for. One that names a zone keeps it: the moment is read
/// there and the session zone does not change.
pub(crate) fn moment_at(local: &str, bias: Option<i32>, session_bias: i32) -> Result<i64, &'static str> {
    let m = Moment { local: local.to_string(), tz_bias_min: Some(bias.unwrap_or(session_bias)) };
    chrono_core::session_instant(&m).map(|(ft, _)| ft).map_err(|e| moment_error_key(&e))
}

/// The hook DLL sits next to the executable (same target dir, matching bitness), the real one when chrono was
/// started through a symbolic link (`own_path`).
pub(crate) fn hook_dll_path() -> Option<std::path::PathBuf> {
    let exe = crate::own_path::own_exe().ok()?;
    hook_dll_in(exe.parent()?)
}

/// The hook DLL inside `dir`, or None when it is not there. The existence check is the whole point
/// (R2-W3): without it a broken install - a half-unpacked release, an antivirus quarantine, someone
/// who copied `chrono.exe` alone - walked past this and failed later inside the target, where
/// `LoadLibraryW` returns NULL and the only word we have for that is `target.inject_failed`. That
/// blames the application under test for a file missing from OUR folder, and the diagnosis that
/// names the real cause (`core.hook_dll_missing`, translated in both languages) was unreachable.
///
/// A file deleted between this check and the injection still lands on the old path, and a directory
/// we cannot stat reads as missing - which is the honest answer either way, since a DLL we cannot
/// see is a DLL we cannot inject.
pub(crate) fn hook_dll_in(dir: &std::path::Path) -> Option<std::path::PathBuf> {
    let dll = dir.join("chrono_hook.dll");
    dll.is_file().then_some(dll)
}

/// Refuse a script Windows or its own needs would keep from running (`powershell::refusal`), with the
/// reason on stderr. Asked before the session begins, so nothing is started and nothing is written.
pub(crate) fn startable(target: &TargetSpec) -> Result<(), (i32, &'static str)> {
    match crate::powershell::refusal(target) {
        None => Ok(()),
        Some(refusal) => {
            diag!("chrono core: {}", refusal.said);
            Err((2, refusal.key))
        }
    }
}

pub(crate) fn build_spec(time: &TimeSpec) -> Result<SessionSpec, (i32, &'static str)> {
    let mode = start_time_mode(time).map_err(|key| (1, key))?;
    let moment = Moment {
        local: time.moment.local.clone().unwrap_or_default(),
        tz_bias_min: time.moment.tz_bias_min,
    };
    // Checked here, before anything is launched, with the key that names the fault. `prepare` checks
    // again for itself, but by then the target's command line has been built.
    chrono_core::session_instant(&moment).map_err(|e| (1, moment_error_key(&e)))?;
    Ok(SessionSpec {
        moment,
        mode,
        scale_duration: time.scale_duration,
        scale_qpc: time.scale_qpc,
        scale_waits: time.scale_waits,
    })
}

/// What the core says when it took over a previous session's control block, or `None` when there was
/// none to take over. The wording follows how that session had ended (R4-D19): after an ordered end the
/// block survives only because the application kept running, and it is on the real clock since that end
/// - "a previous core had died", said there before R4-W2, was false.
pub(crate) fn reclaim_notice(reclaimed: chrono_mech::Reclaimed) -> Option<&'static str> {
    use chrono_mech::Reclaimed as R;
    match reclaimed {
        R::Nothing => None,
        R::EndedSession => Some(
            "chrono core: took over the control block of a session that ended while its application \
             kept running - that application is on the real clock",
        ),
        R::DeadCore => Some("chrono core: reclaimed an orphaned session (a previous core had died)"),
    }
}

/// The key for a target that ended while Windows was loading it (R4-S6). The four statuses the loader
/// ends a process with when a static import fails are each named for what the tester can do about it,
/// and every other code - a library's start-up code that ended the process itself, say - gets one key
/// that says only what is known: the application ended before it ran.
pub(crate) fn loader_failure_key(code: u32) -> &'static str {
    match code {
        0xC000_0135 => "target.loader_dll_not_found",
        0xC000_0139 => "target.loader_entry_missing",
        0xC000_007B => "target.loader_bad_image",
        0xC000_0142 => "target.loader_init_failed",
        _ => "target.died_while_loading",
    }
}

pub(crate) fn map_prepare_error(e: chrono_mech::PrepareError) -> (i32, &'static str, &'static str, String) {
    use chrono_mech::PrepareError as P;
    match e {
        P::Moment(e) => (1, moment_error_key(&e), "core", e.to_string()),
        P::Control(m) => (3, "session.control_failed", "mechanism", m),
        P::Launch(m) => (2, "target.launch_failed", "mechanism", m),
        P::Inject(m) => (2, "target.inject_failed", "mechanism", m),
        // The application's own start failed before the hook got its turn (R4-S6): exit 2 like every
        // failure of the target, with the code on the detail line whichever key names it.
        P::EndedLoading(code) => (
            2,
            loader_failure_key(code),
            "mechanism",
            format!("the target ended while Windows was loading it, with code 0x{code:08X}"),
        ),
        // A usage error, not a failure of the target (docs/08 section 8, exit 1): nothing is wrong
        // with the application - the copy of the tool of its bitness is missing beside the driver, or
        // the application runs at a different bitness than its file declares, which is what the
        // driver picked the core by. Injection cannot cross bitness, so this is a known impossibility
        // declared before the attempt rather than reported as `target.inject_failed` afterwards,
        // where it was indistinguishable from an antivirus block (R2-S1).
        P::BitnessMismatch(target_bits, core_bits) => (
            1,
            "target.bitness_mismatch",
            "mechanism",
            format!(
                "the target runs as {target_bits} and this copy of chrono.exe is {core_bits} - a hook cannot cross bitness, so only the {target_bits} copy of chrono.exe can run this session"
            ),
        ),
        P::Attach(why) => {
            let (key, detail) = crate::attached::refusal(why);
            (2, key, "mechanism", detail.to_string())
        }
        // pid 0 = the other core holds the session lock but has not published its pid yet (it is
        // still starting). Naming "pid 0" would be a lie, so say what is actually known.
        //
        // Exit code 7 of its own (R5-D15): the one start failure that trying again later fixes, so a
        // pipeline can wait and retry instead of reading it as the internal error 3 used to say it was.
        P::SessionActive(0) => (
            SESSION_BUSY_EXIT,
            "session.already_active",
            "mechanism",
            "another session's core is starting or running - one session at a time".to_string(),
        ),
        P::SessionActive(pid) => (
            SESSION_BUSY_EXIT,
            "session.already_active",
            "mechanism",
            format!("another session's core (pid {pid}) is running - one session at a time"),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufReader;

    use chrono_proto::{MomentKind, MomentSpec, TimeModeKind};

    use crate::testutil::unique_temp_dir;

    /// A `TZ` of the tester's own never reaches the target and is named as taken, whatever the program: a
    /// program built on jiff gets the session zone in its place, any other gets none. A `TZ` the same as
    /// the one the session gives is not taken, and a tester without `TZ` loses nothing.
    #[test]
    fn a_tz_of_the_testers_own_is_taken_from_every_target_and_jiff_gets_the_session_zone() {
        use chrono_mech::EnvChange::{Remove, Set};
        let own = |value: &str| Some(std::ffi::OsString::from(value));
        let session = || Some(Set("TZ".to_string(), "CMS-5:30".to_string()));
        let cases = [
            ("not jiff, no TZ", false, None, None, None),
            ("not jiff, TZ of the tester's", false, own("EET-2"), Some(Remove("TZ".to_string())), own("EET-2")),
            ("not jiff, TZ like the session's", false, own("CMS-5:30"), Some(Remove("TZ".to_string())), own("CMS-5:30")),
            ("jiff, no TZ", true, None, session(), None),
            ("jiff, TZ of the tester's", true, own("EET-2"), session(), own("EET-2")),
            ("jiff, TZ the session gives", true, own("CMS-5:30"), session(), None),
        ];
        for (label, jiff, tester, change, taken) in cases {
            assert_eq!(session_zone_change(jiff, -330, tester), (change, taken), "{label}");
        }
    }

    /// ADR-26: the zone's warning joins those known before the launch only when ICU cannot name the zone,
    /// and after them, in the order they were found.
    #[test]
    fn the_zone_warning_follows_the_ones_known_before_the_launch_only_when_icu_cannot_name_the_zone() {
        let known = vec![KEY_TZ_VARIABLE_REMOVED.to_string()];
        assert_eq!(with_zone_warning(known.clone(), false), known);
        assert_eq!(with_zone_warning(known, true), vec![KEY_TZ_VARIABLE_REMOVED, KEY_ZONE_UNNAMED]);
        assert_eq!(with_zone_warning(Vec::new(), true), vec![KEY_ZONE_UNNAMED]);
    }

    /// A target the loader ended is named by its status (R4-S6): four statuses each with the key that
    /// says what to do about it, every other code with the general one, all exit 2, and the code on the
    /// detail line whichever key names it.
    #[test]
    fn a_target_the_loader_ended_is_named_by_its_status() {
        for (code, key) in [
            (0xC000_0135, "target.loader_dll_not_found"),
            (0xC000_0139, "target.loader_entry_missing"),
            (0xC000_007B, "target.loader_bad_image"),
            (0xC000_0142, "target.loader_init_failed"),
            (0xC000_0017, "target.died_while_loading"),
            (1, "target.died_while_loading"),
        ] {
            let (exit, got, origin, detail) = map_prepare_error(chrono_mech::PrepareError::EndedLoading(code));
            assert_eq!((exit, got, origin), (2, key, "mechanism"), "code 0x{code:08X}");
            assert!(detail.contains(&format!("0x{code:08X}")), "the code is not on the detail line: {detail}");
        }
    }

    /// A start refused because another session runs ends with the busy code, not the internal-error
    /// code it shared with a crashed core (R5-D15), whether or not the other core has named itself yet.
    #[test]
    fn another_running_session_is_the_busy_code_not_an_internal_error() {
        for pid in [0, 4242] {
            let (exit, key, origin, detail) = map_prepare_error(chrono_mech::PrepareError::SessionActive(pid));
            assert_eq!((exit, key, origin), (SESSION_BUSY_EXIT, "session.already_active", "mechanism"), "pid {pid}");
            assert_eq!(exit, 7, "the number docs/08 publishes");
            assert!(detail.contains("one session at a time"), "got: {detail}");
        }
    }

    /// A takeover is always said, and said the way the previous session ended (R4-D19). The ordered end
    /// used to be reported as a dead core, which it was not.
    #[test]
    fn a_takeover_says_how_the_previous_session_ended() {
        use chrono_mech::Reclaimed;
        assert_eq!(reclaim_notice(Reclaimed::Nothing), None);
        let ended = reclaim_notice(Reclaimed::EndedSession).expect("an ordered end's takeover is said");
        assert!(ended.contains("ended while its application kept running"), "{ended}");
        assert!(!ended.contains("died"), "an ordered end was reported as a dead core: {ended}");
        let died = reclaim_notice(Reclaimed::DeadCore).expect("a dead core's takeover is said");
        assert!(died.contains("a previous core had died"), "{died}");
    }

    #[test]
    fn build_spec_rejects_a_multiplier_the_clock_cannot_survive() {
        // R2-K2 / R2-K3: the core reads NDJSON from any client, so it validates for itself. The CLI
        // used to be the only gate and only checked the floor, so the protocol accepted a negative
        // rate (measured: the target read 31, 29, 28, 26 December while the session said `works`)
        // and an unbounded one (measured at x1e15: one channel wrapped, another silently fell back
        // to the REAL clock, and successive reads jumped between centuries).
        let spec = |m: i64| TimeSpec {
            moment: MomentSpec {
                kind: MomentKind::Absolute,
                local: Some("2038-01-01T00:00:00".into()),
                tz_bias_min: Some(0),
                delta: None,
            },
            mode: TimeModeKind::Multiplier,
            multiplier: Some(m),
            scale_duration: false,
            scale_qpc: false,
            scale_waits: false,
        };

        assert!(build_spec(&spec(60)).is_ok());
        assert!(build_spec(&spec(0)).is_ok(), "0 is the wire spelling of freeze, a value not an error");
        assert!(build_spec(&spec(chrono_core::MULTIPLIER_MAX)).is_ok());

        for bad in [-1, -1_000_000, chrono_core::MULTIPLIER_MAX + 1, i64::MAX] {
            let err = build_spec(&spec(bad)).expect_err("out of range must be refused");
            assert_eq!(err, (1, "time.bad_multiplier"), "multiplier {bad}");
        }
    }

    fn moment_spec(local: &str, bias: Option<i32>) -> MomentSpec {
        MomentSpec { kind: MomentKind::Absolute, local: Some(local.into()), tz_bias_min: bias, delta: None }
    }

    /// R4-S7 and R4-S9 at the native start: the gate runs before anything launches and names the fault
    /// - a zone the hook's local channels cannot carry, or an instant the clock cannot hold.
    #[test]
    fn build_spec_holds_the_moment_and_its_zone_to_the_session_gate() {
        let spec = |local: &str, bias: Option<i32>| TimeSpec {
            moment: moment_spec(local, bias),
            mode: TimeModeKind::Flow,
            multiplier: None,
            scale_duration: false,
            scale_qpc: false,
            scale_waits: false,
        };
        assert!(build_spec(&spec("2038-01-01T00:00:00", Some(-899))).is_ok());
        assert_eq!(build_spec(&spec("2038-01-01T00:00:00", None)).err(), Some((1, "time.bad_zone")));
        assert_eq!(build_spec(&spec("2038-01-01T00:00:00", Some(i32::MAX))).err(), Some((1, "time.bad_zone")));
        // The report's two examples: past the clock's end, and before 1601 in the session zone.
        assert_eq!(build_spec(&spec("30828-09-14T02:48:05", Some(0))).err(), Some((1, "moment.out_of_range")));
        assert_eq!(build_spec(&spec("1600-12-31T20:00:00", Some(300))).err(), Some((1, "moment.out_of_range")));
        assert_eq!(build_spec(&spec("2038-02-30T00:00:00", Some(0))).err(), Some((1, "moment.invalid")));
    }

    /// R4-S9: an absolute jump that names no zone is read in the SESSION zone, not in UTC - and one
    /// that names a zone keeps it. Both go through the same gate as a start.
    #[test]
    fn an_absolute_jump_without_a_zone_is_read_in_the_session_zone() {
        let east2 = chrono_core::moment_to_filetime_utc(&Moment {
            local: "2030-06-15T12:00:00".into(),
            tz_bias_min: Some(-120),
        })
        .unwrap();
        assert_eq!(moment_at("2030-06-15T12:00:00", None, -120), Ok(east2));
        assert_eq!(
            moment_at("2030-06-15T12:00:00", Some(0), -120),
            Ok(east2 + 120 * 60 * 10_000_000),
            "a zone named on the jump is the one it is read in"
        );
        assert_eq!(moment_at("2030-06-15T12:00:00", Some(-900), 0), Err("time.bad_zone"));
        assert_eq!(moment_at("1000-01-01T00:00:00", None, 0), Err("moment.out_of_range"));
    }

    #[test]
    fn hook_dll_is_only_found_when_it_is_actually_there() {
        // The whole point of the check. Without it this returns Some for an empty folder, `prepare`
        // walks on, LoadLibraryW fails inside the target, and the tester is told `target.inject_failed`
        // - the application under test blamed for a file missing from ours (untouchable rule 6).
        let dir = unique_temp_dir("chrono-hookdll");
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(hook_dll_in(&dir), None, "an empty folder must not claim to hold the hook DLL");

        let dll = dir.join("chrono_hook.dll");
        std::fs::write(&dll, b"").unwrap();
        assert_eq!(hook_dll_in(&dir), Some(dll));

        // A DIRECTORY named chrono_hook.dll is not a DLL either - is_file, not exists.
        let other = unique_temp_dir("chrono-hookdll-dir");
        std::fs::create_dir_all(other.join("chrono_hook.dll")).unwrap();
        assert_eq!(hook_dll_in(&other), None);

        // A folder that does not exist at all reads as missing rather than panicking.
        let gone = unique_temp_dir("chrono-hookdll-gone");
        assert_eq!(hook_dll_in(&gone), None);

        std::fs::remove_dir_all(&dir).ok();
        std::fs::remove_dir_all(&other).ok();
    }

    fn read(stream: &str) -> Result<Start, StartRefusal> {
        read_start(&mut BufReader::new(std::io::Cursor::new(stream.as_bytes().to_vec())))
    }

    /// A `start` built through the real serializer rather than hand-written JSON, so the test cannot
    /// drift from the shape the wire actually carries.
    fn start_line(v: u32, cwd: Option<&str>) -> String {
        start_line_with_id(v, 1, cwd)
    }

    fn start_line_with_id(v: u32, id: u64, cwd: Option<&str>) -> String {
        serde_json::to_string(&Command::Start {
            v,
            id,
            target: TargetSpec {
                path: "app.exe".into(),
                args: Vec::new(),
                cwd: cwd.map(str::to_string),
                embedded: true,
                elevated_embedded: false,
                keep_background_timers: false,
                gecko_sandbox: true,
                console: Default::default(),
                powershell: Default::default(),
                allow_script: false,
                keep_window: false,
                running: None,
            },
            time: TimeSpec {
                moment: MomentSpec {
                    kind: MomentKind::Absolute,
                    local: Some("2038-01-19T03:14:07".into()),
                    tz_bias_min: Some(0),
                    delta: None,
                },
                mode: TimeModeKind::Flow,
                multiplier: None,
                scale_duration: false,
                scale_qpc: false,
                scale_waits: false,
            },
            force: false,
            services: None,
        })
        .expect("a start command serializes")
            + "\n"
    }

    fn refusal(stream: &str) -> &'static str {
        read(stream).expect_err("expected a refusal").key
    }

    /// Nothing at all is "no command", which is a refusal rather than a guess at what the client
    /// meant to say.
    #[test]
    fn an_empty_stream_is_no_command() {
        assert_eq!(refusal(""), "protocol.no_command");
    }

    /// A line past the cap reads the same way. The stream has stopped making sense, and the honest
    /// answer is a refusal rather than a guess at what the first megabyte meant.
    #[test]
    fn a_line_past_the_cap_reads_as_no_command() {
        let mut stream = "x".repeat(crate::wire::MAX_PROTOCOL_LINE + 10);
        stream.push('\n');
        assert_eq!(refusal(&stream), "protocol.no_command");
    }

    /// A line that is not a command at all is answered, not ignored.
    #[test]
    fn a_line_that_is_not_json_is_a_bad_command() {
        assert_eq!(refusal("not a command\n"), "protocol.bad_command");
    }

    /// Only `start` opens a session. Anything else arriving first is told so rather than being
    /// silently waited past.
    #[test]
    fn a_command_other_than_start_cannot_open_a_session() {
        let end = serde_json::to_string(&Command::End { v: PROTOCOL_VERSION, id: 1 }).unwrap();
        assert_eq!(refusal(&(end + "\n")), "protocol.expected_start");
    }

    /// R2-K3: the version field is in every message because the receiver is meant to check it. A
    /// client speaking another version is refused BEFORE anything is launched.
    #[test]
    fn a_client_speaking_another_version_is_refused_before_anything_launches() {
        assert_eq!(
            refusal(&start_line(PROTOCOL_VERSION + 1, None)),
            "protocol.version_mismatch"
        );
    }

    /// A working directory that does not exist is the folder's fault, not the target's. Both
    /// mechanisms would otherwise report it as `target.launch_failed`, which is true and useless.
    /// This is also the one refusal that owes an `ended`, because a valid `start` had been accepted.
    #[test]
    fn a_working_directory_that_does_not_exist_is_named_as_such() {
        let refused = read(&start_line(PROTOCOL_VERSION, Some("C:/no-such-folder-chrono-mock-test")))
            .expect_err("expected a refusal");
        assert_eq!(refused.key, "target.cwd_missing");
        assert_eq!(refused.id, Some(1), "it answers the start it refused");
        assert!(refused.needs_ended, "a session that got this far owes an ended");
    }

    /// `REFUSALS_WITHOUT_ENDED` is exactly the refusals that owe no `ended`: every refusal `read_start` can
    /// give is in it if and only if it owes none, and every key in it is one of those. The driver treats a
    /// missing `ended` after any error outside the list as a session the core left open (R4-W3), so a new
    /// refusal that drifted from the list would be misread in one direction or the other.
    #[test]
    fn the_refusals_that_owe_no_ended_are_exactly_the_listed_ones() {
        let past_the_cap = "x".repeat(crate::wire::MAX_PROTOCOL_LINE + 10) + "\n";
        let end = serde_json::to_string(&Command::End { v: PROTOCOL_VERSION, id: 1 }).unwrap() + "\n";
        let inputs = [
            String::new(),
            past_the_cap,
            "not a command\n".to_string(),
            end,
            start_line(PROTOCOL_VERSION + 1, None),
            start_line(PROTOCOL_VERSION, Some("C:/no-such-folder-chrono-mock-test")),
        ];
        let mut without_ended = std::collections::BTreeSet::new();
        for input in &inputs {
            let refused = read(input).expect_err("every input here is refused");
            assert_eq!(
                REFUSALS_WITHOUT_ENDED.contains(&refused.key),
                !refused.needs_ended,
                "{} owes an ended: {}, and the list says the opposite",
                refused.key,
                refused.needs_ended
            );
            if !refused.needs_ended {
                without_ended.insert(refused.key);
            }
        }
        assert_eq!(
            without_ended,
            REFUSALS_WITHOUT_ENDED.into_iter().collect(),
            "a key in the list that no refusal gives, or the reverse"
        );
    }

    /// The happy path carries the target and the time through untouched, and nothing else opens a
    /// session on the way.
    #[test]
    fn a_well_formed_start_carries_its_target_and_time_through() {
        let Start { id, target, time, force, services } =
            read(&start_line(PROTOCOL_VERSION, None)).expect("a well-formed start is accepted");
        assert!(services.is_none(), "a client that names no service gets no session of services");
        assert_eq!(id, 1);
        assert_eq!(target.path, "app.exe");
        assert_eq!(target.cwd, None);
        assert_eq!(time.mode, TimeModeKind::Flow);
        assert_eq!(time.moment.local.as_deref(), Some("2038-01-19T03:14:07"));
        assert!(!force);
    }

    /// R5-P18: an answer to `start` carries the id the client gave it. Read at an id that is not 1, the
    /// one both built-in clients send, so the old constant cannot pass for it - and every answer the
    /// core gives before its session runs takes the id from the start, not from a digit in the source.
    #[test]
    fn an_answer_to_start_carries_the_id_the_client_gave_it() {
        assert_eq!(read(&start_line_with_id(PROTOCOL_VERSION, 42, None)).expect("accepted").id, 42);
        let refused = read(&start_line_with_id(PROTOCOL_VERSION, 42, Some("C:/no-such-folder-chrono-mock-test")))
            .expect_err("expected a refusal");
        assert_eq!(refused.id, Some(42));
        for (file, source) in [("core.rs", include_str!("core.rs")), ("cdp_session.rs", include_str!("cdp_session.rs"))] {
            let production = &source[..source.find("#[cfg(test)]").expect("a test module")];
            assert!(!production.contains("id: Some(1)"), "{file} answers the start with a fixed id");
        }
    }
}
