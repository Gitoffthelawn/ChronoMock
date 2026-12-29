//! A session on a program that was running before it (`--attach`, ADR-40).
//!
//! The target is this test binary itself, as in `session_end.rs`: the ignored probe below does its work only
//! when the variable names a folder. It reads the clocks without a pause from before the session until after
//! it, on several threads, because what is measured is the one moment the hook goes in under them. The tick
//! count went back by up to 12 ms there (measured 2026-12-29), which a program that starts its waits from it
//! sees as time running backwards. Whether one session shows that depends on a fraction of a millisecond, so
//! the test that catches it every time is `a_program_that_joins_never_sees_its_tick_count_go_back` in
//! `chrono-ctl`, and `tools/probes/pjoin` measures it over many sessions. What is held here is everything
//! else about a program that joins.

#[path = "support/real_session.rs"]
mod real_session;
#[path = "support/reference_clock.rs"]
mod reference_clock;
#[path = "support/scratch.rs"]
mod scratch;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use real_session::one_real_session_at_a_time;
use reference_clock::real_ms;
use scratch::scratch;

/// The list a client picks from names a program the way `target.running` wants it, and says why one cannot join.
/// Asked by this process, which started the tool and is left alone for that.
#[test]
fn the_list_of_running_programs_names_the_one_that_asks() {
    let me = std::env::current_exe().expect("this test's file");
    let name = me.file_name().expect("a file name").to_string_lossy().into_owned();
    let out = Command::new(env!("CARGO_BIN_EXE_chrono")).args(["running", &name, "--json"]).output().expect("the tool runs");
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let list: serde_json::Value = serde_json::from_slice(&out.stdout).expect("a document");
    assert_eq!(list["schema"], "chronomock.running/1");
    let programs = list["programs"].as_array().expect("a list");
    let mine = programs.iter().find(|program| program["pid"] == std::process::id()).expect("this process runs");
    let created = mine["created"].as_str().and_then(|created| created.parse::<u64>().ok());
    assert!(created.is_some_and(|created| created > 0), "{mine}");
    assert_eq!((&mine["name"], &mine["refusal_key"]), (&name.into(), &"attach.ours".into()), "{mine}");

    let refused = Command::new(env!("CARGO_BIN_EXE_chrono")).args(["running", "two", "words"]).output().expect("the tool runs");
    assert_eq!((refused.status.code(), refused.stdout.is_empty()), (Some(1), true), "{refused:?}");
}

/// The folder the probe signs in and answers in. Unset, the probe returns at once.
const PROBE_DIR: &str = "CHRONO_ATTACH_PROBE_DIR";

/// The probe's own name, which is how the binary is asked to run it and nothing else.
const PROBE: &str = "probe_reads_its_clocks_until_told_to_stop";

/// The probe gives up after this long without the word to stop, in real milliseconds.
const PROBE_LIMIT_MS: f64 = 60_000.0;

const READERS: usize = 4;

/// Seconds from 1970 to the date the session below starts at, 2077-01-01.
const SESSION_DATE: u64 = 3_376_684_800;

#[cfg_attr(target_arch = "x86", link(name = "kernel32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "kernel32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn GetTickCount() -> u32;
    fn GetTickCount64() -> u64;
    fn QueryUnbiasedInterruptTime(time: *mut u64) -> i32;
}

#[cfg_attr(target_arch = "x86", link(name = "winmm", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "winmm", kind = "raw-dylib"))]
unsafe extern "system" {
    fn timeGetTime() -> u32;
}

const CLOCKS: [&str; 4] = ["GetTickCount", "GetTickCount64", "timeGetTime", "QueryUnbiasedInterruptTime"];

fn read_clocks() -> [i64; CLOCKS.len()] {
    let mut unbiased = 0u64;
    // SAFETY: three calls without arguments, and one that writes a live local.
    unsafe {
        QueryUnbiasedInterruptTime(&mut unbiased);
        [i64::from(GetTickCount()), GetTickCount64() as i64, i64::from(timeGetTime()), unbiased as i64]
    }
}

fn wall_seconds() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

/// How far a clock went back from one reading to the next, below zero when it went on. `GetTickCount` and
/// `timeGetTime` start again from zero every 49.7 days, which is no step back.
fn step_back(clock: usize, last: i64, now: i64) -> i64 {
    match CLOCKS[clock] {
        "GetTickCount" | "timeGetTime" => i64::from((last as u32).wrapping_sub(now as u32) as i32),
        _ => last.wrapping_sub(now),
    }
}

#[test]
fn a_clock_that_starts_again_from_zero_has_not_gone_back() {
    let full = i64::from(u32::MAX);
    assert_eq!([step_back(0, full, 4), step_back(2, full - 9, 0)], [-5, -10]);
    assert_eq!([step_back(0, 4, full), step_back(2, 100, 88)], [5, 12]);
    assert_eq!([step_back(1, full, full + 1), step_back(3, 100, 88)], [-1, 12]);
}

/// Tells the readers to stop when it goes, so a thread that waits for them does so whatever ends the test.
struct StopsReaders<'a>(&'a AtomicBool);

impl Drop for StopsReaders<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// The largest step back of each clock between two readings of one thread, until `stop` is set.
fn watch_for_steps_back(stop: &AtomicBool) -> [i64; CLOCKS.len()] {
    let mut worst = [0i64; CLOCKS.len()];
    let mut last = read_clocks();
    while !stop.load(Ordering::Relaxed) {
        let now = read_clocks();
        for clock in 0..CLOCKS.len() {
            worst[clock] = worst[clock].max(step_back(clock, last[clock], now[clock]));
        }
        last = now;
    }
    worst
}

/// Signs in with a file named `ready`, reads the clocks until a file named `stop` is there, and writes the
/// largest step back of each, the latest wall clock it saw, and the wall clock at the end.
#[test]
#[ignore = "the target of the session test in this file, not a test on its own"]
fn probe_reads_its_clocks_until_told_to_stop() {
    let Some(dir) = std::env::var_os(PROBE_DIR).map(PathBuf::from) else {
        return;
    };
    let stop = AtomicBool::new(false);
    let started = real_ms();
    let mut latest = 0;
    let worst = std::thread::scope(|scope| {
        let stops = StopsReaders(&stop);
        let readers: Vec<_> = (0..READERS).map(|_| scope.spawn(|| watch_for_steps_back(&stop))).collect();
        std::fs::write(dir.join("ready"), "").expect("the probe signs in");
        while !dir.join("stop").exists() && real_ms() - started < PROBE_LIMIT_MS {
            latest = latest.max(wall_seconds());
            std::thread::sleep(Duration::from_millis(2));
        }
        drop(stops);
        let mut worst = [0i64; CLOCKS.len()];
        for reader in readers {
            let seen = reader.join().expect("a reader ends");
            for clock in 0..CLOCKS.len() {
                worst[clock] = worst[clock].max(seen[clock]);
            }
        }
        worst
    });
    let worst = worst.map(|step| step.to_string()).join(" ");
    std::fs::write(dir.join("answer"), format!("{latest} {} {worst}", wall_seconds())).expect("the probe writes its line");
}

/// The probe, running and reading its clocks. Told to stop when it goes, so a failed test leaves nothing behind.
struct Probe {
    child: Child,
    dir: PathBuf,
}

impl Probe {
    fn start(dir: &Path) -> Probe {
        let me = std::env::current_exe().expect("the test binary knows its own path");
        let child = Command::new(me)
            .args(["--ignored", "--exact", PROBE, "--test-threads", "1"])
            .env(PROBE_DIR, dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("the probe starts");
        let probe = Probe { child, dir: dir.to_path_buf() };
        let started = real_ms();
        while !dir.join("ready").exists() {
            assert!(real_ms() - started < 20_000.0, "the probe did not sign in");
            std::thread::sleep(Duration::from_millis(10));
        }
        probe
    }

    fn is_running(&mut self) -> bool {
        self.child.try_wait().expect("the probe can be asked").is_none()
    }

    fn answer(mut self) -> String {
        self.stop();
        std::fs::read_to_string(self.dir.join("answer")).expect("the probe answered")
    }

    fn stop(&mut self) {
        let _ = std::fs::write(self.dir.join("stop"), "");
        let _ = self.child.wait();
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        self.stop();
    }
}

/// A session of two heartbeats on the running program `pid`.
fn attach(pid: u32) -> Output {
    Command::new(env!("CARGO_BIN_EXE_chrono"))
        .args(["run", "--attach", &pid.to_string(), "--at", "2077-01-01T00:00:00", "--zone", "+00:00"])
        .args(["--mode", "x60", "--scale-duration", "--ticks", "2"])
        .output()
        .expect("the tool must run")
}

/// The program sees the session's date while the session lasts and the real one after it, runs on, and none
/// of its elapsed-time clocks ever goes back. A second session is refused, and the program runs on then too.
#[test]
fn a_running_program_joins_a_session_and_outlives_it() {
    let _session = one_real_session_at_a_time();
    let dir = scratch("attach");
    let mut probe = Probe::start(&dir);
    let pid = probe.child.id();

    let first = attach(pid);
    let after_first = probe.is_running();
    let second = attach(pid);
    let after_second = probe.is_running();
    let answer = probe.answer();

    let said = |out: &Output| format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let context = format!("probe: {answer:?}\nfirst:\n{}\nsecond:\n{}", said(&first), said(&second));
    assert_eq!(first.status.code(), Some(10), "a program that ran before is covered in part. {context}");
    assert!(said(&first).contains("[attach.covered_since_joined]") || said(&first).contains("(attach.joined_running)"), "{context}");
    assert!(after_first && after_second, "the session ended a program it did not start. {context}");
    assert_eq!(second.status.code(), Some(2), "the hook of the first session is still in the program. {context}");
    assert!(said(&second).contains("[attach.earlier_session]"), "{context}");

    let numbers: Vec<i64> = answer.split(' ').filter_map(|number| number.parse().ok()).collect();
    let [latest, at_the_end, steps_back @ ..] = &numbers[..] else { panic!("{context}") };
    assert!(*latest >= SESSION_DATE as i64, "the program never saw the date of the session. {context}");
    assert!((*at_the_end - wall_seconds() as i64).abs() < 60, "the program was left on the date of the session. {context}");
    assert_eq!(steps_back.len(), CLOCKS.len(), "{context}");
    for (clock, step) in CLOCKS.iter().zip(steps_back) {
        assert_eq!(*step, 0, "{clock} went back. {context}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// What cannot be joined is said in words, with the code of a target that could not be used, and nothing is
/// started in its place.
#[test]
fn a_program_that_is_not_there_is_refused_in_words() {
    let run = |who: &str| {
        let out = Command::new(env!("CARGO_BIN_EXE_chrono"))
            .args(["run", "--attach", who, "--at", "2077-01-01T00:00:00"])
            .output()
            .expect("the tool must run");
        (out.status.code(), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    let (code, said) = run("chrono-mock-no-such-program.exe");
    assert_eq!(code, Some(2), "{said}");
    assert!(said.contains("no program named 'chrono-mock-no-such-program.exe' is running"), "{said}");
    // Process numbers are multiples of four, so nothing ever runs under this one.
    let (code, said) = run("4294967295");
    assert_eq!(code, Some(2), "{said}");
    assert!(said.contains("no program is running under process number 4294967295"), "{said}");
}
