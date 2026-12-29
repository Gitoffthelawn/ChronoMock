//! A program under a session is started by its own main thread, and so is every program it starts (ADR-25).
//!
//! The target is created suspended and the hook goes in before its entry point. When the remote thread that
//! loads the hook was the first thread to run in it, that thread did the process's start: the loader told
//! the program's TLS callbacks "the process is attaching" on it, and on the main thread only "a thread is
//! attaching". A runtime that takes the first call for its main thread set its state up on a thread that
//! ended a moment later - measured with a Free Pascal application, which crashed under every session, also
//! with the remote thread loading nothing but a library already there.
//!
//! The target here is this test binary, and `support/start_thread.rs` tells which thread started its
//! process. The probe ends with 0 when that is the thread that runs the program, with 3 when it is another
//! one, with 4 when the start was not seen, which would make the rest blind, and under a session with 5 when
//! the clock it reads is not the session's. The canary starts the probe the old way, with a remote thread
//! first, and requires the 3.

#[path = "support/start_thread.rs"]
mod start_thread;
#[path = "support/real_session.rs"]
mod real_session;

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use real_session::one_real_session_at_a_time;

use windows::core::{s, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Security::{
    CreateRestrictedToken, CreateWellKnownSid, WinBuiltinAdministratorsSid, DISABLE_MAX_PRIVILEGE, PSID,
    SID_AND_ATTRIBUTES, TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE, TOKEN_QUERY,
};
use windows::Win32::System::Diagnostics::Debug::WriteProcessMemory;
use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
use windows::Win32::System::Memory::{VirtualAllocEx, MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE};
use windows::Win32::System::Threading::{
    CreateProcessAsUserW, CreateProcessW, CreateRemoteThread, GetCurrentProcess, GetExitCodeProcess, OpenProcessToken,
    ResumeThread, TerminateProcess, WaitForSingleObject, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT,
    PROCESS_INFORMATION, STARTUPINFOW,
};

use start_thread::{own_start, STARTED_BY_ANOTHER_THREAD, STARTED_BY_ITS_OWN_THREAD};

/// The probe's mode, set for it. Unset, the probe returns at once.
const PROBE_ON: &str = "CHRONO_PROCESS_START_PROBE";

/// The modes. `plain` is the canary's probe, with no session, which takes the clock as it is. `self` and
/// `family` run under a session, and `family` starts three copies of itself in `self`.
const PLAIN: &str = "plain";
const SELF: &str = "self";
const FAMILY: &str = "family";

/// The probe's own name, which is how the binary is asked to run it and nothing else.
const PROBE: &str = "probe_reports_the_thread_that_started_it";

/// The probe's answer when it runs under a session and reads another clock than the session's.
const CLOCK_NOT_THE_SESSIONS: u32 = 5;

/// The session's moment, 2077-01-01T00:00:00Z, in seconds since 1970. A program on the real clock reads a
/// date decades earlier.
const MOMENT_SECS: u64 = 3_376_684_800;

/// Reads the clock, and ends with what it saw of its own start, then, under a session, with whether the
/// clock was the session's. In `family` it then starts three copies of itself - one as a program would, one
/// suspended and resumed a moment later, as a caller that prepares its child does, and one the same way with
/// fewer rights, as a database server starts its workers - and ends with the first answer that is not 0, a
/// child's raised by 10, 20 and 30.
#[test]
#[ignore = "the target of the session tests in this file, not a test on its own"]
fn probe_reports_the_thread_that_started_it() {
    let Some(mode) = std::env::var_os(PROBE_ON) else {
        return;
    };
    let on_the_sessions_clock =
        SystemTime::now().duration_since(UNIX_EPOCH).is_ok_and(|since| since.as_secs() >= MOMENT_SECS);
    let own = own_start();
    if own != STARTED_BY_ITS_OWN_THREAD {
        std::process::exit(own as i32);
    }
    if mode != PLAIN && !on_the_sessions_clock {
        std::process::exit(CLOCK_NOT_THE_SESSIONS as i32);
    }
    if mode != FAMILY {
        std::process::exit(0);
    }
    let me = std::env::current_exe().expect("the probe knows its own path");
    let plain = Command::new(&me)
        .args(["--ignored", "--exact", PROBE, "--test-threads", "1"])
        .env(PROBE_ON, SELF)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .expect("the probe starts a copy of itself");
    let plain = plain.code().unwrap_or(-1) as u32;
    if plain != STARTED_BY_ITS_OWN_THREAD {
        std::process::exit((10 + plain) as i32);
    }
    let held = run_held(&me, SELF, None, Duration::from_millis(300));
    if held != STARTED_BY_ITS_OWN_THREAD {
        std::process::exit((20 + held) as i32);
    }
    let worker = run_held(&me, SELF, Some(fewer_rights()), Duration::from_millis(300));
    if worker != STARTED_BY_ITS_OWN_THREAD {
        std::process::exit((30 + worker) as i32);
    }
    std::process::exit(0);
}

/// This process's own token without its administrators and its rights. The caller closes it.
fn fewer_rights() -> HANDLE {
    let mut own = HANDLE::default();
    let mut fewer = HANDLE::default();
    // Room for the longest identifier, aligned as one needs.
    let mut administrators = [0u32; 17];
    let sid = PSID(administrators.as_mut_ptr().cast());
    let mut size = size_of_val(&administrators) as u32;
    // SAFETY: the pseudo-handle of this process, an identifier that outlives the calls, and a handle this
    // function opened and closes once.
    unsafe {
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_ASSIGN_PRIMARY, &mut own)
            .expect("the token of this process");
        CreateWellKnownSid(WinBuiltinAdministratorsSid, None, Some(sid), &mut size).expect("the administrators");
        let refusing = [SID_AND_ATTRIBUTES { Sid: sid, Attributes: 0 }];
        CreateRestrictedToken(own, DISABLE_MAX_PRIVILEGE, Some(&refusing), None, None, &mut fewer)
            .expect("a token with fewer rights");
        let _ = CloseHandle(own);
    }
    fewer
}

/// This binary's environment with the probe's mode added, as `CreateProcessW` takes it: sorted by name
/// without regard to case (MS Learn, "Changing Environment Variables"), each entry ended, the block ended
/// once more.
fn environment_with_probe(mode: &str) -> Vec<u16> {
    let mut entries: Vec<(String, Vec<u16>)> = std::env::vars_os()
        .filter(|(k, _)| !k.eq_ignore_ascii_case(PROBE_ON))
        .map(|(k, v)| {
            let entry: Vec<u16> = k.encode_wide().chain([u16::from(b'=')]).chain(v.encode_wide()).collect();
            (k.to_string_lossy().to_uppercase(), entry)
        })
        .collect();
    entries.push((PROBE_ON.to_uppercase(), format!("{PROBE_ON}={mode}").encode_utf16().collect()));
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let mut block = Vec::new();
    for (_, entry) in entries {
        block.extend(entry);
        block.push(0);
    }
    block.push(0);
    block
}

/// The probe in `exe`, created suspended in `mode`, under `token` when there is one, and its main thread.
fn start_probe_suspended(exe: &Path, mode: &str, token: Option<HANDLE>) -> PROCESS_INFORMATION {
    let mut line: Vec<u16> = format!("\"{}\" --ignored --exact {PROBE} --test-threads 1", exe.display())
        .encode_utf16()
        .chain([0])
        .collect();
    let app: Vec<u16> = exe.as_os_str().encode_wide().chain([0]).collect();
    let env = environment_with_probe(mode);
    let startup = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, ..Default::default() };
    let mut info = PROCESS_INFORMATION::default();
    let (app, line) = (PCWSTR(app.as_ptr()), Some(PWSTR(line.as_mut_ptr())));
    let flags = CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT;
    let env = Some(env.as_ptr().cast());
    // SAFETY: every buffer is this function's own, alive through the call and terminated as the call needs.
    unsafe {
        match token {
            None => CreateProcessW(app, line, None, None, false, flags, env, None, &startup, &mut info),
            Some(_) => CreateProcessAsUserW(token, app, line, None, None, false, flags, env, None, &startup, &mut info),
        }
        .expect("the probe starts suspended");
    }
    info
}

/// Wait for a started probe to end, and its exit code. A probe still running after the limit is ended and
/// reads as `u32::MAX`.
fn finish(info: PROCESS_INFORMATION) -> u32 {
    // SAFETY: the handles are this function's to close, each once.
    unsafe {
        let ended = WaitForSingleObject(info.hProcess, 60_000) == WAIT_OBJECT_0;
        let mut code = u32::MAX;
        if ended {
            GetExitCodeProcess(info.hProcess, &mut code).expect("an exit code");
        } else {
            let _ = TerminateProcess(info.hProcess, u32::MAX);
        }
        let _ = CloseHandle(info.hThread);
        let _ = CloseHandle(info.hProcess);
        code
    }
}

/// The probe started suspended in `mode`, under `token` when there is one, resumed after `held` - a caller that
/// prepares its child before it runs - and its answer.
fn run_held(exe: &Path, mode: &str, token: Option<HANDLE>, held: Duration) -> u32 {
    let info = start_probe_suspended(exe, mode, token);
    std::thread::sleep(held);
    // SAFETY: the main thread of the process just created.
    assert_ne!(unsafe { ResumeThread(info.hThread) }, u32::MAX, "the probe's main thread resumes");
    finish(info)
}

/// The probe started the way the hook used to be loaded: suspended, then a remote thread running
/// `LoadLibraryW` of a library that is there already, then resumed.
fn run_started_by_a_remote_thread(exe: &Path) -> u32 {
    let info = start_probe_suspended(exe, PLAIN, None);
    let path: Vec<u16> = "kernel32.dll".encode_utf16().chain([0]).collect();
    // SAFETY: the process was created suspended above and is of this binary's bitness, so the address of
    // `LoadLibraryW` here is its address there. Every handle is closed once.
    unsafe {
        let bytes = path.len() * 2;
        let remote = VirtualAllocEx(info.hProcess, None, bytes, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
        assert!(!remote.is_null(), "a page in the probe");
        WriteProcessMemory(info.hProcess, remote, path.as_ptr().cast(), bytes, None).expect("the path written");
        let kernel32 = GetModuleHandleA(s!("kernel32.dll")).expect("kernel32 is loaded");
        let load = GetProcAddress(kernel32, s!("LoadLibraryW")).expect("LoadLibraryW is exported");
        let start = std::mem::transmute::<
            unsafe extern "system" fn() -> isize,
            unsafe extern "system" fn(*mut c_void) -> u32,
        >(load);
        let thread: HANDLE = CreateRemoteThread(info.hProcess, None, 0, Some(start), Some(remote), 0, None)
            .expect("a remote thread");
        assert_eq!(WaitForSingleObject(thread, 10_000), WAIT_OBJECT_0, "the remote load returns");
        let _ = CloseHandle(thread);
        assert_ne!(ResumeThread(info.hThread), u32::MAX, "the probe's main thread resumes");
    }
    finish(info)
}

/// The canary: the probe sees the start the hook used to give a program. Started suspended and resumed, it
/// says its own thread started it - and with a remote thread first, that another thread did. Without the
/// second answer the session tests below would be green over a probe that cannot fail.
#[test]
fn the_probe_tells_a_process_started_by_a_remote_thread() {
    let me = std::env::current_exe().expect("the test binary knows its own path");
    assert_eq!(
        run_held(&me, PLAIN, None, Duration::ZERO),
        STARTED_BY_ITS_OWN_THREAD,
        "a plain start reads as a foreign one, or the probe did not see its start (4)"
    );
    assert_eq!(
        run_started_by_a_remote_thread(&me),
        STARTED_BY_ANOTHER_THREAD,
        "the probe did not see that a remote thread started its process - the session tests here prove nothing"
    );
}

/// One session on the probe in `mode`, and the report.
fn session_on_probe(mode: &str) -> (String, String) {
    let me = std::env::current_exe().expect("the test binary knows its own path");
    let out = Command::new(env!("CARGO_BIN_EXE_chrono"))
        .args([
            "run",
            &me.display().to_string(),
            "--at",
            "2077-01-01T00:00:00",
            "--zone",
            "+00:00",
            "--args",
            &format!("--ignored --exact {PROBE} --test-threads 1"),
        ])
        .env(PROBE_ON, mode)
        .output()
        .expect("the tool must run");
    (String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

/// The target the core launches is started by its own main thread, and the session still covers it.
#[test]
fn the_target_is_started_by_its_own_main_thread() {
    let _session = one_real_session_at_a_time();
    let (stdout, stderr) = session_on_probe(SELF);
    let context = format!("stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(stdout.contains("verdict:  WORKS"), "the probe did not run under the session. {context}");
    assert!(
        stdout.contains("the target closed itself with code 0\n"),
        "3: a thread other than the target's main thread started its process, 4: the probe did not see its \
         start, 5: it read another clock than the session's. {context}"
    );
}

/// A program the target starts is started by its own main thread too - one started as a program does it, one
/// its caller asked for suspended and resumed itself, and one it gave fewer rights - and all of them join the
/// session.
#[test]
fn the_programs_the_target_starts_are_started_by_their_own_main_threads() {
    let _session = one_real_session_at_a_time();
    let (stdout, stderr) = session_on_probe(FAMILY);
    let context = format!("stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(stdout.contains("verdict:  WORKS"), "the probe did not run under the session. {context}");
    assert!(!stdout.contains("inheritance."), "a child ran outside the session. {context}");
    assert!(
        stdout.contains("the target closed itself with code 0\n"),
        "a code of 10 plus the answer of the child the target started as a program does, 20 plus the answer \
         of the child it held and resumed, 30 plus the answer of the child it gave fewer rights: 3 another \
         thread started that child, 5 it read another clock than the session's. {context}"
    );
}
