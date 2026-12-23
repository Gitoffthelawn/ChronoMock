//! A program Windows starts for the application is named, because no hook is in it and it runs on the real
//! clock (`chrono_mech::OutsideStarts`).
//!
//! The target is a script that asks WMI to start a program, so the new process comes out of a process of the
//! system the way one started through the desktop shell or as a scheduled task does. WMI is the one of them
//! that needs neither a desktop nor an administrator, so this runs wherever the tests do. The program is a
//! copy of the command interpreter, waiting on a loopback ping for longer than the session needs to see it.

#[path = "support/command_interpreter.rs"]
mod command_interpreter;
#[path = "support/real_session.rs"]
mod real_session;
#[path = "support/scratch.rs"]
mod scratch;

use std::process::{Command, Stdio};

use command_interpreter::command_interpreter;
use real_session::one_real_session_at_a_time;
use scratch::scratch;

const KEY: &str = "session.started_outside";

/// Has WMI start the command line in the variable `LINE`, and says so when it did not.
const ASK_WMI: &str = "powershell -NoProfile -NonInteractive -Command \"$r = Invoke-CimMethod -ClassName Win32_Process \
                       -MethodName Create -Arguments @{CommandLine=$env:LINE}; if ($r.ReturnValue -ne 0) { exit 9 }\" || exit /b 9\r\n";

/// The session verdict of a run of a script holding `body`, in a folder with an `app` holding the script and
/// `console.exe`, and an `other` holding `stranger.exe`. With it, everything the run said.
fn verdict_of(name: &str, body: &str) -> (serde_json::Value, String) {
    let folder = scratch(name);
    let (app, other) = (folder.join("app"), folder.join("other"));
    for (dir, program) in [(&app, "console.exe"), (&other, "stranger.exe")] {
        std::fs::create_dir_all(dir).expect("a folder of the test's own");
        std::fs::copy(command_interpreter(), dir.join(program)).expect("the command interpreter is copied");
    }
    let script = app.join("app.cmd");
    std::fs::write(&script, format!("@echo off\r\n{body}ping -n 3 127.0.0.1 >nul\r\n")).expect("the script is written");
    let out = Command::new(env!("CARGO_BIN_EXE_chrono"))
        .arg("run")
        .arg(&script)
        .args(["--at", "2091-06-15T12:00:00", "--zone", "+00:00", "--json"])
        .stdin(Stdio::null())
        .output()
        .expect("the tool must run");
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    let context = format!("exit {:?}\nstdout:\n{said}\nstderr:\n{}", out.status.code(), String::from_utf8_lossy(&out.stderr));
    let events = said.lines().filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok()).collect::<Vec<_>>();
    let ended = events.iter().find(|event| event["type"] == "ended").unwrap_or_else(|| panic!("no end. {context}"));
    assert_eq!(ended["target_exit_code"], 0, "WMI did not start the program, so this shows nothing. {context}");
    let verdict = events.iter().find(|event| event["type"] == "session_verdict").unwrap_or_else(|| panic!("no verdict. {context}"));
    // The program outlives the session by a second or two and holds its own file, so the folder may stay.
    let _ = std::fs::remove_dir_all(&folder);
    (verdict.clone(), context)
}

fn images(verdict: &serde_json::Value) -> Vec<&str> {
    verdict["uncovered_children"].as_array().into_iter().flatten().filter_map(|child| child["image"].as_str()).collect()
}

fn warned(verdict: &serde_json::Value) -> bool {
    verdict["warning_keys"].as_array().into_iter().flatten().any(|key| key == KEY)
}

#[test]
fn a_program_of_the_application_that_windows_starts_is_named_and_counts() {
    let _session = one_real_session_at_a_time();
    let body = format!("set LINE=\"%~dp0console.exe\" /d /c ping -n 5 127.0.0.1\r\n{ASK_WMI}");
    let (verdict, context) = verdict_of("outside-named", &body);
    assert_eq!(images(&verdict), ["console.exe"], "{context}");
    assert_eq!(verdict["uncovered_children_total"], 1, "{context}");
    assert!(warned(&verdict), "nothing says why it is there. {context}");
    assert_ne!(verdict["verdict"], "works", "a program of the application ran on the real clock. {context}");
}

/// The same program started by the application itself is on the session clock, and one of another folder that
/// WMI starts meanwhile is somebody else's.
#[test]
fn neither_a_program_the_application_starts_itself_nor_one_of_another_folder_is_named() {
    let _session = one_real_session_at_a_time();
    let own = "start \"\" /b \"%~dp0console.exe\" /d /c ping -n 3 127.0.0.1 >nul\r\n";
    let body = format!("{own}set LINE=\"%~dp0..\\other\\stranger.exe\" /d /c ping -n 5 127.0.0.1\r\n{ASK_WMI}");
    let (verdict, context) = verdict_of("outside-quiet", &body);
    assert!(images(&verdict).is_empty(), "{context}");
    assert!(!warned(&verdict), "{context}");
    assert_eq!(verdict["verdict"], "works", "{context}");
}
