//! A session whose core stopped before it closed it is not reported as its verdict (R4-W3).
//!
//! The core sends the parent's verdict inside the guard window, a fraction of a second into the session,
//! and `ended` only when the session closes. A core that died between the two left `chrono run` standing
//! on the first: a WORKS report over the call counts of that first blink, an evidence file with no
//! unreliable banner, and whatever exit code the killer chose. Measured with `taskkill /F`, which ends a
//! process with 1 - the usage-error code - and nothing was said on stderr at all.
//!
//! The target is this test binary itself, as in `session_identity.rs`: the ignored probe below reads the
//! clock, waits past the guard window, and ends its own parent - the core, which started it - with exit
//! code 1, the case that was measured. Then it exits, so the session has nothing left to follow.
//!
//! The application itself goes on on the real clock (ADR-14), a thread that was asleep at that moment
//! included: what is left of its sleep is slept in real time. The second probe measures that.

#[path = "support/parent_process.rs"]
mod parent_process;
#[path = "support/real_session.rs"]
mod real_session;
#[path = "support/reference_clock.rs"]
mod reference_clock;
#[path = "support/scratch.rs"]
mod scratch;

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, SystemTime};

use parent_process::parent_pid;
use real_session::one_real_session_at_a_time;
use reference_clock::real_ms;
use scratch::scratch;

/// Where the probe writes what it did. Unset, the probe returns at once.
const PROBE_OUT: &str = "CHRONO_CORE_LOST_PROBE_OUT";

/// The probes' own names, which is how the binary is asked to run one and nothing else.
const PROBE: &str = "probe_ends_the_core_that_started_it";
const SLEEPING_PROBE: &str = "probe_ends_the_core_while_a_thread_of_it_sleeps";

/// How long that thread sleeps, in milliseconds of a session at `SLEEP_SPEED`.
const SLEEP_MS: u32 = 9_000;
const SLEEP_SPEED: u32 = 3;

/// How long the probe waits before it ends the core, in real milliseconds. Past the guard window and the
/// first poll, which is when the parent's verdict goes out - the verdict the old report stood on.
const END_CORE_AFTER_MS: u64 = 1_500;

/// The code the probe ends the core with: what `taskkill /F` uses, and a code the contract gives to
/// something else entirely, so passing it through is the failure this file guards.
const CORE_KILLED_WITH: u32 = 1;

const PROCESS_TERMINATE: u32 = 0x0001;

#[cfg_attr(target_arch = "x86", link(name = "kernel32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "kernel32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
    fn TerminateProcess(process: *mut c_void, code: u32) -> i32;
    fn Sleep(milliseconds: u32);
    fn CloseHandle(handle: *mut c_void) -> i32;
}

/// End the process `pid` with `code`, and say whether it was ended.
fn terminate(pid: u32, code: u32) -> bool {
    // SAFETY: a handle opened here, used once and closed here.
    unsafe {
        let process = OpenProcess(PROCESS_TERMINATE, 0, pid);
        if process.is_null() {
            return false;
        }
        let ended = TerminateProcess(process, code) != 0;
        CloseHandle(process);
        ended
    }
}

/// Reads the clock once, so the session has a call to count, waits, ends the core that started it, and
/// writes the core's pid and 1 when it was ended.
#[test]
#[ignore = "the target of the session test in this file, not a test on its own"]
fn probe_ends_the_core_that_started_it() {
    let Some(out) = std::env::var_os(PROBE_OUT) else {
        return;
    };
    let _ = SystemTime::now();
    std::thread::sleep(Duration::from_millis(END_CORE_AFTER_MS));
    let core = parent_pid();
    let ended = core.is_some_and(|pid| terminate(pid, CORE_KILLED_WITH));
    std::fs::write(PathBuf::from(out), format!("{} {}", core.unwrap_or(0), u8::from(ended))).expect("the probe writes its line");
}

/// Puts a thread to sleep, ends the core when a third of the sleep is over, and writes the real milliseconds
/// until then and the ones the whole sleep took.
#[test]
#[ignore = "the target of the session test in this file, not a test on its own"]
fn probe_ends_the_core_while_a_thread_of_it_sleeps() {
    let Some(out) = std::env::var_os(PROBE_OUT) else {
        return;
    };
    let started = real_ms();
    let asleep = std::thread::spawn(move || {
        // SAFETY: a sleep. Not the standard library's, which waits on a kernel timer.
        unsafe { Sleep(SLEEP_MS) };
        real_ms() - started
    });
    while real_ms() - started < f64::from(SLEEP_MS / SLEEP_SPEED) / 3.0 {
        std::thread::sleep(Duration::from_millis(5));
    }
    let ended = parent_pid().is_some_and(|core| terminate(core, CORE_KILLED_WITH));
    let ended_after = if ended { real_ms() - started } else { -1.0 };
    let slept = asleep.join().expect("the thread wakes up");
    std::fs::write(PathBuf::from(out), format!("{ended_after} {slept}")).expect("the probe writes its line");
}

/// The tool on one probe of this file, which writes its line to `file`.
fn session_on(probe: &str, file: &Path, more: &[&str]) -> Output {
    let me = std::env::current_exe().expect("the test binary knows its own path");
    // The probe inherits the tool's error stream, so `output()` returns once the probe is done as well.
    Command::new(env!("CARGO_BIN_EXE_chrono"))
        .args(["run", &me.display().to_string(), "--at", "2077-01-01T00:00:00", "--zone", "+00:00"])
        .args(more)
        .args(["--args", &format!("--ignored --exact {probe} --test-threads 1")])
        .env(PROBE_OUT, file)
        .output()
        .expect("the tool must run")
}

/// A thread asleep for nine seconds at x3 whose core is killed a second in has slept three of them, and the six
/// that are left are real ones. It used to sleep on for the two seconds Windows had been given.
#[test]
fn a_thread_asleep_when_the_core_is_killed_sleeps_the_rest_in_real_time() {
    let _session = one_real_session_at_a_time();
    let dir = scratch("core-lost-asleep");
    let file = dir.join("probe.txt");
    let out = session_on(SLEEPING_PROBE, &file, &["--mode", &format!("x{SLEEP_SPEED}"), "--scale-duration"]);
    let probe = std::fs::read_to_string(&file).unwrap_or_default();
    let context = format!("probe: {probe:?}\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let times: Vec<f64> = probe.split(' ').filter_map(|time| time.parse().ok()).collect();
    let [ended_after, slept] = times[..] else { panic!("the probe did not say how long it slept. {context}") };
    assert!(ended_after > 0.0, "the probe did not end the core. {context}");
    let expected = ended_after + f64::from(SLEEP_MS) - ended_after * f64::from(SLEEP_SPEED);
    assert!((slept - expected).abs() < 1_000.0, "slept {slept} ms instead of {expected} ms. {context}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_core_that_stopped_before_it_closed_the_session_is_no_verdict_and_exits_3() {
    let _session = one_real_session_at_a_time();
    let dir = scratch("core-lost");
    let file = dir.join("probe.txt");
    let evidence = dir.join("evidence.txt");

    let out = session_on(PROBE, &file, &["--report", &evidence.display().to_string()]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let probe = std::fs::read_to_string(&file).unwrap_or_default();
    let report = std::fs::read_to_string(&evidence).unwrap_or_default();
    let context = || format!("probe: {probe:?}\nstdout:\n{stdout}\nstderr:\n{stderr}\nevidence:\n{report}");

    // The case this file is about, or it proves nothing: the probe ran under the session, ended the core,
    // and the verdict the old report stood on had already arrived.
    assert!(probe.ends_with(" 1"), "the probe did not end the core. {}", context());
    assert!(stdout.contains("verdict:  WORKS"), "the parent's verdict had not arrived before the core stopped. {}", context());

    assert!(
        stdout.contains("CUT SHORT - the core stopped before it closed the session"),
        "the report stood on the verdict sent at the start. {}",
        context()
    );
    assert!(
        report.starts_with("!! UNRELIABLE EVIDENCE"),
        "the evidence file cites a session the core never closed as proof. {}",
        context()
    );
    assert!(
        stderr.contains(&format!("the core stopped before it closed the session (exit code {CORE_KILLED_WITH})")),
        "nothing said the core stopped, or with what. {}",
        context()
    );
    assert_eq!(
        out.status.code(),
        Some(3),
        "the core's own code was passed through as the session's result. {}",
        context()
    );
    let _ = std::fs::remove_dir_all(&dir);
}
