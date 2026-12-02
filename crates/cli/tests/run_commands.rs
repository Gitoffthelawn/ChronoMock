//! `chrono run --json --commands`: a session steered from standard input, end to end.
//!
//! The packages drive sessions this way (docs/08 section 9), so what is checked here is what they rely
//! on: a command written to the tool reaches the running session and is answered under its own id, a
//! command the core refuses and a line that is no command are both answered and the session goes on,
//! and the end of the input ends the session - before it runs, too, which is what a test that crashed
//! at once leaves behind.
//!
//! The target is this test binary itself, as in `session_end.rs`: the ignored probe below waits, reading
//! the clock, until the file the variable names exists, so the session stays open while the commands go
//! in, and the application is still running when the session ends.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{mpsc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Held by every session here. The core allows one session at a time, and the tests of one file run on
/// parallel threads.
static REAL_SESSION: Mutex<()> = Mutex::new(());

/// The file whose existence lets the probe go. Unset, the probe returns at once.
const PROBE_STOP: &str = "CHRONO_RUN_COMMANDS_PROBE_STOP";

/// The probe's own name, which is how the binary is asked to run it and nothing else.
const PROBE: &str = "probe_waits_until_the_test_lets_it_go";

/// The longest the probe waits for its file, in case the test that started it never writes it.
const PROBE_LIMIT: Duration = Duration::from_secs(60);

/// How long the test waits for any one line of the session, far past the core's own heartbeat.
const LINE_WAIT: Duration = Duration::from_secs(30);

/// The moment the session starts at and the one it jumps to. The clock is frozen, so a `state` after
/// the jump shows the moment exactly.
const START: &str = "2030-01-01T00:00:00";
const JUMP: &str = "2031-06-15T12:00:00";

#[test]
#[ignore = "the target of the sessions in this file, not a test on its own"]
fn probe_waits_until_the_test_lets_it_go() {
    let Some(stop) = std::env::var_os(PROBE_STOP) else {
        return;
    };
    let stop = PathBuf::from(stop);
    let started = Instant::now();
    while !stop.exists() && started.elapsed() < PROBE_LIMIT {
        // The wall clock, read the way an application reads it, so the session has a clock read to see.
        let _ = std::time::SystemTime::now();
        std::thread::sleep(Duration::from_millis(50));
    }
    // The probe takes the file away itself: the test that wrote it cannot tell when the probe has seen it.
    let _ = std::fs::remove_file(&stop);
}

/// The injected library, which `cargo test` does not build (`dry_run.rs` has the whole story).
fn injected_library() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_chrono"))
        .parent()
        .expect("the binary under test lives in a directory")
        .join("chrono_hook.dll")
}

/// A session of `chrono run` on the probe, steered from standard input, with its lines arriving on a
/// channel and the file that lets the probe go.
struct Steered {
    tool: Child,
    lines: mpsc::Receiver<String>,
    stop: PathBuf,
    seen: Vec<String>,
    _one_at_a_time: MutexGuard<'static, ()>,
}

impl Steered {
    fn start(name: &str, input: Stdio) -> Steered {
        let one_at_a_time = REAL_SESSION.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let library = injected_library();
        assert!(
            library.is_file(),
            "this test drives a real session and needs {}, which `cargo test` does not build. \
             Run `cargo build --workspace` first - CI and tools/gates.ps1 both do that.",
            library.display()
        );
        let me = std::env::current_exe().expect("the test binary knows its own path");
        let stop = std::env::temp_dir().join(format!("chrono-run-commands-{name}-{}", std::process::id()));
        let _ = std::fs::remove_file(&stop);
        let probe_args = ["--ignored", "--exact", PROBE, "--test-threads", "1"].join(" ");
        let mut tool = Command::new(env!("CARGO_BIN_EXE_chrono"))
            .args(["run", &me.display().to_string(), "--at", START, "--zone", "+00:00", "--mode", "frozen"])
            .args(["--json", "--commands", "--timeout", "90", "--args", &probe_args])
            .env(PROBE_STOP, &stop)
            .stdin(input)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("the tool must start");
        let stdout = tool.stdout.take().expect("piped stdout");
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Steered { tool, lines, stop, seen: Vec::new(), _one_at_a_time: one_at_a_time }
    }

    /// Write one line to the tool's standard input.
    fn send(&mut self, line: &str) {
        let input = self.tool.stdin.as_mut().expect("the session takes commands");
        input.write_all(format!("{line}\n").as_bytes()).expect("the tool reads its input");
        input.flush().expect("the tool reads its input");
    }

    /// The next line that matches, as JSON, after the lines before it - all kept for the message of a
    /// failure, since a missing answer is only explained by what came instead.
    fn until(&mut self, what: &str, matches: impl Fn(&serde_json::Value) -> bool) -> serde_json::Value {
        let deadline = Instant::now() + LINE_WAIT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let line = self.lines.recv_timeout(left).unwrap_or_else(|_| {
                let _ = std::fs::write(&self.stop, b"");
                let _ = self.tool.kill();
                panic!("no {what} within {LINE_WAIT:?}. The session wrote:\n{}", self.seen.join("\n"))
            });
            self.seen.push(line.clone());
            let event: serde_json::Value =
                serde_json::from_str(&line).unwrap_or_else(|e| panic!("not JSON on standard output ({e}): {line}"));
            if matches(&event) {
                return event;
            }
        }
    }

    /// Let the probe go and wait for the tool's exit code.
    fn finish(mut self) -> (i32, Vec<String>) {
        std::fs::write(&self.stop, b"").expect("the file that lets the probe go");
        let deadline = Instant::now() + LINE_WAIT;
        let code = loop {
            if let Some(status) = self.tool.try_wait().expect("the tool can be waited on") {
                break status.code().expect("the tool exits with a code");
            }
            assert!(Instant::now() < deadline, "the tool did not exit after `ended`:\n{}", self.seen.join("\n"));
            std::thread::sleep(Duration::from_millis(50));
        };
        let mut seen = std::mem::take(&mut self.seen);
        seen.extend(self.lines.try_iter());
        (code, seen)
    }
}

impl Drop for Steered {
    /// A test that failed part-way still lets the probe go and stops the tool, so neither outlives it.
    fn drop(&mut self) {
        if !matches!(self.tool.try_wait(), Ok(Some(_))) {
            let _ = std::fs::write(&self.stop, b"");
            let _ = self.tool.kill();
            let _ = self.tool.wait();
        }
    }
}

fn is(event: &serde_json::Value, kind: &str) -> bool {
    event["type"] == kind
}

fn answers(event: &serde_json::Value, kind: &str, id: u64) -> bool {
    is(event, kind) && event["id"] == id
}

/// The exit codes a session that reached its verdict ends with (docs/08 section 8) - not 3, a core lost,
/// nor 6, a session the driver cut short.
const VERDICTS: [i32; 4] = [0, 4, 10, 11];

/// Commands reach the running session and come back answered under their own ids, a refusal included,
/// a line that is no command is answered by the tool and costs nothing else, and the end of the input
/// ends the session while the application still runs.
#[test]
fn a_session_takes_its_commands_from_standard_input_and_ends_with_it() {
    let mut session = Steered::start("steered", Stdio::piped());
    session.until("the first heartbeat", |e| is(e, "state"));

    session.send(&format!(r#"{{"v":1,"type":"jump","id":21,"to":{{"kind":"absolute","local":"{JUMP}"}}}}"#));
    session.until("the ack of the jump", |e| answers(e, "ack", 21));
    let after = session.until("the clock after the jump", |e| is(e, "state"));
    assert!(
        after["fake"]["wall"].as_str().is_some_and(|wall| wall.starts_with(JUMP)),
        "the jump did not land: {after}"
    );

    session.send(r#"{"v":1,"type":"jump","id":22}"#);
    let refused = session.until("the refusal of a line that is no command", |e| answers(e, "error", 22));
    assert_eq!(refused["key"], "protocol.bad_command_ignored", "{refused}");
    assert_eq!(refused["origin"], "driver", "{refused}");

    session.send(r#"{"v":1,"type":"set_multiplier","id":23,"multiplier":-5}"#);
    let refused = session.until("the core's refusal of a backwards speed", |e| answers(e, "error", 23));
    assert_eq!(refused["key"], "time.bad_multiplier", "{refused}");
    assert_eq!(refused["origin"], "core", "{refused}");

    session.send(r#"{"v":1,"type":"query","id":24,"what":"state"}"#);
    session.until("the ack of the query", |e| answers(e, "ack", 24));

    // The refusals left the clock where the jump put it.
    let still = session.until("a heartbeat after the refusals", |e| is(e, "state"));
    assert!(still["fake"]["wall"].as_str().is_some_and(|wall| wall.starts_with(JUMP)), "{still}");

    let closed = Instant::now();
    drop(session.tool.stdin.take());
    let verdict = session.until("the verdict of the session", |e| is(e, "session_verdict"));
    session.until("the end of the session", |e| is(e, "ended"));
    let took = closed.elapsed();
    let (code, seen) = session.finish();
    assert!(
        verdict["warning_keys"].as_array().is_some_and(|keys| keys.iter().any(|k| k == "session.left_running")),
        "the input ended while the application ran, and the session did not say it let it go: {verdict}"
    );
    // Well under the core's idle limit of 15 s, which would end a session that nobody ended.
    assert!(took < Duration::from_secs(10), "the end of the input took {took:?} to end the session");
    assert!(VERDICTS.contains(&code), "exit code {code}, not a verdict:\n{}", seen.join("\n"));
}

/// An input that is closed from the start - the caller gone before the session ran - still ends the
/// session as soon as it runs, rather than leaving the application on the session's clock.
#[test]
fn an_input_closed_before_the_session_runs_ends_it_once_it_runs() {
    let mut session = Steered::start("closed", Stdio::null());
    session.until("the end of the session", |e| is(e, "ended"));
    let (code, seen) = session.finish();
    assert!(seen.iter().any(|line| line.contains("\"session_verdict\"")), "{}", seen.join("\n"));
    assert!(VERDICTS.contains(&code), "exit code {code}, not a verdict:\n{}", seen.join("\n"));
}
