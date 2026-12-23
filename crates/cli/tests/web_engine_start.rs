//! The switches a session asks of a WebView2 browser are on the command line the application starts it with,
//! whatever the application does with its environment (ADR-33).
//!
//! The browser here is the command interpreter under the browser's file name, told to print the command line
//! it was started with, so a test needs no web engine and reads exactly what the hook wrote. The target is a
//! script that starts it for three data folders: one nobody has open, one a browser outside the session has
//! open without a debugging port, and one a browser outside has open with the port a session writes.
//! WebView2 opens a page in a browser already running only for a line with the same switches, so each of
//! the three gets a line of its own.
//!
//! A session run as administrator asks no port of any browser: that takes `--elevated-embedded`, which the
//! tester has to choose. What these tests expect follows the rights they run with, so a machine that builds
//! as administrator holds that rule and one with ordinary rights holds the port itself.

#[path = "support/command_interpreter.rs"]
mod command_interpreter;
#[path = "support/real_session.rs"]
mod real_session;
#[path = "support/scratch.rs"]
mod scratch;

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use command_interpreter::command_interpreter;
use real_session::one_real_session_at_a_time;
use scratch::scratch;

const PORT: &str = "--remote-debugging-port=0";
const ALREADY_RUNNING: &str = "embedded.engine_already_running";

/// The data folders the script opens, and the line each browser printed is in the file of the same name.
const NOBODY_HAS: &str = "nobody";
const OPEN_WITHOUT_PORT: &str = "plain";
const OPEN_WITH_PORT: &str = "given";

/// Whether a session started from here asks a browser for the port, when no option speaks of it.
fn asks_for_the_port() -> bool {
    let elevated = chrono_mech::process_elevated(std::process::id()).expect("this process may read its own token");
    println!("this test runs {}", if elevated { "as administrator" } else { "with ordinary rights" });
    !elevated
}

/// A browser that runs outside the session until it is dropped: it waits for a line of input nobody writes.
struct Outside(Child);

impl Outside {
    fn start(browser: &Path, folder: &Path, switches: &str) -> Self {
        let waits = format!("/d /c set /p X= & rem --user-data-dir=\"{}\" {switches}", folder.display());
        let child = Command::new(browser).raw_arg(waits).stdin(Stdio::piped()).stdout(Stdio::null()).spawn();
        Outside(child.expect("the copy of the command interpreter starts"))
    }
}

impl Drop for Outside {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The line of a script that starts a browser for `data` and keeps the line it was started with.
fn starts_browser(data: &str) -> String {
    format!("\"%~dp0msedgewebview2.exe\" /d /c echo %%CMDCMDLINE%% --user-data-dir=\"%~dp0{data}\" > \"%~dp0{data}.txt\"\r\n")
}

fn waits(seconds: u32) -> String {
    format!("ping -n {} 127.0.0.1 >nul\r\n", seconds + 1)
}

/// Asks Windows for a browser whose file is no program, and ends the script with 9 when that worked.
fn fails_to_start_a_browser(data: &str) -> String {
    format!(
        "set FILE=%~dp0broken\\msedgewebview2.exe\r\nset ARGS=--user-data-dir=\"%~dp0{data}\"\r\n\
         powershell -NoProfile -NonInteractive -Command \"$s = New-Object Diagnostics.ProcessStartInfo; $s.FileName = $env:FILE; \
         $s.Arguments = $env:ARGS; $s.UseShellExecute = $false; try {{ [void][Diagnostics.Process]::Start($s) }} catch {{ exit 0 }}; \
         exit 9\" || exit /b 9\r\n"
    )
}

/// What one session left behind: the line each browser was started with, and the protocol it wrote.
struct Session {
    folder: PathBuf,
    said: String,
    context: String,
}

impl Session {
    /// Run a script that starts a browser for each of the three folders, after `pause` seconds of its own.
    fn run(name: &str, pause: u32, options: &[&str]) -> Session {
        let starts = [NOBODY_HAS, OPEN_WITHOUT_PORT, OPEN_WITH_PORT].map(starts_browser);
        // The wait at the end keeps the session going past its guard window, so it gives a verdict.
        Session::of(name, &format!("{}{}{}", waits(pause), starts.concat(), waits(1)), options)
    }

    /// Run a script of these `lines` under a session with `options`, beside the two browsers outside it.
    fn of(name: &str, lines: &str, options: &[&str]) -> Session {
        let folder = scratch(name);
        let browser = folder.join("msedgewebview2.exe");
        std::fs::copy(command_interpreter(), &browser).expect("the command interpreter is copied");
        let broken = folder.join("broken");
        std::fs::create_dir_all(&broken).expect("a folder of the test's own");
        std::fs::write(broken.join("msedgewebview2.exe"), "not a program").expect("the file is written");
        let script = folder.join("start.cmd");
        std::fs::write(&script, format!("@echo off\r\n{lines}")).expect("the script is written");

        let _plain = Outside::start(&browser, &folder.join(OPEN_WITHOUT_PORT), "");
        let _given = Outside::start(&browser, &folder.join(OPEN_WITH_PORT), PORT);
        let out = Command::new(env!("CARGO_BIN_EXE_chrono"))
            .arg("run")
            .arg(&script)
            .args(["--at", "2091-06-15T12:00:00", "--zone", "+00:00", "--json"])
            .args(options)
            .stdin(Stdio::null())
            .output()
            .expect("the tool must run");
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        let context = format!("exit {:?}\nstdout:\n{said}\nstderr:\n{}", out.status.code(), String::from_utf8_lossy(&out.stderr));
        Session { folder, said, context }
    }

    /// Whether the browser started for `data` had the session's port on its line. The line has to be there
    /// and name the folder: a browser that never started has no port either.
    fn has_port(&self, data: &str) -> bool {
        let line = std::fs::read_to_string(self.folder.join(format!("{data}.txt"))).unwrap_or_default();
        assert!(line.contains(&format!("\\{data}\"")), "the browser for {data} printed no line: {line:?}\n{}", self.context);
        line.contains(PORT)
    }

    /// The folder goes when the test is done with it, so one left behind is what a failed test looked at.
    fn done(self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

#[test]
fn a_browser_gets_the_port_unless_one_without_it_has_the_folder_open() {
    let _session = one_real_session_at_a_time();
    let asks = asks_for_the_port();
    let session = Session::run("engine-start", 0, &[]);
    assert_eq!(session.has_port(NOBODY_HAS), asks, "a browser that starts afresh. {}", session.context);
    assert!(!session.has_port(OPEN_WITHOUT_PORT), "WebView2 refuses a page asked for with another switch. {}", session.context);
    assert!(session.has_port(OPEN_WITH_PORT), "the browser there has it. {}", session.context);
    assert_eq!(session.said.contains(ALREADY_RUNNING), asks, "why that page is on the real clock. {}", session.context);
    session.done();
}

/// Whether the report says that a page opened in a browser from outside the session. One older than the session
/// is that whatever it carries, as the browser an earlier session left with its application does. A start that
/// failed opened no page anywhere.
#[test]
fn a_browser_older_than_the_session_is_told_of_and_a_start_that_failed_is_not() {
    let _session = one_real_session_at_a_time();
    let asks = asks_for_the_port();
    for (lines, said) in [
        (starts_browser(NOBODY_HAS), false),
        (starts_browser(OPEN_WITH_PORT), asks),
        (fails_to_start_a_browser(OPEN_WITHOUT_PORT), false),
    ] {
        let session = Session::of("engine-older", &format!("{lines}{}", waits(1)), &[]);
        assert!(session.said.contains("\"target_exit_code\":0"), "the script did not do its part. {}", session.context);
        assert_eq!(session.said.contains(ALREADY_RUNNING), said, "{lines}\n{}", session.context);
        session.done();
    }
}

/// The option that leaves web engines alone: nothing is asked of a browser and nothing is said of one. It
/// also shows that the port above comes from the session, not from this machine.
#[test]
fn a_session_told_to_leave_web_engines_alone_asks_nothing_of_a_browser() {
    let _session = one_real_session_at_a_time();
    let session = Session::run("engine-alone", 0, &["--no-embedded"]);
    assert!(!session.has_port(NOBODY_HAS), "{}", session.context);
    assert!(!session.has_port(OPEN_WITHOUT_PORT), "{}", session.context);
    assert!(session.has_port(OPEN_WITH_PORT), "the browser there decides, or its page would be refused. {}", session.context);
    assert!(!session.said.contains(ALREADY_RUNNING), "{}", session.context);
    session.done();
}

/// A program the session let go: no browser of its own opens a port any more, and a page in one that still
/// runs from the session opens as it did.
#[test]
fn after_the_session_a_browser_gets_the_port_only_where_one_with_it_still_runs() {
    let _session = one_real_session_at_a_time();
    let session = Session::run("engine-after", 4, &["--ticks", "1"]);
    assert!(session.said.contains("session.left_running"), "the script has to outlive the session. {}", session.context);
    assert!(!session.has_port(NOBODY_HAS), "a port nobody asked for after the end. {}", session.context);
    assert!(!session.has_port(OPEN_WITHOUT_PORT), "{}", session.context);
    assert!(session.has_port(OPEN_WITH_PORT), "a page in the browser of the session would be refused. {}", session.context);
    session.done();
}

/// A browser of the session that still runs when the session ends keeps the switches it was given, and
/// WebView2 refuses it to a program with other ones, so the report says so. One that was given none keeps
/// nothing.
#[test]
fn a_browser_that_outlives_the_session_is_named_only_when_the_session_gave_it_switches() {
    let _session = one_real_session_at_a_time();
    let browser = format!("\"%~dp0msedgewebview2.exe\" /d /c ping -n 5 127.0.0.1 ^>nul ^& rem --user-data-dir=\"%~dp0{NOBODY_HAS}\"\r\n");
    let asks = asks_for_the_port();
    for (options, said) in [(&["--ticks", "2"][..], asks), (&["--ticks", "2", "--no-embedded"][..], false)] {
        let session = Session::of("engine-stays", &browser, options);
        assert!(session.said.contains("session.left_running"), "the browser has to outlive the session. {}", session.context);
        assert_eq!(session.said.contains("embedded.engine_outlives_session"), said, "{options:?} {}", session.context);
        session.done();
    }
}
