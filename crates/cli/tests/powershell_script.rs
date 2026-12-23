//! A PowerShell script as the target, run for real (ADR-32): it runs on the session clock with its
//! arguments as they were given, a script Windows blocks is refused before anything starts, and Windows
//! PowerShell finds its own modules whatever terminal the session was started from.
//!
//! The evidence is the file the script writes, not the exit code. PowerShell exits 1 for a script it was
//! not allowed to run, exactly as it does for one that ran and failed, and a session reported such a
//! script as one that worked (measured 2026-12-22) - which is what the refusal is there for.
//!
//! The policy of the machine these run on is not known, so each test names one: `Restricted` handed to
//! the session the way a PowerShell hands its own down, or `--allow-script`.

#[path = "support/real_session.rs"]
mod real_session;
#[path = "support/scratch.rs"]
mod scratch;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use real_session::one_real_session_at_a_time;
use scratch::scratch;

/// What a PowerShell hands down to what it starts, and what stands for this machine's policy here.
const POLICY_VARIABLE: &str = "PSExecutionPolicyPreference";

/// Writes down what the script got and what it saw: its arguments, the year on its clock, the version
/// that runs it, and whether a command from a module of PowerShell's own was found.
const WITNESS: &str = r#"param([Parameter(ValueFromRemainingArguments)] [string[]] $rest)
$given = ($args + $rest | Where-Object { $null -ne $_ } | ForEach-Object { "[$_]" }) -join ''
$module = if (Get-Command Get-FileHash -ErrorAction SilentlyContinue) { 'found' } else { 'lost' }
[IO.File]::WriteAllText((Join-Path $PSScriptRoot 'saw.txt'), "$given $((Get-Date).Year) $($PSVersionTable.PSVersion.Major) $module")
exit 7
"#;

/// A folder named the way that breaks a command line, or a path read as a pattern, with a script in it.
fn script_folder(name: &str, script: &str) -> (PathBuf, PathBuf) {
    let dir = scratch(&format!("powershell {name} R&D (x86) [1]"));
    let path = dir.join("probe it.ps1");
    std::fs::write(&path, script).expect("the script");
    (dir, path)
}

fn chrono(script: &Path, more: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_chrono"));
    command.arg("run").arg(script).args(["--at", "2038-01-19T03:14:07"]).args(more);
    command
}

fn said(out: &Output) -> String {
    format!("stdout: {} stderr: {}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

/// What the script wrote down, or `None` when it never ran.
fn saw(dir: &Path) -> Option<String> {
    std::fs::read_to_string(dir.join("saw.txt")).ok()
}

/// Windows PowerShell, from an environment a PowerShell 7 terminal leaves: a module folder of version 7
/// ahead of its own, holding a module under a name Windows PowerShell has too, which it cannot load.
#[test]
fn a_powershell_script_runs_on_the_session_clock_with_its_arguments() {
    let _session = one_real_session_at_a_time();
    let (dir, script) = script_folder("args", WITNESS);
    let of_seven = dir.join("PowerShell").join("Modules");
    let module = of_seven.join("Microsoft.PowerShell.Utility");
    std::fs::create_dir_all(&module).expect("a module folder");
    std::fs::write(
        module.join("Microsoft.PowerShell.Utility.psd1"),
        "@{ ModuleVersion = '7.0.0.0'; PowerShellVersion = '7.0'; CompatiblePSEditions = @('Core'); CmdletsToExport = @() }",
    )
    .expect("a module");
    let own = r"C:\Windows\System32\WindowsPowerShell\v1.0\Modules";
    let out = chrono(&script, &["--allow-script", "--powershell", "5", "--args", r#""one a" a&b 50% "" last"#])
        .env("PSModulePath", format!("{};{own}", of_seven.display()))
        .output()
        .expect("the tool must run");
    let said = said(&out);
    assert_eq!(saw(&dir).as_deref(), Some("[one a][a&b][50%][][last] 2038 5 found"), "{said}");
    assert!(said.lines().any(|line| line.trim_start().starts_with("exited:") && line.contains("code 7")), "the code the script ended with is reported: {said}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// PowerShell 7 for a script that asks for it, where there is one. Every image CI runs on has it.
#[test]
fn a_script_that_asks_for_powershell_7_gets_it() {
    let _session = one_real_session_at_a_time();
    let (dir, script) = script_folder("seven", &format!("#requires -Version 7\n{WITNESS}"));
    let out = chrono(&script, &["--allow-script", "--args", "one"]).output().expect("the tool must run");
    let said = said(&out);
    if said.contains("target.powershell_missing") {
        assert_eq!((out.status.code(), saw(&dir)), (Some(2), None), "refused, and nothing ran: {said}");
        eprintln!("there is no PowerShell 7 here, so only its refusal was checked");
    } else {
        assert_eq!(saw(&dir).as_deref(), Some("[one] 2038 7 found"), "{said}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The evidence names the PowerShell that ran the script, not the one the file would get now: this script
/// asks for the other version once it has started.
#[test]
fn the_evidence_names_the_powershell_that_ran_the_script() {
    let _session = one_real_session_at_a_time();
    let (dir, script) = script_folder("evidence", &WITNESS.replace("exit 7", "Add-Content -LiteralPath $PSCommandPath \"`n#requires -Version 7\"\nexit 7"));
    let report = dir.join("evidence.txt");
    let out = chrono(&script, &["--allow-script", "--report", report.to_str().expect("text")]).output().expect("the tool must run");
    let said = said(&out);
    let changed = std::fs::read_to_string(&script).expect("the script");
    assert!(changed.trim_end().ends_with("#requires -Version 7"), "the script changed itself: {said}");
    let evidence = std::fs::read_to_string(&report).unwrap_or_else(|e| panic!("no evidence ({e}): {said}"));
    assert!(evidence.contains("(run by Windows PowerShell 5.1)"), "{evidence}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The run and its plan refuse a blocked script alike, naming the way past it, and it never runs. The
/// same script under the same policy runs with that option, which is what says the refusal was the
/// policy's doing.
#[test]
fn a_script_windows_blocks_is_refused_before_it_starts() {
    let _session = one_real_session_at_a_time();
    let (dir, script) = script_folder("blocked", WITNESS);
    for more in [&[][..], &["--dry-run"]] {
        let out = chrono(&script, more).env(POLICY_VARIABLE, "Restricted").output().expect("the tool must run");
        let said = said(&out);
        assert_eq!((out.status.code(), saw(&dir)), (Some(2), None), "{more:?}: {said}");
        assert!(said.contains("--allow-script"), "{more:?} names the way past it: {said}");
    }
    let out = chrono(&script, &["--allow-script"]).env(POLICY_VARIABLE, "Restricted").output().expect("the tool must run");
    assert!(saw(&dir).is_some(), "the option starts it: {}", said(&out));
    let _ = std::fs::remove_dir_all(&dir);
}
