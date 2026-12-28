//! Programs of the application that start during the session and from outside it.
//!
//! The hook follows what a process of the family starts itself. An application can also have Windows start
//! a program for it: through the desktop shell, as administrator, as a scheduled task or through WMI. The
//! new process then comes out of a process of the system, with no hook in it, and it runs on the real
//! clock. Measured 2026-12-23 on a program that opens its web console through the shell: the console's
//! page and process were on the real date, and the report said `works` without a word about them.
//!
//! No process says who asked for it, so the session reads the process list once a second for one that
//! appeared since it began and nobody accounts for, and takes it for the application's in two cases:
//!
//! - it names a process of the session as its parent. A start as administrator looks like that: a service
//!   creates the process and sets the asking one as its parent.
//! - it was started by one of the processes Windows starts programs from (`STARTS_FOR_OTHERS`), and its
//!   program lies in the application's folder. A folder everybody shares, such as the downloads, is no
//!   application's: a program the tester opens there by hand would be taken for the application's.
//!
//! A program that is part of Windows is never taken for the application's: a console window's host has the
//! program as its parent as well. The Windows folder holds programs of others too, for example those a
//! service unpacks into its temporary folder, and they are judged like any other ([`of_others_in`]).
//!
//! A program that names a process of the session as its parent and that this user may not ask about is named
//! all the same: one started as another administrator is like that, and one named too many is the safer
//! error.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

use crate::folders::{is_shared, of_others_in, windows_folder};
use crate::handoff::fold_case;
use crate::identity::{image_path_of, name_unhooked, open_error_means_alive, process_created, UncoveredChild};
use crate::tree::{process_entries, ProcessEntry};

/// The processes Windows starts a program from when another one asks it to: the desktop shell, the host of
/// the services (a start as administrator, a scheduled task, a COM server), and WMI.
const STARTS_FOR_OTHERS: [&str; 3] = ["explorer.exe", "svchost.exe", "wmiprvse.exe"];

/// How many processes one session names. An application that has a program started every second for hours
/// would otherwise grow the texts without end. The ones past it are counted.
const NAMED_MAX: usize = 256;

/// The folders a program found is judged by. Naming them is a dozen questions to the shell and the file
/// system, 12 ms as a rule and 240 ms on a busy machine (2026-12-23), so they are asked before the
/// application is started. Asked after that, they held back the first look at the processes it starts, and
/// a short one of those was gone before it could be named.
pub struct ApplicationFolders {
    /// The application's folder and the Windows folder, each with its case folded and a separator at the
    /// end. `None` for one that is not known, or that is nobody's: nothing is then taken to be in it.
    application: Option<String>,
    windows: Option<String>,
    /// The places inside the Windows folder whose programs are not part of Windows, written the same way.
    of_others: Vec<String>,
}

impl ApplicationFolders {
    /// `folder` is the one the application lies in.
    pub fn of(folder: Option<&Path>) -> ApplicationFolders {
        ApplicationFolders::from_paths(folder.filter(|folder| !is_shared(folder)), windows_folder().as_deref())
    }

    fn from_paths(application: Option<&Path>, windows: Option<&Path>) -> ApplicationFolders {
        ApplicationFolders {
            application: application.and_then(as_prefix),
            windows: windows.and_then(as_prefix),
            of_others: windows.into_iter().flat_map(of_others_in).filter_map(|place| as_prefix(&place)).collect(),
        }
    }

    /// Whether `program` is part of Windows.
    fn of_windows(&self, program: &str) -> bool {
        lies_in(program, self.windows.as_deref()) && !self.of_others.iter().any(|place| lies_in(program, Some(place)))
    }
}

/// The watch for such programs over one session.
pub struct OutsideStarts {
    folders: ApplicationFolders,
    /// When the launched process was created. One older than it started before the session.
    since: u64,
    /// The processes that were judged and are still there. One that has gone is forgotten, because the system
    /// hands its number on.
    judged: HashSet<ProcessEntry>,
    /// The processes seen once under a parent of the session that is still running. The hook may be
    /// inside the call that starts one, and it signs in before that call ends.
    starting: HashSet<ProcessEntry>,
    found: Vec<Found>,
}

/// A process found, by its identity: its pid, and when it was created where the system says.
struct Found {
    pid: u32,
    created: Option<u64>,
    /// Its parent is a process of the session.
    of_member: bool,
    /// Its name, for the first [`NAMED_MAX`].
    child: Option<UncoveredChild>,
}

/// What a watch found by the end of its session.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct StartedOutside {
    pub named: Vec<UncoveredChild>,
    /// How many there were, the ones past the naming included.
    pub total: u32,
}

/// What the system says about a process.
enum Asked {
    Known { program: String, created: u64 },
    /// It is there, and this user may not ask about it.
    Refused,
    Gone,
}

/// What one look makes of a process.
enum Judged {
    NotOurs,
    /// To be looked at once more.
    MayBeStarting,
    Outside { of_member: bool, created: Option<u64> },
}

impl OutsideStarts {
    pub(crate) fn new(folders: ApplicationFolders, since: Option<u64>) -> OutsideStarts {
        // A creation time the system would not give makes every process an older one: nothing is then
        // claimed about any of them.
        let since = since.unwrap_or(u64::MAX);
        OutsideStarts { folders, since, judged: HashSet::new(), starting: HashSet::new(), found: Vec::new() }
    }

    /// Look at the process list once. `members` are the pids the session holds a handle on, so each still
    /// names the process it was taken for. An error is the process list's own.
    pub(crate) fn look(&mut self, members: &HashSet<u32>) -> Result<(), String> {
        self.look_among(&process_entries()?, members, ask, name_unhooked);
        Ok(())
    }

    /// [`look`](Self::look) over a list and with the questions about a process passed in, so each condition
    /// is tested on a made-up machine.
    fn look_among(
        &mut self,
        entries: &[ProcessEntry],
        members: &HashSet<u32>,
        about: impl Fn(u32) -> Asked,
        name: impl Fn(u32, u32) -> UncoveredChild,
    ) {
        let running: HashMap<u32, &ProcessEntry> = entries.iter().map(|entry| (entry.pid, entry)).collect();
        let still_there = |entry: &ProcessEntry| running.get(&entry.pid).is_some_and(|now| *now == entry);
        self.judged.retain(still_there);
        self.starting.retain(still_there);
        for entry in entries {
            if self.judged.contains(entry) {
                continue;
            }
            match self.judge(entry, members, running.get(&entry.parent).map(|parent| parent.image.as_str()), &about) {
                Judged::MayBeStarting => {
                    self.starting.insert(entry.clone());
                    continue;
                }
                Judged::Outside { of_member, created } => {
                    let child = (self.found.len() < NAMED_MAX).then(|| {
                        let named = name(entry.pid, entry.parent);
                        // The process list has the name of one that cannot be asked, or that has gone by now.
                        UncoveredChild { image: named.image.or_else(|| Some(entry.image.clone())), ..named }
                    });
                    self.found.push(Found { pid: entry.pid, created, of_member, child });
                }
                Judged::NotOurs => {}
            }
            self.judged.insert(entry.clone());
        }
    }

    /// `parent` is the file name of the process's parent, when that one still runs. The cheap questions
    /// come first: a process is opened only when its parent makes it a candidate.
    fn judge(
        &self,
        entry: &ProcessEntry,
        members: &HashSet<u32>,
        parent: Option<&str>,
        about: impl Fn(u32) -> Asked,
    ) -> Judged {
        let of_member = members.contains(&entry.parent);
        let for_others = parent.is_some_and(|name| STARTS_FOR_OTHERS.iter().any(|starter| name.eq_ignore_ascii_case(starter)));
        if members.contains(&entry.pid) || !(of_member || for_others) {
            return Judged::NotOurs;
        }
        let (in_folder, created) = match about(entry.pid) {
            Asked::Known { program, created } if created >= self.since && !self.folders.of_windows(&program) => {
                (lies_in(&program, self.folders.application.as_deref()), Some(created))
            }
            Asked::Refused => (false, None),
            Asked::Known { .. } | Asked::Gone => return Judged::NotOurs,
        };
        if of_member {
            let may_be_starting = parent.is_some() && !self.starting.contains(entry);
            return if may_be_starting { Judged::MayBeStarting } else { Judged::Outside { of_member, created } };
        }
        if in_folder { Judged::Outside { of_member, created } } else { Judged::NotOurs }
    }

    /// The processes found, less those the session accounts for by its end: `accounted_for` is asked with a
    /// pid, when that process was created, and its file name, each of the two where it is known. When a child
    /// the hook could not follow went unnamed (`every_child_named` is false), one found under a process of the
    /// session may be that child, already counted, so none of those is counted here.
    pub fn finish(self, every_child_named: bool, accounted_for: impl Fn(u32, Option<u64>, Option<&str>) -> bool) -> StartedOutside {
        let mut out = StartedOutside::default();
        for found in self.found {
            let image = found.child.as_ref().and_then(|child| child.image.as_deref());
            if (found.of_member && !every_child_named) || accounted_for(found.pid, found.created, image) {
                continue;
            }
            out.total = out.total.saturating_add(1);
            out.named.extend(found.child);
        }
        out
    }
}

/// A folder as the start of the paths in it, or `None` for a whole drive.
fn as_prefix(folder: &Path) -> Option<String> {
    folder.parent()?;
    Some(format!("{}\\", fold_case(folder.to_string_lossy().trim_end_matches(['\\', '/']))))
}

fn lies_in(program: &str, folder: Option<&str>) -> bool {
    folder.is_some_and(|folder| fold_case(program).starts_with(folder))
}

/// The full path of a running process's executable, and when the process was created. One that opens and then
/// answers neither is on its way out.
fn ask(pid: u32) -> Asked {
    // SAFETY: the handle is closed on the way out, and limited query access is all the questions need.
    unsafe {
        let handle = match OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            Ok(handle) => handle,
            Err(e) if open_error_means_alive(e.code()) => return Asked::Refused,
            Err(_) => return Asked::Gone,
        };
        let answers = image_path_of(handle).zip(process_created(handle));
        let _ = CloseHandle(handle);
        answers.map_or(Asked::Gone, |(program, created)| Asked::Known { program, created })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP: u32 = 100;
    const SHELL: u32 = 7;
    const BEGAN: u64 = 1_000;

    fn entry(pid: u32, parent: u32, image: &str) -> ProcessEntry {
        ProcessEntry { pid, parent, image: image.to_string() }
    }

    fn child(pid: u32, parent_pid: u32) -> UncoveredChild {
        UncoveredChild { pid, parent_pid, image: None, command_line: None }
    }

    /// A machine with the application, the desktop shell, and one more process with `parent`, whose program is
    /// at `program`, created at `created`. One without a program cannot be asked about.
    #[derive(Clone, Copy)]
    struct Machine {
        parent: u32,
        program: &'static str,
        created: u64,
    }

    /// Nothing but the application itself is accounted for.
    fn only_the_application(pid: u32, _created: Option<u64>, _image: Option<&str>) -> bool {
        pid == APP
    }

    /// The pid of the one more process.
    const NEW: u32 = 200;

    impl Machine {
        fn look(&self, watch: &mut OutsideStarts, app_runs: bool) {
            let image = self.program.rsplit('\\').next().unwrap_or_default();
            let mut list = vec![entry(SHELL, 1, "Explorer.EXE"), entry(8, 1, "code.exe"), entry(NEW, self.parent, image)];
            if app_runs {
                list.push(entry(APP, SHELL, "app.exe"));
            }
            let about = |pid| match (pid, self.program) {
                (NEW, "") => Asked::Refused,
                (NEW, program) => Asked::Known { program: program.to_string(), created: self.created },
                _ => Asked::Gone,
            };
            watch.look_among(&list, &HashSet::from([APP]), about, child);
        }

        /// The pids named after `looks` looks.
        fn named_after(&self, looks: usize, app_runs: bool) -> Vec<u32> {
            let mut watch = watch();
            (0..looks).for_each(|_| self.look(&mut watch, app_runs));
            watch.finish(true, only_the_application).named.iter().map(|child| child.pid).collect()
        }
    }

    fn watch() -> OutsideStarts {
        let folders = ApplicationFolders::from_paths(Some(Path::new(r"D:\Apps\Tool")), Some(Path::new(r"C:\Windows")));
        OutsideStarts::new(folders, Some(BEGAN))
    }

    const OURS: &str = r"d:\apps\TOOL\bin\console.exe";

    #[test]
    fn a_program_the_shell_started_from_the_applications_folder_is_named_at_once() {
        let console = Machine { parent: SHELL, program: OURS, created: BEGAN };
        assert_eq!(console.named_after(1, true), [NEW]);
        assert_eq!(console.named_after(5, true), [NEW], "named once, however long it runs");
        assert!(Machine { program: r"D:\Apps\Toolbox\other.exe", ..console }.named_after(2, true).is_empty(), "another folder");
        assert!(Machine { created: BEGAN - 1, ..console }.named_after(2, true).is_empty(), "it ran before the session");
        assert!(Machine { parent: 8, ..console }.named_after(2, true).is_empty(), "a program started it for itself");
        assert!(Machine { parent: 9, ..console }.named_after(2, true).is_empty(), "nobody knows who started it");
    }

    /// A process that names one of the session's as its parent is one nobody followed only once the call that
    /// starts it must be over: on the second look, or at once when the parent has gone.
    #[test]
    fn a_program_that_names_a_process_of_the_session_as_its_parent_is_named_wherever_it_lies() {
        let as_administrator = Machine { parent: APP, program: r"E:\elsewhere\helper.exe", created: BEGAN + 5 };
        assert!(as_administrator.named_after(1, true).is_empty(), "the hook may be starting it right now");
        assert_eq!(as_administrator.named_after(2, true), [NEW]);
        assert_eq!(as_administrator.named_after(1, false), [NEW], "its parent has ended, so its start is over");
        let console_host = Machine { program: r"C:\WINDOWS\system32\conhost.exe", ..as_administrator };
        assert!(console_host.named_after(3, true).is_empty(), "a part of Windows");
        let beside = Machine { program: r"C:\Windows\Temporary\part.exe", ..as_administrator };
        assert!(beside.named_after(3, true).is_empty(), "a folder of Windows whose name only begins like the temporary one");
        for unpacked in [r"C:\WINDOWS\TEMP\is-4\helper.exe", r"c:\windows\system32\config\systemprofile\tool\helper.exe"] {
            let helper = Machine { program: unpacked, ..as_administrator };
            assert_eq!(helper.named_after(2, true), [NEW], "{unpacked} lies in the Windows folder and is no part of Windows");
        }
    }

    /// A service unpacks its application into the temporary folder inside the Windows folder.
    #[test]
    fn an_application_in_the_temporary_folder_of_windows_has_a_folder_like_any_other() {
        let windows = Path::new(r"C:\Windows");
        let folders = ApplicationFolders::from_paths(Some(Path::new(r"C:\Windows\Temp\app")), Some(windows));
        let mut watch = OutsideStarts::new(folders, Some(BEGAN));
        Machine { parent: SHELL, program: r"C:\Windows\Temp\app\console.exe", created: BEGAN }.look(&mut watch, true);
        assert_eq!(watch.finish(true, only_the_application).total, 1);
    }

    /// A program started as another administrator is there and answers nothing. Under a process of the session
    /// it is named, by the name in the process list. Under the shell nothing says whose it is.
    #[test]
    fn a_program_that_cannot_be_asked_is_named_only_under_a_process_of_the_session() {
        let refused = Machine { parent: APP, program: "", created: 0 };
        assert_eq!(refused.named_after(2, true), [NEW]);
        assert!(Machine { parent: SHELL, ..refused }.named_after(2, true).is_empty());
        let mut watch = watch();
        let list = [entry(NEW, APP, "helper.exe")];
        watch.look_among(&list, &HashSet::from([APP]), |_| Asked::Refused, child);
        assert_eq!(watch.finish(true, only_the_application).named[0].image.as_deref(), Some("helper.exe"));
    }

    #[test]
    fn what_the_session_accounts_for_by_its_end_is_not_named_again() {
        let machine = Machine { parent: APP, program: OURS, created: BEGAN };
        let found_as = |known: Option<u64>| {
            let mut watch = watch();
            (0..2).for_each(|_| machine.look(&mut watch, true));
            watch.finish(true, |pid, created, _| pid == NEW && created == known).total
        };
        assert_eq!(found_as(Some(BEGAN)), 0, "the hook named it later");
        assert_eq!(found_as(Some(BEGAN - 1)), 1, "a process of the session had the pid before it");

        for (parent, named) in [(APP, 0), (SHELL, 1)] {
            let mut watch = self::watch();
            (0..2).for_each(|_| Machine { parent, ..machine }.look(&mut watch, true));
            let found = watch.finish(false, only_the_application);
            assert_eq!(found.total, named, "parent {parent}: a child went unnamed, and only one under {APP} may be it");
        }
    }

    /// Windows gives the pid of a process that ended to the next one, between two looks as well.
    #[test]
    fn a_program_that_got_the_pid_of_one_already_judged_is_judged_itself() {
        let mut watch = watch();
        Machine { parent: SHELL, program: r"D:\else\where.exe", created: BEGAN }.look(&mut watch, true);
        Machine { parent: SHELL, program: OURS, created: BEGAN + 1 }.look(&mut watch, true);
        assert_eq!(watch.finish(true, only_the_application).total, 1);
    }

    #[test]
    fn the_programs_past_the_naming_are_counted() {
        let mut watch = watch();
        let many = NAMED_MAX as u32 + 3;
        let list: Vec<ProcessEntry> =
            std::iter::once(entry(SHELL, 1, "explorer.exe")).chain((0..many).map(|n| entry(1_000 + n, SHELL, "console.exe"))).collect();
        watch.look_among(&list, &HashSet::from([APP]), |_| Asked::Known { program: OURS.into(), created: BEGAN }, child);
        let found = watch.finish(true, only_the_application);
        assert_eq!((found.named.len(), found.total), (NAMED_MAX, many));
    }

    /// A whole drive is nobody's folder, and an unknown creation time claims nothing.
    #[test]
    fn a_watch_that_knows_too_little_names_nothing() {
        for (folder, since) in [(Some(Path::new(r"D:\")), Some(BEGAN)), (None, Some(BEGAN)), (Some(Path::new(r"D:\Apps\Tool")), None)] {
            let mut watch = OutsideStarts::new(ApplicationFolders::from_paths(folder, None), since);
            Machine { parent: SHELL, program: OURS, created: BEGAN }.look(&mut watch, true);
            assert_eq!(watch.finish(true, |_, _, _| false), StartedOutside::default(), "{folder:?} since {since:?}");
        }
    }

    /// The questions put to this machine: this test's own process is read, and the Windows folder is the one
    /// a system program lies in.
    #[test]
    fn a_process_and_the_windows_folder_are_read_from_the_machine() {
        let Asked::Known { program, created } = ask(std::process::id()) else { panic!("this process can be asked") };
        assert!(program.ends_with(".exe") && created > 0, "{program} {created}");
        assert!(matches!(ask(u32::MAX - 1), Asked::Gone), "a pid nobody has");
        let windows = windows_folder().expect("Windows names its folder");
        let interpreter = windows.join("System32").join("cmd.exe");
        assert!(lies_in(&interpreter.to_string_lossy(), as_prefix(&windows).as_deref()));
        let folder_of = |folder: &Path| ApplicationFolders::of(Some(folder)).application;
        assert_eq!(folder_of(&std::env::temp_dir()), None, "a folder everybody shares is no application's");
        assert!(folder_of(&windows.join("System32")).is_some());
        let mut watch = OutsideStarts::new(ApplicationFolders::of(None), Some(0));
        watch.look(&HashSet::from([std::process::id()])).expect("the process list is read");
        assert!(!watch.judged.is_empty(), "the look judged nothing");
    }
}
