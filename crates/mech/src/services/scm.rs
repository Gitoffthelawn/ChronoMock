//! The service manager of Windows: what the services of this computer are, and asking it to stop one and to
//! start one again (ADR-40).
//!
//! It is the only way a session touches a service. The process of one is never ended here, its settings are
//! never written, and a name goes to Windows as a name and never into a command line.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf, Prefix};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_DEPENDENT_SERVICES_RUNNING, ERROR_MORE_DATA, ERROR_SERVICE_ALREADY_RUNNING,
    ERROR_SERVICE_DOES_NOT_EXIST, ERROR_SERVICE_NOT_ACTIVE,
};
use windows::Win32::System::Services::{
    CloseServiceHandle, ControlService, EnumDependentServicesW, EnumServicesStatusExW, OpenSCManagerW, OpenServiceW,
    QueryServiceConfig2W, QueryServiceConfigW, QueryServiceStatusEx, StartServiceW, ENUM_SERVICE_STATUSW,
    ENUM_SERVICE_STATUS_PROCESSW, QUERY_SERVICE_CONFIGW, SC_ENUM_PROCESS_INFO, SC_HANDLE, SC_MANAGER_CONNECT,
    SC_MANAGER_ENUMERATE_SERVICE, SC_STATUS_PROCESS_INFO, SERVICE_ACCEPT_STOP, SERVICE_ACTIVE, SERVICE_CONFIG,
    SERVICE_CONFIG_LAUNCH_PROTECTED, SERVICE_CONFIG_SERVICE_SID_INFO, SERVICE_CONTROL_STOP, SERVICE_DISABLED,
    SERVICE_DRIVER, SERVICE_ENUMERATE_DEPENDENTS, SERVICE_PAUSED, SERVICE_QUERY_CONFIG, SERVICE_QUERY_STATUS,
    SERVICE_RUNNING, SERVICE_START, SERVICE_STATE_ALL, SERVICE_STATUS, SERVICE_STATUS_PROCESS, SERVICE_STOP,
    SERVICE_STOPPED, SERVICE_WIN32, SERVICE_WIN32_SHARE_PROCESS,
};
use windows::core::{PCWSTR, PWSTR};

use super::plan::{Barred, Installed, Service, State};
use crate::failure::{win32_detail, AttachRefusal};
use crate::folders::windows_folder;
use crate::case::fold_case;
use crate::launch::to_wide;
use crate::machine::machine_of;
use crate::process_facts::process_image_path;

/// The mark a need for a group of services stands behind, where a name would.
const GROUP_MARK: char = '+';

/// `SERVICE_SID_TYPE_RESTRICTED`: Windows lets the service write only where it is named itself.
const RESTRICTED: u32 = 3;

/// The most one call may be given for the list of services, for the list of those that need one, and for the
/// settings of one, by its documentation.
const LIST_BYTES: usize = 256 * 1024;
const DEPENDENT_BYTES: usize = 64 * 1024;
const SETTINGS_BYTES: usize = 8 * 1024;

/// How often a service that is stopping or starting is looked at.
const LOOK_EVERY: Duration = Duration::from_millis(50);

/// What Windows answered instead of doing what it was asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotDone {
    /// The core does not run as administrator.
    NotAllowed,
    /// There is no such service any more.
    Gone,
    /// These services run and need this one. No names when Windows did not say which.
    StillNeeded(Vec<String>),
    /// It runs already: something else started it.
    RunsAlready,
    /// It stopped reporting progress, or took longer than any service is given.
    TookTooLong,
    /// It stopped by itself while it was starting, with this code.
    Ended(u32),
    /// The same, and programs it had started run on, these: each by its file and its process number.
    EndedLeaving(Vec<String>),
    /// Its program runs as another processor than this core does, which showed only when it ran.
    OtherBitness,
    /// It runs, and cannot be put on the session's clock.
    Refused(AttachRefusal),
    /// The tester called the session off before this step.
    CalledOff,
    /// Anything else, in words for the tester with the code Windows gave.
    Failed(String),
}

impl NotDone {
    fn from(operation: &str, e: &windows::core::Error) -> NotDone {
        let is = |code: windows::Win32::Foundation::WIN32_ERROR| e.code() == code.to_hresult();
        match () {
            () if is(ERROR_ACCESS_DENIED) => NotDone::NotAllowed,
            () if is(ERROR_SERVICE_DOES_NOT_EXIST) => NotDone::Gone,
            () if is(ERROR_DEPENDENT_SERVICES_RUNNING) => NotDone::StillNeeded(Vec::new()),
            () if is(ERROR_SERVICE_ALREADY_RUNNING) => NotDone::RunsAlready,
            () => NotDone::Failed(win32_detail(operation, e)),
        }
    }
}

/// A handle of the service manager's, closed when it goes.
struct Handle(SC_HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: opened by this module, and closed here alone.
        unsafe {
            let _ = CloseServiceHandle(self.0);
        }
    }
}

/// The service manager of this computer.
pub struct Manager(Handle);

impl Manager {
    /// Anybody may look at the services. Stopping and starting one asks for an administrator, at the service.
    pub fn open() -> Result<Manager, NotDone> {
        // SAFETY: no pointer is passed, and the handle is owned by what comes back.
        unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT | SC_MANAGER_ENUMERATE_SERVICE) }
            .map(|manager| Manager(Handle(manager)))
            .map_err(|e| NotDone::from("OpenSCManagerW", &e))
    }

    /// Every service and driver of this computer. `machine_of_file` says which processor a program starts at,
    /// which only its file can say about a service that is not running.
    pub fn installed(&self, machine_of_file: &dyn Fn(&Path) -> Option<u16>) -> Result<Installed, NotDone> {
        let windows = windows_folder();
        let mut read: Vec<Read> = self.list()?.into_iter().map(|seen| self.read(seen, windows.as_deref())).collect();
        let shared = shared_programs(&read);
        for service in &mut read {
            let is_shared = service.shares && service.program_key().is_some_and(|program| shared.contains_key(&program));
            if is_shared && service.barred.is_none() {
                service.barred = Some(Barred::SharesItsProcess);
            }
        }
        let mut in_group: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for service in read.iter().filter(|service| !service.group.is_empty()) {
            in_group.entry(fold_case(&service.group)).or_default().push(service.name.clone());
        }
        Ok(Installed::new(read.into_iter().map(|service| service.finished(&in_group, machine_of_file))))
    }

    /// The services as they stand in the manager's list, without their settings.
    fn list(&self) -> Result<Vec<Seen>, NotDone> {
        let mut room = vec![0u64; LIST_BYTES / 8];
        let mut from = 0u32;
        let mut all = Vec::new();
        loop {
            let (mut needed, mut count) = (0u32, 0u32);
            // SAFETY: the room is ours and its length goes with it. The entries stand at its start, and what
            // they point at is in it too, copied out before the next call writes over it.
            let more = unsafe {
                let bytes = std::slice::from_raw_parts_mut(room.as_mut_ptr().cast::<u8>(), LIST_BYTES);
                let said = EnumServicesStatusExW(
                    (self.0).0,
                    SC_ENUM_PROCESS_INFO,
                    SERVICE_WIN32 | SERVICE_DRIVER,
                    SERVICE_STATE_ALL,
                    Some(bytes),
                    &mut needed,
                    &mut count,
                    Some(&mut from),
                    PCWSTR::null(),
                );
                let more = match said {
                    Ok(()) => false,
                    Err(e) if e.code() == ERROR_MORE_DATA.to_hresult() && count > 0 => true,
                    Err(e) => return Err(NotDone::from("EnumServicesStatusExW", &e)),
                };
                let entries = std::slice::from_raw_parts(room.as_ptr().cast::<ENUM_SERVICE_STATUS_PROCESSW>(), count as usize);
                all.extend(entries.iter().map(|entry| Seen {
                    name: text_in(&room, entry.lpServiceName),
                    title: text_in(&room, entry.lpDisplayName),
                    status: entry.ServiceStatusProcess,
                }));
                more
            };
            if !more {
                return Ok(all);
            }
        }
    }

    /// One service of the list with its settings. The settings of some may not be read, and one can be
    /// removed in between, and neither stops the rest from being listed.
    fn read(&self, seen: Seen, windows: Option<&Path>) -> Read {
        let Seen { name, title, status } = seen;
        let running = (status.dwProcessId != 0).then_some(status.dwProcessId);
        let state = match status.dwCurrentState {
            SERVICE_STOPPED => State::Stopped,
            SERVICE_RUNNING => State::Running,
            SERVICE_PAUSED => State::Paused,
            _ => State::Changing,
        };
        let mut read = Read { name, title, state, running, ..Read::default() };
        if status.dwServiceType.0 & SERVICE_DRIVER.0 != 0 {
            read.barred = Some(Barred::Driver);
            return read;
        }
        let Ok(settings) = self.service(&read.name, SERVICE_QUERY_CONFIG).and_then(|service| service.settings()) else {
            read.barred = Some(Barred::Unreadable);
            return read;
        };
        let is_file = |file: &Path| lies_here(file) && file.is_file();
        read.program = running.and_then(process_image_path).or_else(|| program_of(&settings.command, &is_file));
        read.shares = settings.shares;
        read.needs = settings.needs;
        read.group = settings.group;
        let of_windows = windows.zip(read.program.as_deref()).is_some_and(|(windows, program)| lies_in(windows, program));
        let cannot_stop = state == State::Running && status.dwControlsAccepted & SERVICE_ACCEPT_STOP == 0;
        read.barred = match () {
            () if of_windows => Some(Barred::PartOfWindows),
            () if settings.protected => Some(Barred::Protected),
            () if settings.restricted => Some(Barred::Restricted),
            () if settings.disabled => Some(Barred::Disabled),
            () if cannot_stop => Some(Barred::CannotStop),
            () => None,
        };
        read
    }

    fn service(&self, name: &str, rights: u32) -> Result<OpenService, NotDone> {
        // SAFETY: the name ends in a zero and outlives the call, and the handle is owned by what comes back.
        unsafe { OpenServiceW((self.0).0, PCWSTR(to_wide(name).as_ptr()), rights) }
            .map(|service| OpenService(Handle(service)))
            .map_err(|e| NotDone::from("OpenServiceW", &e))
    }

    /// The service opened to be stopped and started, or why this core may not.
    pub(super) fn to_restart(&self, name: &str) -> Result<OpenService, NotDone> {
        let rights = SERVICE_START | SERVICE_STOP | SERVICE_QUERY_STATUS | SERVICE_QUERY_CONFIG | SERVICE_ENUMERATE_DEPENDENTS;
        self.service(name, rights)
    }
}

/// A line of the manager's list.
struct Seen {
    name: String,
    title: String,
    status: SERVICE_STATUS_PROCESS,
}

/// A service as it was read, before it is known what stands in its groups and who else runs in its process.
#[derive(Default)]
struct Read {
    name: String,
    title: String,
    state: State,
    running: Option<u32>,
    program: Option<PathBuf>,
    shares: bool,
    needs: Vec<String>,
    group: String,
    barred: Option<Barred>,
}

impl Read {
    fn program_key(&self) -> Option<String> {
        self.program.as_deref().map(|program| fold_case(&program.to_string_lossy()))
    }

    fn finished(self, in_group: &BTreeMap<String, Vec<String>>, machine_of_file: &dyn Fn(&Path) -> Option<u16>) -> Service {
        let (groups, needs): (Vec<String>, Vec<String>) = self.needs.into_iter().partition(|need| need.starts_with(GROUP_MARK));
        let any_of = groups
            .iter()
            .filter_map(|group| in_group.get(&fold_case(group.trim_start_matches(GROUP_MARK))))
            .flatten()
            .cloned()
            .collect();
        // Not asked about one that cannot go in: hundreds of files would be read for nothing. A process may
        // not be asked by everybody, and its file says nearly as much.
        let of_the_file = || self.program.as_deref().filter(|file| lies_here(file)).and_then(machine_of_file);
        let machine = match self.barred {
            Some(_) => None,
            None => self.running.and_then(machine_of).or_else(of_the_file),
        };
        Service {
            name: self.name,
            title: self.title,
            needs,
            any_of,
            state: self.state,
            machine,
            program: self.program,
            barred: self.barred,
        }
    }
}

/// The programs that more than one service runs in one process of.
fn shared_programs(read: &[Read]) -> BTreeMap<String, usize> {
    let mut programs: BTreeMap<String, usize> = BTreeMap::new();
    for program in read.iter().filter(|service| service.shares).filter_map(Read::program_key) {
        *programs.entry(program).or_default() += 1;
    }
    programs.retain(|_, services| *services > 1);
    programs
}

/// What the settings of a service say, as far as a session asks.
struct Settings {
    command: String,
    group: String,
    needs: Vec<String>,
    shares: bool,
    disabled: bool,
    protected: bool,
    restricted: bool,
}

/// A service opened to be asked or told something.
pub(super) struct OpenService(Handle);

/// What a service is doing, its process and how it ended, as the manager says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Doing {
    pub(super) state: State,
    pub(super) pid: Option<u32>,
    step: u32,
    hint: Duration,
    /// The code it stopped with last.
    pub(super) code: u32,
}

impl OpenService {
    fn settings(&self) -> Result<Settings, NotDone> {
        let mut room = [0u64; SETTINGS_BYTES / 8];
        let mut needed = 0u32;
        // SAFETY: the room is ours and as long as is said. The answer stands at its start, and what it points
        // at is in it too and is copied out here.
        unsafe {
            let answer = room.as_mut_ptr().cast::<QUERY_SERVICE_CONFIGW>();
            QueryServiceConfigW((self.0).0, Some(answer), SETTINGS_BYTES as u32, &mut needed)
                .map_err(|e| NotDone::from("QueryServiceConfigW", &e))?;
            let answer = *answer;
            Ok(Settings {
                command: text_in(&room, answer.lpBinaryPathName),
                group: text_in(&room, answer.lpLoadOrderGroup),
                needs: texts_in(&room, answer.lpDependencies),
                shares: answer.dwServiceType.0 & SERVICE_WIN32_SHARE_PROCESS.0 != 0,
                disabled: answer.dwStartType == SERVICE_DISABLED,
                protected: self.number(SERVICE_CONFIG_LAUNCH_PROTECTED).is_some_and(|level| level != 0),
                restricted: self.number(SERVICE_CONFIG_SERVICE_SID_INFO) == Some(RESTRICTED),
            })
        }
    }

    /// One of the settings that are a number. `None` when Windows does not say.
    fn number(&self, what: SERVICE_CONFIG) -> Option<u32> {
        let mut answer = [0u8; size_of::<u32>()];
        let mut needed = 0u32;
        // SAFETY: the answer is ours and its length goes with it.
        unsafe { QueryServiceConfig2W((self.0).0, what, Some(&mut answer), &mut needed) }.ok()?;
        Some(u32::from_ne_bytes(answer))
    }

    /// The command line Windows starts its process with. The manager has filled in every variable of it.
    pub(super) fn command_line(&self) -> Result<String, NotDone> {
        self.settings().map(|settings| settings.command)
    }

    pub(super) fn doing(&self) -> Result<Doing, NotDone> {
        let mut status = SERVICE_STATUS_PROCESS::default();
        let mut needed = 0u32;
        // SAFETY: a structure of ours, written whole or not at all, given as the bytes it is made of.
        unsafe {
            let bytes = std::slice::from_raw_parts_mut((&raw mut status).cast::<u8>(), size_of::<SERVICE_STATUS_PROCESS>());
            QueryServiceStatusEx((self.0).0, SC_STATUS_PROCESS_INFO, Some(bytes), &mut needed)
                .map_err(|e| NotDone::from("QueryServiceStatusEx", &e))?;
        }
        Ok(Doing {
            state: match status.dwCurrentState {
                SERVICE_STOPPED => State::Stopped,
                SERVICE_RUNNING => State::Running,
                SERVICE_PAUSED => State::Paused,
                _ => State::Changing,
            },
            pid: (status.dwProcessId != 0).then_some(status.dwProcessId),
            step: status.dwCheckPoint,
            hint: Duration::from_millis(u64::from(status.dwWaitHint)),
            // 1066 says that the service gave a code of its own beside it.
            code: if status.dwWin32ExitCode == 1066 { status.dwServiceSpecificExitCode } else { status.dwWin32ExitCode },
        })
    }

    /// Ask the service to stop and wait until it has. One that is stopped already is as it was asked to be.
    pub(super) fn stop(&self) -> Result<(), NotDone> {
        // Windows takes no request for a service that is on its way somewhere, so it gets there first.
        self.settled()?;
        let mut status = SERVICE_STATUS::default();
        // SAFETY: a structure of ours that outlives the call.
        match unsafe { ControlService((self.0).0, SERVICE_CONTROL_STOP, &mut status) } {
            Ok(()) => {}
            Err(e) if e.code() == ERROR_SERVICE_NOT_ACTIVE.to_hresult() => {}
            Err(e) => {
                return Err(match NotDone::from("ControlService", &e) {
                    NotDone::StillNeeded(_) => NotDone::StillNeeded(self.running_that_need_it()),
                    other => other,
                });
            }
        }
        self.wait_until(State::Stopped).map(|_| ())
    }

    /// The services that run and need this one, by the names people see.
    fn running_that_need_it(&self) -> Vec<String> {
        let mut room = vec![0u64; DEPENDENT_BYTES / 8];
        let (mut needed, mut count) = (0u32, 0u32);
        // SAFETY: the room is ours and its length goes with it. The entries stand at its start, and what they
        // point at is in it too and is copied out here.
        unsafe {
            let entries = room.as_mut_ptr().cast::<ENUM_SERVICE_STATUSW>();
            let said = EnumDependentServicesW((self.0).0, SERVICE_ACTIVE, Some(entries), DEPENDENT_BYTES as u32, &mut needed, &mut count);
            if said.is_err() {
                return Vec::new();
            }
            let entries = std::slice::from_raw_parts(entries, count as usize);
            entries.iter().map(|entry| text_in(&room, entry.lpDisplayName)).collect()
        }
    }

    /// Ask Windows to start the service. The answer comes once its process has reported to the manager, which
    /// Windows waits up to half a minute for.
    pub(super) fn start(&self) -> Result<(), NotDone> {
        // SAFETY: no arguments are passed.
        unsafe { StartServiceW((self.0).0, None) }.map_err(|e| NotDone::from("StartServiceW", &e))
    }

    /// Wait until the service is running or stopped, as `wanted` says, for as long as it reports progress.
    pub(super) fn wait_until(&self, wanted: State) -> Result<Doing, NotDone> {
        self.wait_for(|doing| match doing.state {
            state if state == wanted => Some(Ok(doing)),
            State::Stopped if wanted == State::Running => Some(Err(NotDone::Ended(doing.code))),
            _ => None,
        })
    }

    /// Wait until the service is not on its way anywhere.
    pub(super) fn settled(&self) -> Result<Doing, NotDone> {
        self.wait_for(|doing| (doing.state != State::Changing).then_some(Ok(doing)))
    }

    fn wait_for(&self, answer: impl Fn(Doing) -> Option<Result<Doing, NotDone>>) -> Result<Doing, NotDone> {
        let began = Instant::now();
        let mut patience = Patience::default();
        loop {
            let doing = self.doing()?;
            if let Some(answer) = answer(doing) {
                return answer;
            }
            if patience.is_out(began.elapsed(), doing.step, doing.hint) {
                return Err(NotDone::TookTooLong);
            }
            std::thread::sleep(LOOK_EVERY);
        }
    }
}

/// How long a service that is stopping or starting is waited for. One reports its progress by a number that
/// grows and says how long the next step may take, and while it does it is waited for, up to a limit.
#[derive(Debug, Default)]
struct Patience {
    step: u32,
    moved_at: Duration,
}

impl Patience {
    /// The least a step is given, because many services name a hint of zero or one far too short.
    const A_STEP: Duration = Duration::from_secs(30);
    /// The most a step is given, whatever the service says.
    const A_LONG_STEP: Duration = Duration::from_secs(120);
    /// The most a service is given altogether.
    const ALTOGETHER: Duration = Duration::from_secs(300);

    /// Whether to stop waiting, `after` this long, for a service at `step` that asks for `hint`.
    fn is_out(&mut self, after: Duration, step: u32, hint: Duration) -> bool {
        if step != self.step {
            *self = Patience { step, moved_at: after };
        }
        let still = after.saturating_sub(self.moved_at);
        after >= Patience::ALTOGETHER || still >= hint.clamp(Patience::A_STEP, Patience::A_LONG_STEP)
    }
}

/// The text at `at`, which Windows has put into `room`. Empty when it points outside of it.
fn text_in(room: &[u64], at: PWSTR) -> String {
    let rest = units_from(room, at);
    String::from_utf16_lossy(rest.split(|unit| *unit == 0).next().unwrap_or_default())
}

/// The texts at `at`, each ended by a zero and the last one by two.
fn texts_in(room: &[u64], at: PWSTR) -> Vec<String> {
    units_from(room, at).split(|unit| *unit == 0).take_while(|text| !text.is_empty()).map(String::from_utf16_lossy).collect()
}

/// What stands in `room` from `at` to its end.
fn units_from(room: &[u64], at: PWSTR) -> &[u16] {
    // SAFETY: the same memory in units a quarter as long, and any bits make a unit.
    let units = unsafe { std::slice::from_raw_parts(room.as_ptr().cast::<u16>(), room.len() * 4) };
    let offset = (at.0 as usize).checked_sub(units.as_ptr() as usize).map(|bytes| bytes / 2);
    offset.and_then(|offset| units.get(offset..)).unwrap_or_default()
}

/// The program a service's command line starts, by the rule Windows starts it by: what stands in the quotes,
/// and without them the shortest beginning that ends at a space and is a file. `None` when no file is there.
fn program_of(command: &str, is_file: &dyn Fn(&Path) -> bool) -> Option<PathBuf> {
    let command = command.trim_start();
    let as_file = |named: &str| {
        let file = PathBuf::from(named);
        let with_ending = file.extension().is_none().then(|| PathBuf::from(format!("{named}.exe")));
        [Some(file), with_ending].into_iter().flatten().find(|file| is_file(file))
    };
    if let Some(quoted) = command.strip_prefix('"') {
        return as_file(quoted.split('"').next()?);
    }
    let ends = command.match_indices(' ').map(|(at, _)| at).chain([command.len()]);
    ends.map(|end| &command[..end]).filter(|begin| !begin.is_empty()).find_map(as_file)
}

/// Whether a file lies on a disk of this computer. The program of a service can lie on another computer, which
/// may be switched off, and a look at a file there lasts until the network gives up. A letter somebody mapped
/// to a folder of another one is theirs, and no service starts from it.
fn lies_here(file: &Path) -> bool {
    match file.components().next() {
        Some(Component::Prefix(start)) => matches!(start.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)),
        _ => true,
    }
}

/// Whether `program` lies in `folder`, however either is written.
fn lies_in(folder: &Path, program: &Path) -> bool {
    let folder = fold_case(&folder.to_string_lossy());
    let program = fold_case(&program.to_string_lossy());
    program.strip_prefix(folder.trim_end_matches('\\')).is_some_and(|rest| rest.starts_with('\\'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// The services that need one are asked of Windows in another way than the list with what each needs, and
    /// the two agree. Only the names are compared: a service may stop between the two questions.
    #[test]
    fn a_service_names_the_running_ones_that_need_it() {
        let manager = Manager::open().expect("the manager");
        let service = manager.service("rpcss", SERVICE_ENUMERATE_DEPENDENTS).expect("every account may ask");
        let named = service.running_that_need_it();
        let installed = manager.installed(&|_| None).expect("the list");
        let needs_it = |service: &&Service| service.needs.iter().any(|need| need.eq_ignore_ascii_case("rpcss"));
        let running = installed.iter().filter(|service| service.state == State::Running).filter(needs_it);
        let found = running.filter(|service| named.contains(&service.title)).count();
        assert!(found > 0, "none of the services that need it is among {named:?}");
    }

    /// This computer's own list, which every account may read. The service manager of any Windows has the
    /// service that the others call each other through, and it is a part of Windows.
    #[test]
    fn the_services_of_this_computer_are_read() {
        let installed = Manager::open().expect("the manager").installed(&|_| None).expect("the list");
        let rpc = installed.find("rpcss").expect("every Windows has it");
        assert_eq!((rpc.state, rpc.barred), (State::Running, Some(Barred::PartOfWindows)));
        assert!(!rpc.title.is_empty() && rpc.needs.iter().any(|need| need.eq_ignore_ascii_case("RpcEptMapper")), "{rpc:?}");
        assert!(rpc.program.as_deref().is_some_and(|program| program.ends_with("svchost.exe")), "{rpc:?}");
        assert!(installed.iter().any(|service| service.barred == Some(Barred::Driver)), "drivers are needs too");
        assert!(installed.iter().count() > 100);
    }

    #[test]
    fn a_service_that_is_not_there_is_gone() {
        let manager = Manager::open().expect("the manager");
        assert_eq!(manager.to_restart("ChronoProbe no such service").err(), Some(NotDone::Gone));
    }

    #[test]
    fn a_file_on_another_computer_is_not_looked_at() {
        for (file, here) in [
            (r"C:\Program Files\App\server.exe", true),
            (r"\\?\C:\App\server.exe", true),
            (r"system32\server.exe", true),
            (r"\\files\share\server.exe", false),
            ("//files/share/server.exe", false),
            (r"\\?\UNC\files\share\server.exe", false),
            (r"\\.\pipe\server", false),
        ] {
            assert_eq!(lies_here(Path::new(file)), here, "{file}");
        }
        let far = Read { program: Some(r"\\files\share\server.exe".into()), ..Read::default() };
        let service = far.finished(&BTreeMap::new(), &|file| panic!("{} was opened", file.display()));
        assert_eq!(service.machine, None);
    }

    #[test]
    fn the_program_is_found_in_a_command_line_as_windows_finds_it() {
        let there = |files: &'static [&'static str]| move |file: &Path| files.iter().any(|name| Path::new(name) == file);
        let program = |line: &str, files| program_of(line, &there(files)).map(|file| file.to_string_lossy().into_owned());
        let spaced = r"C:\Program Files\App\server.exe";
        assert_eq!(program(r#""C:\Program Files\App\server.exe" -k "a b""#, &[r"C:\Program Files\App\server.exe"]).as_deref(), Some(spaced));
        assert_eq!(program(r"C:\Program Files\App\server.exe -k", &[r"C:\Program Files\App\server.exe"]).as_deref(), Some(spaced));
        assert_eq!(program(r"C:\Program Files\App\server -k", &[r"C:\Program Files\App\server.exe"]).as_deref(), Some(spaced));
        // The mistake such a line is known for: a file in the way is what Windows starts.
        let in_the_way = &[r"C:\Program.exe", r"C:\Program Files\App\server.exe"];
        assert_eq!(program(r"C:\Program Files\App\server.exe", in_the_way).as_deref(), Some(r"C:\Program.exe"));
        assert_eq!(program("", &[]), None);
        assert_eq!(program(r#""C:\gone.exe""#, &[]), None);
    }

    #[test]
    fn a_folder_that_only_begins_the_same_is_another_one() {
        let windows = Path::new(r"C:\Windows");
        assert!(lies_in(windows, Path::new(r"c:\WINDOWS\System32\svchost.exe")));
        assert!(!lies_in(windows, Path::new(r"C:\Windows Server App\app.exe")) && !lies_in(windows, windows));
        assert!(lies_in(Path::new(r"C:\Windows\"), Path::new(r"C:\Windows\a.exe")));
    }

    /// A service is waited for while its number grows, given at least half a minute for a step however little
    /// it asks for, and never waited for without an end.
    #[test]
    fn patience_follows_the_progress_and_ends() {
        let secs = Duration::from_secs;
        let mut still = Patience::default();
        assert!(!still.is_out(secs(29), 0, Duration::ZERO));
        assert!(still.is_out(secs(30), 0, Duration::ZERO));
        let mut slow = Patience::default();
        assert!(!slow.is_out(secs(25), 1, Duration::ZERO) && !slow.is_out(secs(54), 1, Duration::ZERO));
        assert!(slow.is_out(secs(55), 1, Duration::ZERO));
        let mut asks = Patience::default();
        assert!(!asks.is_out(secs(100), 0, secs(110)) && asks.is_out(secs(120), 0, secs(86_400)));
    }

    proptest! {
        /// However a service reports, the wait for it ends.
        #[test]
        fn no_report_makes_the_wait_endless(steps in prop::collection::vec((0u32..5, 0u64..1_000_000), 400)) {
            let mut patience = Patience::default();
            let gave_up = steps.iter().enumerate().any(|(at, (step, hint))| {
                patience.is_out(Duration::from_secs(at as u64), *step, Duration::from_secs(*hint))
            });
            prop_assert!(gave_up);
        }

        /// A command line is a text somebody wrote. Whatever stands in it, a program comes back only when it
        /// is a file.
        #[test]
        fn any_command_line_gives_a_file_or_nothing(line in "\\PC{0,60}|[\" a.\\\\:]{0,40}", seed in any::<u64>()) {
            use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
            let is_file = |file: &Path| {
                BuildHasherDefault::<DefaultHasher>::default().hash_one((seed, file)) % 3 == 0
            };
            prop_assert!(program_of(&line, &is_file).is_none_or(|file| is_file(&file)));
        }
    }
}
