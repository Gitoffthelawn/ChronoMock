//! A session that changes speed or jumps reaches what the application set before it (ADR-36).
//!
//! Windows holds a timer and a sleep as a real delay worked out when it was set, so until 2026-12-24 a program
//! that was running kept its old rhythm after every change: at x60 the clock in its window ran, and the timers
//! behind it went on once a second. Every kind of timer the hook scales is set here once, at x1 and for a minute,
//! and has to fire within seconds once the session goes to x600. A timer for a date has to fire when the session
//! jumps past it. And a timer the program has let go of must stay silent, whichever way it let go of it.
//!
//! The target is this test binary itself, as in `duration_axis.rs`: the ignored probe below does its work only
//! when the variable names a file. It runs until everything has fired, so a session takes a few seconds, and it
//! measures its limits on the clock no session changes.

#[path = "support/real_session.rs"]
mod real_session;
#[path = "support/reference_clock.rs"]
mod reference_clock;
#[path = "support/scratch.rs"]
mod scratch;

use std::ffi::c_void;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use real_session::one_real_session_at_a_time;
use reference_clock::real_ms;
use scratch::scratch;

use windows::core::w;
use windows::Win32::Foundation::{FILETIME, HANDLE, HWND};
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows::Win32::System::Threading::{
    CancelWaitableTimer, CloseThreadpoolCleanupGroupMembers, CloseThreadpoolTimer, CreateThreadpoolCleanupGroup,
    CreateThreadpoolTimer, CreateTimerQueueTimer, CreateWaitableTimerW, INFINITE, PTP_CALLBACK_INSTANCE, PTP_TIMER,
    SetThreadpoolTimer, SetWaitableTimer, Sleep, TP_CALLBACK_ENVIRON_V3, TP_CALLBACK_PRIORITY_NORMAL, WaitForSingleObject,
    WORKER_THREAD_FLAGS,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DispatchMessageW, GetMessageW, KillTimer, MSG, SetCoalescableTimer, SetTimer, WINDOW_EX_STYLE,
    WM_TIMECHANGE, WM_TIMER, WS_OVERLAPPED,
};

/// Where the probe writes how often each timer fired. Unset, the probe returns at once.
const PROBE_OUT: &str = "CHRONO_RUNNING_TIMERS_PROBE_OUT";

/// Set for a probe that has nothing but a window timer without a window.
const WITHOUT_A_WINDOW: &str = "CHRONO_RUNNING_TIMERS_WITHOUT_A_WINDOW";

/// The probe's own name, which is how the binary is asked to run it and nothing else.
const PROBE: &str = "probe_sets_every_timer_once_and_counts";

/// What every timer is set for, in milliseconds of the session: a minute, which is a tenth of a second at x600
/// and longer than the whole probe at x1.
const MINUTE_MS: u32 = 60_000;

/// The longest the probe waits for its timers, in real milliseconds, and how long it goes on once they have all
/// fired, for one it has let go of to give itself away.
const LIMIT_MS: f64 = 20_000.0;
const SILENCE_MS: f64 = 1_000.0;

/// What has to fire after the change of speed, by the place of its count in `FIRED`.
const RUNNING: [&str; 7] = [
    "a window timer", "a coalescable window timer", "a kernel timer", "a thread-pool timer", "a timer-queue timer",
    "a window timer with a procedure", "a sleep",
];
/// What has to happen at the jump.
const AT_THE_JUMP: [&str; 2] = ["a kernel timer for a date", "a window told of the new date"];
/// What the probe has let go of before the change.
const LET_GO: [&str; 4] =
    ["a killed window timer", "a cancelled kernel timer", "a closed thread-pool timer", "a timer closed with its cleanup group"];

const AFTER_RUNNING: usize = RUNNING.len();
const AFTER_JUMP: usize = AFTER_RUNNING + AT_THE_JUMP.len();
const ALL: usize = AFTER_JUMP + LET_GO.len();

static FIRED: [AtomicU32; ALL] = [const { AtomicU32::new(0) }; ALL];

fn fired(at: usize) {
    FIRED[at].fetch_add(1, Ordering::SeqCst);
}

/// Windows calls it for a window timer only while that very procedure is the timer's.
unsafe extern "system" fn timer_procedure(_: HWND, _: u32, _: usize, _: u32) {
    fired(5);
}

/// The window timers, on a thread with a window of its own that nobody sees.
fn window_timers() {
    // SAFETY: a window of a class of the system's, and timers on it, all from the thread it belongs to.
    unsafe {
        let window = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("probe"), WS_OVERLAPPED, 0, 0, 0, 0, None, None, None, None)
            .expect("a window");
        let window = Some(window);
        assert_ne!(SetTimer(window, 1, MINUTE_MS, None), 0);
        assert_ne!(SetCoalescableTimer(window, 2, MINUTE_MS, None, 0), 0);
        assert_ne!(SetTimer(window, 3, MINUTE_MS, None), 0);
        KillTimer(window, 3).expect("the timer was set");
        assert_ne!(SetTimer(window, 4, MINUTE_MS, Some(timer_procedure)), 0);
        let mut message = MSG::default();
        while GetMessageW(&raw mut message, None, 0, 0).as_bool() {
            match (message.message, message.wParam.0) {
                (WM_TIMER, 1) => fired(0),
                (WM_TIMER, 2) => fired(1),
                (WM_TIMER, 3) => fired(AFTER_JUMP),
                (WM_TIMER, 4) => {
                    DispatchMessageW(&raw const message);
                }
                (WM_TIMECHANGE, _) => fired(AFTER_RUNNING + 1),
                _ => {}
            }
        }
    }
}

/// A kernel timer for `due`, repeated every minute when it is `periodic`, and a thread that counts it.
fn kernel_timer(at: usize, due: i64, periodic: bool) -> HANDLE {
    let period = if periodic { MINUTE_MS as i32 } else { 0 };
    // SAFETY: a timer of this process, never closed, and a due that is read during the call.
    let timer = unsafe {
        let timer = CreateWaitableTimerW(None, false, None).expect("a kernel timer");
        SetWaitableTimer(timer, &due, period, None, None, false).expect("the timer is set");
        timer
    };
    let handle = timer.0 as usize;
    std::thread::spawn(move || {
        loop {
            // SAFETY: the timer is never closed.
            unsafe { WaitForSingleObject(HANDLE(handle as *mut c_void), INFINITE) };
            fired(at);
        }
    });
    timer
}

unsafe extern "system" fn pool_callback(_: PTP_CALLBACK_INSTANCE, at: *mut c_void, _: PTP_TIMER) {
    fired(at as usize);
}

unsafe extern "system" fn queue_callback(at: *mut c_void, _: u8) {
    fired(at as usize);
}

fn as_filetime(time: i64) -> FILETIME {
    FILETIME { dwLowDateTime: time as u32, dwHighDateTime: (time >> 32) as u32 }
}

/// A minute from now, as a timer takes a length of time.
const IN_A_MINUTE: i64 = -(MINUTE_MS as i64) * 10_000;

/// A thread-pool timer that fires every minute.
fn pool_timer(at: usize, environment: Option<&TP_CALLBACK_ENVIRON_V3>) -> PTP_TIMER {
    // SAFETY: a callback that lives as long as the process, and a due that is read during the call.
    unsafe {
        let timer = CreateThreadpoolTimer(Some(pool_callback), Some(at as *mut c_void), environment.map(std::ptr::from_ref))
            .expect("a thread-pool timer");
        SetThreadpoolTimer(timer, Some(&as_filetime(IN_A_MINUTE)), MINUTE_MS, None);
        timer
    }
}

/// Everything this file is about, set once.
fn set_every_timer() {
    std::thread::spawn(window_timers);
    kernel_timer(2, IN_A_MINUTE, true);
    pool_timer(3, None);
    std::thread::spawn(|| {
        // SAFETY: a sleep. Not the standard library's, which waits on a kernel timer.
        unsafe { Sleep(MINUTE_MS) };
        fired(6);
    });
    // SAFETY: the time is read into a value of its own, the callbacks live as long as the process, and what is
    // closed here is not used again.
    unsafe {
        let mut queue_timer = HANDLE::default();
        CreateTimerQueueTimer(&raw mut queue_timer, None, Some(queue_callback), Some(4 as *const c_void), MINUTE_MS, MINUTE_MS, WORKER_THREAD_FLAGS(0))
            .expect("a timer-queue timer");

        let now = GetSystemTimeAsFileTime();
        let now = i64::from(now.dwHighDateTime) << 32 | i64::from(now.dwLowDateTime);
        kernel_timer(AFTER_RUNNING, now + 10 * 3_600 * 10_000_000, false);

        CancelWaitableTimer(kernel_timer(AFTER_JUMP + 1, IN_A_MINUTE, true)).expect("the timer was set");
        CloseThreadpoolTimer(pool_timer(AFTER_JUMP + 2, None));
        let group = CreateThreadpoolCleanupGroup().expect("a cleanup group");
        let environment = TP_CALLBACK_ENVIRON_V3 {
            Version: 3,
            CleanupGroup: group,
            CallbackPriority: TP_CALLBACK_PRIORITY_NORMAL,
            Size: size_of::<TP_CALLBACK_ENVIRON_V3>() as u32,
            ..Default::default()
        };
        pool_timer(AFTER_JUMP + 3, Some(&environment));
        CloseThreadpoolCleanupGroupMembers(group, true, None);
    }
}

#[test]
#[ignore = "the target of the sessions in this file, not a test on its own"]
fn probe_sets_every_timer_once_and_counts() {
    let Some(out) = std::env::var_os(PROBE_OUT) else {
        return;
    };
    let started = real_ms();
    if std::env::var_os(WITHOUT_A_WINDOW).is_some() {
        // SAFETY: a timer of this thread, which ends with it.
        assert_ne!(unsafe { SetTimer(None::<HWND>, 0, MINUTE_MS, None) }, 0);
        while real_ms() - started < 4_000.0 {
            let _ = std::time::SystemTime::now();
            std::thread::sleep(Duration::from_millis(20));
        }
        return;
    }
    set_every_timer();
    let count = |at: usize| FIRED[at].load(Ordering::SeqCst);
    let mut silent_since = None;
    while real_ms() - started < LIMIT_MS && silent_since.is_none_or(|since| real_ms() - since < SILENCE_MS) {
        if silent_since.is_none() && (0..AFTER_JUMP).all(|at| count(at) > 0) {
            silent_since = Some(real_ms());
        }
        // The wall clock, read the way an application reads it, so the session has a clock read to see.
        let _ = std::time::SystemTime::now();
        std::thread::sleep(Duration::from_millis(20));
    }
    let counts: Vec<String> = (0..ALL).map(|at| count(at).to_string()).collect();
    std::fs::write(&out, counts.join(" ")).expect("the probe writes its result");
}

/// The report of a session on the probe that starts at x1 and goes to x600 at its second beat.
fn session(out: &std::path::Path, more: &[&str], without_a_window: bool) -> String {
    let me = std::env::current_exe().expect("the test binary knows its own path");
    let probe_args = ["--ignored", "--exact", PROBE, "--test-threads", "1"].join(" ");
    let mut tool = Command::new(env!("CARGO_BIN_EXE_chrono"));
    tool.args(["run", &me.display().to_string(), "--at", "2031-03-04T05:06:07", "--mode", "flow", "--scale-duration"])
        .args(["--set-after", "2:600"])
        .args(more)
        .args(["--args", &probe_args])
        .env(PROBE_OUT, out);
    if without_a_window {
        tool.env(WITHOUT_A_WINDOW, "1");
    }
    let ran = tool.output().expect("the tool must run");
    format!("{}{}", String::from_utf8_lossy(&ran.stdout), String::from_utf8_lossy(&ran.stderr))
}

/// Everything set before the session changed follows it, and nothing the application let go of comes back.
#[test]
fn what_was_set_before_a_change_follows_it() {
    let _session = one_real_session_at_a_time();
    let dir = scratch("running-timers");
    let out = dir.join("fired.txt");
    let report = session(&out, &["--jump-after", "4:+1d"], false);
    let written = std::fs::read_to_string(&out).unwrap_or_else(|e| panic!("the probe wrote nothing ({e}):\n{report}"));
    let counts: Vec<u32> = written.split(' ').map(|count| count.parse().expect("a count")).collect();
    let names: Vec<&str> = [&RUNNING[..], &AT_THE_JUMP, &LET_GO].concat();
    let wrong: Vec<String> = names
        .iter()
        .zip(&counts)
        .enumerate()
        .filter(|&(at, (_, &count))| (count > 0) != (at < AFTER_JUMP))
        .map(|(_, (name, count))| format!("{name}: {count} times"))
        .collect();
    assert!(wrong.is_empty() && counts.len() == ALL, "{wrong:?} of {counts:?}\n{report}");
    // At x600 a minute takes a tenth of a second, so a timer that repeats has fired many times by the end. One
    // that fired once was given the time it had left and not its period.
    for (name, count) in names.iter().zip(&counts).take(AFTER_RUNNING - 1) {
        assert!(*count > 5, "{name} fired {count} times only\n{report}");
    }
    assert!(!report.contains("timer.left_behind"), "the session left a timer behind:\n{report}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A window timer without a window belongs to its thread, and Windows lets no other thread set it again. The
/// session says so instead of leaving it out.
#[test]
fn a_timer_the_session_could_not_reach_is_named() {
    let _session = one_real_session_at_a_time();
    let dir = scratch("timer-without-a-window");
    let report = session(&dir.join("fired.txt"), &[], true);
    assert!(report.contains("timer.left_behind"), "nothing in the report names the timer that stayed behind:\n{report}");
    let _ = std::fs::remove_dir_all(&dir);
}
