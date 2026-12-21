//! A child started after its session ended runs on the real clock (R4-W2).
//!
//! A session often ends while the application keeps running - a `--ticks` cutoff, a Stop in the panel,
//! a core that died - and the hook then lets the application go back to the real clock (ADR-14). Until
//! R4/6 it still followed that application's children: a child started a minute later was injected,
//! found the control block its parent kept mapped, joined it and stayed on the session's date for good,
//! with the hook loaded. Measured before the fix on a probe of our own (`tools/probes/r4-6`), after a
//! clean end and after a killed core alike.
//!
//! The target is this test binary itself, as in `session_end.rs`: the ignored probe below does its work
//! only when the variable names a file. It writes the time it reads, outlives the session, then starts
//! itself as a child through `CreateProcessW` - the call the hook follows - and the child writes the
//! time it reads and whether the hook library is loaded in it.
//!
//! The second test starts ANOTHER session while that application still runs. Before the fix its later
//! child joined the second session - it read that session's date and stood in its coverage - and the
//! second core called the first session's ordered end a dead core.
//!
//! The third is about the application itself: one that read no clock while its session ran, and reads
//! it for the first time after the end. Its hook starts watching the core from the first detour, not
//! when it joins, so that first read used to come back on the session's clock.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Where the probe writes what it read. Unset, the probe returns at once.
const PROBE_OUT: &str = "CHRONO_SESSION_IDENTITY_PROBE_OUT";

/// Set in the child the probe starts, so the same probe knows which half it is.
const PROBE_CHILD: &str = "CHRONO_SESSION_IDENTITY_PROBE_CHILD";

/// Milliseconds the probe waits before it starts its child. Unset, it waits `CHILD_AFTER_MS`.
const PROBE_CHILD_AFTER: &str = "CHRONO_SESSION_IDENTITY_PROBE_CHILD_AFTER_MS";

/// Set, the probe only writes one line and waits this many milliseconds - the second session's target.
const PROBE_IDLE: &str = "CHRONO_SESSION_IDENTITY_PROBE_IDLE_MS";

/// Set, the probe reaches no detour until it can take the named mutex this names, which the test holds
/// until the core has gone, then reads the clock once - the target of the third test.
const PROBE_LATE_GATE: &str = "CHRONO_SESSION_IDENTITY_PROBE_LATE_GATE";

/// The probe's own name, which is how the binary is asked to run it and nothing else.
const PROBE: &str = "probe_starts_a_child_after_its_session_ends";

/// How long the probe waits before it starts its child, in real milliseconds. The session below ends
/// after two heartbeats, so the child starts about three seconds after the end. A plain sleep: the
/// session does not scale durations, so it is not shortened.
const CHILD_AFTER_MS: u64 = 5_000;

/// How long a session of two heartbeats may take to end in the third test, far past the few seconds it
/// takes on a slow runner, before the test calls it stuck rather than waiting on it for good.
const CORE_ENDS_WITHIN: Duration = Duration::from_secs(60);

/// The session's moment, far enough ahead that no real clock reading can be mistaken for it.
const SESSION_AT: &str = "2077-01-01T00:00:00";

/// The second session's moment in the takeover test.
const SECOND_AT: &str = "2088-01-01T00:00:00";

/// Seconds between the Unix epoch and 2070-01-01, a line every reading on a session's clock here is
/// past and no real reading this century reaches.
const SESSION_LINE: u64 = 3_155_760_000;

/// The core runs one session at a time, and the two tests below each run one. Taken by both, so the
/// harness running them in parallel does not make one refuse the other.
static ONE_SESSION: Mutex<()> = Mutex::new(());

#[cfg_attr(target_arch = "x86", link(name = "kernel32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "kernel32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn GetModuleHandleA(name: *const core::ffi::c_char) -> *mut core::ffi::c_void;
    fn CreateMutexA(attributes: *const core::ffi::c_void, owned: i32, name: *const core::ffi::c_char) -> *mut core::ffi::c_void;
    fn OpenMutexA(access: u32, inherit: i32, name: *const core::ffi::c_char) -> *mut core::ffi::c_void;
    fn ReleaseMutex(mutex: *mut core::ffi::c_void) -> i32;
    fn WaitForSingleObject(handle: *mut core::ffi::c_void, ms: u32) -> u32;
    fn CloseHandle(handle: *mut core::ffi::c_void) -> i32;
}

/// The right to wait on an object, and the wait with no end and its failure, as Windows numbers them.
const SYNCHRONIZE: u32 = 0x0010_0000;
const INFINITE: u32 = u32::MAX;
const WAIT_FAILED: u32 = u32::MAX;

/// The wall clock as this process reads it, in whole seconds since the Unix epoch.
fn wall_seconds() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Whether the hook library is loaded in this process.
fn hooked() -> bool {
    // SAFETY: a lookup by name with a NUL-terminated literal, no other state.
    !unsafe { GetModuleHandleA(c"chrono_hook.dll".as_ptr()) }.is_null()
}

fn append(file: &Path, role: &str) {
    append_seconds(file, role, wall_seconds());
}

/// `append` with the seconds given, so a line can be written without reading the clock.
fn append_seconds(file: &Path, role: &str, seconds: u64) {
    use std::io::Write;
    let line = format!("{role} {seconds} {} {}\n", u8::from(hooked()), std::process::id());
    let mut out = std::fs::OpenOptions::new().create(true).append(true).open(file).expect("the probe opens its file");
    out.write_all(line.as_bytes()).expect("the probe writes its line");
}

/// A number of milliseconds from the variable `name`, when it is set.
fn millis(name: &str) -> Option<u64> {
    std::env::var(name).ok()?.parse().ok()
}

/// Writes `parent-start`, waits past the session, starts itself as the child, which writes `child`,
/// then writes `parent-after`. Each line holds the wall seconds read, 1 when the hook is loaded, and the
/// pid. With `PROBE_IDLE` set it writes `idle` and only waits. With `PROBE_LATE_GATE` set it waits for
/// the gate, reads the clock once, and only then writes `late-start` and `late-read`.
#[test]
#[ignore = "the target of the two session tests in this file, not a test on its own"]
fn probe_starts_a_child_after_its_session_ends() {
    let Some(out) = std::env::var_os(PROBE_OUT) else {
        return;
    };
    let out = PathBuf::from(out);
    if let Ok(gate) = std::env::var(PROBE_LATE_GATE) {
        // Nothing here reaches a detour that starts the hook's watcher until the clock is read: a wait on
        // an object is only counted. Measured: opening a file arms a thread-pool timer inside Windows,
        // through the timer detour, so the probe that wrote a line and slept had its watcher running while
        // the session ran, and with the first look taken out of the hook it still read the real clock -
        // the test proved nothing about a first read after the end. So the clock is read first, and the
        // lines are written after it. The hook itself is what starts the watcher early where this probe has
        // a shared C runtime loaded: it has the runtime read the zone before the program runs (ADR-27).
        // What the first look alone does is measured by the mutation entry `r4-6 r1`, which leaves that
        // read out as well.
        let name = std::ffi::CString::new(gate).expect("a gate name without NUL");
        // SAFETY: a lookup and a wait on a handle this block opened and closes, with a NUL-terminated name.
        let opened = unsafe {
            let mutex = OpenMutexA(SYNCHRONIZE, 0, name.as_ptr());
            let waited = !mutex.is_null() && WaitForSingleObject(mutex, INFINITE) != WAIT_FAILED;
            if !mutex.is_null() {
                CloseHandle(mutex);
            }
            waited
        };
        let seconds = wall_seconds();
        append_seconds(&out, "late-start", 0);
        append_seconds(&out, if opened { "late-read" } else { "late-gate-failed" }, seconds);
        return;
    }
    if let Some(idle) = millis(PROBE_IDLE) {
        append(&out, "idle");
        std::thread::sleep(Duration::from_millis(idle));
        return;
    }
    if std::env::var_os(PROBE_CHILD).is_some() {
        append(&out, "child");
        return;
    }
    append(&out, "parent-start");
    std::thread::sleep(Duration::from_millis(millis(PROBE_CHILD_AFTER).unwrap_or(CHILD_AFTER_MS)));
    let me = std::env::current_exe().expect("the probe knows its own path");
    let child = Command::new(me)
        .args(["--ignored", "--exact", PROBE, "--test-threads", "1"])
        .env(PROBE_CHILD, "1")
        .status();
    append(&out, if child.is_ok() { "parent-after" } else { "parent-spawn-failed" });
}

/// The injected library, which `cargo test` does not build (`dry_run.rs` has the whole story).
fn injected_library() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_chrono"))
        .parent()
        .expect("the binary under test lives in a directory")
        .join("chrono_hook.dll")
}

/// What the probe wrote for one role.
struct Reading {
    seconds: u64,
    hooked: bool,
    pid: u32,
}

/// The line the probe wrote for `role`.
fn line(text: &str, role: &str) -> Option<Reading> {
    let mut parts = text.lines().find(|l| l.split_whitespace().next() == Some(role))?.split_whitespace().skip(1);
    Some(Reading { seconds: parts.next()?.parse().ok()?, hooked: parts.next()? == "1", pid: parts.next()?.parse().ok()? })
}

/// A child's stream read to its end on a thread of its own, so that neither stream fills while the test
/// waits on the process.
fn drain(stream: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut stream) = stream {
            let _ = stream.read_to_end(&mut bytes);
        }
        String::from_utf8_lossy(&bytes).into_owned()
    })
}

/// The library is built and the scratch directory `name` is empty, before a session starts.
fn prepare(name: &str) -> PathBuf {
    let library = injected_library();
    assert!(
        library.is_file(),
        "this probe drives a real session and needs {}, which `cargo test` does not build. \
         Run `cargo build --workspace` first - CI and tools/gates.ps1 both do that.",
        library.display()
    );
    let dir = std::env::temp_dir().join(format!("chrono-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    dir
}

/// `chrono run` on this test binary's probe at `at`, ending after `ticks` heartbeats, in `--json`.
fn session(at: &str, ticks: &str) -> Command {
    let me = std::env::current_exe().expect("the test binary knows its own path");
    let mut run = Command::new(env!("CARGO_BIN_EXE_chrono"));
    run.args([
        "run",
        &me.display().to_string(),
        "--at",
        at,
        "--zone",
        "+00:00",
        "--ticks",
        ticks,
        "--json",
        "--args",
        &format!("--ignored --exact {PROBE} --test-threads 1"),
    ]);
    run
}

/// Whether the child's reading is the real clock, not a session's, with no hook in it.
fn is_real(child: &Reading, real_now: u64) -> bool {
    child.seconds <= real_now && real_now - child.seconds < 600 && !child.hooked
}

/// An application that outlives its session starts its children as it would without the tool: on the
/// real clock and without the hook, while its own start was on the session's clock.
#[test]
fn a_child_started_after_its_session_ended_runs_on_the_real_clock() {
    let _one = ONE_SESSION.lock().unwrap_or_else(|e| e.into_inner());
    let dir = prepare("session-identity");
    let file = dir.join("probe.txt");

    // The probe inherits the tool's error stream, so `output()` returns once the probe and its child are
    // done as well - which is what the result file needs.
    let out = session(SESSION_AT, "2").env(PROBE_OUT, &file).output().expect("the tool must run");
    let real_now = wall_seconds();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    let context = || format!("probe: {text:?} stdout: {stdout} stderr: {}", String::from_utf8_lossy(&out.stderr));

    // The session took effect on the application, or nothing below says anything about it.
    let Some(start) = line(&text, "parent-start") else {
        panic!("the probe wrote nothing under the session. {}", context());
    };
    assert!(start.seconds > SESSION_LINE && start.hooked, "the application did not start on the session's clock. {}", context());
    // The session ended with the application still running, so the child really came after the end.
    assert!(
        stdout.lines().any(|l| l.contains("\"session_verdict\"") && l.contains("\"session.left_running\"")),
        "the session did not end before the application did, so this proves nothing. {}",
        context()
    );
    let Some(child) = line(&text, "child") else {
        panic!("the application started no child after the session. {}", context());
    };
    assert!(
        is_real(&child, real_now),
        "a child started after the session ended read {} (real {real_now}) with the hook {} - it joined a \
         session that was over (R4-W2). {}",
        child.seconds,
        if child.hooked { "loaded" } else { "not loaded" },
        context()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The pids the session's coverage events name.
fn coverage_pids(stdout: &str) -> Vec<u64> {
    stdout
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter(|event| event["type"] == "coverage")
        .filter_map(|event| event["pid"].as_u64())
        .collect()
}

/// A second session started while an application of the first still runs takes the control block over,
/// says that the first one ended with its application running, and does not get that application's
/// later child: the child runs on the real clock and is not in the second session's coverage.
#[test]
fn a_second_session_neither_adopts_the_first_ones_application_nor_calls_its_end_a_death() {
    let _one = ONE_SESSION.lock().unwrap_or_else(|e| e.into_inner());
    let dir = prepare("session-takeover");
    let first_file = dir.join("first.txt");
    let second_file = dir.join("second.txt");

    // The first session ends after two heartbeats, and its application starts a child seven seconds in,
    // while the second session is running. Nobody reads its streams, so they go nowhere.
    let mut first = session(SESSION_AT, "2")
        .env(PROBE_OUT, &first_file)
        .env(PROBE_CHILD_AFTER, "7000")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("the tool must run");
    let first_exit = first.wait().expect("the first session ends");
    assert!(line(&std::fs::read_to_string(&first_file).unwrap_or_default(), "parent-start").is_some(), "the first session never started its application");

    // The second session's application only waits, for longer than the first one's child takes to come.
    let second = session(SECOND_AT, "6")
        .env(PROBE_OUT, &second_file)
        .env(PROBE_IDLE, "8000")
        .stdin(Stdio::null())
        .output()
        .expect("the tool must run");
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut first_text = String::new();
    while Instant::now() < deadline {
        first_text = std::fs::read_to_string(&first_file).unwrap_or_default();
        if line(&first_text, "parent-after").is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let real_now = wall_seconds();
    let stdout = String::from_utf8_lossy(&second.stdout);
    let stderr = String::from_utf8_lossy(&second.stderr);
    let context = || format!("first exit {first_exit:?}, first probe: {first_text:?} second stdout: {stdout} second stderr: {stderr}");

    assert!(
        stderr.contains("took over the control block of a session that ended while its application kept running"),
        "the second core did not say it took over a session that had ended in order (R4-D19). {}",
        context()
    );
    assert!(!stderr.contains("a previous core had died"), "an ordered end was reported as a dead core. {}", context());
    let Some(child) = line(&first_text, "child") else {
        panic!("the first session's application started no child. {}", context());
    };
    assert!(
        is_real(&child, real_now),
        "the first session's application started a child that read {} (real {real_now}) with the hook {} - \
         it joined the second session (R4-W2). {}",
        child.seconds,
        if child.hooked { "loaded" } else { "not loaded" },
        context()
    );
    let covered = coverage_pids(&stdout);
    assert!(!covered.is_empty(), "the second session reported no coverage, so it proves nothing. {}", context());
    assert!(
        !covered.contains(&u64::from(child.pid)),
        "the second session's coverage names the first one's child {}. {}",
        child.pid,
        context()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// An application that read no clock while its session ran reads the real clock the first time it reads
/// one after the end - not the session's date until its watcher happens to run.
#[test]
fn a_process_that_read_no_clock_in_its_session_reads_the_real_clock_after_it() {
    let _one = ONE_SESSION.lock().unwrap_or_else(|e| e.into_inner());
    let dir = prepare("session-late-read");
    let file = dir.join("probe.txt");

    // The probe waits on this mutex until the core has gone, so its one read comes after the end however
    // slow the machine is. Should this test stop before it lets go, the mutex is abandoned with it, and
    // the probe's wait ends all the same.
    let gate_name = format!("Local\\chrono-session-identity-gate-{}", std::process::id());
    let gate_c = std::ffi::CString::new(gate_name.as_str()).expect("a gate name without NUL");
    // SAFETY: a named object created with a NUL-terminated name, owned by this thread from the start.
    let gate = unsafe { CreateMutexA(std::ptr::null(), 1, gate_c.as_ptr()) };
    assert!(!gate.is_null(), "the gate could not be made");
    let mut run = session(SESSION_AT, "2")
        .env(PROBE_OUT, &file)
        .env(PROBE_LATE_GATE, &gate_name)
        // With TERM set, as in a Unix-like shell, the test harness inside the probe looks for a terminfo file
        // before it runs anything, and opening a file starts the watcher (see the probe).
        .env_remove("TERM")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the tool must run");
    let stdout = drain(run.stdout.take());
    let stderr = drain(run.stderr.take());
    // The core's own exit, not the end of its streams: the probe holds the error stream until it is done,
    // and it is not done until the gate opens. Bounded, because a core that came to wait for its target
    // would wait on the probe, the probe on the gate and this test on the core.
    let deadline = Instant::now() + CORE_ENDS_WITHIN;
    let ended = loop {
        match run.try_wait().expect("the core can be waited on") {
            Some(_) => break true,
            None if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            None => break false,
        }
    };
    // SAFETY: the mutex this thread created and owns.
    unsafe {
        ReleaseMutex(gate);
        CloseHandle(gate);
    }
    if !ended {
        let _ = run.kill();
        let _ = run.wait();
    }
    let stdout = stdout.join().unwrap_or_default();
    let stderr = stderr.join().unwrap_or_default();
    assert!(
        ended,
        "the core did not end within {CORE_ENDS_WITHIN:?} of a session of two heartbeats - it waited for its \
         target, which waited for this test. stdout: {stdout} stderr: {stderr}"
    );
    let real_now = wall_seconds();
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    let context = || format!("probe: {text:?} stdout: {stdout} stderr: {stderr}");

    // The application joined the session, or the read below says nothing about a session.
    let Some(start) = line(&text, "late-start") else {
        panic!("the probe wrote nothing under the session. {}", context());
    };
    assert!(start.hooked, "the application did not join the session. {}", context());
    assert!(
        stdout.lines().any(|l| l.contains("\"session_verdict\"") && l.contains("\"session.left_running\"")),
        "the session did not end before the application did, so this proves nothing. {}",
        context()
    );
    let Some(read) = line(&text, "late-read") else {
        panic!("the application never read the clock after the session. {}", context());
    };
    assert!(
        read.seconds <= real_now && real_now - read.seconds < 600,
        "the first read after the session ended came back at {} (real {real_now}) - the session's clock. {}",
        read.seconds,
        context()
    );
    let _ = std::fs::remove_dir_all(&dir);
}
