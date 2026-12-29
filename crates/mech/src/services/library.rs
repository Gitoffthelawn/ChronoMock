//! The copy of the hook that services load (ADR-40).
//!
//! A service often runs as an account that cannot read the folder Chrono Mock lies in, and one that runs as
//! the system must not load a library from a folder an ordinary user can write to: whoever changed the file
//! would run as the system. So a session with services puts a copy into a folder made for it alone, which only
//! administrators may change and everybody may read, and removes it at the end.
//!
//! The folder is new every time. One that was there already could have been made by anybody, with whatever
//! rights they liked.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{LocalFree, GENERIC_WRITE, HANDLE, HLOCAL};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT,
};
use windows::Win32::Security::{
    IsWellKnownSid, WinBuiltinAdministratorsSid, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES,
};
use windows::Win32::Storage::FileSystem::{
    CreateDirectoryW, CreateFileW, CREATE_NEW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_NONE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, READ_CONTROL,
};
use windows::core::{w, PCWSTR};

use crate::failure::win32_detail;
use crate::folders::program_data_folder;
use crate::launch::to_wide;

/// Owned by the administrators, changed by them and by the system, read and run by everybody, and nothing
/// taken over from the folder above.
const ONLY_ADMINISTRATORS_WRITE: PCWSTR = w!("O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;GRGX;;;WD)");

/// What the folder of every session begins with, by which one that was left behind is known.
const FOLDER: &str = "ChronoMock-services-";
const FILE: &str = "chrono_hook.dll";

/// The copy, removed when this goes.
pub(super) struct ServiceLibrary {
    folder: PathBuf,
}

impl ServiceLibrary {
    /// Copy the hook for the services of one session. Copies an earlier one could not remove are removed
    /// first.
    pub(super) fn copy_of(hook: &Path) -> Result<ServiceLibrary, String> {
        let place = program_data_folder().ok_or("Windows does not name the folder programs keep shared data in")?;
        ServiceLibrary::copy_into(&place, hook)
    }

    fn copy_into(place: &Path, hook: &Path) -> Result<ServiceLibrary, String> {
        sweep(place);
        let content = std::fs::read(hook).map_err(|e| format!("the hook library could not be read: {e}"))?;
        let rights = Rights::new()?;
        let folder = place.join(format!("{FOLDER}{}-{}", std::process::id(), crate::clocks::real_system_filetime()));
        let name = to_wide(&folder.to_string_lossy());
        // SAFETY: the name ends in a zero, and it and the rights outlive the call.
        unsafe { CreateDirectoryW(PCWSTR(name.as_ptr()), Some(&rights.attributes())) }
            .map_err(|e| win32_detail("CreateDirectoryW", &e))?;
        // Held from here, so that a copy that fails takes its folder with it.
        let library = ServiceLibrary { folder };
        let mut file = new_file(&library.file(), &rights)?;
        file.write_all(&content).and_then(|()| file.sync_all()).map_err(|e| format!("the hook library could not be copied: {e}"))?;
        Ok(library)
    }

    pub(super) fn file(&self) -> PathBuf {
        self.folder.join(FILE)
    }
}

impl Drop for ServiceLibrary {
    /// A process that still has the library loaded holds the file, and the next session with services removes
    /// it then.
    fn drop(&mut self) {
        remove(&self.folder);
    }
}

/// Remove the one file of such a folder and then the folder, which goes only when nothing else is in it.
///
/// Everybody may make folders where ours lie, one named like ours included, and turn it into a link to
/// somewhere else a moment after it was looked at. This runs with the rights of an administrator, and would
/// then remove a file its maker could not. So only a folder of the administrators is touched, which nobody
/// else can make or change.
fn remove(folder: &Path) {
    let Some(held) = hold_ours(folder) else { return };
    let _ = std::fs::remove_file(folder.join(FILE));
    drop(held);
    let _ = std::fs::remove_dir(folder);
}

/// The folder, held open so that nothing takes its place meanwhile, when it is one and not a link, and
/// belongs to the administrators.
fn hold_ours(folder: &Path) -> Option<File> {
    let held = OpenOptions::new()
        .access_mode((READ_CONTROL | FILE_READ_ATTRIBUTES).0)
        // Whoever would rename it or remove it is refused for as long as this lasts.
        .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0)
        .custom_flags((FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS).0)
        .open(folder)
        .ok()?;
    let attributes = held.metadata().ok()?.file_attributes();
    let is_a_folder = attributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT).0 == FILE_ATTRIBUTE_DIRECTORY.0;
    (is_a_folder && belongs_to_administrators(&held)).then_some(held)
}

fn belongs_to_administrators(file: &File) -> bool {
    let (mut owner, mut descriptor) = (PSID::default(), PSECURITY_DESCRIPTOR::default());
    // SAFETY: the file is open with the right to read this, the places for the answer outlive the call, and
    // the owner points into the descriptor, which is freed once and after the last look at it.
    unsafe {
        let handle = HANDLE(file.as_raw_handle());
        let read = GetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            None,
            None,
            Some(&mut descriptor),
        );
        let theirs = read.is_ok() && !owner.is_invalid() && IsWellKnownSid(owner, WinBuiltinAdministratorsSid).as_bool();
        let _ = LocalFree(Some(HLOCAL(descriptor.0)));
        theirs
    }
}

/// Remove the copy a core left behind that was ended, once its services run without it. Only for the holder of
/// the guard's lock: no other session with services is there then, whose copy this could be.
pub(super) fn remove_left_behind() {
    if let Some(place) = program_data_folder() {
        sweep(&place);
    }
}

/// Remove the folders of earlier sessions in `place`.
fn sweep(place: &Path) {
    let Ok(entries) = std::fs::read_dir(place) else { return };
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().starts_with(FOLDER) {
            remove(&entry.path());
        }
    }
}

fn new_file(path: &Path, rights: &Rights) -> Result<File, String> {
    let name = to_wide(&path.to_string_lossy());
    let attributes = rights.attributes();
    // SAFETY: the name ends in a zero, and it and the rights outlive the call. The handle is owned by what
    // comes back.
    unsafe {
        CreateFileW(
            PCWSTR(name.as_ptr()),
            GENERIC_WRITE.0,
            FILE_SHARE_NONE,
            Some(&attributes),
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
        .map(|file| File::from_raw_handle(file.0))
        .map_err(|e| win32_detail("CreateFileW", &e))
    }
}

/// The rights the folder and the file are made with.
struct Rights(PSECURITY_DESCRIPTOR);

impl Rights {
    fn new() -> Result<Rights, String> {
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: a constant text, and a place for the answer that outlives the call.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(ONLY_ADMINISTRATORS_WRITE, SDDL_REVISION_1, &mut descriptor, None)
        }
        .map_err(|e| win32_detail("ConvertStringSecurityDescriptorToSecurityDescriptorW", &e))?;
        Ok(Rights(descriptor))
    }

    fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0.0,
            bInheritHandle: false.into(),
        }
    }
}

impl Drop for Rights {
    fn drop(&mut self) {
        // SAFETY: allocated by the conversion and freed here alone.
        unsafe {
            let _ = LocalFree(Some(HLOCAL(self.0.0)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::access::RunsAs;
    use crate::process_facts::process_elevated;
    use windows::Win32::Security::Authorization::{
        ConvertSecurityDescriptorToStringSecurityDescriptorW, GetNamedSecurityInfoW, SetNamedSecurityInfoW,
    };
    use windows::Win32::Security::DACL_SECURITY_INFORMATION;
    use windows::Win32::System::Threading::GetCurrentProcess;

    /// Give a folder to the account the test runs under, as one it made without the rights of an
    /// administrator would be.
    fn hand_to_an_ordinary_account(folder: &Path) {
        let name = to_wide(&folder.to_string_lossy());
        // SAFETY: the pseudo-handle of this process, a name that ends in a zero, and an identifier that
        // outlives the call.
        unsafe {
            let me = RunsAs::of(GetCurrentProcess()).expect("this account").account;
            let set = SetNamedSecurityInfoW(PCWSTR(name.as_ptr()), SE_FILE_OBJECT, OWNER_SECURITY_INFORMATION, Some(me.sid()), None, None, None);
            assert!(set.is_ok(), "{set:?}");
        }
    }

    /// Anybody may make a folder named like ours. What lies in it is not removed with the rights of an
    /// administrator, whether the folder is one or leads to another.
    #[test]
    fn a_folder_somebody_else_made_is_left_alone() {
        let place = std::env::temp_dir().join(format!("chrono-library-theirs-{}", std::process::id()));
        let (theirs, elsewhere) = (place.join(format!("{FOLDER}3-3")), place.join("elsewhere"));
        for folder in [&theirs, &elsewhere] {
            std::fs::create_dir_all(folder).expect("a folder of the test's own");
            std::fs::write(folder.join(FILE), b"keep").expect("its file");
        }
        hand_to_an_ordinary_account(&theirs);
        // Making a link takes a right not every account has. Without it the folder alone is asked about.
        let link = place.join(format!("{FOLDER}4-4"));
        let linked = std::os::windows::fs::symlink_dir(&elsewhere, &link).is_ok();
        sweep(&place);
        assert!(theirs.join(FILE).is_file(), "a file in a folder of an ordinary account was removed");
        assert!(elsewhere.join(FILE).is_file(), "a file behind a link was removed");
        assert_eq!(link.join(FILE).is_file(), linked);
        std::fs::remove_dir_all(&place).expect("the test's folder goes");
    }

    /// Who owns a file and what everybody may do with it, in the words Windows writes rights in.
    fn rights_of(path: &Path) -> String {
        let name = to_wide(&path.to_string_lossy());
        let asked = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        let mut text = windows::core::PWSTR::null();
        // SAFETY: the name ends in a zero, the answers have places that outlive the calls, and what Windows
        // allocated is copied before it is freed, once each.
        unsafe {
            let read = GetNamedSecurityInfoW(PCWSTR(name.as_ptr()), SE_FILE_OBJECT, asked, None, None, None, None, &mut descriptor);
            assert_eq!(read.0, 0, "the rights of {}", path.display());
            ConvertSecurityDescriptorToStringSecurityDescriptorW(descriptor, SDDL_REVISION_1, asked, &mut text, None).expect("in words");
            let said = text.to_string().expect("text");
            let _ = LocalFree(Some(HLOCAL(text.0.cast())));
            let _ = LocalFree(Some(HLOCAL(descriptor.0)));
            said
        }
    }

    /// The copy is the same library, only administrators may change it or its folder, and it goes with the
    /// session. What an earlier session left goes too, and nothing else does.
    #[test]
    fn the_copy_is_the_administrators_and_goes_with_the_session() {
        let place = std::env::temp_dir().join(format!("chrono-library-{}", std::process::id()));
        std::fs::create_dir_all(&place).expect("a folder of the test's own");
        let hook = place.join("hook.dll");
        std::fs::write(&hook, b"a library").expect("a file to copy");
        let copy = ServiceLibrary::copy_into(&place, &hook);
        if process_elevated(std::process::id()) != Some(true) {
            assert!(copy.is_err(), "only an administrator can hand a folder to the administrators");
        } else {
            // As a session leaves it that was ended before it could remove it, and one with something else in it.
            let left = [false, true].map(|with_more| {
                let left = ServiceLibrary::copy_into(&place, &hook).expect("a copy");
                let folder = left.folder.clone();
                std::mem::forget(left);
                if with_more {
                    std::fs::write(folder.join("notes.txt"), b"keep").expect("a file beside it");
                }
                folder
            });
            sweep(&place);
            assert!(!left[0].exists(), "what an earlier session left is removed");
            assert!(left[1].join("notes.txt").is_file(), "and nothing else with it");
            let copy = ServiceLibrary::copy_into(&place, &hook).expect("a copy");
            assert_eq!(std::fs::read(copy.file()).expect("readable"), b"a library");
            for path in [copy.folder.clone(), copy.file()] {
                let rights = rights_of(&path);
                assert!(rights.starts_with("O:BAD:P") || rights.starts_with("O:BAD:"), "{rights}");
                let everybody = rights.split('(').find(|entry| entry.ends_with(";;;WD)")).expect("everybody may read it");
                assert!(!everybody.contains("FA") && !everybody.contains("GA") && !everybody.contains("GW"), "{rights}");
                assert_eq!(rights.matches('(').count(), 3, "nobody else is named: {rights}");
            }
            let folder = copy.folder.clone();
            drop(copy);
            assert!(!folder.exists(), "it goes with the session");
        }
        std::fs::remove_dir_all(&place).expect("the test's folder goes");
    }
}
