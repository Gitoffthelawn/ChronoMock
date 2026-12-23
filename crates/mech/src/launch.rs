//! Starting a program: the command line, the environment and the job it starts in, for a session's target
//! and for a program started without a hook.

use std::ffi::{c_void, OsStr};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::time::Instant;

use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::System::Threading::{
    CREATE_UNICODE_ENVIRONMENT, CreateProcessW, GetExitCodeProcess, PROCESS_CREATION_FLAGS,
    PROCESS_INFORMATION, TerminateProcess, WaitForSingleObject,
};
use windows::core::{PCWSTR, PWSTR};

use crate::{batch, ending, job, powershell, stdio};
use crate::batch::is_batch_script;
use crate::environment::{EnvChange, environment_block};
use crate::failure::win32_detail;
use crate::powershell::{is_powershell_script, ScriptStart};
use crate::stdio::TargetStdio;

/// What to launch.
pub struct Target<'a> {
    pub path: &'a str,
    pub args: &'a [String],
    pub cwd: Option<&'a str>,
    /// What the target's environment changes from this process's: variables set (a name already present
    /// is replaced) and variables removed, in order. Empty means the child inherits the environment
    /// untouched, through a null `lpEnvironment` - byte for byte what a session with nothing to change
    /// hands on. Non-empty means a block built by `environment_block`.
    pub env: &'a [EnvChange],
    /// The standard handles it starts with (R4-W1, ADR-17) - never this process's stdin or stdout.
    pub stdio: TargetStdio,
    /// How it is started when it is a script (ADR-32). A program ignores it.
    pub script: ScriptStart,
}

/// A process launched WITHOUT the hook, for a probe that needs a host running with the session's
/// environment and nothing else - the embedded-engine channel proves its port discovery and its
/// attach on a host it started this way (docs/09) - and for the browser of the Chromium mechanism. The
/// process is the owner's for as long as this value lives and is TERMINATED when it drops, whichever
/// way the owner leaves - an early return included. A probe that launched an application must never
/// leave it running with the session's variables in its environment. Nothing today needs to keep such
/// a process alive past its owner, so there is no way to detach one - the day a caller needs that, it
/// gets a method, not a default.
///
/// It runs in a job from its first instruction, with everything it starts (R4-N15, R4-N30): ending
/// only the process we started left its children running, and a killed owner ended nothing at all.
/// The job ends them all together, the second case included, because the kernel closes a killed
/// process's handles.
pub struct PlainChild {
    pub pid: u32,
    pub(crate) handle: HANDLE,
    /// `None` only when the system would not give it one, which `job_note` then says.
    pub(crate) job: Option<job::Job>,
    job_note: Option<String>,
}

impl PlainChild {
    /// Whether the process is still running.
    pub fn is_alive(&self) -> bool {
        // SAFETY: the handle is ours until drop.
        unsafe { WaitForSingleObject(self.handle, 0) == WAIT_TIMEOUT }
    }

    /// Wait up to `timeout_ms` for the process to end and return its exit code, or None if it is
    /// still running when the wait runs out.
    pub fn wait_exit(&self, timeout_ms: u32) -> Option<i32> {
        // SAFETY: the handle is ours until drop, and the exit code is read only after the wait
        // said the process signalled.
        unsafe {
            if WaitForSingleObject(self.handle, timeout_ms) != WAIT_OBJECT_0 {
                return None;
            }
            let mut code: u32 = 0;
            GetExitCodeProcess(self.handle, &mut code).ok()?;
            Some(code as i32)
        }
    }

    /// End the process now, with everything it started. Idempotent: a process already gone is not an
    /// error here.
    pub fn terminate(&self) {
        if let Some(job) = &self.job {
            job.end_all(1);
        }
        // SAFETY: the handle is ours until drop, and terminating a process that already exited fails
        // harmlessly.
        unsafe {
            let _ = TerminateProcess(self.handle, 1);
        }
    }

    /// End the process with everything it started, as [`terminate`](Self::terminate) does, and wait up
    /// to `timeout_ms` for every one of them to have ended - by then the files they held are closed.
    /// True when all ended in time. False also when a process of the job could not be opened to be
    /// waited on, or the job's processes could not be listed: those cannot be confirmed to have ended,
    /// and the files they held may still be held.
    ///
    /// The processes of the job are opened before it is ended, because a launcher that handed its work
    /// to a process of its own has ended already: waiting for it alone waited for nothing while the
    /// process it handed over to was still closing its files. An installed Chromium browser does that as
    /// it starts (measured on two, 2026-11-09), and the profile its session removes next was left behind
    /// in about one session of eight. Without a job, the launched process alone is waited for.
    pub fn terminate_and_wait(&self, timeout_ms: u32) -> bool {
        let (members, unconfirmed) = self.job.as_ref().map(job::Job::members).unwrap_or_default();
        self.terminate();
        let ended = self.ended_with(&members, Instant::now() + std::time::Duration::from_millis(u64::from(timeout_ms)));
        ended && unconfirmed == 0
    }

    /// Whether the process and `members` have all ended by `deadline`, waiting for them until then.
    /// Every one is waited for, whatever the ones before it did, so the wait covers them all.
    fn ended_with(&self, members: &[job::Member], deadline: Instant) -> bool {
        let launched = !ending::waits_out(self.handle, deadline);
        members.iter().fold(launched, |all, member| member.ended_by(deadline) && all)
    }

    /// Why the process runs without a job, when it does - its children then outlive it, and a killed
    /// owner leaves it running. The owner says so rather than let it pass (rule 6).
    pub fn job_note(&self) -> Option<&str> {
        self.job_note.as_deref()
    }
}

impl Drop for PlainChild {
    fn drop(&mut self) {
        self.terminate();
        // SAFETY: closing the one process handle this struct opened, once. The job closes after this,
        // with its own drop.
        unsafe {
            let _ = CloseHandle(self.handle);
        }
    }
}

/// Launch a target without suspending or injecting it: `CreateProcessW` with the command line the
/// hooked launch builds, the working folder, and the same environment treatment, in a job that ends
/// it and its children with the value (R4-N15). The one way a probe starts a host the channel then
/// has to find, and the way the Chromium mechanism starts its browser (R4-N30).
pub fn launch_plain(target: &Target) -> Result<PlainChild, String> {
    let (app, cmdline) = launch_line(target)?;
    // SAFETY: the buffers `launch_line` made for this target. The thread handle is closed at once -
    // nothing here resumes or inspects the thread.
    unsafe {
        let (pi, job) = create_in_job(&app, &cmdline, target, PROCESS_CREATION_FLAGS(0), false)?;
        let _ = CloseHandle(pi.hThread);
        let (job, job_note) = match job {
            Ok(job) => (Some(job), None),
            Err(why) => (None, Some(why)),
        };
        Ok(PlainChild { pid: pi.dwProcessId, handle: pi.hProcess, job, job_note })
    }
}

/// The job a process was started in, or why it runs without one.
pub(crate) type JobOrWhy = Result<job::Job, String>;

/// Start `target` in a job that ends it when the job's last handle closes. With `children_stay_out`
/// the children it starts stay outside that job, which is how `prepare` holds a target only while it
/// starts it. A job the system will not start a process in (this process runs in one that forbids
/// nesting, say) is not a reason to refuse the launch: the process then starts without one, and the
/// answer says why. A launch that fails for another reason fails the same way the second time.
///
/// # Safety
/// `app` and `cmdline` are the NUL-terminated buffers `launch_line` made for `target`.
pub(crate) unsafe fn create_in_job(
    app: &[u16],
    cmdline: &[u16],
    target: &Target,
    flags: PROCESS_CREATION_FLAGS,
    children_stay_out: bool,
) -> Result<(PROCESS_INFORMATION, JobOrWhy), String> { unsafe {
    let job = job::Job::ending_with_us(children_stay_out);
    if let Ok(held) = &job {
        match create_process(app, cmdline, target, flags, Some(held.handle())) {
            Ok(pi) => return Ok((pi, job)),
            Err(in_job) => {
                let pi = create_process(app, cmdline, target, flags, None)?;
                return Ok((pi, Err(format!("the system would not start it in a job ({in_job})"))));
            }
        }
    }
    let pi = create_process(app, cmdline, target, flags, None)?;
    Ok((pi, job))
}}

/// One `CreateProcessW` for `target`: its environment, its standard handles and, when named, the job
/// it starts in. The command line is copied for the call, because `CreateProcessW` may write to it.
///
/// # Safety
/// `app` and `cmdline` are NUL-terminated.
pub(crate) unsafe fn create_process(
    app: &[u16],
    cmdline: &[u16],
    target: &Target,
    flags: PROCESS_CREATION_FLAGS,
    job: Option<HANDLE>,
) -> Result<PROCESS_INFORMATION, String> { unsafe {
    let stdio = stdio::launch_stdio(target.stdio, job)?;
    let mut line = cmdline.to_vec();
    let cwd_wide = target.cwd.map(to_wide);
    let cwd_ptr = cwd_wide
        .as_ref()
        .map(|w| PCWSTR(w.as_ptr()))
        .unwrap_or(PCWSTR::null());
    let mut pi = PROCESS_INFORMATION::default();
    let (block, env_ptr, env_flag) = environment_for(&environment_changes(target));
    let launched = CreateProcessW(
        PCWSTR(app.as_ptr()),
        Some(PWSTR(line.as_mut_ptr())),
        None,
        None,
        stdio.inherit,
        flags | env_flag | stdio.flags,
        env_ptr,
        cwd_ptr,
        stdio.startup_info(),
        &mut pi,
    );
    // The child holds its own copies now, so this process's are closed at once.
    drop(block);
    drop(stdio);
    launched.map_err(|e| win32_detail("CreateProcessW", &e))?;
    Ok(pi)
}}

/// A zero character ends the string `CreateProcessW` reads, so a path, an argument or a working folder
/// holding one lost whatever followed it without a word - for a program, while the batch path already
/// refused it (R4-N16). No command line typed in a shell can carry one, but the protocol can, so it is
/// refused here, before anything starts, for both kinds of target.
fn refuse_zero_character(target: &Target) -> Result<(), String> {
    let fields = std::iter::once(("the target path", target.path))
        .chain(target.cwd.map(|cwd| ("the working folder", cwd)))
        .chain(target.args.iter().map(|arg| ("the argument", arg.as_str())));
    for (what, text) in fields {
        if text.contains('\0') {
            return Err(format!(
                "{what} {text:?} holds a zero character, where Windows would cut it short - remove that character"
            ));
        }
    }
    Ok(())
}

/// The application and the command line `CreateProcessW` is given for a target: the target itself
/// with its arguments quoted for the C runtime, or, for a script, the interpreter with the script and its
/// arguments quoted for it (see `batch` and `powershell`). One definition for both launches.
pub(crate) fn launch_line(target: &Target) -> Result<(Vec<u16>, Vec<u16>), String> {
    refuse_zero_character(target)?;
    let path = Path::new(target.path);
    if is_batch_script(path) {
        let (app, line) = batch::interpreter_line(target.path, target.args, target.script.keep_window)?;
        return Ok((to_wide(&app), to_wide(&line)));
    }
    if is_powershell_script(path) {
        let (app, line) = powershell::powershell_line(target.path, target.args, target.script)?;
        return Ok((to_wide(&app), to_wide(&line)));
    }
    Ok((to_wide(target.path), build_command_line(target.path, target.args)))
}

/// What the target's environment changes, with what its interpreter needs changed when it is a PowerShell
/// script (`powershell::module_path_change`). First, so a change the caller asks for has the last word.
fn environment_changes(target: &Target) -> Vec<EnvChange> {
    let modules = is_powershell_script(Path::new(target.path)).then(|| powershell::module_path_change(target.script));
    modules.flatten().into_iter().chain(target.env.iter().cloned()).collect()
}

/// The `lpEnvironment` argument and its creation flag for a launch: null and no flag when there is
/// nothing to change (the child inherits this process's environment), or a Unicode block with its flag.
/// The block is returned so it outlives the call - the pointer is into it.
fn environment_for(
    changes: &[EnvChange],
) -> (Option<Vec<u16>>, Option<*const c_void>, windows::Win32::System::Threading::PROCESS_CREATION_FLAGS) {
    if changes.is_empty() {
        return (None, None, windows::Win32::System::Threading::PROCESS_CREATION_FLAGS(0));
    }
    let block = environment_block(changes);
    let ptr = block.as_ptr().cast::<c_void>();
    (Some(block), Some(ptr), CREATE_UNICODE_ENVIRONMENT)
}

pub(crate) fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

/// Quote one argument so the target's CRT (CommandLineToArgvW) parses it back verbatim, per the
/// standard Windows rule: double-quote when the argument is empty or holds whitespace or a quote,
/// and double the run of backslashes that precedes a quote or the closing quote. Without this an
/// `--args` value containing a space or quote would reach the target split or mangled (P9).
pub(crate) fn quote_arg(arg: &str) -> String {
    let needs_quotes = arg.is_empty()
        || arg
            .chars()
            .any(|c| c == ' ' || c == '\t' || c == '\n' || c == '\x0b' || c == '"');
    if !needs_quotes {
        return arg.to_string();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for c in arg.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                // Backslashes before a quote must be doubled to stay literal, then escape the quote.
                for _ in 0..(backslashes * 2 + 1) {
                    out.push('\\');
                }
                out.push('"');
                backslashes = 0;
            }
            _ => {
                for _ in 0..backslashes {
                    out.push('\\');
                }
                backslashes = 0;
                out.push(c);
            }
        }
    }
    // Trailing backslashes precede the closing quote, so double them too.
    for _ in 0..(backslashes * 2) {
        out.push('\\');
    }
    out.push('"');
    out
}

/// Quote a target path for the command line. Reuses `quote_arg` - one escaping rule for the whole
/// line, not two - but ALWAYS ends up wrapped: `CreateProcessW` resolves an unquoted path containing
/// spaces ambiguously, so the quotes are not optional here even when the escaping is a no-op.
pub(crate) fn quote_path(path: &str) -> String {
    let quoted = quote_arg(path);
    if quoted.starts_with('"') {
        return quoted; // already wrapped and escaped
    }

    // quote_arg leaves a token with no space or quote bare, so the wrapping is ours to add - and a
    // trailing backslash would then escape the closing quote (`"C:\dir\"` reads as a path plus an
    // unterminated quote). Double that run, the same rule quote_arg applies inside a wrapped argument.
    let trailing = quoted.chars().rev().take_while(|&c| c == '\\').count();
    let mut out = String::with_capacity(quoted.len() + trailing + 2);
    out.push('"');
    out.push_str(&quoted);
    for _ in 0..trailing {
        out.push('\\');
    }

    out.push('"');
    out
}

/// The `"path" arg1 arg2` command line as text, each argument quoted with `quote_arg` so a target
/// argument with spaces or quotes survives the round trip through CreateProcess.
fn command_line_string(path: &str, args: &[String]) -> String {
    // The path goes through the same quoting as the arguments. It was wrapped in bare quotes, so a path
    // containing one would have ended the quoted section early and split the command line somewhere the
    // caller never intended. Windows does not allow a quote in a file name, so this is defence rather
    // than a fix - but one rule for every part of the line beats two, and quote_arg leaves an ordinary
    // path exactly as the bare wrapping did.
    let mut s = String::with_capacity(path.len() + 2);
    s.push_str(&quote_path(path));
    for a in args {
        s.push(' ');
        s.push_str(&quote_arg(a));
    }
    s
}

/// Build a mutable command line: `"path" arg1 arg2`, wide-encoded for CreateProcessW.
fn build_command_line(path: &str, args: &[String]) -> Vec<u16> {
    to_wide(&command_line_string(path, args))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::process_is_alive;
    use crate::identity::tests::gone_soon;
    use crate::tree;

    /// A zero character anywhere in what `CreateProcessW` reads is refused before anything starts, for
    /// a program as for a script (R4-N16): the program used to get the line up to it and nothing after.
    /// Nothing is launched here - the refusal comes first, and the control proves the same target
    /// without the character gets past it.
    #[test]
    fn a_zero_character_in_a_launch_is_refused_before_anything_starts() {
        let program = r"C:\no-such-dir\app.exe";
        let clean = ["one".to_string(), "two".to_string()];
        let cut = ["one".to_string(), "tw\0o".to_string()];
        let target = |path, args, cwd| super::Target { path, args, cwd, env: &[], stdio: super::TargetStdio::Shared, script: Default::default() };

        for (label, t) in [
            ("argument", target(program, &cut[..], None)),
            ("path", target("C:\\app\0.exe", &clean[..], None)),
            ("working folder", target(program, &clean[..], Some("C:\\work\0dir"))),
            ("script argument", target(r"C:\no-such-dir\run.bat", &cut[..], None)),
        ] {
            let e = super::launch_line(&t).expect_err(label);
            assert!(e.contains("zero character"), "{label}: {e}");
        }
        assert!(super::launch_line(&target(program, &clean[..], Some(r"C:\work"))).is_ok());
    }

    /// The shell every Windows has, asked one question about its environment and answering with
    /// its exit code - no pipes, no output, the one oracle a plain launch offers.
    fn cmd_exit_if_defined(name: &str, env: &[super::EnvChange]) -> i32 {
        let system_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
        let path = format!(r"{system_root}\System32\cmd.exe");
        let args = vec!["/c".to_string(), format!("if defined {name} (exit 3) else (exit 0)")];
        let target = super::Target { path: &path, args: &args, cwd: None, env, stdio: super::TargetStdio::Shared, script: Default::default() };
        let child = super::launch_plain(&target)
            .expect("cmd.exe launches");
        child.wait_exit(10_000).expect("cmd.exe exits within ten seconds")
    }


    /// R4-N15: a plain child and what it started end together, and without any code of ours running.
    /// Closing the job's handle is what the kernel does for an owner that was killed, so the job is
    /// dropped on its own here, the process untouched. Ending only the process we started used to leave
    /// its children running, and a killed owner ended nothing at all.
    #[test]
    fn a_plain_child_and_what_it_started_end_when_its_job_closes() {
        let system_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
        let path = format!(r"{system_root}\System32\cmd.exe");
        let ping = format!(r"{system_root}\System32\PING.EXE");
        let args = ["/c".to_string(), ping, "-n".into(), "30".into(), "127.0.0.1".into()];
        let target = super::Target { path: &path, args: &args, cwd: None, env: &[], stdio: super::TargetStdio::Discarded, script: Default::default() };
        let mut child = super::launch_plain(&target).expect("cmd.exe launches");
        assert!(child.job_note().is_none(), "the child runs without a job: {:?}", child.job_note());

        // The grandchild, once cmd.exe has started it.
        let Some(grandchild) = tree::tests::started_by(child.pid, "PING.EXE") else {
            panic!("cmd.exe did not start ping within five seconds");
        };

        drop(child.job.take());
        let (root_gone, grandchild_gone) = (gone_soon(child.pid), gone_soon(grandchild));
        child.terminate();
        assert!(root_gone, "closing the job left the process we started running");
        assert!(grandchild_gone, "closing the job left the process it started running");
    }

    /// `cmd.exe` that starts `PING.EXE` with `start` and ends at once: a launcher that handed its work
    /// over, the shape of an installed Chromium browser.
    fn handing_over_to_ping(count: &str) -> PlainChild {
        let system_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
        let path = format!(r"{system_root}\System32\cmd.exe");
        let ping = format!(r"{system_root}\System32\PING.EXE");
        let args = ["/c".to_string(), "start".into(), "\"\"".into(), "/b".into(), ping, "-n".into(), count.into(), "127.0.0.1".into()];
        let target = super::Target { path: &path, args: &args, cwd: None, env: &[], stdio: super::TargetStdio::Discarded, script: Default::default() };
        let child = super::launch_plain(&target).expect("cmd.exe launches");
        assert!(child.wait_exit(5_000).is_some(), "cmd.exe hands over and ends");
        child
    }

    /// The process a launcher handed its work to, found by its parent.
    fn handed_to(child: &PlainChild) -> u32 {
        tree::tests::started_by(child.pid, "PING.EXE").expect("cmd.exe started ping within five seconds")
    }

    /// The wait covers the process a launcher handed over to, not only the launcher. Without the end, so
    /// the wait is all there is: `PING.EXE -n 2` ends on its own after about a second, and the wait
    /// returns once it has, not at once because the launcher had ended. Waiting for the launcher alone
    /// waited for nothing, and a browser's profile was removed while the browser still held its files.
    #[test]
    fn the_wait_covers_the_process_a_launcher_handed_over_to() {
        let child = handing_over_to_ping("2");
        let handed_to = handed_to(&child);
        let (members, unconfirmed) = child.job.as_ref().expect("the child runs in a job").members();
        assert_eq!(unconfirmed, 0, "every process of the job could be opened");
        assert!(process_is_alive(handed_to), "ping ended before the wait began, so the wait proves nothing");

        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        assert!(child.ended_with(&members, deadline), "ping ends on its own well inside ten seconds");
        assert!(!process_is_alive(handed_to), "the wait returned while the process it handed over to still ran");
    }

    /// Ending a launcher that handed over ends the process it handed over to and waits for it.
    #[test]
    fn ending_a_launcher_that_handed_over_waits_for_the_process_it_handed_over_to() {
        let child = handing_over_to_ping("30");
        let handed_to = handed_to(&child);
        assert!(child.terminate_and_wait(5_000), "the wait ran out with a process of the job still running");
        assert!(!process_is_alive(handed_to), "the end left the process it handed over to running");
    }

    #[test]
    fn a_launched_child_sees_the_variable_the_block_added_and_the_environment_it_inherited() {
        let extra = vec![super::EnvChange::Set("CHRONO_MECH_PROBE".to_string(), "1".to_string())];
        // The block carries the new name...
        assert_eq!(cmd_exit_if_defined("CHRONO_MECH_PROBE", &extra), 3);
        // ...and everything the parent had - a block that dropped SystemRoot would start a child
        // that cannot find its own system folder.
        assert_eq!(cmd_exit_if_defined("SystemRoot", &extra), 3);
        // Reversal: without the block the name is not there, so the variable is the block's doing.
        assert_eq!(cmd_exit_if_defined("CHRONO_MECH_PROBE", &[]), 0);
    }

    /// A variable this process holds is not in the environment of a child launched without it, named in
    /// another case than it was set in, and the rest of the environment still is. The same launch without
    /// the removal hands it on, so its absence is the removal's doing.
    #[test]
    fn a_launched_child_does_not_get_a_variable_the_launch_removed() {
        use windows::core::PCWSTR;
        use windows::Win32::System::Environment::SetEnvironmentVariableW;
        let name: Vec<u16> = "CHRONO_MECH_REMOVED_PROBE".encode_utf16().chain([0]).collect();
        let value: Vec<u16> = "EET-2".encode_utf16().chain([0]).collect();
        // SAFETY: both strings are zero-terminated and outlive the call. The name is this test's own.
        unsafe { SetEnvironmentVariableW(PCWSTR(name.as_ptr()), PCWSTR(value.as_ptr())) }.expect("the variable is set");
        assert_eq!(cmd_exit_if_defined("CHRONO_MECH_REMOVED_PROBE", &[]), 3, "a child inherits what this process holds");
        let removed = [super::EnvChange::Remove("chrono_mech_removed_probe".to_string())];
        assert_eq!(cmd_exit_if_defined("CHRONO_MECH_REMOVED_PROBE", &removed), 0);
        assert_eq!(cmd_exit_if_defined("SystemRoot", &removed), 3);
    }

    #[test]
    fn quote_arg_leaves_simple_tokens_bare() {
        assert_eq!(quote_arg("simple"), "simple");
        assert_eq!(quote_arg("C:\\path\\file"), "C:\\path\\file"); // backslashes without a quote stay
        assert_eq!(quote_arg("a-b_c.txt"), "a-b_c.txt");
    }

    #[test]
    fn quote_arg_wraps_and_escapes() {
        assert_eq!(quote_arg("a b"), "\"a b\"");
        assert_eq!(quote_arg(""), "\"\"");
        assert_eq!(quote_arg("a\"b"), "\"a\\\"b\""); // an embedded quote is escaped
        // A trailing backslash is doubled before the closing quote so it stays literal.
        assert_eq!(quote_arg("with space\\"), "\"with space\\\\\"");
    }

    #[test]
    fn command_line_quotes_each_arg() {
        let cl = command_line_string("C:\\dir\\app.exe", &["a b".to_string(), "c".to_string()]);
        assert_eq!(cl, "\"C:\\dir\\app.exe\" \"a b\" c");
    }

    /// S-36. The path was wrapped in bare quotes, so one inside it ended the quoted section early and
    /// split the command line somewhere the caller never meant. Windows forbids a quote in a file name,
    /// so this is defence - but the path now goes through the same escaping as every argument, and an
    /// ordinary path still comes out exactly as the bare wrapping produced it.
    #[test]
    fn a_quote_in_the_target_path_cannot_break_the_command_line() {
        assert_eq!(quote_path("C:\\dir\\app.exe"), "\"C:\\dir\\app.exe\"");
        assert_eq!(quote_path("C:\\my apps\\app.exe"), "\"C:\\my apps\\app.exe\"");
        // The quote is escaped rather than closing the wrapper.
        assert_eq!(quote_path("C:\\od\"d\\app.exe"), "\"C:\\od\\\"d\\app.exe\"");
        // A trailing backslash is doubled so it cannot escape the closing quote.
        assert_eq!(quote_path("C:\\dir\\"), "\"C:\\dir\\\\\"");
    }

    mod properties {
        use super::super::command_line_string;
        use crate::search::{argument, arguments_of};
        use proptest::prelude::*;

        proptest! {
            /// Whatever the tester types for the target reaches it as typed: Windows takes the command
            /// line apart into the program and exactly those arguments.
            #[test]
            fn a_program_is_given_its_arguments_as_they_were_typed(
                name in "[A-Za-z0-9 &%()\\[\\].-]{0,12}[a-z]",
                args in proptest::collection::vec(argument(), 0..5),
            ) {
                let path = format!(r"C:\zq\{name}");
                let line = command_line_string(&path, &args);
                let given: Vec<String> = std::iter::once(path).chain(args).collect();
                prop_assert_eq!(arguments_of(&line), given, "{}", line);
            }
        }
    }
}
