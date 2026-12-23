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
//! program as its parent as well.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

use crate::folders::{is_shared, windows_folder};
use crate::handoff::fold_case;
use crate::identity::{image_path_of, name_unhooked, process_created, UncoveredChild};
use crate::tree::{process_entries, ProcessEntry};

/// The processes Windows starts a program from when another one asks it to: the desktop shell, the host of
/// the services (a start as administrator, a scheduled task, a COM server), and WMI.
const STARTS_FOR_OTHERS: [&str; 3] = ["explorer.exe", "svchost.exe", "wmiprvse.exe"];

/// How many processes one session names. An application that has a program started every second for hours
/// would otherwise grow the list without end.
const NAMED_MAX: usize = 256;

/// The watch for such programs over one session.
pub struct OutsideStarts {
    /// The application's folder and the Windows folder, each with its case folded and a separator at the
    /// end. `None` for one that is not known, or that is nobody's: nothing is then taken to be in it.
    folder: Option<String>,
    windows: Option<String>,
    /// When the launched process was created. One older than it started before the session.
    since: u64,
    /// The pids that were judged and are still there. One that has gone is forgotten, because the system
    /// hands its number on.
    judged: HashSet<u32>,
    /// The processes seen once under a parent of the session that is still running. The hook may be
    /// inside the call that starts one, and it signs in before that call ends.
    starting: HashSet<u32>,
    found: Vec<Found>,
}

struct Found {
    child: UncoveredChild,
    /// Its parent is a process of the session.
    of_member: bool,
}

/// What one look makes of a process.
enum Judged {
    NotOurs,
    /// To be looked at once more.
    MayBeStarting,
    Outside { of_member: bool },
}

impl OutsideStarts {
    pub(crate) fn new(folder: Option<&Path>, since: Option<u64>) -> OutsideStarts {
        // A creation time the system would not give makes every process an older one: nothing is then
        // claimed about any of them.
        OutsideStarts::with(folder.filter(|folder| !is_shared(folder)), windows_folder().as_deref(), since.unwrap_or(u64::MAX))
    }

    fn with(folder: Option<&Path>, windows: Option<&Path>, since: u64) -> OutsideStarts {
        let (folder, windows) = (folder.and_then(as_prefix), windows.and_then(as_prefix));
        OutsideStarts { folder, windows, since, judged: HashSet::new(), starting: HashSet::new(), found: Vec::new() }
    }

    /// Look at the process list once. `members` are the pids the session holds a handle on, so each still
    /// names the process it was taken for. An error is the process list's own.
    pub(crate) fn look(&mut self, members: &HashSet<u32>) -> Result<(), String> {
        self.look_among(&process_entries()?, members, path_and_created, name_unhooked);
        Ok(())
    }

    /// [`look`](Self::look) over a list and with the questions about a process passed in, so each condition
    /// is tested on a made-up machine. `about` gives a process's program and when it was created.
    fn look_among(
        &mut self,
        entries: &[ProcessEntry],
        members: &HashSet<u32>,
        about: impl Fn(u32) -> Option<(String, u64)>,
        name: impl Fn(u32, u32) -> UncoveredChild,
    ) {
        let running: HashMap<u32, &str> = entries.iter().map(|entry| (entry.pid, entry.image.as_str())).collect();
        self.judged.retain(|pid| running.contains_key(pid));
        self.starting.retain(|pid| running.contains_key(pid));
        for entry in entries {
            if self.judged.contains(&entry.pid) {
                continue;
            }
            match self.judge(entry, members, running.get(&entry.parent).copied(), &about) {
                Judged::MayBeStarting => {
                    self.starting.insert(entry.pid);
                    continue;
                }
                Judged::Outside { of_member } if self.found.len() < NAMED_MAX => {
                    self.found.push(Found { child: name(entry.pid, entry.parent), of_member });
                }
                Judged::Outside { .. } | Judged::NotOurs => {}
            }
            self.judged.insert(entry.pid);
        }
    }

    /// `parent` is the file name of the process's parent, when that one still runs. The cheap questions
    /// come first: a process is opened only when its parent makes it a candidate.
    fn judge(
        &self,
        entry: &ProcessEntry,
        members: &HashSet<u32>,
        parent: Option<&str>,
        about: impl Fn(u32) -> Option<(String, u64)>,
    ) -> Judged {
        let of_member = members.contains(&entry.parent);
        let for_others = parent.is_some_and(|name| STARTS_FOR_OTHERS.iter().any(|starter| name.eq_ignore_ascii_case(starter)));
        if members.contains(&entry.pid) || !(of_member || for_others) {
            return Judged::NotOurs;
        }
        let Some((program, created)) = about(entry.pid) else {
            return Judged::NotOurs;
        };
        if created < self.since || lies_in(&program, self.windows.as_deref()) {
            return Judged::NotOurs;
        }
        if of_member {
            let may_be_starting = parent.is_some() && !self.starting.contains(&entry.pid);
            return if may_be_starting { Judged::MayBeStarting } else { Judged::Outside { of_member } };
        }
        if lies_in(&program, self.folder.as_deref()) { Judged::Outside { of_member } } else { Judged::NotOurs }
    }

    /// The processes found, less those the session accounts for by its end (`known`). When a child the hook
    /// could not follow went unnamed (`every_child_named` is false), one found under a process of the
    /// session may be that child, already counted, so none of those is named.
    pub fn finish(self, known: &HashSet<u32>, every_child_named: bool) -> Vec<UncoveredChild> {
        self.found
            .into_iter()
            .filter(|found| every_child_named || !found.of_member)
            .map(|found| found.child)
            .filter(|child| !known.contains(&child.pid))
            .collect()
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

/// The full path of a running process's executable and when the process was created, or `None` when it
/// cannot be asked.
fn path_and_created(pid: u32) -> Option<(String, u64)> {
    // SAFETY: the handle is closed on the way out, and limited query access is all the questions need.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let answers = image_path_of(handle).zip(process_created(handle));
        let _ = CloseHandle(handle);
        answers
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
    /// at `program`, created at `created`.
    struct Machine {
        parent: u32,
        program: &'static str,
        created: u64,
    }

    /// The pid of the one more process.
    const NEW: u32 = 200;

    impl Machine {
        fn look(&self, watch: &mut OutsideStarts, app_runs: bool) {
            let mut list = vec![entry(SHELL, 1, "Explorer.EXE"), entry(8, 1, "code.exe"), entry(NEW, self.parent, "new.exe")];
            if app_runs {
                list.push(entry(APP, SHELL, "app.exe"));
            }
            let about = |pid| (pid == NEW).then(|| (self.program.to_string(), self.created));
            watch.look_among(&list, &HashSet::from([APP]), about, child);
        }

        /// The pids named after `looks` looks.
        fn named_after(&self, looks: usize, app_runs: bool) -> Vec<u32> {
            let mut watch = watch();
            (0..looks).for_each(|_| self.look(&mut watch, app_runs));
            watch.finish(&HashSet::from([APP]), true).iter().map(|child| child.pid).collect()
        }
    }

    fn watch() -> OutsideStarts {
        OutsideStarts::with(Some(Path::new(r"D:\Apps\Tool")), Some(Path::new(r"C:\Windows")), BEGAN)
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
    }

    #[test]
    fn what_the_session_accounts_for_by_its_end_is_not_named_again() {
        let mut watch = watch();
        let machine = Machine { parent: APP, program: OURS, created: BEGAN };
        (0..2).for_each(|_| machine.look(&mut watch, true));
        assert!(watch.finish(&HashSet::from([APP, NEW]), true).is_empty(), "the hook named it later");

        for (parent, named) in [(APP, 0), (SHELL, 1)] {
            let mut watch = self::watch();
            (0..2).for_each(|_| Machine { parent, ..machine }.look(&mut watch, true));
            let found = watch.finish(&HashSet::from([APP]), false);
            assert_eq!(found.len(), named, "parent {parent}: a child went unnamed, and only one under {APP} may be it");
        }
    }

    /// A whole drive is nobody's folder, and an unknown creation time claims nothing.
    #[test]
    fn a_watch_that_knows_too_little_names_nothing() {
        for (folder, since) in [(Some(Path::new(r"D:\")), BEGAN), (None, BEGAN), (Some(Path::new(r"D:\Apps\Tool")), u64::MAX)] {
            let mut watch = OutsideStarts::with(folder, None, since);
            Machine { parent: SHELL, program: OURS, created: BEGAN }.look(&mut watch, true);
            assert!(watch.finish(&HashSet::new(), true).is_empty(), "{folder:?} since {since}");
        }
    }

    /// The questions put to this machine: this test's own process is read, and the Windows folder is the one
    /// a system program lies in.
    #[test]
    fn a_process_and_the_windows_folder_are_read_from_the_machine() {
        let (program, created) = path_and_created(std::process::id()).expect("this process can be asked");
        assert!(program.ends_with(".exe") && created > 0, "{program} {created}");
        let windows = windows_folder().expect("Windows names its folder");
        let interpreter = windows.join("System32").join("cmd.exe");
        assert!(lies_in(&interpreter.to_string_lossy(), as_prefix(&windows).as_deref()));
        let folder_of = |folder: &Path| OutsideStarts::new(Some(folder), Some(0)).folder;
        assert_eq!(folder_of(&std::env::temp_dir()), None, "a folder everybody shares is no application's");
        assert!(folder_of(&windows.join("System32")).is_some());
        let mut watch = OutsideStarts::new(None, Some(0));
        watch.look(&HashSet::from([std::process::id()])).expect("the process list is read");
        assert!(!watch.judged.is_empty(), "the look judged nothing");
    }
}
