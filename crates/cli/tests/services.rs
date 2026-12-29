//! What the built program answers about Windows services where no session comes of it (ADR-40).
//!
//! Every case here is a refusal or a list, so none of them stops or starts a service: a test that did would do it
//! to whoever runs the tests. The session itself is tried on a machine kept for that, with services made for it.
//!
//! `EventLog` is the service these name, because every Windows has it, it always runs, and it is a part of Windows,
//! which no session takes.

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Output, Stdio};

const PART_OF_WINDOWS: &str = "EventLog";

fn chrono(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_chrono")).args(args).stdin(Stdio::null()).output().expect("the tool must run")
}

fn said(out: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

/// A plan and a run say the same about services that make no session, and end the same way.
#[test]
fn a_run_and_its_plan_refuse_the_same_services() {
    for (name, why) in [("no-such-service-of-chrono-mock", "no service of this computer has that name"), (PART_OF_WINDOWS, "part of Windows")] {
        for more in [&["--dry-run"][..], &["--restart-services"], &[]] {
            let mut args = vec!["run", "--service", name, "--at", "2038-01-19T03:14:07"];
            args.extend_from_slice(more);
            let out = chrono(&args);
            assert_eq!(out.status.code(), Some(2), "{args:?}: {}", said(&out));
            assert!(said(&out).contains(why) && said(&out).contains("No service was stopped"), "{args:?}: {}", said(&out));
        }
    }
}

/// The core decides for itself. A client that agreed to a service which cannot go in, or to nothing, gets the
/// refusal and an `ended`, and the core still leaves with the code of a target that could not be started.
#[test]
fn the_core_refuses_the_services_a_client_may_not_have() {
    for (chosen, key) in [("no-such-service-of-chrono-mock", "service.not_found"), (PART_OF_WINDOWS, "service.part_of_windows")] {
        let start = format!(
            r#"{{"type":"start","v":1,"id":7,"target":{{"path":""}},"time":{{"moment":{{"kind":"absolute","local":"2038-01-19T03:14:07","tz_bias_min":0}},"mode":"flow"}},"services":{{"chosen":["{chosen}"],"agreed":["{chosen}"]}}}}"#
        );
        let mut core = Command::new(env!("CARGO_BIN_EXE_chrono"))
            .arg("__core")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the core must start");
        // Dropped after the line, so a core that went on would find its client gone rather than wait.
        writeln!(core.stdin.take().expect("a pipe"), "{start}").expect("the core reads its first line");
        let out = core.wait_with_output().expect("the core ends");
        let events: Vec<serde_json::Value> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(|line| serde_json::from_str(line).unwrap_or_else(|e| panic!("{line}: {e}")))
            .collect();
        let of = |kind: &str| events.iter().find(|event| event["type"] == kind).unwrap_or_else(|| panic!("no {kind} in {events:?}"));
        assert_eq!((&of("error")["key"], &of("error")["id"]), (&key.into(), &7.into()), "{events:?}");
        assert_eq!((&of("service")["news"], &of("service")["reason_key"]), (&"failed".into(), &key.into()), "{events:?}");
        assert_eq!(events.last().map(|event| &event["type"]), Some(&"ended".into()), "{events:?}");
        assert_eq!(of("ended")["residue_keys"], serde_json::json!([]), "nothing was touched, so nothing is left: {events:?}");
        assert_eq!(out.status.code(), Some(2), "{events:?}");
    }
}

/// The process that puts services back does nothing without a plan it can read. A plan of no services is one, and
/// a core that is gone leaves it nothing to do.
#[test]
fn the_guard_does_nothing_without_a_plan() {
    for (said, code) in [("", 1), ("not a plan\n", 1), ("{\"name\":\"EventLog\"}\n", 1), ("[]\ndone\n", 0), ("[]\n", 0)] {
        let mut guard = Command::new(env!("CARGO_BIN_EXE_chrono"))
            .arg("__guard")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("the guard must start");
        // One that refused the plan is gone already, and the write then fails.
        let _ = guard.stdin.take().expect("a pipe").write_all(said.as_bytes());
        let out = guard.wait_with_output().expect("the guard ends");
        assert_eq!(out.status.code(), Some(code), "{said:?}");
        assert_eq!(String::from_utf8_lossy(&out.stdout).contains("ready"), code == 0, "{said:?}");
    }

    // One at a time: while one has a plan, another says no and touches nothing. In this test, because the two
    // would get in the way of the ones above.
    let start = || {
        let mut guard = Command::new(env!("CARGO_BIN_EXE_chrono"))
            .arg("__guard")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("the guard must start");
        let mut words = guard.stdin.take().expect("a pipe");
        words.write_all(b"[]\n").expect("the guard reads its plan");
        let mut answer = String::new();
        BufReader::new(guard.stdout.take().expect("a pipe")).read_line(&mut answer).expect("an answer or the end");
        (guard, words, answer)
    };
    let (mut first, words, answer) = start();
    assert!(answer.starts_with("ready"), "{answer:?}");
    let (mut second, _words, answer) = start();
    assert_eq!((answer.as_str(), second.wait().expect("it ends").code()), ("", Some(1)));
    drop(words);
    assert_eq!(first.wait().expect("it ends").code(), Some(0));
    let (mut third, words, answer) = start();
    drop(words);
    assert!(answer.starts_with("ready"), "the first one is gone and keeps nobody out: {answer:?}");
    assert_eq!(third.wait().expect("it ends").code(), Some(0));
}

/// The list holds what this computer has, and says of a part of Windows that it cannot go in.
#[test]
fn the_list_of_services_is_the_one_of_this_computer() {
    let out = chrono(&["services", PART_OF_WINDOWS, "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", said(&out));
    let list: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {}", said(&out)));
    assert_eq!(list["schema"], "chronomock.services/1");
    let one = list["services"].as_array().expect("a list").iter().find(|one| one["name"] == PART_OF_WINDOWS).expect("it is listed");
    assert_eq!((&one["refusal_key"], &one["state"]), (&"service.part_of_windows".into(), &"running".into()));

    let all = chrono(&["services"]);
    assert_eq!(all.status.code(), Some(0), "{}", said(&all));
    assert!(said(&all).contains("services and drivers of Windows are not listed"), "{}", said(&all));
    for refused in [&["services", "two", "words"][..], &["services", "--every"]] {
        assert_eq!(chrono(refused).status.code(), Some(1), "{refused:?}");
    }
}
