//! Putting a program on a session's clock that was running before the session (ADR-40).
//!
//! What a session can do for such a program is less than for one it starts. It has read the real clock already
//! and may keep what it read, and a wait or a timer it began before runs out at its real time. So a session
//! with one never says it covers everything (`Coverage::joined_running`). It also never ends one: whatever
//! goes wrong here, the program is left as it was, on the real clock.

use std::os::windows::io::{AsRawHandle, FromRawHandle, IntoRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use chrono_core::{Coverage, SessionSpec};
use chrono_ctl::inject::INJECT_TIMEOUT_MS;
use chrono_ctl::names::Reach;
use chrono_ctl::{abandon_load_gate, close_load_gate, cov_at, find_pid_slot, open_load_gate, read_installed, JoinsAs};
use windows::Win32::Foundation::{ERROR_INVALID_PARAMETER, HANDLE, HWND, WAIT_TIMEOUT};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetProcessInformation, IsProcessCritical, OpenProcess, ProcessProtectionLevelInfo, WaitForSingleObject,
    PROCESS_ACCESS_RIGHTS, PROCESS_CREATE_THREAD, PROCESS_PROTECTION_LEVEL_INFORMATION, PROCESS_QUERY_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_VM_OPERATION, PROCESS_VM_READ, PROCESS_VM_WRITE,
    PROTECTION_LEVEL_NONE,
};
use windows::Win32::UI::WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId};

use crate::access::{DebugRight, RunsAs};
use crate::coverage::gather_coverage;
use crate::engine::EngineAsk;
use crate::failure::PrepareError;
use crate::folders::system_folder;
use crate::handoff::fold_case;
use crate::identity::{image_path_of, name_unhooked, process_created, process_parent, UncoveredChild};
use crate::inject::{load_hook, NotLoaded};
use crate::launch::to_wide;
use crate::machine::{bitness_mismatch, process_machine};
use crate::prepare::{Prepared, GUARD_MS};
use crate::process_facts::{process_has_module, process_image_path, ModuleProbe};
use crate::session::{Root, Session};
use crate::shared_clock::SharedClock;
use crate::tree::descendants_of;

/// The file name of the hook, by which a process that still holds one from an earlier session is told.
const HOOK_LIBRARY: &str = "chrono_hook.dll";

/// How often the registry is looked at for a process whose hook has begun to install.
const SIGN_IN_POLL: Duration = Duration::from_millis(5);

/// A program that is running, as whoever picked it saw it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Running {
    pub pid: u32,
    /// When it was created, as [`process_created_at`] says. Windows gives the number of a process that has
    /// ended to another one, and this tells them apart. `None` takes whatever runs under the number.
    pub created: Option<u64>,
}

/// Why a running program cannot be put on the session's clock. Nothing was done to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachRefusal {
    /// It has ended.
    Gone,
    /// It has ended, and its number belongs to another program now.
    Replaced,
    /// This account may not reach it: it runs as administrator or under another account, and the core does
    /// not run as administrator.
    NotAllowed,
    /// Windows protects it from every other program, as it does with antivirus programs and its own core.
    Protected,
    /// It is Chrono Mock.
    Ours,
    /// It is a part of Windows that everything else depends on.
    PartOfWindows,
    /// Windows keeps it in a container of its own, where it cannot see the session.
    Packaged,
    /// An earlier session was in it, and what that one left cannot be used again.
    InAnEarlierSession,
}

/// When the process `pid` was created, which with the pid names it for good. `None` when it has ended or may
/// not be asked.
pub fn process_created_at(pid: u32) -> Option<u64> {
    // SAFETY: the handle is this function's own and lives through the question.
    unsafe {
        let process = open(pid, PROCESS_QUERY_LIMITED_INFORMATION).ok()?;
        process_created(raw(&process))
    }
}

/// A running program this core may put on a clock: every question about it answered, its handle open with the
/// rights that takes.
pub(crate) struct Joining {
    process: OwnedHandle,
    pid: u32,
    pub(crate) created: u64,
    image: Option<String>,
    runs_as: RunsAs,
}

fn raw(handle: &OwnedHandle) -> HANDLE {
    HANDLE(handle.as_raw_handle())
}

/// # Safety
/// Always sound: the handle is owned by what comes back.
unsafe fn open(pid: u32, rights: PROCESS_ACCESS_RIGHTS) -> windows::core::Result<OwnedHandle> { unsafe {
    OpenProcess(rights, false, pid).map(|handle| OwnedHandle::from_raw_handle(handle.0))
}}

impl Joining {
    /// Look at a running program and open it, or say why it cannot be put on a clock.
    pub(crate) fn look(who: Running) -> Result<Joining, PrepareError> {
        let refused = |why| Err(PrepareError::Attach(why));
        let Running { pid, created: picked } = who;
        // SAFETY: every handle is owned by a value that outlives the calls it is given to.
        unsafe {
            // Held to the end of this function, so the number cannot pass to another program between the
            // questions and the open that follows them.
            let seen = match open(pid, PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE) {
                Ok(seen) => seen,
                // The answer for a number nothing runs under.
                Err(e) if e.code() == ERROR_INVALID_PARAMETER.to_hresult() => return refused(AttachRefusal::Gone),
                Err(_) => return refused(AttachRefusal::NotAllowed),
            };
            let created = match process_created(raw(&seen)) {
                Some(created) if picked.is_none_or(|picked| picked == created) => created,
                Some(_) => return refused(AttachRefusal::Replaced),
                None => return refused(AttachRefusal::NotAllowed),
            };
            if WaitForSingleObject(raw(&seen), 0) != WAIT_TIMEOUT {
                return refused(AttachRefusal::Gone);
            }
            if let Some(why) = left_alone(raw(&seen), pid) {
                return refused(why);
            }
            let image = image_path_of(raw(&seen));
            let Some(process) = open_to_load(pid) else {
                return refused(AttachRefusal::NotAllowed);
            };
            let runs_as = RunsAs::of(raw(&process)).map_err(PrepareError::Inject)?;
            if runs_as.packaged {
                return refused(AttachRefusal::Packaged);
            }
            if let Some((theirs, own)) = bitness_mismatch(raw(&process)) {
                return Err(PrepareError::BitnessMismatch(theirs, own));
            }
            if process_has_module(pid, HOOK_LIBRARY) == ModuleProbe::Loaded {
                return refused(AttachRefusal::InAnEarlierSession);
            }
            Ok(Joining { process, pid, created, image, runs_as })
        }
    }
}

/// What a running program says of itself to somebody who only looks.
pub(crate) struct Glance {
    pub(crate) created: Option<u64>,
    pub(crate) file: Option<PathBuf>,
    pub(crate) machine: Option<u16>,
    /// What already shows of why it cannot be joined.
    pub(crate) refusal: Option<AttachRefusal>,
}

/// Look at the program under `pid` without asking for the rights a join takes: a list of everything that runs
/// is made of these, and a program that opens every other one to write into it is what an antivirus looks for.
///
/// `None` when nothing runs under the number any more.
pub(crate) fn glance(pid: u32) -> Option<Glance> {
    // SAFETY: the handles are this function's own and live through the questions.
    unsafe {
        let seen = match open(pid, PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE) {
            Ok(seen) => seen,
            Err(e) if e.code() == ERROR_INVALID_PARAMETER.to_hresult() => return None,
            Err(_) => return Some(Glance { created: None, file: None, machine: None, refusal: Some(AttachRefusal::NotAllowed) }),
        };
        if WaitForSingleObject(raw(&seen), 0) != WAIT_TIMEOUT {
            return None;
        }
        let refusal = left_alone(raw(&seen), pid).or_else(|| {
            // Windows refuses this question to the same accounts it refuses the rights of a join to.
            let Ok(process) = open(pid, PROCESS_QUERY_INFORMATION) else { return Some(AttachRefusal::NotAllowed) };
            match RunsAs::of(raw(&process)) {
                Ok(runs_as) => runs_as.packaged.then_some(AttachRefusal::Packaged),
                Err(_) => Some(AttachRefusal::NotAllowed),
            }
        });
        Some(Glance {
            created: process_created(raw(&seen)),
            file: image_path_of(raw(&seen)).map(PathBuf::from),
            machine: process_machine(raw(&seen)),
            refusal,
        })
    }
}

/// Why nothing is to touch the process, whoever asks: it is ours, protected, or a part of Windows.
///
/// # Safety
/// `process` must be an open process handle with at least limited query access, to the process `pid`.
unsafe fn left_alone(process: HANDLE, pid: u32) -> Option<AttachRefusal> { unsafe {
    if is_ours(pid) {
        Some(AttachRefusal::Ours)
    } else if is_protected(process) {
        Some(AttachRefusal::Protected)
    } else if is_part_of_windows(process, pid) {
        Some(AttachRefusal::PartOfWindows)
    } else {
        None
    }
}}

/// The program opened with what loading a library into it takes. An administrator's right to open processes
/// of other accounts is switched on only when the ordinary way is refused, and off again right after.
///
/// # Safety
/// As [`open`].
unsafe fn open_to_load(pid: u32) -> Option<OwnedHandle> { unsafe {
    let rights = PROCESS_CREATE_THREAD
        | PROCESS_VM_OPERATION
        | PROCESS_VM_WRITE
        | PROCESS_VM_READ
        | PROCESS_QUERY_INFORMATION
        | PROCESS_SYNCHRONIZE;
    open(pid, rights).ok().or_else(|| {
        let _right = DebugRight::switched_on()?;
        open(pid, rights).ok()
    })
}}

/// This core, or the program that started it: the window, or the command a person typed.
fn is_ours(pid: u32) -> bool {
    let me = std::process::id();
    pid == me || process_parent(me) == Some(pid)
}

/// Whether Windows keeps other programs out of the process, whoever they run as.
///
/// # Safety
/// `process` must be an open process handle with at least limited query access.
unsafe fn is_protected(process: HANDLE) -> bool { unsafe {
    let mut level = PROCESS_PROTECTION_LEVEL_INFORMATION::default();
    let size = size_of::<PROCESS_PROTECTION_LEVEL_INFORMATION>() as u32;
    GetProcessInformation(process, ProcessProtectionLevelInfo, (&raw mut level).cast(), size).is_ok()
        && level.ProtectionLevel != PROTECTION_LEVEL_NONE
}}

/// A process whose failure stops the computer, or the shell, which starts nearly every program a person
/// opens and would bring each of them into the session.
///
/// # Safety
/// `process` must be an open process handle with at least limited query access, to the process `pid`.
unsafe fn is_part_of_windows(process: HANDLE, pid: u32) -> bool { unsafe {
    let mut critical = windows::core::BOOL::default();
    let critical = IsProcessCritical(process, &mut critical).is_ok() && critical.as_bool();
    let shell: HWND = GetShellWindow();
    let mut owner = 0u32;
    if !shell.is_invalid() {
        GetWindowThreadProcessId(shell, Some(&mut owner));
    }
    critical || owner == pid
}}

/// Load the hook into a process that joins a clock, and wait until it is on it. Its slot in the registry
/// comes back, or `None` when every slot is taken: the process is on the clock then, and cannot say what it
/// covers.
pub(crate) fn join(
    clock: &SharedClock,
    program: &Joining,
    joins_as: JoinsAs,
    dll_wide: &[u16],
) -> Result<Option<usize>, PrepareError> {
    let failed = |why: String| PrepareError::Inject(format!("{why} - the program was left running, on the real clock"));
    clock.let_in(&program.runs_as.account).map_err(failed)?;
    let ctl = clock.ctl();
    // SAFETY: the block is the clock's, mapped for as long as it lives, and the process handle is open with
    // the rights a remote load takes.
    unsafe {
        // Without a gate the hook would take the program for one held before its first instruction, so there
        // is no going on without one.
        let Some(gate) = open_load_gate(ctl, program.pid, program.created, joins_as) else {
            return Err(failed("too many programs are joining the session at once".into()));
        };
        let loaded = load_hook(raw(&program.process), dll_wide, INJECT_TIMEOUT_MS, (ctl, program.pid));
        // The gate is taken back whatever became of the load. One nobody passed is closed by that for good,
        // and a load that ends later finds itself refused.
        let passed = !abandon_load_gate(ctl, gate);
        let signed_in = || find_pid_slot(ctl, program.pid, Some(program.created));
        match loaded {
            // Windows runs a library's start-up code once. One that was there already did not run it now.
            Ok(()) if !passed => return Err(PrepareError::Attach(AttachRefusal::InAnEarlierSession)),
            Ok(()) | Err(NotLoaded::EndStuck) => {}
            Err(NotLoaded::Ended(_)) => return Err(PrepareError::Attach(AttachRefusal::Gone)),
            // The hook passed the gate as the time ran out, so it is installing, and that takes milliseconds.
            Err(NotLoaded::TimedOut) if passed && wait_until(|| signed_in().is_some()) => {}
            Err(NotLoaded::TimedOut) => {
                return Err(failed(format!(
                    "the hook did not load within {INJECT_TIMEOUT_MS} ms - a library of the program is holding the \
                     lock Windows loads libraries under"
                )));
            }
            Err(NotLoaded::Failed(why)) => {
                if passed {
                    close_load_gate(ctl, gate);
                }
                return Err(failed(why));
            }
        }
        close_load_gate(ctl, gate);
        Ok(signed_in())
    }
}

/// Look until `done` or until the time a load is given has passed, and say which came first.
fn wait_until(done: impl Fn() -> bool) -> bool {
    let limit = Instant::now() + Duration::from_millis(u64::from(INJECT_TIMEOUT_MS));
    loop {
        if done() {
            return true;
        }
        if Instant::now() >= limit {
            return false;
        }
        std::thread::sleep(SIGN_IN_POLL);
    }
}

/// Start a session on a program that is running already.
///
/// The program joins while the clock runs at the speed of the real one, and the session's speed is set right
/// after: its elapsed-time clocks then go on from the values it has been reading, and none of them jumps.
pub fn attach(spec: &SessionSpec, who: Running, engine: EngineAsk, hook_dll: &Path) -> Result<Prepared, PrepareError> {
    let program = Joining::look(who)?;
    let clock = SharedClock::start(spec, spec.mode.rate().min(1), reach_of(&program.runs_as), engine)?;
    attach_program(clock, spec, program, hook_dll)
}

/// The same on a clock that services are on already, which runs at the speed of the real one until here.
pub fn attach_on(clock: SharedClock, spec: &SessionSpec, who: Running, hook_dll: &Path) -> Result<Prepared, PrepareError> {
    attach_program(clock, spec, Joining::look(who)?, hook_dll)
}

fn attach_program(clock: SharedClock, spec: &SessionSpec, program: Joining, hook_dll: &Path) -> Result<Prepared, PrepareError> {
    // Before it joins: what the program started so far is not in the session, and what it starts later is.
    let running_before = started_so_far(program.pid);
    let joined = real_now();
    let slot = join(&clock, &program, JoinsAs { running: true, service: false }, &to_wide(&hook_dll.to_string_lossy()))?;
    clock.reach_speed_of(spec)?;
    let Joining { process, pid, image, .. } = program;
    // The look at the channels comes after the same window a program the session starts gets, so its counts
    // mean the same.
    // SAFETY: the process handle is open for a wait, and the slot is one the registry gave.
    let coverage = unsafe {
        WaitForSingleObject(raw(&process), GUARD_MS);
        slot.map_or_else(Coverage::default, |slot| {
            let cov = cov_at(clock.ctl(), slot);
            gather_coverage(cov, read_installed(cov), clock.scaled())
        })
    };
    let reclaimed = clock.reclaimed();
    let process = HANDLE(process.into_raw_handle());
    let root = Root { pid, slot, process, image, joined: Some(joined), of_services: false };
    Ok(Prepared {
        coverage,
        session: Session::begin(clock, root),
        vanished_lived_ms: None,
        reclaimed,
        start_job_note: None,
        running_before,
    })
}

/// The real time now, as a process's creation time counts it.
fn real_now() -> u64 {
    crate::clocks::real_system_filetime() as u64
}

/// The names a session has to stand under for this process to find it.
fn reach_of(runs_as: &RunsAs) -> Reach {
    // SAFETY: the pseudo-handle of this process.
    let own = unsafe { RunsAs::of(GetCurrentProcess()) };
    match own {
        Ok(own) if own.windows_session == runs_as.windows_session => Reach::User,
        _ => Reach::Machine,
    }
}

/// The processes the program has started and that still run. None of them is on the session's clock.
fn started_so_far(pid: u32) -> Vec<UncoveredChild> {
    let system = system_folder().unwrap_or_default();
    descendants_of(pid)
        .unwrap_or_default()
        .into_iter()
        .filter(|&(pid, _)| !process_image_path(pid).is_some_and(|image| is_console_host(&image, &system)))
        .map(|(pid, parent)| name_unhooked(pid, parent))
        .collect()
}

/// The process that draws the console window of a program. Windows starts it by itself and lists it as the
/// program's child, and no time of the program's comes from it.
fn is_console_host(image: &Path, system: &str) -> bool {
    fold_case(&image.to_string_lossy()) == fold_case(&format!(r"{system}\conhost.exe"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launch::launch_plain;
    use crate::tree::programs_named;
    use crate::{Target, TargetStdio};

    fn refusal(pid: u32, created: Option<u64>) -> Option<AttachRefusal> {
        match Joining::look(Running { pid, created }) {
            Ok(_) => None,
            Err(PrepareError::Attach(why)) => Some(why),
            Err(other) => panic!("not a refusal to join: {other:?}"),
        }
    }

    /// The process picked is the one that is joined: its creation time tells it from another that was handed
    /// its number, and one that has ended is said to have ended.
    #[test]
    fn a_program_is_taken_only_while_it_is_the_one_that_was_picked() {
        let path = format!(r"{}\PING.EXE", system_folder().expect("Windows has a system folder"));
        let args = ["-n".to_string(), "30".into(), "127.0.0.1".into()];
        let target = Target { path: &path, args: &args, cwd: None, env: &[], stdio: TargetStdio::Discarded, script: Default::default() };
        let child = launch_plain(&target).expect("ping starts");
        let pid = child.pid;
        let created = process_created_at(pid).expect("the creation time of an own child");
        let answers = [refusal(pid, Some(created)), refusal(pid, None), refusal(pid, Some(created + 1))];
        assert!(child.terminate_and_wait(5_000), "ping ends");
        assert_eq!(answers, [None, None, Some(AttachRefusal::Replaced)]);
        // The handle of the child is still open here, so its number cannot have passed on.
        assert_eq!(refusal(pid, Some(created)), Some(AttachRefusal::Gone));
    }

    #[test]
    fn this_process_and_the_one_that_started_it_are_not_joined() {
        assert_eq!(refusal(std::process::id(), None), Some(AttachRefusal::Ours));
        let parent = process_parent(std::process::id()).expect("a test has a parent");
        if process_created_at(parent).is_some() {
            assert_eq!(refusal(parent, None), Some(AttachRefusal::Ours));
        }
    }

    /// Asked by an administrator and by an ordinary user alike: what the computer stops without is refused.
    /// Only questions are asked here, so a wrong answer reddens the test and nothing else.
    #[test]
    fn what_windows_depends_on_is_not_joined() {
        let mut asked = 0;
        for name in ["csrss.exe", "wininit.exe", "services.exe", "smss.exe"] {
            for pid in programs_named(name).expect("the list of processes") {
                assert!(refusal(pid, None).is_some(), "{name} would be joined");
                asked += 1;
            }
        }
        assert!(asked >= 3, "only {asked} of the processes every Windows has were found");
    }

    #[test]
    fn only_the_console_host_of_windows_is_left_out_of_what_a_program_started() {
        let system = r"C:\Windows\System32";
        assert!(is_console_host(Path::new(r"C:\WINDOWS\system32\conhost.exe"), system));
        assert!(!is_console_host(Path::new(r"C:\tools\conhost.exe"), system));
        assert!(!is_console_host(Path::new(r"C:\Windows\System32\cmd.exe"), system));
        assert!(!is_console_host(Path::new("conhost.exe"), ""), "a system folder nobody named matches nothing real");
    }
}
