//! The copy of the hook that services load (ADR-40).
//!
//! A service often runs as an account that cannot read the folder Chrono Mock lies in, and one that runs as
//! the system must not load a library from a folder an ordinary user can write to: whoever changed the file
//! would run as the system. So a session with services puts a copy into a folder made for it alone, which only
//! administrators may change and everybody may read, and removes it at the end.
//!
//! The folder is new every time. One that was there already could have been made by anybody, with whatever
//! rights they liked.

use std::fs::File;
use std::io::Write;
use std::os::windows::io::FromRawHandle;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{LocalFree, GENERIC_WRITE, HLOCAL};
use windows::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::Storage::FileSystem::{
    CreateDirectoryW, CreateFileW, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_NONE,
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
fn remove(folder: &Path) {
    let _ = std::fs::remove_file(folder.join(FILE));
    let _ = std::fs::remove_dir(folder);
}

/// Remove the folders of earlier sessions in `place`. A link that only looks like one is left alone.
fn sweep(place: &Path) {
    let Ok(entries) = std::fs::read_dir(place) else { return };
    for entry in entries.flatten() {
        let ours = entry.file_name().to_string_lossy().starts_with(FOLDER);
        if ours && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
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
    use crate::process_facts::process_elevated;
    use windows::Win32::Security::Authorization::{
        ConvertSecurityDescriptorToStringSecurityDescriptorW, GetNamedSecurityInfoW, SE_FILE_OBJECT,
    };
    use windows::Win32::Security::{DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION};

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
        let left = place.join(format!("{FOLDER}1-1"));
        std::fs::create_dir(&left).expect("one left behind");
        std::fs::write(left.join(FILE), b"old").expect("its file");
        let other = place.join(format!("{FOLDER}2-2"));
        std::fs::create_dir(&other).expect("one with something else in it");
        std::fs::write(other.join("notes.txt"), b"keep").expect("its file");

        let copy = ServiceLibrary::copy_into(&place, &hook);
        if process_elevated(std::process::id()) != Some(true) {
            assert!(copy.is_err(), "only an administrator can hand a folder to the administrators");
        } else {
            let copy = copy.expect("a copy");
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
        assert!(!left.exists() && other.join("notes.txt").is_file());
        std::fs::remove_dir_all(&place).expect("the test's folder goes");
    }
}
