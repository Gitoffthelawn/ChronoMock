//! A program whose starter ends in the middle of starting it still runs (ADR-39).
//!
//! The hook holds a new program for the tens of milliseconds its own load takes. Windows ends every other
//! thread of a process that exits, so a starter that exited on one thread while another was starting a
//! program would leave that program held for good: it never runs, and nothing ends it. An exit therefore
//! waits for the starts under way, and the program runs on the session clock. A starter that is terminated
//! instead gives no such chance, and there the program it was starting goes on by itself.
//!
//! The starter and the program are this test binary. The program's thread-local-storage callback runs
//! while the process starts, before the place the hook holds it at. It says it is there, stands until the
//! starter says it is ending, and then a moment longer, so the starter always ends while the start is under
//! way. One that says so too late fails the test instead of passing beside the case it is about.

#[path = "support/real_session.rs"]
mod real_session;
#[path = "support/scratch.rs"]
mod scratch;

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::fs::File;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use real_session::one_real_session_at_a_time;
use scratch::scratch;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, OpenProcess, PROCESS_TERMINATE, TerminateProcess,
};

/// The folder the probes write into. Unset, both probes return at once.
const OUT: &str = "CHRONO_STARTER_EXIT_PROBE_OUT";

/// How the starter ends: `EXIT` or `TERMINATE`.
const ENDS_BY: &str = "CHRONO_STARTER_EXIT_PROBE_ENDS_BY";
const EXIT: &str = "exit";
const TERMINATE: &str = "terminate";

/// Set for the program the starter starts, and for nothing else: the folder again, for its callback.
const STARTED: &str = "CHRONO_STARTER_EXIT_PROBE_STARTED";

/// The two probes' own names, which is how the binary is asked to run one and nothing else.
const STARTER_PROBE: &str = "probe_ends_while_it_starts_a_program";
const PROGRAM_PROBE: &str = "probe_writes_the_wall_clock_it_reads";

/// The files of a run: the program's pid, written as Windows starts it, the starter's word that it ends now,
/// the program's word that this did not come in time, and the clock the program read.
const PID_FILE: &str = "pid.txt";
const ENDING_FILE: &str = "ending.txt";
const MISSED_FILE: &str = "missed.txt";
const CLOCK_FILE: &str = "clock.txt";

/// The session's moment, 2077-01-01T00:00:00Z, in seconds since 1970. A program on the real clock reads
/// a date decades earlier.
const MOMENT_SECS: u64 = 3_376_684_800;

/// Well past the session's opening guard window of 300 ms (ADR-4), which a target gone sooner falls in.
const PAST_THE_GUARD: Duration = Duration::from_secs(1);

/// How long the program stands in its start for the starter to say it is ending: half of what the hook gives
/// a start (`INJECT_TIMEOUT_MS`), so a slow machine is not taken for a start that hangs.
const WAITS_FOR_THE_END: Duration = Duration::from_secs(5);

/// How long it stands after that: far longer than the starter needs from saying so to ending.
const STANDS: Duration = Duration::from_millis(400);

/// How long the starter waits to see the program, and the test to see what the program wrote.
const LIMIT: Duration = Duration::from_secs(20);

/// The session's own limit, in seconds. A program left held in the session keeps it open, and the test would
/// then wait for ever instead of failing.
const SESSION_LIMIT: &str = "60";

const DLL_PROCESS_ATTACH: u32 = 1;

/// The program's own TLS callback, listed where the C runtime collects them. In every other process of
/// this binary it does nothing.
#[used]
#[unsafe(link_section = ".CRT$XLM")]
static ON_PROCESS_START: unsafe extern "system" fn(*mut c_void, u32, *mut c_void) = on_process_start;

unsafe extern "system" fn on_process_start(_module: *mut c_void, reason: u32, _reserved: *mut c_void) {
    if reason != DLL_PROCESS_ATTACH {
        return;
    }
    let Some(out) = std::env::var_os(STARTED) else {
        return;
    };
    // SAFETY: a query about this process, no arguments.
    let me = unsafe { GetCurrentProcessId() };
    let out = PathBuf::from(out);
    let _ = std::fs::write(out.join(PID_FILE), me.to_string());
    if read_within(&out.join(ENDING_FILE), WAITS_FOR_THE_END).is_none() {
        let _ = std::fs::write(out.join(MISSED_FILE), "the starter did not end during the start");
    }
    std::thread::sleep(STANDS);
}

/// What `file` holds once something is written there, or `None` when nothing was within `limit`.
/// Asked by the clock and not by a count of sleeps: Windows makes a sleep of 5 ms up to three times longer.
fn read_within(file: &Path, limit: Duration) -> Option<String> {
    let began = Instant::now();
    while began.elapsed() < limit {
        match std::fs::read_to_string(file) {
            Ok(text) if !text.is_empty() => return Some(text),
            _ => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    None
}

/// Starts a program on a thread of its own and ends as soon as Windows is starting it.
#[test]
#[ignore = "the target of the session tests in this file, not a test on its own"]
fn probe_ends_while_it_starts_a_program() {
    let Some(out) = std::env::var_os(OUT) else {
        return;
    };
    let me = std::env::current_exe().expect("the probe knows its own path");
    std::thread::sleep(PAST_THE_GUARD);
    let folder = out.clone();
    std::thread::spawn(move || {
        Command::new(me)
            .args(["--ignored", "--exact", PROGRAM_PROBE, "--test-threads", "1"])
            .env(STARTED, folder)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    });
    let out = PathBuf::from(out);
    read_within(&out.join(PID_FILE), LIMIT).expect("Windows starts the program");
    std::fs::write(out.join(ENDING_FILE), "now").expect("the starter says it is ending");
    if std::env::var(ENDS_BY).as_deref() == Ok(TERMINATE) {
        // SAFETY: this process's own pseudo-handle.
        unsafe {
            let _ = TerminateProcess(GetCurrentProcess(), 0);
        }
    }
    std::process::exit(0);
}

/// Writes the wall clock this process reads, in seconds since 1970.
#[test]
#[ignore = "the program the starter probe starts, not a test on its own"]
fn probe_writes_the_wall_clock_it_reads() {
    let Some(out) = std::env::var_os(STARTED) else {
        return;
    };
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    std::fs::write(PathBuf::from(out).join(CLOCK_FILE), secs.to_string()).expect("the program writes its clock");
}

/// End the program a failed run left held, so it does not stay on the machine that ran the test.
fn end_program(pid: &str) {
    let Ok(pid) = pid.parse() else {
        return;
    };
    // SAFETY: a handle opened here, used once and closed here. The program was seen running under this pid
    // seconds ago and never ended, so the pid is still its own.
    unsafe {
        if let Ok(process) = OpenProcess(PROCESS_TERMINATE, false, pid) {
            let _ = TerminateProcess(process, 1);
            let _ = CloseHandle(process);
        }
    }
}

/// Run the starter in a session, ending the way `ends_by` names. The clock the program it was starting read,
/// and the session's verdict.
fn run_a_starter_that_ends(ends_by: &str) -> (u64, serde_json::Value) {
    let dir = scratch(&format!("starter-{ends_by}"));
    let me = std::env::current_exe().expect("the test binary knows its own path");
    let (stdout, stderr) = (dir.join("stdout.txt"), dir.join("stderr.txt"));
    // To files, not pipes: a program left held keeps a copy of the tool's streams, and reading a pipe to its
    // end would then wait for ever instead of failing.
    let status = Command::new(env!("CARGO_BIN_EXE_chrono"))
        .args(["run", &me.display().to_string(), "--at", "2077-01-01T00:00:00", "--zone", "+00:00", "--json"])
        .args(["--args", &format!("--ignored --exact {STARTER_PROBE} --test-threads 1"), "--timeout", SESSION_LIMIT])
        .env(OUT, &dir)
        .env(ENDS_BY, ends_by)
        .stdin(Stdio::null())
        .stdout(File::create(&stdout).expect("a file for the output"))
        .stderr(File::create(&stderr).expect("a file for the errors"))
        .status()
        .expect("the tool must run");
    let read = |file: &Path| std::fs::read_to_string(file).unwrap_or_default();
    let context = || format!("{status}\nstdout:\n{}\nstderr:\n{}", read(&stdout), read(&stderr));
    // The case this file is about, or it proves nothing: the starter ended while the program was being started.
    let pid = std::fs::read_to_string(dir.join(PID_FILE))
        .unwrap_or_else(|e| panic!("Windows started no program ({e}). {}", context()));
    let Some(clock) = read_within(&dir.join(CLOCK_FILE), LIMIT) else {
        end_program(&pid);
        panic!("the program whose starter ended by {ends_by} never ran (ended here instead). {}", context());
    };
    assert!(!dir.join(MISSED_FILE).exists(), "the starter ended after the start, not during it. {}", context());
    let verdict = read(&stdout)
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .find(|event| event["type"] == "session_verdict")
        .unwrap_or_else(|| panic!("the session gave no verdict. {}", context()));
    let _ = std::fs::remove_dir_all(&dir);
    (clock.trim().parse().unwrap_or(0), verdict)
}

#[test]
fn a_program_whose_starter_exits_while_starting_it_runs_on_the_session_clock() {
    let _session = one_real_session_at_a_time();
    let (secs, verdict) = run_a_starter_that_ends(EXIT);
    assert!(secs >= MOMENT_SECS, "the program read {secs} seconds since 1970, not the session's moment. {verdict}");
    assert_eq!(verdict["verdict"], "works", "every process of the session was covered. {verdict}");
}

/// Nothing holds up a termination, so the hook may not be in the program yet when its starter is gone. What
/// is promised is that the program runs, and that the report does not call the session covered when it ran on
/// the real clock.
#[test]
fn a_program_whose_starter_is_terminated_while_starting_it_still_runs() {
    let _session = one_real_session_at_a_time();
    let (secs, verdict) = run_a_starter_that_ends(TERMINATE);
    assert!(
        secs >= MOMENT_SECS || verdict["verdict"] != "works",
        "the program read {secs} seconds since 1970, the real clock, and the session says it works. {verdict}"
    );
}
