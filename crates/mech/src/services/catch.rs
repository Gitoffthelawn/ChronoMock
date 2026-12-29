//! A service started by Windows, with the hook in it before its program runs (ADR-40).
//!
//! Windows starts the process of a service itself, so there is no way to ask for it suspended. What there is
//! is time: the process loads its libraries for some milliseconds before its own first instruction. So the
//! service is asked for on another thread, its process is looked for meanwhile, and the moment it is there it
//! is stopped, told to wait before its program's entry point (`park`), and let go to that point. From there
//! on it is a program the session starts like any other.
//!
//! The process is looked for among those that were made since (`newcomers`). The service manager is no help
//! with that: it names the process of a service only once that one has reported to it, which its program does.
//! Measured on Windows Server 2025 on 2026-12-29, 40 starts each way: the program's own code began 6 ms after
//! the start was asked for or later. The process was stopped within 2.2 ms the one way, and after 8 ms at the
//! earliest the other.
//!
//! On a busy computer the look can come too late. The service then joins as a program that was running does
//! (`attach`), and the session says how long it lived on the real clock. Whether it was too late is read from
//! the main thread itself (`thread_start`): the call that holds it reaches a program that runs already too, as
//! soon as that one waits, and would be taken for a program held before its first instruction.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::PathBuf;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use chrono_ctl::inject::INJECT_TIMEOUT_MS;
use chrono_ctl::{abandon_load_gate, close_load_gate, find_pid_slot, open_load_gate, JoinsAs};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
use windows::Win32::System::Threading::{
    GetCurrentThread, GetProcessId, GetThreadPriority, SetThreadPriority, PROCESS_CREATE_THREAD, PROCESS_DUP_HANDLE,
    PROCESS_QUERY_INFORMATION, PROCESS_SUSPEND_RESUME, PROCESS_SYNCHRONIZE, PROCESS_VM_OPERATION, PROCESS_VM_READ,
    PROCESS_VM_WRITE, THREAD_ALL_ACCESS, THREAD_PRIORITY, THREAD_PRIORITY_TIME_CRITICAL,
};
use windows::core::{s, PCSTR};

use super::plan::State;
use super::scm::{Manager, NotDone, OpenService};
use crate::access::{open_process, DebugRight, RunsAs};
use crate::attach::{join, Joining, Running};
use crate::case::fold_case;
use crate::clocks::real_system_filetime;
use crate::failure::{win32_detail, PrepareError};
use crate::folders::windows_folder;
use crate::identity::{command_line_of, parent_of, process_created, process_created_at};
use crate::inject::{load_hook, NotLoaded};
use crate::machine::bitness_mismatch;
use crate::newcomers::Newcomers;
use crate::park::{Park, Parking};
use crate::process_facts::process_image_path;
use crate::shared_clock::SharedClock;
use crate::thread_start::{stage_of, Stage};
use crate::tree::{not_older_than, process_entries, ProcessEntry};

/// How long the process of a service is looked for without a pause. It is there within milliseconds of being
/// asked for, and each one counts.
const WITHOUT_A_PAUSE: Duration = Duration::from_millis(250);

/// How long it is looked for altogether, a little over the half a minute Windows itself gives a service.
const UNTIL_GIVEN_UP: Duration = Duration::from_secs(40);

/// How long only the new processes are looked at, before the service manager is asked which one it is. The
/// answer comes from another process, which is at work on this very service then, and nobody looks while it is
/// waited for.
const ONLY_THE_NEW: Duration = Duration::from_secs(1);

/// How often the service manager is asked from then on.
const ASK_EVERY: Duration = Duration::from_millis(1);

/// How often a service that has not parked yet is asked about, in milliseconds.
const PARK_LOOK_MS: u32 = 20;

/// A service on the session's clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OnClock {
    pub pid: u32,
    /// When its process was created, which tells it from another that is given its number later.
    pub created: u64,
    /// Its slot in the registry, or `None` when every one was taken.
    pub slot: Option<usize>,
    /// How long it ran on the real clock before it joined. `None` when it joined before its program ran.
    pub late_ms: Option<u64>,
}

/// Start the service with the clock in it, and wait until it reports that it runs.
pub(super) fn start_on_clock(clock: &SharedClock, service: &OpenService, name: &str, dll_wide: &[u16]) -> Result<OnClock, NotDone> {
    // Held while its process is opened: a service can run as an account whose processes only this right
    // opens. Nothing is started by this process meanwhile that would inherit it.
    let _right = DebugRight::switched_on();
    let mut lookout = Lookout::for_service(service);
    // Until the process is held, and no longer.
    let ahead = Ahead::of_the_others();
    let mut asked = Asked::to_start(name);
    let pid = asked.process(service, lookout.as_mut())?;
    let held = hold(pid, &asked);
    drop(ahead);
    let on_clock = match held {
        Ok(Some(held)) => held.put_on(clock, dll_wide),
        Ok(None) => join_late(clock, Running { pid, created: None }, dll_wide),
        Err(why) => Err(why),
    };
    // Asked for in either case, so that no thread is left behind: a service that failed here is let go, and
    // whoever called stops it.
    let started = asked.answer();
    let on_clock = on_clock?;
    match started {
        // Somebody else started it in the meantime, and that is the process that is on the clock now.
        Ok(()) | Err(NotDone::RunsAlready) => {}
        Err(why) => return Err(why),
    }
    let runs = service.wait_until(State::Running).map_err(|why| with_what_it_left(why, on_clock.pid, on_clock.created))?;
    match runs.pid {
        // Another service with the very same command line started at that moment, and it was that one's.
        Some(pid) if pid != on_clock.pid => join_late(clock, Running { pid, created: None }, dll_wide),
        _ => Ok(on_clock),
    }
}

/// The same reason, with the programs that the process `pid` of the service, created at `created`, had started
/// and that run on without it.
///
/// A service can be no more than the starter of the server it is named after. When it gives the start up, that
/// server may run on, hold its files and its port, and keep the service from starting ever again (measured
/// 2026-12-29 with a database server). No process of a service is ended here, so whoever can has to be told.
fn with_what_it_left(why: NotDone, pid: u32, created: u64) -> NotDone {
    let NotDone::Ended(_) = why else { return why };
    // Those of the first level say it all: the rest are theirs. One that is older was started by another
    // process, which had the same number once, and is not to be ended on this one's account. One whose age
    // Windows does not tell is named: left out, nobody would hear of it.
    let is_its = |child: &ProcessEntry| child.parent == pid && not_older_than(process_created_at(child.pid), Some(created));
    let left = process_entries().unwrap_or_default().into_iter().filter(is_its);
    let named: Vec<String> = left.map(|child| format!("{} {}", child.image, child.pid)).collect();
    if named.is_empty() { why } else { NotDone::EndedLeaving(named) }
}

/// Put a service that is running already on the clock: one that Windows started again by itself. `who` is its
/// process as it was seen. Another one that was given its number since is left alone.
pub(super) fn join_late(clock: &SharedClock, who: Running, dll_wide: &[u16]) -> Result<OnClock, NotDone> {
    let program = Joining::look(who).map_err(not_joined)?;
    let (pid, created) = (who.pid, program.created);
    let slot = join(clock, &program, JoinsAs { running: true, service: true }, dll_wide).map_err(not_joined)?;
    let late = (real_system_filetime() as u64).saturating_sub(created) / 10_000;
    Ok(OnClock { pid, created, slot, late_ms: Some(late) })
}

fn not_joined(why: PrepareError) -> NotDone {
    match why {
        PrepareError::Attach(why) => NotDone::Refused(why),
        PrepareError::BitnessMismatch(..) => NotDone::OtherBitness,
        PrepareError::Inject(why) | PrepareError::Control(why) | PrepareError::Launch(why) => NotDone::Failed(why),
        // The rest are answers about a program the core itself starts, and a service is not one.
        other => NotDone::Failed(format!("{other:?}")),
    }
}

/// The process of a service among those that are made from now on: one that the service manager starts, with
/// the command line of the service.
struct Lookout {
    newcomers: Newcomers,
    manager: u32,
    command: String,
    /// Started by the manager, with a command line that cannot be read yet: they are being made.
    unread: Vec<OwnedHandle>,
    /// The one that was found. Held open, so that its number stays its own.
    found: Option<OwnedHandle>,
}

impl Lookout {
    /// `None` when Windows does not say something it takes. The process is then the one the manager names.
    fn for_service(service: &OpenService) -> Option<Lookout> {
        let command = service.command_line().ok()?;
        Lookout::for_child_of(service_manager()?, command)
    }

    fn for_child_of(manager: u32, command: String) -> Option<Lookout> {
        Some(Lookout { newcomers: Newcomers::from_now_on()?, manager, command, unread: Vec::new(), found: None })
    }

    /// Its number, as soon as it is there.
    fn look(&mut self) -> Option<u32> {
        // SAFETY: every process here is open with the right to be asked for as long as it is asked.
        unsafe {
            while let Some(process) = self.newcomers.newcomer() {
                if parent_of(raw(&process)) == Some(self.manager) {
                    self.unread.push(process);
                }
            }
            for process in std::mem::take(&mut self.unread) {
                match command_line_of(raw(&process)).filter(|line| !line.is_empty()) {
                    None => self.unread.push(process),
                    Some(line) if line == self.command => self.found = Some(process),
                    Some(_) => {}
                }
            }
            self.found.as_ref().map(|process| GetProcessId(raw(process)))
        }
    }
}

/// The process of the service manager, known by where its file lies: anybody can give a program its name.
fn service_manager() -> Option<u32> {
    let file = windows_folder()?.join("System32").join("services.exe");
    let is_it = |found: PathBuf| fold_case(&found.to_string_lossy()) == fold_case(&file.to_string_lossy());
    let of_its_name = process_entries().ok()?.into_iter().filter(|entry| entry.image.eq_ignore_ascii_case("services.exe"));
    of_its_name.map(|entry| entry.pid).find(|&pid| process_image_path(pid).is_some_and(is_it))
}

/// Wait a moment before the next look, `waited` into the wait.
///
/// The processor is not offered to other threads at first. One that takes it may keep it for a whole slice, and
/// the process that is waited for is in its own code by then: 27 of 90 starts were late that way on Windows
/// Server 2025 on 2026-12-29. Only on a computer with one processor it has to be, for the service to start.
fn pause(waited: Duration) {
    if waited >= WITHOUT_A_PAUSE {
        std::thread::sleep(Duration::from_millis(1));
    } else if std::thread::available_parallelism().is_ok_and(|processors| processors.get() == 1) {
        std::thread::yield_now();
    } else {
        std::hint::spin_loop();
    }
}

/// This thread ahead of the ordinary ones of every program, for as long as this lives.
struct Ahead {
    before: THREAD_PRIORITY,
}

impl Ahead {
    fn of_the_others() -> Ahead {
        // SAFETY: the pseudo-handle of this thread. A refusal leaves the thread as it is, which only makes it
        // likelier that a service joins late, and that is said.
        unsafe {
            let before = THREAD_PRIORITY(GetThreadPriority(GetCurrentThread()));
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
            Ahead { before }
        }
    }
}

impl Drop for Ahead {
    fn drop(&mut self) {
        // SAFETY: as above. What was read cannot be the mark of a failure: this thread may ask about itself.
        unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), self.before);
        }
    }
}

/// A service Windows was asked to start, on a thread that waits for the answer.
struct Asked {
    began: Instant,
    thread: Option<JoinHandle<Result<(), NotDone>>>,
}

impl Asked {
    fn to_start(name: &str) -> Asked {
        let name = name.to_string();
        let ask = move || Manager::open()?.to_restart(&name)?.start();
        Asked { began: Instant::now(), thread: Some(std::thread::spawn(ask)) }
    }

    /// Whether Windows has answered: the service has reported to it, or could not be started.
    fn is_answered(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }

    fn answer(&mut self) -> Result<(), NotDone> {
        let Some(thread) = self.thread.take() else { return Ok(()) };
        thread.join().unwrap_or_else(|_| Err(NotDone::Failed("the thread that asked Windows to start the service stopped".into())))
    }

    /// The process of the service, as soon as it is there.
    fn process(&mut self, service: &OpenService, mut lookout: Option<&mut Lookout>) -> Result<u32, NotDone> {
        let mut ask_at = if lookout.is_some() { ONLY_THE_NEW } else { Duration::ZERO };
        loop {
            if let Some(pid) = lookout.as_mut().and_then(|lookout| lookout.look()) {
                return Ok(pid);
            }
            let waited = self.began.elapsed();
            if waited >= ask_at || self.is_answered() {
                if let Some(pid) = self.named(service)? {
                    return Ok(pid);
                }
                ask_at = self.began.elapsed() + ASK_EVERY;
            }
            if waited >= UNTIL_GIVEN_UP {
                return Err(NotDone::TookTooLong);
            }
            pause(waited);
        }
    }

    /// The process of the service as the manager names it, or `None` while it does not.
    fn named(&mut self, service: &OpenService) -> Result<Option<u32>, NotDone> {
        // Asked in this order: an answer that comes between the two leaves the process named.
        let answered = self.is_answered();
        if let Some(pid) = service.doing()?.pid {
            return Ok(Some(pid));
        }
        if !answered {
            return Ok(None);
        }
        match self.answer() {
            Ok(()) | Err(NotDone::RunsAlready) => {}
            Err(why) => return Err(why),
        }
        // It started and has ended since.
        service.wait_until(State::Running).and_then(|doing| doing.pid.ok_or(NotDone::Gone)).map(Some)
    }
}

/// A service's process waiting before its program's entry point.
struct Held {
    process: OwnedHandle,
    pid: u32,
    created: u64,
    parking: Parking,
}

fn raw(handle: &OwnedHandle) -> HANDLE {
    HANDLE(handle.as_raw_handle())
}

/// Stop the process where it is and have it wait before its program's entry point. `None` when it is past
/// that point already.
fn hold(pid: u32, asked: &Asked) -> Result<Option<Held>, NotDone> {
    let failed = |why: String| NotDone::Failed(why);
    let calls = Calls::resolve().ok_or_else(|| failed("the system does not export the calls a service is held with".into()))?;
    let rights = PROCESS_CREATE_THREAD
        | PROCESS_DUP_HANDLE
        | PROCESS_QUERY_INFORMATION
        | PROCESS_SUSPEND_RESUME
        | PROCESS_SYNCHRONIZE
        | PROCESS_VM_OPERATION
        | PROCESS_VM_READ
        | PROCESS_VM_WRITE;
    let began = Instant::now();
    let too_late = |asked: &Asked| asked.is_answered() || began.elapsed().as_millis() >= u128::from(INJECT_TIMEOUT_MS);
    // SAFETY: every handle is owned here and outlives the calls it is given to. A process that is stopped is
    // let go on every way out, by `Stopped`, and its thread is read while it is stopped or waits.
    unsafe {
        let process = open_process(pid, rights).map_err(|e| failed(win32_detail("OpenProcess", &e)))?;
        // The calls below are at the addresses they have in this process, which are somebody else's in one of
        // the other bitness.
        if bitness_mismatch(raw(&process)).is_some() {
            return Err(NotDone::OtherBitness);
        }
        let created = process_created(raw(&process)).ok_or_else(|| failed("the start of the service's process could not be read".into()))?;
        let (stopped, main) = loop {
            let stopped = Stopped::new(&calls, raw(&process)).map_err(failed)?;
            if let Some(main) = calls.first_thread(raw(&process)) {
                break (stopped, main);
            }
            // It has no thread yet, and one of ours must not become its first: that one starts the process.
            drop(stopped);
            if too_late(asked) {
                return Ok(None);
            }
            pause(began.elapsed());
        };
        if stage_of(raw(&process), raw(&main)) == Stage::Program {
            return Ok(None);
        }
        let parking = Parking::put_on(raw(&process), raw(&main)).map_err(failed)?;
        drop(stopped);
        loop {
            // Asked before the wait: a service that has reported to Windows is running its own code.
            let too_late = too_late(asked);
            match parking.wait(raw(&process), PARK_LOOK_MS) {
                Park::Parked => {
                    let in_time = stage_of(raw(&process), raw(&main)) == Stage::Loader;
                    return Ok(in_time.then_some(Held { process, pid, created, parking }));
                }
                Park::TargetEnded(code) => return Err(NotDone::Ended(code)),
                Park::TargetEndedUnread => return Err(NotDone::Ended(0)),
                Park::WaitFailed => return Err(failed("waiting for the service's start failed".into())),
                Park::TimedOut if too_late => return Ok(None),
                Park::TimedOut => {}
            }
        }
    }
}

impl Held {
    /// Load the hook into the waiting process and let it go on. When that fails the process goes on without
    /// it, for the caller to stop: a service is stopped by asking Windows and never ended.
    fn put_on(self, clock: &SharedClock, dll_wide: &[u16]) -> Result<OnClock, NotDone> {
        let Held { process, pid, created, parking } = self;
        let ctl = clock.ctl();
        // SAFETY: the block is the clock's, mapped for as long as it lives, and the process is open with the
        // rights a remote load takes, waiting before its entry point.
        unsafe {
            let account = RunsAs::of(raw(&process)).map_err(NotDone::Failed)?.account;
            clock.let_in(&account).map_err(NotDone::Failed)?;
            let as_a_service = JoinsAs { running: false, service: true };
            let gate = open_load_gate(ctl, pid, created, as_a_service)
                .ok_or_else(|| NotDone::Failed("too many programs are joining the session at once".into()))?;
            let loaded = load_hook(raw(&process), dll_wide, INJECT_TIMEOUT_MS, (ctl, pid));
            if abandon_load_gate(ctl, gate) {
                return Err(match loaded {
                    Err(NotLoaded::Ended(code)) => NotDone::Ended(code.unwrap_or_default()),
                    Err(NotLoaded::Failed(why)) => NotDone::Failed(why),
                    _ => NotDone::Failed(format!("the hook did not load within {INJECT_TIMEOUT_MS} ms")),
                });
            }
            close_load_gate(ctl, gate);
            match loaded {
                Ok(()) => {}
                Err(NotLoaded::Ended(code)) => return Err(NotDone::Ended(code.unwrap_or_default())),
                Err(NotLoaded::Failed(why)) => return Err(NotDone::Failed(why)),
                Err(NotLoaded::TimedOut | NotLoaded::EndStuck) => {
                    return Err(NotDone::Failed(format!("the hook did not finish loading within {INJECT_TIMEOUT_MS} ms")));
                }
            }
            parking.release().map_err(NotDone::Failed)?;
            Ok(OnClock { pid, created, slot: find_pid_slot(ctl, pid, Some(created)), late_ms: None })
        }
    }
}

type OnAProcess = unsafe extern "system" fn(HANDLE) -> i32;
type NextThread = unsafe extern "system" fn(HANDLE, HANDLE, u32, u32, u32, *mut HANDLE) -> i32;

/// The calls of ntdll that stop a whole process and name its threads. The documented way to a thread is a list
/// of every thread of the computer, which takes longer than the time there is.
struct Calls {
    suspend: OnAProcess,
    resume: OnAProcess,
    next_thread: NextThread,
}

impl Calls {
    fn resolve() -> Option<Calls> {
        // SAFETY: a module every process has loaded, asked by name for exports whose signatures are the ones
        // they are cast to.
        unsafe {
            let ntdll = GetModuleHandleA(s!("ntdll.dll")).ok()?;
            let entry = |name: PCSTR| GetProcAddress(ntdll, name);
            type Export = unsafe extern "system" fn() -> isize;
            Some(Calls {
                suspend: std::mem::transmute::<Export, OnAProcess>(entry(s!("NtSuspendProcess"))?),
                resume: std::mem::transmute::<Export, OnAProcess>(entry(s!("NtResumeProcess"))?),
                next_thread: std::mem::transmute::<Export, NextThread>(entry(s!("NtGetNextThread"))?),
            })
        }
    }

    /// The first thread of the process, which is its main one while no other has been started.
    ///
    /// # Safety
    /// `process` must be open for queries.
    unsafe fn first_thread(&self, process: HANDLE) -> Option<OwnedHandle> { unsafe {
        let mut thread = HANDLE::default();
        let status = (self.next_thread)(process, HANDLE::default(), THREAD_ALL_ACCESS.0, 0, 0, &mut thread);
        (status >= 0).then(|| OwnedHandle::from_raw_handle(thread.0))
    }}
}

/// A process whose threads are stopped, until this goes. Windows counts the stops, so a process that is not
/// begun yet by whoever made it is still theirs to begin.
struct Stopped<'a> {
    calls: &'a Calls,
    process: HANDLE,
}

impl<'a> Stopped<'a> {
    /// # Safety
    /// `process` must stay open, with the right to stop it, for as long as the value lives.
    unsafe fn new(calls: &'a Calls, process: HANDLE) -> Result<Stopped<'a>, String> { unsafe {
        let status = (calls.suspend)(process);
        if status < 0 {
            return Err(format!("NtSuspendProcess failed (status 0x{:08X})", status as u32));
        }
        Ok(Stopped { calls, process })
    }}
}

impl Drop for Stopped<'_> {
    fn drop(&mut self) {
        // SAFETY: the process is open for as long as this value lives, as `new` asks.
        unsafe {
            (self.calls.resume)(self.process);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `cmd` stands in for a service that starts its server and gives up: the server runs on without it. A
    /// reason that is not such an end, a program older than the service, and an end that leaves nothing change
    /// nothing.
    #[test]
    fn a_service_that_gave_up_names_the_programs_it_left_running() {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let (cmd, server) = (format!(r"{root}\System32\cmd.exe"), "PING.EXE -n 30 127.0.0.1".to_string());
        let starter = |line: String| {
            let args = ["/c".to_string(), line];
            let stdio = crate::TargetStdio::Discarded;
            let target = crate::Target { path: &cmd, args: &args, cwd: None, env: &[], stdio, script: Default::default() };
            let child = crate::launch_plain(&target).expect("cmd starts");
            assert!(child.wait_exit(30_000).is_some(), "cmd does not wait for what it started");
            // SAFETY: the process is open for as long as the child is kept.
            unsafe { (GetProcessId(child.handle), process_created(child.handle).expect("when it was made"), child) }
        };
        let (gave_up, created, held) = starter(format!("start /b {server}"));
        let left = with_what_it_left(NotDone::Ended(0), gave_up, created);
        let other_reason = with_what_it_left(NotDone::TookTooLong, gave_up, created);
        let in_an_hour = created + 3600 * 10_000_000;
        let of_an_earlier_one = with_what_it_left(NotDone::Ended(0), gave_up, in_an_hour);
        held.terminate();
        assert!(matches!(&left, NotDone::EndedLeaving(one) if one.len() == 1 && one[0].starts_with("PING.EXE ")), "{left:?}");
        assert_eq!((other_reason, of_an_earlier_one), (NotDone::TookTooLong, NotDone::Ended(0)));
        let (nothing_left, created, _held) = starter("exit 0".into());
        assert_eq!(with_what_it_left(NotDone::Ended(5), nothing_left, created), NotDone::Ended(5));
    }

    /// The process of a service is told from the others its manager starts by the whole command line, and one
    /// that somebody else starts by that line is not it. This test stands in for the manager.
    #[test]
    fn the_lookout_takes_only_the_child_with_the_command_line_it_was_given() {
        let own = std::env::current_exe().expect("this test's own file").display().to_string();
        let start = |filter: &str| {
            let args = ["--list".to_string(), filter.to_string()];
            let target = crate::Target {
                path: &own,
                args: &args,
                cwd: None,
                env: &[],
                stdio: crate::TargetStdio::Discarded,
                script: Default::default(),
            };
            crate::launch_plain(&target).expect("this test's own file starts")
        };
        let me = std::process::id();
        let wanted = format!("\"{own}\" --list the_service");
        let lookout = |manager| Lookout::for_child_of(manager, wanted.clone()).expect("Windows names its processes");
        let (mut ours, mut of_another) = (lookout(me), lookout(me + 1));

        let other = start("the_other_service");
        assert_eq!(ours.look(), None);
        let service = start("the_service");
        // SAFETY: the process is open for as long as its child lives here.
        assert_eq!(ours.look(), Some(unsafe { GetProcessId(service.handle) }));
        assert_eq!(of_another.look(), None);
        assert!(other.wait_exit(30_000).is_some() && service.wait_exit(30_000).is_some());
    }
}
