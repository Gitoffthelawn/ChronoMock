//! The one promise `--dry-run` makes that no unit test can check: it starts nothing.
//!
//! Everything else about the flag is a pure rendering, tested where it is built. This is the other
//! half - the branch that returns before the spawn. A unit test cannot see that branch move, because
//! moving it below the spawn changes no value it could read. So this runs the real executable against
//! a target that would leave a mark on the filesystem, and looks for the mark.
//!
//! The target is the command interpreter with a `mkdir` into a scratch directory. Chosen because the
//! evidence is a directory rather than parsed output - present or absent, with nothing to interpret.
//!
//! It is named by FULL PATH, and that is not tidiness. The first version of this file wrote `cmd.exe`
//! and the control below failed: the mechanism hands the target to `CreateProcessW` as
//! `lpApplicationName`, which Microsoft documents as never using the search path. That failure is
//! what corrected `--dry-run` itself, which until then declined to judge a bare name.

#[path = "support/command_interpreter.rs"]
mod command_interpreter;
#[path = "support/real_session.rs"]
mod real_session;
#[path = "support/repo_root.rs"]
mod repo_root;
#[path = "support/run_line.rs"]
mod run_line;
#[path = "support/scratch.rs"]
mod scratch;
#[path = "support/workflow_jobs.rs"]
mod workflow_jobs;

use std::path::PathBuf;
use std::process::Command;

use command_interpreter::command_interpreter;
use real_session::{injected_library, one_real_session_at_a_time};
use repo_root::repo_root;
use run_line::run_line;
use scratch::scratch;
use workflow_jobs::workflow_jobs;

/// The flag's whole contract. If the branch that returns before the spawn were ever moved below it,
/// the target would run, `cmd` would create the directory, and this is what would say so.
#[test]
fn a_dry_run_starts_no_target() {
    let dir = scratch("dry-run-starts-nothing");
    let marker = dir.join("the-target-ran");

    let out = Command::new(env!("CARGO_BIN_EXE_chrono"))
        .args([
            "run",
            &command_interpreter(),
            "--args",
            "/c mkdir the-target-ran",
            "--cwd",
            &dir.display().to_string(),
            "--at",
            "2038-01-19T03:14:07",
            "--dry-run",
        ])
        .output()
        .expect("the tool must run");

    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("Nothing was started and nothing was written"),
        "the plan must be on stdout: {stdout}"
    );
    assert!(
        !marker.exists(),
        "a dry run started the target - it created {}",
        marker.display()
    );
    assert_eq!(out.status.code(), Some(0), "a valid plan exits 0: {stdout}");

    let _ = std::fs::remove_dir_all(&dir);
}

/// The same command line without the flag, so the probe above is known to be able to fail. A guard
/// whose subject cannot happen is a guard nobody has seen work - here the target does run, creates
/// the directory, and the assertion above would catch it.
///
/// This one drives a real session on `cmd.exe`, which is what the tool does for a living.
#[test]
fn the_same_command_line_without_the_flag_does_start_the_target() {
    let _session = one_real_session_at_a_time();
    let dir = scratch("dry-run-starts-something");
    let marker = dir.join("the-target-ran");

    let out = Command::new(env!("CARGO_BIN_EXE_chrono"))
        .args([
            "run",
            &command_interpreter(),
            "--args",
            "/c mkdir the-target-ran",
            "--cwd",
            &dir.display().to_string(),
            "--at",
            "2038-01-19T03:14:07",
        ])
        .output()
        .expect("the tool must run");

    assert!(
        marker.exists(),
        "the probe cannot prove anything: without --dry-run the target did not run either. \
         stdout: {} stderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// The probe above needs an artifact `cargo test` does not build, so whatever runs the workspace
/// tests has to build it first. That ordering is a precondition living in other files, and nothing
/// else would notice it leaving: `tools/gates.ps1` builds too, so the local gates would stay green
/// while every clean machine went red. This is how that was found in the first place.
///
/// It is checked in EVERY committed file that runs those tests, and not only in CI, because the
/// release packaging script was missed when CI was fixed. Phase A of a release calls that script,
/// so the first tagged release failed on precisely the fault this guard exists for, with the guard
/// green beside it. A guard that watches one of two doors reports on the door, not on the house.
/// In CI it is each JOB that is asked, because a job has a machine of its own: what another one
/// built is not there.
///
/// The 32-bit debug core is the second build each runner needs: `tests/core_choice.rs` runs a 32-bit
/// target and requires the 32-bit core to run it, and no `cargo test` builds the other target.
#[test]
fn every_committed_runner_builds_the_debug_artifacts_before_it_runs_the_tests() {
    let root = repo_root();
    let read = |name: &str| std::fs::read_to_string(root.join(name)).unwrap_or_else(|e| panic!("{name} is readable: {e}"));
    // Both doors into the workspace tests. `tools/gates.ps1` is deliberately absent: it lives
    // outside the repository, so a clean clone could not read it and this would fail for the
    // wrong reason - which is its own kind of lie about what is guarded.
    let ci = workflow_jobs(&read(".github/workflows/ci.yml"));
    let script = ("build-dist.ps1".to_string(), read("packaging/build-dist.ps1"));

    let testing = ci.iter().filter(|(_, body)| test_starts_at(body).is_some()).count();
    assert_eq!(testing, 2, "two jobs of ci.yml run the workspace tests, so this guard is not reading the file it thinks it is");
    assert!(test_starts_at(&script.1).is_some(), "build-dist.ps1 no longer runs the tests, so this guard is watching nothing");
    for (runner, text) in ci.iter().chain([&script]) {
        assert_eq!(missing_build(text), None, "in {runner}");
    }

    // And a runner with either build after the tests, or without it, is seen.
    let tests = "      - run: cargo test --workspace\n";
    let builds = BUILDS.map(|(command, _)| format!("      - run: {command}\n"));
    let [host, other] = &builds;
    assert_eq!(missing_build(&format!("{host}{other}{tests}")), None);
    for wrong in [format!("{host}{tests}"), format!("{other}{tests}"), format!("{host}{tests}{other}"), format!("{tests}{host}{other}")] {
        assert_ne!(missing_build(&wrong), None, "not seen: {wrong}");
    }
}

/// Each build the tests drive, and what fails on a clean machine without it.
const BUILDS: [(&str, &str); 2] = [
    (
        "cargo build --workspace",
        "the probe that drives a real session fails with the product's message about an incomplete installation",
    ),
    (
        "cargo build --target i686-pc-windows-msvc -p chrono-cli -p chrono-hook",
        "the test that runs a 32-bit target finds no 32-bit core to run it on",
    ),
];

/// The first line that runs `command`, or a command that begins with it.
///
/// It is the START of the line that is asked rather than the words anywhere in it, because a bare
/// `cargo build` is also in the comments that explain these steps and in two release-build steps.
/// An assertion that prose about itself can satisfy is not an assertion.
fn runs_at(text: &str, command: &str) -> Option<usize> {
    text.lines().position(|line| run_line(line).starts_with(command))
}

fn test_starts_at(text: &str) -> Option<usize> {
    runs_at(text, "cargo test")
}

/// What a runner that runs the tests does not build first, if there is anything. The tests read the folder as it is
/// when they run, so a build after them is the same as none.
fn missing_build(text: &str) -> Option<String> {
    let test = test_starts_at(text)?;
    BUILDS.iter().find(|(build, _)| runs_at(text, build).is_none_or(|at| at > test)).map(|(build, without)| {
        format!("the tests run without `{build}` before them, so on any clean machine {without}")
    })
}

/// A plan refuses what the run would refuse, with the code the run gives for it (docs/08 section 8):
/// a moment the core cannot read exits 1 in the core's own words, and a file Windows will not start
/// exits 2. Both used to exit 0 with a plan calling them sound - measured, while the real run refused
/// both. A batch script is the control: `CreateProcessW` starts one through the command interpreter,
/// so a plan that refused it would be wrong the other way.
#[test]
fn a_plan_refuses_what_the_run_would_refuse_and_nothing_else() {
    let target = command_interpreter();
    for (at, words) in [
        ("2038-13-45T00:00:00", "month 13 out of range"),
        ("2030-02-30T00:00:00", "day 30 out of range for month 2"),
        ("2030-02-28T25:61:00", "hour 25 out of range"),
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_chrono"))
            .args(["run", &target, "--at", at, "--dry-run"])
            .output()
            .expect("the tool must run");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{at}: {stderr}");
        assert!(stderr.contains(words), "{at}: the refusal must name the field: {stderr}");
        assert!(
            !String::from_utf8_lossy(&out.stdout).contains("Nothing was started"),
            "{at}: no plan is printed for a moment that cannot be"
        );
    }

    let dir = scratch("dry-run-not-a-program");
    let note = dir.join("note.txt");
    std::fs::write(&note, "a note, not a program").expect("a text file");
    let out = Command::new(env!("CARGO_BIN_EXE_chrono"))
        .args(["run", &note.display().to_string(), "--at", "2038-01-19T03:14:07", "--dry-run"])
        .output()
        .expect("the tool must run");
    assert_eq!(out.status.code(), Some(2), "{}", String::from_utf8_lossy(&out.stdout));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("not a program Windows can start"),
        "the reason must be on stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let script = dir.join("script.bat");
    std::fs::write(&script, "@echo off\r\n").expect("a batch script");
    let out = Command::new(env!("CARGO_BIN_EXE_chrono"))
        .args(["run", &script.display().to_string(), "--at", "2038-01-19T03:14:07", "--dry-run"])
        .output()
        .expect("the tool must run");
    assert_eq!(out.status.code(), Some(0), "a batch script is started by Windows: {}", String::from_utf8_lossy(&out.stderr));

    // The same script given a launch the interpreter would not run (a line break that cuts its line
    // short, a line longer than it takes): the plan refuses both too, with the code the run gives
    // (batch_script.rs).
    for (args, why) in [("\"a\nb\"".to_string(), "line break"), ("a".repeat(8200), "8191")] {
        let out = Command::new(env!("CARGO_BIN_EXE_chrono"))
            .args(["run", &script.display().to_string(), "--args", &args, "--at", "2038-01-19T03:14:07", "--dry-run"])
            .output()
            .expect("the tool must run");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{why}: {stderr}");
        assert!(stderr.contains(why), "{why}: {stderr}");
    }

    // A library is a whole PE image, and still not a program: its header says so, and Windows
    // refuses it. The state, not only the code, because a missing file exits 2 as well.
    let library = injected_library();
    let out = Command::new(env!("CARGO_BIN_EXE_chrono"))
        .args(["run", &library.display().to_string(), "--at", "2038-01-19T03:14:07", "--dry-run", "--json"])
        .output()
        .expect("the tool must run");
    let plan = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(2), "{plan}");
    assert!(plan.contains(r#""state":"not_a_program""#), "a library is not a program: {plan}");

    let _ = std::fs::remove_dir_all(&dir);
}

/// The premise under the refusal above, checked on a real run: the text file and the library really
/// do fail to launch with exit 2. Should the core ever start such a file, the plan's refusal would
/// become the lie, and this is what would say so.
#[test]
fn a_real_run_of_a_file_windows_will_not_start_exits_two() {
    let library = injected_library();
    let _session = one_real_session_at_a_time();
    let dir = scratch("dry-run-real-not-a-program");
    let note = dir.join("note.txt");
    std::fs::write(&note, "a note, not a program").expect("a text file");
    for target in [note.display().to_string(), library.display().to_string()] {
        let out = Command::new(env!("CARGO_BIN_EXE_chrono"))
            .args(["run", &target, "--at", "2038-01-19T03:14:07", "--ticks", "1"])
            .output()
            .expect("the tool must run");
        assert_eq!(
            out.status.code(),
            Some(2),
            "{target}: stdout: {} stderr: {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A path with a directory component that holds no file is a fact the plan can establish without
/// starting anything, and it exits 2 - the code a real run gives for the same fact. That is what
/// makes `--dry-run` usable as a pre-flight check rather than a pretty printer.
#[test]
fn a_path_that_leads_to_no_file_exits_two_without_starting_anything() {
    let missing = std::env::temp_dir().join("chrono-dry-run-no-such-target.exe");
    let _ = std::fs::remove_file(&missing);

    let out = Command::new(env!("CARGO_BIN_EXE_chrono"))
        .args(["run", &missing.display().to_string(), "--dry-run"])
        .output()
        .expect("the tool must run");

    assert_eq!(
        out.status.code(),
        Some(2),
        "stdout: {} stderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("would not start anything"),
        "the reason must be on stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    // A bare name that IS on PATH is the case worth pinning, because it is the one a reader expects
    // to work. It does not: the mechanism resolves a target as a path and never through PATH, so the
    // plan exits 2 exactly as the real run does - measured, `chrono run notepad` exits 2 too.
    let on_path = Command::new(env!("CARGO_BIN_EXE_chrono"))
        .args(["run", "notepad", "--dry-run"])
        .output()
        .expect("the tool must run");
    assert_eq!(
        on_path.status.code(),
        Some(2),
        "a bare name on PATH is not resolved by the mechanism, and the plan must say the same: {}",
        String::from_utf8_lossy(&on_path.stdout)
    );
    assert!(
        String::from_utf8_lossy(&on_path.stdout).contains("never through PATH"),
        "the plan must say why: {}",
        String::from_utf8_lossy(&on_path.stdout)
    );
}

/// Relative to the crate, where cargo runs its tests, so the folder reads the same on every machine.
const RECORDED_PLANS: &str = "tests/data/run-plans.json";

/// Plans with every part a window reads, exactly as recorded beside the tests. The window's own tests read
/// that file as what the engine answers, so this is one end of a bridge: a change to the plan turns this red,
/// and a change to what the window makes of it turns that red. A deliberate change is recorded with
/// `CHRONO_BLESS=1` and read as a diff. The targets are not there, because one that is would bring its machine
/// into the answer.
#[test]
fn a_plan_gives_its_recorded_answer() {
    let app = [
        r"C:\nowhere\app.exe", "--at", "2038-01-19T03:14:07", "--zone", "+02:00", "--mode", "x60", "--scale-duration",
        "--scale-waits", "--no-embedded", "--force", "--cwd", r"C:\nowhere\data", "--args", r#"--level "3 and 4""#,
    ];
    let script = [
        r"C:\nowhere\script.ps1", "--at", "2030-06-01T12:00:00", "--zone", "-05:00", "--mode", "frozen", "--scale-qpc",
        "--keep-background-timers", "--no-gecko-sandbox", "--powershell", "5", "--allow-script", "--ticks", "3",
        "--timeout", "90",
    ];
    let services = ["--service", "no service here has this name", "--at", "2038-01-19T03:14:07", "--zone", "+02:00"];
    let plans: Vec<serde_json::Value> = [&app[..], &script[..], &services[..]].map(recordable_plan).into();
    let got = serde_json::to_string_pretty(&plans).expect("the plans serialise") + "\n";
    if std::env::var_os("CHRONO_BLESS").is_some() {
        std::fs::write(RECORDED_PLANS, &got).expect("the recorded plans are writable");
        return;
    }
    let want = std::fs::read_to_string(RECORDED_PLANS).expect("the recorded plans exist").replace("\r\n", "\n");
    assert_eq!(got, want, "a plan no longer gives the recorded answer - record a deliberate change with CHRONO_BLESS=1");
}

/// The plan of `chrono run <words>` without what differs between two machines: where PowerShell is installed
/// and the bitness this test was built for.
fn recordable_plan(words: &[&str]) -> serde_json::Value {
    let out = Command::new(env!("CARGO_BIN_EXE_chrono"))
        .args(["run", "--dry-run", "--json"])
        .args(words)
        .output()
        .expect("the tool must run");
    assert_eq!(out.status.code(), Some(2), "a target that is not there: {}", String::from_utf8_lossy(&out.stderr));
    let mut plan: serde_json::Value = serde_json::from_slice(&out.stdout).expect("a plan");
    plan["core_bitness"] = "x64".into();
    if plan["target"]["script"].is_object() {
        plan["target"]["script"]["program"] = "powershell.exe".into();
    }
    plan
}

// ---------------------------------------------------------------------------------------------
// R4/3: the plan says what the run does - presets, moments, a bare target name
// ---------------------------------------------------------------------------------------------

/// A scratch catalogue: one preset, and the shipped calendars beside it. Nothing sits beside the
/// binary under test, so it reads both from its current directory, which is this folder.
fn catalogue_with(id: &str, market: &str, moment: &str, multiplier: i64) -> PathBuf {
    let dir = scratch(&format!("dry-run-{id}"));
    let presets = dir.join("presets");
    let calendars = dir.join("calendars");
    std::fs::create_dir_all(&presets).expect("a presets folder");
    std::fs::create_dir_all(&calendars).expect("a calendars folder");
    let preset = format!(
        r#"{{"schema":"chronomock.preset/1","stability":"unstable","id":"{id}","name":{{"en":"{id}","pl":"{id}"}},"explains":{{"en":"{id}","pl":"{id}"}},"applies_to":"substitution","market":{market},"moment":{moment},"time_mode":{{"multiplier":{multiplier},"scale_duration_clock":false}}}}"#
    );
    std::fs::write(presets.join(format!("{id}.json")), preset).expect("the preset");
    let shipped = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("dates").join("catalogue").join("calendars");
    for entry in std::fs::read_dir(shipped).expect("the shipped calendars") {
        let path = entry.expect("a directory entry").path();
        std::fs::copy(&path, calendars.join(path.file_name().expect("a file name"))).expect("a calendar copy");
    }
    dir
}

/// The plan of a session on `preset`, run from `dir`.
fn preset_plan(dir: &std::path::Path, preset: &str) -> std::process::Output {
    preset_plan_with(dir, preset, &[])
}

fn preset_plan_with(dir: &std::path::Path, preset: &str, flags: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_chrono"))
        .current_dir(dir)
        .args(["run", &command_interpreter(), "--preset", preset, "--zone", "+00:00", "--dry-run", "--json"])
        .args(flags)
        .output()
        .expect("the tool must run")
}

fn planned_moment(out: &std::process::Output) -> String {
    let plan: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!("not a plan ({e}): {} {}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
    });
    plan["time"]["moment"].as_str().unwrap_or_default().to_string()
}

/// A preset that counts business days is counted in its market's calendar, as the panel's scenario
/// list counts it, instead of being refused with advice to pass a `--calendar` that `run` does not
/// have (R4-S12). 1 January 2030 is a holiday in the US banking calendar, so one business day on is
/// the 2nd. Without a market there is still nothing to count in, and that stays exit 5 - without the
/// advice.
#[test]
fn a_preset_counts_business_days_in_its_markets_calendar() {
    let moment = r#"{"base":{"absolute":"2030-01-01T00:00:00"},"steps":[{"shift":{"sign":"+","amount":1,"unit":"bd"}}]}"#;

    let us = catalogue_with("bd-us", r#""us""#, moment, 1);
    let out = preset_plan(&us, "bd-us");
    let _ = std::fs::remove_dir_all(&us);
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(planned_moment(&out), "2030-01-02T00:00:00");

    let none = catalogue_with("bd-none", "null", moment, 1);
    let out = preset_plan(&none, "bd-none");
    let _ = std::fs::remove_dir_all(&none);
    let said = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(5), "{said}");
    assert!(said.contains("calc.needs_calendar") && !said.contains("pass --calendar"), "{said}");
}

/// A preset is a date, and the speed beside it is the one that was named: `--mode` and `--scale-duration`
/// go with `--preset`, on the preset's own moment.
#[test]
fn a_preset_runs_at_the_speed_named_beside_it() {
    let moment = r#"{"base":{"absolute":"2030-01-01T00:00:00"},"steps":[]}"#;
    let dir = catalogue_with("own-speed", "null", moment, 10);
    let plans = [vec![], vec!["--mode", "frozen"], vec!["--mode", "x60", "--scale-duration"]]
        .map(|flags| preset_plan_with(&dir, "own-speed", &flags));
    let _ = std::fs::remove_dir_all(&dir);

    let said = plans.map(|out| {
        assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(planned_moment(&out), "2030-01-01T00:00:00");
        let plan: serde_json::Value = serde_json::from_slice(&out.stdout).expect("a plan");
        serde_json::json!([plan["time"]["mode"], plan["time"]["multiplier"], plan["time"]["scale_duration"], plan["origin"]["preset"]])
    });
    assert_eq!(said[0], serde_json::json!(["multiplier", 10, false, "own-speed"]));
    assert_eq!(said[1], serde_json::json!(["frozen", null, false, "own-speed"]));
    assert_eq!(said[2], serde_json::json!(["multiplier", 60, true, "own-speed"]));
}

/// R4/20, the owner's case on the session side: a preset that counts business days in its market's
/// calendar, where that calendar was checked against the law long before today, says so on stderr -
/// a session has no marks to carry it. A calendar whose check is not older than a year says nothing.
#[test]
fn a_preset_counted_in_an_old_calendar_says_a_holiday_may_be_missing() {
    let moment = r#"{"base":{"absolute":"2030-01-01T00:00:00"},"steps":[{"shift":{"sign":"+","amount":1,"unit":"bd"}}]}"#;
    let said_with = |law_as_of: &str| {
        let dir = catalogue_with(&format!("bd-law-{}", &law_as_of[..4]), r#""us""#, moment, 1);
        let banking = dir.join("calendars").join("us-banking.json");
        let text = std::fs::read_to_string(&banking).expect("the copied calendar");
        // Whatever day the shipped file was last checked on, this copy says another.
        let key = r#""law_as_of": ""#;
        let at = text.find(key).expect("the shipped calendar has a check date") + key.len();
        let text = format!("{}{law_as_of}{}", &text[..at], &text[at + "YYYY-MM-DD".len()..]);
        std::fs::write(&banking, text).expect("the calendar with another check date");
        let out = preset_plan(&dir, &format!("bd-law-{}", &law_as_of[..4]));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(planned_moment(&out), "2030-01-02T00:00:00");
        String::from_utf8_lossy(&out.stderr).to_string()
    };
    let old = said_with("2020-01-01");
    assert!(old.contains("(calendar_outdated)") && old.contains("us-banking"), "{old}");
    let fresh = said_with("2999-01-01");
    assert!(!fresh.contains("calendar_outdated"), "{fresh}");
}

/// R4-S20 on the session side: a preset that counts business days back past the first year of its
/// market's calendar is refused, with the year, and with a way out a session has - `--at` - rather than
/// the calculator's "another calendar", which `chrono run` cannot pick (the same class as R4-S12).
#[test]
fn a_preset_that_walks_before_its_calendar_is_refused_with_a_way_out() {
    let moment = r#"{"base":{"absolute":"2002-01-02T00:00:00"},"steps":[{"shift":{"sign":"-","amount":1,"unit":"bd"}}]}"#;
    let dir = catalogue_with("bd-before-pl", r#""pl""#, moment, 1);
    let out = preset_plan(&dir, "bd-before-pl");
    let _ = std::fs::remove_dir_all(&dir);
    let said = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(said.contains("(calc.before_calendar)") && said.contains("2002") && said.contains("--at"), "{said}");
    assert!(!said.contains("another calendar"), "{said}");
}

/// A zone step moves where a later step counts, not the instant the session starts at (R4-S12). "The
/// start of the month in +05:45" is 2029-12-31T18:15 in UTC, and the plan used to carry 2030-01-01
/// 00:00 - the Kathmandu wall clock, read as UTC.
#[test]
fn a_preset_zone_step_keeps_its_instant_in_the_session_zone() {
    let moment = r#"{"base":{"absolute":"2030-01-15T00:00:00"},"steps":[{"zone":"+05:45"},{"snap":"start-of-month"}]}"#;
    let dir = catalogue_with("zone-step", "null", moment, 1);
    let out = preset_plan(&dir, "zone-step");
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(planned_moment(&out), "2029-12-31T18:15:00");
}

/// A preset's speed has the ceiling `--mode xN` has, and the refusal names the preset (R4-S12): the
/// plan used to approve it with exit 0, and the core refused the start with a message that named no
/// file.
#[test]
fn a_preset_faster_than_a_session_can_run_is_refused_by_name() {
    let moment = r#"{"base":"today","steps":[]}"#;
    let dir = catalogue_with("too-fast", "null", moment, 1_000_001);
    let out = preset_plan(&dir, "too-fast");
    let _ = std::fs::remove_dir_all(&dir);
    let said = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(said.contains("preset 'too-fast'") && said.contains("<= 1000000"), "{said}");
}

/// A moment the core would refuse is refused by the plan, with the core's exit code (R4-S12).
/// Measured before: `--at 1500-01-01T00:00:00` planned with exit 0, and the run exited 1.
#[test]
fn a_plan_refuses_a_moment_outside_the_session_range() {
    for at in ["1500-01-01T00:00:00", "30829-01-01T00:00:00"] {
        let out = Command::new(env!("CARGO_BIN_EXE_chrono"))
            .args(["run", &command_interpreter(), "--at", at, "--zone", "+00:00", "--dry-run"])
            .output()
            .expect("the tool must run");
        let said = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{at}: {said}");
        assert!(said.contains("outside the range"), "{at}: {said}");
    }
}

/// A target named by its bare file name is fingerprinted in the current directory, where the session
/// starts it (R4-S13). Measured before: beside a `jvm.dll` the bare name warned of nothing, and the
/// same file by full path warned of Java.
#[test]
fn a_bare_target_name_is_fingerprinted_where_it_is_started() {
    let dir = scratch("dry-run-bare-name");
    std::fs::copy(command_interpreter(), dir.join("game.exe")).expect("a target to name");
    std::fs::write(dir.join("jvm.dll"), b"").expect("a runtime marker");
    let out = Command::new(env!("CARGO_BIN_EXE_chrono"))
        .current_dir(&dir)
        .args(["run", "game.exe", "--at", "2030-01-01T00:00:00", "--zone", "+00:00", "--dry-run", "--json"])
        .output()
        .expect("the tool must run");
    let _ = std::fs::remove_dir_all(&dir);
    let plan: serde_json::Value = serde_json::from_slice(&out.stdout).expect("a plan");
    let warnings: Vec<&str> = plan["warnings"].as_array().expect("warnings").iter().filter_map(|w| w.as_str()).collect();
    assert!(warnings.contains(&"runtime.java_nanotime_qpc"), "{warnings:?}");
}
