//! The folders of this machine that belong to Windows or to everybody, asked of Windows itself: a user
//! can move most of them, and a synchronised folder often holds the documents and the desktop.

use std::path::{Path, PathBuf};

use windows::core::GUID;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_LocalAppData, FOLDERID_Profile, FOLDERID_ProgramData,
    FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86, FOLDERID_PublicDesktop, FOLDERID_RoamingAppData, FOLDERID_UserProgramFiles,
    SHGetKnownFolderPath, KF_FLAG_DEFAULT,
};

/// The folders in which unrelated programs lie side by side. Program Files as a 64-bit process sees it is
/// not among them, because a 32-bit one may not ask for it by name ([`is_shared`] reads it elsewhere).
const SHARED: [GUID; 11] = [
    FOLDERID_Desktop,
    FOLDERID_PublicDesktop,
    FOLDERID_Downloads,
    FOLDERID_Documents,
    FOLDERID_Profile,
    FOLDERID_ProgramFiles,
    FOLDERID_ProgramFilesX86,
    FOLDERID_ProgramData,
    FOLDERID_LocalAppData,
    FOLDERID_RoamingAppData,
    FOLDERID_UserProgramFiles,
];

/// The places inside the Windows folder where programs of others lie: what a service or an installer
/// unpacks, and the profiles of the accounts that services run as.
const OF_OTHERS_IN_WINDOWS: [&str; 5] =
    ["Temp", "SystemTemp", "ServiceProfiles", r"System32\config\systemprofile", r"SysWOW64\config\systemprofile"];

/// The system folder of this process's bitness: Windows gives a 32-bit process its own one under the
/// same name.
pub(crate) fn system_folder() -> Result<String, String> {
    let mut buffer = [0u16; 260];
    // SAFETY: the buffer is ours and its length goes with it. The call writes at most that much and
    // returns how much it wrote, or the size it needs when that is more.
    let written = unsafe { GetSystemDirectoryW(Some(&mut buffer)) } as usize;
    let folder = buffer
        .get(..written)
        .filter(|_| written > 0 && written < buffer.len())
        .ok_or("GetSystemDirectoryW did not name the system folder")?;
    Ok(String::from_utf16_lossy(folder))
}

/// The Windows folder, which holds the system folder of either bitness.
pub(crate) fn windows_folder() -> Option<PathBuf> {
    Path::new(&system_folder().ok()?).parent().map(Path::to_path_buf)
}

/// The places inside `windows`, the Windows folder, whose programs are not part of Windows.
pub(crate) fn of_others_in(windows: &Path) -> impl Iterator<Item = PathBuf> {
    OF_OTHERS_IN_WINDOWS.iter().map(move |place| windows.join(place))
}

/// The user's documents folder, wherever it has been moved to.
pub(crate) fn documents_folder() -> Option<PathBuf> {
    known_folder(&FOLDERID_Documents)
}

/// The folder programs keep what all users of the computer share.
pub(crate) fn program_data_folder() -> Option<PathBuf> {
    known_folder(&FOLDERID_ProgramData)
}

/// Whether `folder` is one that nobody owns: the desktop, the downloads, Program Files itself and the
/// like. An application that lies right in one of them has no folder of its own.
pub(crate) fn is_shared(folder: &Path) -> bool {
    let Ok(folder) = std::fs::canonicalize(folder) else { return false };
    let same = |other: &Path| std::fs::canonicalize(other).is_ok_and(|other| other == folder);
    // Set for a 32-bit process on a 64-bit Windows, whose own Program Files is the 32-bit one.
    let program_files_64 = std::env::var_os("ProgramW6432").map(PathBuf::from);
    let in_windows = windows_folder().into_iter().flat_map(|windows| of_others_in(&windows).collect::<Vec<_>>());
    let named = SHARED.iter().filter_map(known_folder).chain(program_files_64).chain([std::env::temp_dir()]);
    named.chain(in_windows).any(|other| same(&other))
}

fn known_folder(id: &GUID) -> Option<PathBuf> {
    // SAFETY: the call allocates the path it answers with, and it is copied before it is freed, once.
    unsafe {
        let path = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let text = path.to_string().ok();
        CoTaskMemFree(Some(path.as_ptr().cast()));
        text.map(PathBuf::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_everybody_uses_is_shared_and_one_inside_it_is_not() {
        let profile = known_folder(&FOLDERID_Profile).expect("Windows names the user's profile");
        assert!(is_shared(&profile));
        assert!(is_shared(&profile.join(".")), "written another way");
        assert!(is_shared(&std::env::temp_dir()));
        let windows = windows_folder().expect("Windows names its folder");
        assert!(!is_shared(&windows), "answered for on its own");
        assert!(is_shared(&windows.join("Temp")), "the temporary folder of the services, whatever this user's is");
        let own = std::env::temp_dir().join(format!("chrono-folders-{}", std::process::id()));
        std::fs::create_dir_all(&own).expect("a folder of the test's own");
        let shared = is_shared(&own);
        std::fs::remove_dir(&own).expect("the test's folder goes");
        assert!(!shared, "a folder inside a shared one");
        assert!(!is_shared(&own), "a folder that is not there");
    }

    #[test]
    fn the_windows_folder_holds_the_system_folder() {
        let windows = windows_folder().expect("Windows names its folder");
        assert!(windows.join("System32").join("cmd.exe").is_file(), "{}", windows.display());
    }
}
