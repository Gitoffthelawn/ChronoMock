//! The time limit of a wait for an object, in a session that asks for it and in one that does not (ADR-37).
//!
//! The timers of .NET, Python, Java and Node.js are a thread that waits for "something new, or the next timer is
//! due", so `--scale-waits` is what speeds them up. Every such wait is started here once, at x1 and for a minute.
//! Once the session goes to x600 each has to run out within seconds - and none of them, in a session without the
//! option, because there a limit can be the timeout of a disk or a server. Whichever it is, a wait that is
//! signalled ends as one that was signalled, and its application must never read that as a timeout.
//!
//! The target is this test binary itself, as in `running_timers.rs`.

#[path = "support/real_session.rs"]
mod real_session;
#[path = "support/reference_clock.rs"]
mod reference_clock;
#[path = "support/scratch.rs"]
mod scratch;

use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use real_session::one_real_session_at_a_time;
use reference_clock::real_ms;
use scratch::scratch;

use windows::Win32::Foundation::{ERROR_TIMEOUT, GetLastError, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Networking::WinSock::{WSA_WAIT_TIMEOUT, WSADATA, WSAStartup, WSAWaitForMultipleEvents};
use windows::Win32::System::IO::{
    CreateIoCompletionPort, GetQueuedCompletionStatus, GetQueuedCompletionStatusEx, OVERLAPPED, OVERLAPPED_ENTRY,
    PostQueuedCompletionStatus,
};
use windows::Win32::System::Threading::{
    CONDITION_VARIABLE, CreateEventW, SRWLOCK, SetEvent, SignalObjectAndWait, SleepConditionVariableSRW, WaitForMultipleObjects,
    WaitForMultipleObjectsEx, WaitForSingleObject, WaitForSingleObjectEx, WaitOnAddress, AcquireSRWLockExclusive,
};
use windows::Win32::UI::WindowsAndMessaging::{
    MSG_WAIT_FOR_MULTIPLE_OBJECTS_EX_FLAGS, MsgWaitForMultipleObjects, MsgWaitForMultipleObjectsEx, QS_ALLINPUT,
};

/// Where the probe writes how each wait went. Unset, the probe returns at once.
const PROBE_OUT: &str = "CHRONO_TIME_LIMITS_PROBE_OUT";

/// The probe's own name, which is how the binary is asked to run it and nothing else.
const PROBE: &str = "probe_waits_for_a_minute_in_every_way";

/// What every wait is given, in milliseconds of the session: a minute, which is a tenth of a second at x600 and
/// longer than the whole probe at x1.
const MINUTE_MS: u32 = 60_000;

/// The longest the probe goes on, in real milliseconds. Without the option it always goes on this long, because
/// nothing runs out, so it is what the session that must not shorten anything is watched for.
const LIMIT_MS: f64 = 9_000.0;

/// How a wait went: not over yet, its time ran out, or it was over for another reason.
const WAITING: u32 = 0;
const RAN_OUT: u32 = 1;
const OTHERWISE: u32 = 2;

/// A wait for `handle` that is never signalled, or for a port nothing comes to. Answers whether its time ran out.
type Wait = fn(HANDLE) -> bool;

/// Every wait that runs out by the session's clock, by the name of what it calls.
const NEVER_SIGNALLED: [(&str, Wait); 11] = [
    // SAFETY, for all of them: a handle that is never closed, and values that live through the call.
    ("WaitForSingleObject", |h| unsafe { WaitForSingleObject(h, MINUTE_MS) == WAIT_TIMEOUT }),
    ("WaitForSingleObjectEx", |h| unsafe { WaitForSingleObjectEx(h, MINUTE_MS, true) == WAIT_TIMEOUT }),
    ("WaitForMultipleObjects", |h| unsafe { WaitForMultipleObjects(&[h], false, MINUTE_MS) == WAIT_TIMEOUT }),
    ("WaitForMultipleObjectsEx", |h| unsafe { WaitForMultipleObjectsEx(&[h], false, MINUTE_MS, true) == WAIT_TIMEOUT }),
    ("SignalObjectAndWait", |h| unsafe { SignalObjectAndWait(event(), h, MINUTE_MS, false) == WAIT_TIMEOUT }),
    ("MsgWaitForMultipleObjects", |h| unsafe {
        MsgWaitForMultipleObjects(Some(&[h]), false, MINUTE_MS, QS_ALLINPUT) == WAIT_TIMEOUT
    }),
    ("MsgWaitForMultipleObjectsEx", |h| unsafe {
        MsgWaitForMultipleObjectsEx(Some(&[h]), MINUTE_MS, QS_ALLINPUT, MSG_WAIT_FOR_MULTIPLE_OBJECTS_EX_FLAGS(0)) == WAIT_TIMEOUT
    }),
    ("WSAWaitForMultipleEvents", |h| unsafe { WSAWaitForMultipleEvents(&[h], false, MINUTE_MS, false).0 == WSA_WAIT_TIMEOUT }),
    ("WaitOnAddress", |_| {
        let (value, same) = (7u32, 7u32);
        unsafe {
            WaitOnAddress((&raw const value).cast(), (&raw const same).cast(), size_of::<u32>(), Some(MINUTE_MS)).is_err()
                && GetLastError() == ERROR_TIMEOUT
        }
    }),
    ("GetQueuedCompletionStatus", |_| from_port(port(), MINUTE_MS) == Err(WAIT_TIMEOUT.0)),
    ("GetQueuedCompletionStatusEx", |_| {
        let (mut entries, mut taken) = ([OVERLAPPED_ENTRY::default()], 0);
        let ended = unsafe { GetQueuedCompletionStatusEx(port(), &mut entries, &mut taken, MINUTE_MS, false) };
        ended.is_err() && unsafe { GetLastError() }.0 == WAIT_TIMEOUT.0
    }),
];

/// The waits that are signalled once the session has long changed, so in one of their later parts.
const SIGNALLED: [&str; 2] = ["a wait that is signalled", "a port something comes to"];

const FIRST_SIGNALLED: usize = NEVER_SIGNALLED.len();
/// A wait on a condition variable does not hear of the change, so what is asked of it is that one started after
/// it is short. This is how often such a wait of a second ran out, and how often it does at x600 in no time.
const CONDITION: usize = FIRST_SIGNALLED + SIGNALLED.len();
const OFTEN: u32 = 20;
const ALL: usize = CONDITION + 1;

static WENT: [AtomicU32; ALL] = [const { AtomicU32::new(WAITING) }; ALL];

fn event() -> HANDLE {
    // SAFETY: an event of this process, never closed.
    unsafe { CreateEventW(None, false, false, None) }.expect("an event")
}

fn port() -> HANDLE {
    // SAFETY: a port of this process, never closed.
    unsafe { CreateIoCompletionPort(INVALID_HANDLE_VALUE, None, 0, 1) }.expect("a port")
}

/// The key of the packet that came to `port` within `ms`, or the error the wait ended with.
fn from_port(port: HANDLE, ms: u32) -> Result<usize, u32> {
    let (mut bytes, mut key, mut overlapped) = (0u32, 0usize, std::ptr::null_mut::<OVERLAPPED>());
    // SAFETY: three values of this call's own.
    let ended = unsafe { GetQueuedCompletionStatus(port, &mut bytes, &mut key, &mut overlapped, ms) };
    // SAFETY: reads this thread's own last error.
    ended.map(|()| key).map_err(|_| unsafe { GetLastError() }.0)
}

fn went(at: usize, ran_out: bool) {
    WENT[at].store(if ran_out { RAN_OUT } else { OTHERWISE }, Ordering::SeqCst);
}

/// Every wait this file is about, each on a thread of its own.
fn wait_in_every_way() {
    // The wait on socket events belongs to Winsock, which has to be started before it is called.
    // SAFETY: a value of this call's own, and the start is never undone, as nothing here ends before the process.
    assert_eq!(unsafe { WSAStartup(0x0202, &mut WSADATA::default()) }, 0);
    for (at, (_, wait)) in NEVER_SIGNALLED.into_iter().enumerate() {
        std::thread::spawn(move || went(at, wait(event())));
    }
    let (signalled, port) = (event().0 as usize, port().0 as usize);
    // An hour of the session, six real seconds after the change, so on a slow machine too they are still being
    // waited for when they are signalled.
    const HOUR_MS: u32 = 60 * MINUTE_MS;
    // SAFETY: a handle that is never closed.
    std::thread::spawn(move || went(FIRST_SIGNALLED, unsafe { WaitForSingleObject(handle(signalled), HOUR_MS) } != WAIT_OBJECT_0));
    std::thread::spawn(move || went(FIRST_SIGNALLED + 1, from_port(handle(port), HOUR_MS) != Ok(42)));
    std::thread::spawn(move || {
        real_sleep(1_700.0);
        // SAFETY: handles that are never closed, and a packet without an operation behind it.
        unsafe {
            SetEvent(handle(signalled)).expect("the event is set");
            PostQueuedCompletionStatus(handle(port), 0, 42, None).expect("the packet is posted");
        }
    });
    std::thread::spawn(|| {
        let (mut variable, mut lock) = (CONDITION_VARIABLE::default(), SRWLOCK::default());
        // SAFETY: a variable and a lock of this thread's own, held as the wait asks.
        unsafe { AcquireSRWLockExclusive(&mut lock) };
        while unsafe { SleepConditionVariableSRW(&mut variable, &mut lock, 1_000, 0) }.is_err() {
            WENT[CONDITION].fetch_add(1, Ordering::SeqCst);
        }
    });
}

fn handle(raw: usize) -> HANDLE {
    HANDLE(raw as *mut std::ffi::c_void)
}

/// Lets `ms` of real time go by, whatever the session does to a sleep.
fn real_sleep(ms: f64) {
    let start = real_ms();
    while real_ms() - start < ms {
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
#[ignore = "the target of the sessions in this file, not a test on its own"]
fn probe_waits_for_a_minute_in_every_way() {
    let Some(out) = std::env::var_os(PROBE_OUT) else {
        return;
    };
    let started = real_ms();
    wait_in_every_way();
    let went = |at: usize| WENT[at].load(Ordering::SeqCst);
    let all_over = || (0..CONDITION).all(|at| went(at) != WAITING) && went(CONDITION) > OFTEN;
    while real_ms() - started < LIMIT_MS && !all_over() {
        // The wall clock, read the way an application reads it, so the session has a clock read to see.
        let _ = std::time::SystemTime::now();
        real_sleep(20.0);
    }
    let result: Vec<String> = WENT.iter().map(|went| went.load(Ordering::SeqCst).to_string()).collect();
    std::fs::write(&out, result.join(" ")).expect("the probe writes its result");
}

/// How each wait went in a session that starts at x1 and goes to x600 at its first beat, and its report.
fn session(name: &str, more: &[&str]) -> (Vec<u32>, String) {
    let _session = one_real_session_at_a_time();
    let dir = scratch(name);
    let out = dir.join("went.txt");
    let me = std::env::current_exe().expect("the test binary knows its own path");
    let probe_args = ["--ignored", "--exact", PROBE, "--test-threads", "1"].join(" ");
    let ran = Command::new(env!("CARGO_BIN_EXE_chrono"))
        .args(["run", &me.display().to_string(), "--at", "2031-03-04T05:06:07", "--mode", "flow", "--scale-duration"])
        .args(["--set-after", "1:600"])
        .args(more)
        .args(["--args", &probe_args])
        .env(PROBE_OUT, &out)
        .output()
        .expect("the tool must run");
    let report = format!("{}{}", String::from_utf8_lossy(&ran.stdout), String::from_utf8_lossy(&ran.stderr));
    let written = std::fs::read_to_string(&out).unwrap_or_else(|e| panic!("the probe wrote nothing ({e}):\n{report}"));
    let went: Vec<u32> = written.split(' ').map(|one| one.parse().expect("a number")).collect();
    assert_eq!(went.len(), ALL, "{went:?}");
    let _ = std::fs::remove_dir_all(&dir);
    (went, report)
}

/// The names of the waits that did not go as `wanted`.
fn not_as(went: &[u32], wanted: u32) -> Vec<&'static str> {
    NEVER_SIGNALLED.iter().zip(went).filter(|&(_, &one)| one != wanted).map(|((name, _), _)| *name).collect()
}

#[test]
fn a_limit_set_before_the_change_runs_out_by_the_sessions_clock() {
    let (went, report) = session("time-limits", &["--scale-waits"]);
    assert_eq!(not_as(&went, RAN_OUT), Vec::<&str>::new(), "still waiting, or over for a wrong reason: {went:?}\n{report}");
    for (at, name) in (FIRST_SIGNALLED..).zip(SIGNALLED) {
        assert_eq!(went[at], OTHERWISE, "{name} was reported as one that ran out: {went:?}\n{report}");
    }
    assert!(went[CONDITION] > OFTEN, "a second on a condition variable ran out {} times only\n{report}", went[CONDITION]);
    assert!(report.contains("wait.time_limits_scaled"), "the report does not say what the option costs:\n{report}");
}

/// The promise of a session without the option: a timeout of a disk, a server or another program is not touched.
#[test]
fn without_the_option_no_limit_is_shortened() {
    let (went, report) = session("time-limits-left", &[]);
    assert_eq!(not_as(&went, WAITING), Vec::<&str>::new(), "ended before its minute: {went:?}\n{report}");
    assert!((1..OFTEN).contains(&went[CONDITION]), "a second on a condition variable ran out {} times\n{report}", went[CONDITION]);
    assert!(report.contains("wait.object_waits_not_scaled"), "the report does not say the waits were left alone:\n{report}");
}
