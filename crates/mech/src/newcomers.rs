//! The processes that are made from some moment on, in the order they are made.
//!
//! For the ones that others start and that a session has to reach before their own code runs (ADR-40). Windows
//! keeps its processes in the order they were made and says which one stands after another, so looking again
//! costs a microsecond for as long as there is none. A snapshot of them all costs milliseconds, and that is all
//! the time there is. When a process was made does not tell a new one: the clock of a computer can have been
//! set back since (measured 2026-12-29 on a virtual machine).

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
use windows::Win32::System::Threading::PROCESS_QUERY_LIMITED_INFORMATION;
use windows::core::s;

/// `NtGetNextProcess` as ntdll exports it: the process to go on from, the rights, two sets of flags, and where
/// the handle of the next one goes.
type NextProcess = unsafe extern "system" fn(HANDLE, u32, u32, u32, *mut HANDLE) -> i32;

/// The processes made since this was. Each is opened only to be asked what it is: a program that opens every
/// process of a computer with the right to write into it is what one that steals passwords looks like.
pub(crate) struct Newcomers {
    next: NextProcess,
    /// The last one seen. Held open, so that it keeps its place in the order when it ends.
    last: OwnedHandle,
}

impl Newcomers {
    /// `None` when Windows does not name its processes this way.
    pub(crate) fn from_now_on() -> Option<Newcomers> {
        // SAFETY: a module every process has loaded, asked by name for an export of the signature it is cast to.
        let next = unsafe {
            let entry = GetProcAddress(GetModuleHandleA(s!("ntdll.dll")).ok()?, s!("NtGetNextProcess"))?;
            std::mem::transmute::<unsafe extern "system" fn() -> isize, NextProcess>(entry)
        };
        let mut last = after(next, None)?;
        while let Some(later) = after(next, Some(&last)) {
            last = later;
        }
        Some(Newcomers { next, last })
    }

    /// The next one, or `None` when there is none yet. One that may not be asked anything is passed over.
    pub(crate) fn newcomer(&mut self) -> Option<OwnedHandle> {
        let found = after(self.next, Some(&self.last))?;
        let to_give = found.try_clone().ok()?;
        self.last = found;
        Some(to_give)
    }
}

fn after(next: NextProcess, last: Option<&OwnedHandle>) -> Option<OwnedHandle> {
    let last = last.map_or(HANDLE::default(), |last| HANDLE(last.as_raw_handle()));
    let mut found = HANDLE::default();
    // SAFETY: the handle to go on from is open, or none, which means from the first process. The place for the
    // answer outlives the call, and the handle in it is owned from here on.
    unsafe {
        let status = next(last, PROCESS_QUERY_LIMITED_INFORMATION.0, 0, 0, &mut found);
        (status >= 0).then(|| OwnedHandle::from_raw_handle(found.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Threading::GetProcessId;

    /// The children are this test's own file, asked only for the names of its tests.
    #[test]
    fn a_process_made_later_is_a_newcomer_and_an_earlier_one_is_not() {
        let own = std::env::current_exe().expect("this test's own file").display().to_string();
        let args = ["--list".to_string()];
        let target = crate::Target {
            path: &own,
            args: &args,
            cwd: None,
            env: &[],
            stdio: crate::TargetStdio::Discarded,
            script: Default::default(),
        };
        let start = || crate::launch_plain(&target).expect("this test's own file starts");
        let earlier = start();
        let mut newcomers = Newcomers::from_now_on().expect("Windows names its processes");
        let later = start();
        // SAFETY: each process is open for as long as it is asked.
        let pid = |process: HANDLE| unsafe { GetProcessId(process) };
        let mut seen = Vec::new();
        while let Some(process) = newcomers.newcomer() {
            seen.push(pid(HANDLE(process.as_raw_handle())));
        }
        assert!(earlier.wait_exit(30_000).is_some() && later.wait_exit(30_000).is_some());
        assert_eq!(seen.iter().filter(|&&one| one == pid(later.handle)).count(), 1, "{seen:?}");
        assert!(!seen.contains(&pid(earlier.handle)) && !seen.contains(&std::process::id()), "{seen:?}");
    }
}
