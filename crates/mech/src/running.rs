//! The programs running on this computer, for somebody who is to pick the one a session joins (ADR-40).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindow, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible, GW_OWNER};
use windows::core::BOOL;

use crate::access::DebugRight;
use crate::attach::glance;
use crate::failure::AttachRefusal;
use crate::folders::windows_folder;
use crate::case::fold_case;
use crate::tree::{first_of_their_name, process_entries, text_up_to_nul};

/// The longest window title that is read. More than that is a document and not a name.
const TITLE_UNITS: usize = 256;

/// One program that is running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningProgram {
    pub pid: u32,
    /// When it was created, which with the pid names it for good (see [`crate::Running`]). `None` when it may
    /// not be asked.
    pub created: Option<u64>,
    /// The name of its file, which Windows gives for every process.
    pub name: String,
    pub file: Option<PathBuf>,
    /// The title of a window of its own, when it shows one.
    pub window: Option<String>,
    /// The processor it runs as.
    pub machine: Option<u16>,
    /// Its file is in the folder of Windows.
    pub of_windows: bool,
    /// Why a session cannot join it, as far as that shows from outside. A join looks closer and may refuse one
    /// this lets through.
    pub refusal: Option<AttachRefusal>,
}

/// Every running program, in the order Windows lists them. A process that another one of the same name started
/// is left out, as [`crate::programs_named`] leaves it out: a program that runs in several processes is one, and a
/// session joins the process the others came from.
pub fn running_programs() -> Result<Vec<RunningProgram>, String> {
    let entries = process_entries()?;
    let windows = window_titles();
    let folder = windows_folder();
    // Programs of other accounts say what they are only to somebody with this right.
    let _right = DebugRight::switched_on();
    let programs = first_of_their_name(&entries).filter(|entry| entry.pid != 0).filter_map(|entry| {
        let seen = glance(entry.pid)?;
        Some(RunningProgram {
            pid: entry.pid,
            created: seen.created,
            name: entry.image.clone(),
            of_windows: folder.as_deref().zip(seen.file.as_deref()).is_some_and(|(folder, file)| is_under(file, folder)),
            file: seen.file,
            window: windows.get(&entry.pid).cloned(),
            machine: seen.machine,
            refusal: seen.refusal,
        })
    });
    Ok(programs.collect())
}

/// Whether `file` is somewhere under `folder`, compared as Windows compares names.
fn is_under(file: &Path, folder: &Path) -> bool {
    let of = |path: &Path| path.components().map(|part| fold_case(&part.as_os_str().to_string_lossy())).collect::<Vec<_>>();
    of(file).starts_with(&of(folder))
}

/// The title of the first window each program shows, by its pid. Windows walks them from the front one back, so
/// for a program with several it is the one that was used last.
fn window_titles() -> HashMap<u32, String> {
    let mut titles = HashMap::new();
    // SAFETY: the callback runs on this thread before `EnumWindows` returns, and the pointer it gets is to
    // `titles`, which lives across the call. The call fails only when a callback stops the walk, which this one
    // never does.
    unsafe {
        let _ = EnumWindows(Some(note_title), LPARAM(&raw mut titles as isize));
    }
    titles
}

/// One top-level window of the walk. A window another one owns is a dialog or a tool of it, and its title says
/// what it asks and not what the program is.
///
/// # Safety
/// `lparam` is the address of the map `window_titles` passed, alive for the whole walk.
unsafe extern "system" fn note_title(window: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: see the function's contract. Nothing else holds the map while the walk runs. The calls only read
    // about the window, and one that closed meanwhile answers with nothing. The title of another process's
    // window comes from Windows itself, so a program that hangs does not hold this up.
    unsafe {
        let titles = &mut *(lparam.0 as *mut HashMap<u32, String>);
        let owned = GetWindow(window, GW_OWNER).is_ok_and(|owner| !owner.is_invalid());
        if IsWindowVisible(window).as_bool() && !owned {
            let mut units = [0u16; TITLE_UNITS];
            GetWindowTextW(window, &mut units);
            let title = text_up_to_nul(&units);
            let mut pid = 0u32;
            GetWindowThreadProcessId(window, Some(&raw mut pid));
            if pid != 0 && !title.trim().is_empty() {
                titles.entry(pid).or_insert(title);
            }
        }
    }
    BOOL(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::process_parent;

    /// The list holds this very process with what a session would join it by, and says a session cannot. The
    /// program that started it is told apart as well.
    #[test]
    fn this_process_is_on_the_list_and_is_not_offered() {
        let me = std::process::id();
        let all = running_programs().expect("the list of processes");
        let mine = all.iter().find(|program| program.pid == me).expect("this process runs");
        assert_eq!(mine.created, crate::process_created_at(me));
        assert_eq!(mine.machine, crate::machine_of(me));
        assert_eq!(mine.file.as_deref().and_then(Path::file_name), std::env::current_exe().expect("a file").file_name());
        assert!(!mine.of_windows);
        assert_eq!(mine.refusal, Some(AttachRefusal::Ours));
        if let Some(starter) = process_parent(me).and_then(|parent| all.iter().find(|program| program.pid == parent)) {
            assert_eq!(starter.refusal, Some(AttachRefusal::Ours));
        }
        assert!(all.iter().all(|program| program.pid != 0 && !program.name.is_empty()));
    }

    #[test]
    fn a_file_is_of_windows_only_under_its_folder() {
        let windows = Path::new("C:/Windows");
        for (file, under) in [
            ("C:/Windows/System32/notepad.exe", true),
            ("c:/WINDOWS/explorer.exe", true),
            ("C:/WindowsApps/tool.exe", false),
            ("C:/Tools/Windows/tool.exe", false),
            ("D:/Windows/tool.exe", false),
        ] {
            assert_eq!(is_under(Path::new(file), windows), under, "{file}");
        }
    }
}
