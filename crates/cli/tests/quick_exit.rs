//! A program that ends at once ends its session, unless a windowed program was in its family (ADR-4,
//! owner decision 2026-10-27).
//!
//! The guard window after the start reads an exit inside it as the second instance of a single-instance
//! application handing its work to the first. Until 2026-10-27 it read every such exit that way, so a
//! console tool that did its work in a few milliseconds - a date printed, a commit made, a file written,
//! each measured with the session's date in it - was reported as a session that never took effect, with
//! exit code 12. The suspicion now needs a windowed program in the family, which is what a hand-off is,
//! and the hook says which kind each process is (`Cov.subsystem`).
//!
//! The system targets come with every Windows installation, so this runs on a clean runner: the command
//! interpreter as the console program, and `rundll32.exe` with nothing to run as the windowed one, which
//! ends at once without showing anything (measured: 1 to 3 ms after the start, both bitnesses). The
//! 32-bit interpreter of a 64-bit system is the child the hook cannot enter. The targets that are not system
//! programs are written here, a few bytes of console program each: one whose PE header lies past the first
//! page, the same with its header in the first page as the control, and ones that end by returning
//! from their entry point (`support/console_program.rs`).

#[path = "support/console_program.rs"]
mod console_program;
#[path = "support/real_session.rs"]
mod real_session;
#[path = "support/scratch.rs"]
mod scratch;

use std::process::Command;

use console_program::{write_console_program, Ending, LEFT_THREAD_EXIT, MAIN_THREAD_EXIT};
use real_session::one_real_session_at_a_time;
use scratch::scratch;

/// A program from the system folder, by full path, because the target is never searched for on PATH.
fn system_program(name: &str) -> String {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
    format!(r"{root}\System32\{name}")
}

/// One session over `program`, with the protocol on stdout: its exit code, stdout and stderr. Every
/// program here ends within milliseconds, so the session is given a minute: a session that does not end
/// fails the test with exit code 6 instead of holding the run.
fn session(program: &str, args: Option<&str>) -> (Option<i32>, String, String) {
    let _session = one_real_session_at_a_time();
    let mut command = Command::new(env!("CARGO_BIN_EXE_chrono"));
    command.args(["run", program, "--at", "2091-06-15T12:00:00", "--zone", "+00:00", "--timeout", "60", "--json"]);
    if let Some(args) = args {
        command.args(["--args", args]);
    }
    let out = command.output().expect("the tool must run");
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

/// The command interpreter told to end at once is a console program that does its work inside the guard
/// window, and its session ends the way any other does: a verdict for the family, no vanish, exit 0.
#[test]
fn a_console_program_that_ends_at_once_ends_its_session_instead_of_vanishing() {
    let (code, stdout, stderr) = session(&system_program("cmd.exe"), Some("/c exit 0"));
    let context = format!("exit {code:?}\nstdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(!stdout.contains("\"vanished\""), "a console program that ended was called a vanish. {context}");
    assert!(stdout.contains("\"session_verdict\""), "the session ended without a family verdict. {context}");
    assert_eq!(code, Some(0), "the interpreter read the session's clock, so the session works. {context}");
}

/// The guard window asks the hook's ring which children ran uncovered, and the ring names each child
/// once. A console family that ended inside the window goes on to its report, so the children the window
/// named have to reach it: the 32-bit interpreter a 64-bit one starts is such a child, which the hook
/// cannot enter, and both end at once. The report names as many children as it counts.
#[test]
#[cfg(target_pointer_width = "64")]
fn a_console_family_that_ends_at_once_names_the_children_it_ran_uncovered() {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
    let other_bitness = format!(r"{root}\SysWOW64\cmd.exe /c exit 0");
    let (code, stdout, stderr) = session(&system_program("cmd.exe"), Some(&format!("/c {other_bitness}")));
    let context = format!("exit {code:?}\nstdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(!stdout.contains("\"vanished\""), "a console family that ended was called a vanish. {context}");
    let verdict = stdout
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .find(|event| event["type"] == "session_verdict")
        .unwrap_or_else(|| panic!("the session gave no verdict. {context}"));
    let total = verdict["uncovered_children_total"].as_u64().unwrap_or(0);
    let named = verdict["uncovered_children"].as_array().map_or(0, Vec::len) as u64;
    assert!(total >= 1, "the 32-bit child was not counted as uncovered. {context}");
    assert_eq!(named, total, "the report counts children it does not name. {context}");
}

/// The code the program of a session ended with, from the session's `ended` event.
fn own_exit_code(stdout: &str) -> Option<i64> {
    stdout
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .find(|event| event["type"] == "ended")
        .and_then(|ended| ended["target_exit_code"].as_i64())
}

/// A console program whose PE header lies past the first page of its image is a console program all the
/// same, and the hook reads its subsystem wherever the header is, so its session ends the way any other
/// does. The same program with its header in the first page is the control: a refusal or a crash there
/// means the bytes written here are wrong, not the reading.
#[test]
fn a_console_program_with_its_pe_header_past_the_first_page_ends_its_session() {
    let dir = scratch("quick-exit");
    let cases = [("header-in-first-page", 0x80, 0x1000), ("header-past-first-page", 0x1100, 0x2000)];
    let mut results = Vec::new();
    for (name, pe, align) in cases {
        let program = dir.join(format!("{name}.exe"));
        write_console_program(&program, pe, align, Ending::ExitProcess);
        let (code, stdout, stderr) = session(&program.to_string_lossy(), None);
        results.push((name, code, own_exit_code(&stdout), format!("{name}: exit {code:?}\nstdout:\n{stdout}\nstderr:\n{stderr}")));
    }
    let _ = std::fs::remove_dir_all(&dir);
    for (name, code, own_code, context) in results {
        assert_eq!(own_code, Some(i64::from(MAIN_THREAD_EXIT)), "{name} did not end with its own code. {context}");
        assert!(!context.contains("target.single_instance_suspected"), "{name} was suspected of handing off. {context}");
        assert_eq!(code, Some(0), "{name} ran under the session, which works. {context}");
    }
}

/// A program that ends by returning from its entry point ends its only thread, and Windows ends a process
/// with its last thread, with that thread's code. The hook's watcher is a thread of the process too, and it
/// waits on the core for as long as the session runs, so it lets the program go once the program's own
/// threads are gone: the session ends with the program's code, the same as without a session.
///
/// A thread the Windows loader started for its own work is not the program's. One is left behind now and
/// then after the hook's library was loaded, idle for about a minute, and the session of a program that had
/// ended waited for it. The program here leaves such a thread every time, for longer than the session may
/// last.
#[test]
fn a_program_that_returns_from_its_entry_point_ends_its_session() {
    let dir = scratch("quick-exit-return");
    let endings = [
        ("returns", Ending::Return),
        ("returns-beside-a-loader-thread", Ending::ReturnLeaving { ms: 90_000, loaders: true }),
    ];
    let mut results = Vec::new();
    for (name, ending) in endings {
        let program = dir.join(format!("{name}.exe"));
        write_console_program(&program, 0x80, 0x1000, ending);
        let (code, stdout, stderr) = session(&program.to_string_lossy(), None);
        let context = format!("{name}: exit {code:?}\nstdout:\n{stdout}\nstderr:\n{stderr}");
        results.push((code, own_exit_code(&stdout), context));
    }
    let _ = std::fs::remove_dir_all(&dir);
    for (code, own_code, context) in results {
        assert_ne!(code, Some(6), "the program ended, yet its session ran until the timeout. {context}");
        assert_eq!(own_code, Some(i64::from(MAIN_THREAD_EXIT)), "the program did not end with its own code. {context}");
        assert_eq!(code, Some(0), "the program ran under the session, which works. {context}");
    }
}

/// A program whose main thread ends first lives on in its other threads, under a session as without one, and
/// ends with the code of the thread that ended last. Run without a session first, so the code asked of the
/// session is the one Windows gives.
#[test]
fn a_program_that_outlives_its_main_thread_ends_with_its_last_threads_code() {
    let dir = scratch("quick-exit-last-thread");
    let program = dir.join("lives-on.exe");
    write_console_program(&program, 0x80, 0x1000, Ending::ReturnLeaving { ms: 400, loaders: false });
    let alone = Command::new(&program).status().expect("the program runs without a session").code();
    let (code, stdout, stderr) = session(&program.to_string_lossy(), None);
    let _ = std::fs::remove_dir_all(&dir);
    let context = format!("exit {code:?}\nstdout:\n{stdout}\nstderr:\n{stderr}");
    assert_eq!(alone, Some(i32::from(LEFT_THREAD_EXIT)), "Windows gave another thread's code");
    assert_eq!(own_exit_code(&stdout), Some(i64::from(LEFT_THREAD_EXIT)), "the session cut the program short. {context}");
    assert_eq!(code, Some(0), "the program ran under the session, which works. {context}");
}

/// A windowed program that ends at once is what the second instance of a single-instance application
/// looks like from outside, and the suspicion stays: exit 12, named.
#[test]
fn a_windowed_program_that_ends_at_once_is_still_a_suspected_hand_off() {
    let (code, stdout, stderr) = session(&system_program("rundll32.exe"), None);
    let context = format!("exit {code:?}\nstdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(
        stdout.contains("target.single_instance_suspected"),
        "a windowed program that ended at once was not suspected of handing off. {context}"
    );
    assert_eq!(code, Some(12), "{context}");
}
