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

#[path = "support/real_session.rs"]
mod real_session;
#[path = "support/search_with.rs"]
mod search_with;

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{mpsc, MutexGuard};
use std::time::{Duration, Instant};

use real_session::one_real_session_at_a_time;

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
        let one_at_a_time = one_real_session_at_a_time();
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
    fn send(&mut self, line: impl AsRef<[u8]>) {
        let input = self.tool.stdin.as_mut().expect("the session takes commands");
        input.write_all(&[line.as_ref(), b"\n"].concat()).expect("the tool reads its input");
        input.flush().expect("the tool reads its input");
    }

    /// The next line that matches, as JSON, after the lines before it - all kept for the message of a
    /// failure, since a missing answer is only explained by what came instead.
    fn until(&mut self, what: &str, matches: impl Fn(&serde_json::Value) -> bool) -> serde_json::Value {
        let deadline = Instant::now() + LINE_WAIT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let line = self.lines.recv_timeout(left).unwrap_or_else(|missing| {
                let _ = std::fs::write(&self.stop, b"");
                let _ = self.tool.kill();
                let how = match missing {
                    mpsc::RecvTimeoutError::Timeout => format!("within {LINE_WAIT:?}"),
                    mpsc::RecvTimeoutError::Disconnected => "before the tool stopped writing".to_string(),
                };
                panic!("no {what} {how}. The session wrote:\n{}", self.seen.join("\n"))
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

    session.send(format!(r#"{{"v":1,"type":"jump","id":21,"to":{{"kind":"absolute","local":"{JUMP}"}}}}"#));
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

mod properties {
    use super::*;
    use super::search_with::search_with;
    use proptest::prelude::*;
    use proptest::sample::select;

    /// A session a case, a second and a half of it, so a run draws few of them: two for a pull request and,
    /// in the weekly run, as many as fit in its minutes.
    fn session_cases() -> u32 {
        (ProptestConfig::default().cases / 128).clamp(1, 400)
    }

    /// What one line has to be answered with. The core and the tool answer apart, each in the order the
    /// lines came, because the tool refuses what is no command without asking the core.
    #[derive(Debug, Clone, PartialEq)]
    enum Owed {
        /// The core takes it, and the clock it shows next is the one asked for.
        Taken(Clock),
        /// The core refuses it, under this key when the line is wrong in one known way.
        Refused(Option<&'static str>),
        /// The tool refuses it as no command, naming the id only when the line does.
        NoCommand { key: &'static str, named: bool },
        /// Nothing: an empty line.
        Nothing,
    }

    /// What a taken command does to the clock.
    #[derive(Debug, Clone, PartialEq)]
    enum Clock {
        Runs,
        RunsAt(i64),
        /// Moved, to this moment when it was named in the session's own zone.
        Moved(Option<String>),
    }

    /// One line, with `ID` where its own id goes.
    #[derive(Clone)]
    struct Sent {
        line: Vec<u8>,
        owed: Owed,
    }

    impl std::fmt::Debug for Sent {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "{} -> {:?}", String::from_utf8_lossy(&self.line), self.owed)
        }
    }

    fn command(fields: String, owed: Owed) -> Sent {
        Sent { line: format!(r#"{{"v":1,"id":ID,{fields}}}"#).into_bytes(), owed }
    }

    /// The fastest clock a session takes (`MULTIPLIER_MAX`), and one past it.
    const FASTEST: i64 = 1_000_000;

    fn speed() -> impl Strategy<Value = Sent> {
        let taken = prop_oneof![select(vec![0, 1, 2, 60, FASTEST]), 1..=FASTEST];
        let refused = select(vec![-1, -60, FASTEST + 1, i64::MAX, i64::MIN]);
        let line = |n: i64, owed| command(format!(r#""type":"set_multiplier","multiplier":{n}"#), owed);
        prop_oneof![
            3 => taken.prop_map(move |n| line(n, Owed::Taken(Clock::RunsAt(n)))),
            1 => refused.prop_map(move |n| line(n, Owed::Refused(Some("time.bad_multiplier")))),
        ]
    }

    fn jump() -> impl Strategy<Value = Sent> {
        let moment = (1990i32..2400, 1u32..=12, 1u32..=28, 0u32..24, 0u32..60)
            .prop_map(|(y, mo, d, h, mi)| format!("{y}-{mo:02}-{d:02}T{h:02}:{mi:02}:00"));
        let to = |fields: String, owed| command(format!(r#""type":"jump","to":{{{fields}}}"#), owed);
        let bad = select(vec![
            (r#""kind":"absolute","local":"2031-02-30T00:00:00""#, None),
            (r#""kind":"absolute","local":"soon""#, None),
            (r#""kind":"absolute""#, Some("moment.invalid")),
            (r#""kind":"relative","delta":"++1d""#, Some("moment.invalid")),
            (r#""kind":"relative","delta":"+99999999999999999999y""#, Some("moment.invalid")),
            (r#""kind":"relative""#, Some("moment.invalid")),
            (r#""kind":"sideways""#, Some("moment.unsupported_kind")),
        ]);
        prop_oneof![
            3 => moment.clone().prop_map(move |at| {
                to(format!(r#""kind":"absolute","local":"{at}""#), Owed::Taken(Clock::Moved(Some(at))))
            }),
            1 => (moment, -840i32..=840).prop_map(move |(at, bias)| {
                to(format!(r#""kind":"absolute","local":"{at}","tz_bias_min":{bias}"#), Owed::Taken(Clock::Moved(None)))
            }),
            2 => select(vec!["+1d", "-1d", "+1mo", "-2w", "+3h", "-1y", "+90min"]).prop_map(move |delta| {
                to(format!(r#""kind":"relative","delta":"{delta}""#), Owed::Taken(Clock::Moved(None)))
            }),
            2 => bad.prop_map(move |(fields, key)| to(fields.to_string(), Owed::Refused(key))),
        ]
    }

    /// Lines that are no command, and one that is a command no running session takes.
    fn other() -> impl Strategy<Value = Sent> {
        let no_command = |line: &[u8], named| Sent {
            line: line.to_vec(),
            owed: Owed::NoCommand { key: "protocol.bad_command_ignored", named },
        };
        select(vec![
            command(r#""type":"query","what":"state""#.into(), Owed::Taken(Clock::Runs)),
            command(
                r#""type":"start","target":{"path":"zq.exe","args":[]},"time":{"moment":{"kind":"absolute"},"mode":"flow"}"#.into(),
                Owed::Refused(None),
            ),
            no_command(br#"{"v":1,"type":"jump","id":ID}"#, true),
            no_command(br#"{"v":1,"type":"warp","id":ID}"#, true),
            no_command(br#"{"v":1,"type":"end"}"#, false),
            no_command(b"end", false),
            no_command(b"[1,2]", false),
            Sent {
                line: b"{\"v\":1,\"type\":\"query\",\"id\":ID,\"what\":\"\xC3\x28\"}".to_vec(),
                owed: Owed::NoCommand { key: "protocol.stream_unreadable", named: false },
            },
            Sent { line: Vec::new(), owed: Owed::Nothing },
            Sent { line: b" \t\r".to_vec(), owed: Owed::Nothing },
        ])
    }

    /// The line with its id in it.
    fn numbered(line: &[u8], id: u64) -> Vec<u8> {
        match line.windows(2).position(|two| two == b"ID") {
            Some(at) => [&line[..at], id.to_string().as_bytes(), &line[at + 2..]].concat(),
            None => line.to_vec(),
        }
    }

    /// The answers of `origin` among the lines of a session: the id each names, and the key of a refusal.
    fn answers_of(events: &[serde_json::Value], origin: &str) -> Vec<(Option<u64>, Option<String>)> {
        let text = |v: &serde_json::Value| v.as_str().map(str::to_string);
        events
            .iter()
            .filter_map(|e| match e["type"].as_str() {
                Some("ack") if origin == "core" => Some((e["id"].as_u64(), None)),
                Some("error") if e["origin"] == origin => Some((e["id"].as_u64(), text(&e["key"]))),
                _ => None,
            })
            .collect()
    }

    /// Every line answered once, by the one that owes the answer, in the order the lines came.
    fn answered_in_order(sent: &[(u64, Sent)], events: &[serde_json::Value]) -> Result<(), TestCaseError> {
        let (mut core, mut tool) = (answers_of(events, "core").into_iter(), answers_of(events, "driver").into_iter());
        for (id, line) in sent {
            match &line.owed {
                Owed::Taken(_) => prop_assert_eq!(core.next(), Some((Some(*id), None)), "{:?}", line),
                Owed::Refused(key) => {
                    let Some((named, Some(said))) = core.next() else {
                        return Err(TestCaseError::fail(format!("the core did not refuse {line:?}")));
                    };
                    prop_assert_eq!(named, Some(*id), "{:?}", line);
                    prop_assert!(!said.is_empty() && key.is_none_or(|key| key == said), "{:?} was refused with {}", line, said);
                }
                Owed::NoCommand { key, named } => {
                    prop_assert_eq!(tool.next(), Some((named.then_some(*id), Some(key.to_string()))), "{:?}", line);
                }
                Owed::Nothing => {}
            }
        }
        prop_assert_eq!((core.next(), tool.next()), (None, None), "an answer to no line");
        Ok(())
    }

    /// The clocks of the session, state by state. The one that measures how long something took never
    /// goes back, whatever was sent. The wall clock goes back only when a jump took it there, and the
    /// state behind a jump or a change of speed shows what was asked for.
    fn clocks_hold(sent: &[(u64, Sent)], events: &[serde_json::Value]) -> Result<(), TestCaseError> {
        // Moments compare as text once the longer year counts as the later one.
        let later = |wall: &str| (wall.len(), wall.to_string());
        let (mut wall, mut elapsed, mut asked) = (None, (0, 0), &Clock::Runs);
        for event in events {
            match event["type"].as_str() {
                Some("ack") => {
                    let taken = sent.iter().find(|(id, _)| event["id"] == *id).map(|(_, line)| &line.owed);
                    if let Some(Owed::Taken(clock)) = taken {
                        asked = clock;
                    }
                }
                Some("state") => {
                    let now = later(event["fake"]["wall"].as_str().unwrap_or_default());
                    match std::mem::replace(&mut asked, &Clock::Runs) {
                        Clock::Moved(None) => {}
                        Clock::Moved(Some(to)) => prop_assert!(now >= later(to), "a jump to {} shows {}", to, now.1),
                        Clock::RunsAt(speed) => prop_assert_eq!(&event["multiplier"], *speed, "{}", event),
                        Clock::Runs => prop_assert!(wall.as_ref().is_none_or(|before| now >= *before), "back from {:?}: {}", wall, event),
                    }
                    wall = Some(now);
                    let ran = |key: &str| event[key].as_i64().unwrap_or(-1);
                    let ran = (ran("elapsed_fake_ms"), ran("elapsed_real_ms"));
                    prop_assert!(ran.0 >= elapsed.0 && ran.1 >= elapsed.1, "from {:?} ms back to {:?}", elapsed, ran);
                    elapsed = ran;
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Whatever a client sends a running session, and however fast: every line is answered once and
    /// in order, the clocks keep their promises, and the session ends once and only when it is asked
    /// to - by `end` or by the end of the input.
    #[test]
    fn any_commands_are_answered_in_order_and_the_session_outlives_them() {
        let config = ProptestConfig {
            cases: session_cases(),
            max_shrink_iters: 40,
            source_file: Some(file!()),
            ..ProptestConfig::default()
        };
        let lines = proptest::collection::vec(prop_oneof![3 => speed(), 4 => jump(), 3 => other()], 1..40);
        search_with(config, (lines, any::<bool>()), |(lines, says_end)| {
            let sent: Vec<(u64, Sent)> = (100u64..).zip(lines).collect();
            let mut session = Steered::start("searched", Stdio::piped());
            session.until("the first heartbeat", |e| is(e, "state"));
            for (id, line) in &sent {
                session.send(numbered(&line.line, *id));
            }
            // Asked last, so its answer says the session is still there behind all of them.
            session.send(r#"{"v":1,"type":"query","id":99,"what":"state"}"#);
            session.until("the answer to the last line", |e| answers(e, "ack", 99));
            if says_end {
                session.send(r#"{"v":1,"type":"end","id":98}"#);
            } else {
                drop(session.tool.stdin.take());
            }
            session.until("the end of the session", |e| is(e, "ended"));
            let (code, seen) = session.finish();

            let events: Vec<serde_json::Value> = seen
                .iter()
                .map(|line| serde_json::from_str(line).expect("every line was JSON when it came"))
                .filter(|e| !answers(e, "ack", 99))
                .collect();
            answered_in_order(&sent, &events)?;
            clocks_hold(&sent, &events)?;
            for once in ["session_verdict", "ended"] {
                prop_assert_eq!(events.iter().filter(|e| is(e, once)).count(), 1, "{}", once);
            }
            prop_assert!(VERDICTS.contains(&code), "exit code {}", code);
            Ok(())
        });
    }
}
