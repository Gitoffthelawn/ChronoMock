//! Which machine a process runs as, and whether this core can reach it (R2-S1).
//!
//! A 64-bit core cannot inject into a 32-bit target and the other way round: the remote LoadLibraryW
//! simply returns NULL, and the only word we had for that was `target.inject_failed` - the same word
//! an antivirus block, a corrupt DLL and (until R2-W3) a missing one all produced. The tester was left
//! to guess, when the one fact that would have told them to run the other chrono.exe was knowable.
//!
//! We ASK THE OS rather than read the target's PE header. A .NET Framework AnyCPU executable carries
//! IMAGE_FILE_MACHINE_I386 in its file header yet runs 64-bit on 64-bit Windows unless
//! COMIMAGE_FLAGS_32BITREQUIRED is set, so a header-reading gate would refuse a target that works
//! today. `IsWow64Process2` reports what the loader actually decided, and stays exact on an ARM64 host
//! where an emulated x64 process would fool the older `IsWow64Process`.

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::SystemInformation::{
    IMAGE_FILE_MACHINE, IMAGE_FILE_MACHINE_AMD64, IMAGE_FILE_MACHINE_ARM64, IMAGE_FILE_MACHINE_I386,
    IMAGE_FILE_MACHINE_UNKNOWN,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, IsWow64Process2, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
};

/// A machine constant as a label for the report. Unknown values are shown as their raw value rather
/// than guessed at - we never name a machine we do not recognise.
pub(crate) fn machine_label(m: u16) -> &'static str {
    match m {
        x if x == IMAGE_FILE_MACHINE_I386.0 => "x86",
        x if x == IMAGE_FILE_MACHINE_AMD64.0 => "x64",
        x if x == IMAGE_FILE_MACHINE_ARM64.0 => "arm64",
        _ => "an unrecognised machine",
    }
}

/// The machine a live process actually runs as. `IsWow64Process2` reports `IMAGE_FILE_MACHINE_UNKNOWN`
/// for a process that is NOT emulated, in which case the native machine is the answer.
///
/// # Safety
/// `hproc` must be a valid process handle with QUERY_LIMITED_INFORMATION rights.
pub(crate) unsafe fn process_machine(hproc: HANDLE) -> Option<u16> { unsafe {
    let (process, native) = wow64_machines(hproc)?;
    Some(if process == IMAGE_FILE_MACHINE_UNKNOWN { native.0 } else { process.0 })
}}

/// The machine this computer runs natively, whatever this process runs as: the bitness a .NET program
/// built for any processor starts at, which `chrono run` needs to pick the core for one. `None` when
/// Windows does not say.
pub fn native_machine() -> Option<u16> {
    // SAFETY: the pseudo-handle of this process needs no closing and carries every right.
    let (_, native) = unsafe { wow64_machines(GetCurrentProcess()) }?;
    Some(native.0)
}

/// The machine the running process `pid` runs as, which a program that joins a session is given its core by.
/// `None` when it has ended or may not be asked.
pub fn machine_of(pid: u32) -> Option<u16> {
    // SAFETY: the handle is closed on every path out, and nothing is borrowed from the caller.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let machine = process_machine(process);
        let _ = CloseHandle(process);
        machine
    }
}

/// What `IsWow64Process2` says of `hproc`: the machine it is emulated as (`IMAGE_FILE_MACHINE_UNKNOWN`
/// when it is not emulated), and the machine of this computer. `None` when Windows does not say.
///
/// # Safety
/// `hproc` must be a valid process handle with QUERY_LIMITED_INFORMATION rights.
unsafe fn wow64_machines(hproc: HANDLE) -> Option<(IMAGE_FILE_MACHINE, IMAGE_FILE_MACHINE)> { unsafe {
    let mut process = IMAGE_FILE_MACHINE(0);
    let mut native = IMAGE_FILE_MACHINE(0);
    IsWow64Process2(hproc, &mut process, Some(&mut native)).ok()?;
    Some((process, native))
}}

/// Whether this core can reach `hproc` at all. `None` means "go ahead": either the bitness matches, or
/// the query failed and we do not know - and a guess is not grounds for refusing a session (rule 6 cuts
/// both ways, we only declare what we actually established).
///
/// # Safety
/// `hproc` must be a valid process handle with QUERY_LIMITED_INFORMATION rights.
pub(crate) unsafe fn bitness_mismatch(hproc: HANDLE) -> Option<(&'static str, &'static str)> { unsafe {
    let target = process_machine(hproc)?;
    let core = process_machine(GetCurrentProcess())?;
    (target != core).then(|| (machine_label(target), machine_label(core)))
}}

/// The machine a PE file is built for, read from its headers, or `None` when `bytes` does not hold them.
pub(crate) fn pe_machine(bytes: &[u8]) -> Option<u16> {
    if bytes.get(..2)? != b"MZ" {
        return None;
    }
    let pe = u32::from_le_bytes(bytes.get(0x3C..0x40)?.try_into().ok()?) as usize;
    if bytes.get(pe..pe.checked_add(4)?)? != b"PE\0\0" {
        return None;
    }
    let at = pe.checked_add(4)?;
    Some(u16::from_le_bytes(bytes.get(at..at.checked_add(2)?)?.try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_core_reports_its_own_machine_and_matches_itself() {
        // The gate compares the target's machine with our own, so our own has to be knowable at all -
        // and comparing this process against itself must never read as a mismatch (R2-S1).
        let me = unsafe { process_machine(GetCurrentProcess()) };
        let me = me.expect("IsWow64Process2 must answer for our own process");
        let expected = if cfg!(target_pointer_width = "64") { "x64" } else { "x86" };
        assert_eq!(machine_label(me), expected);
        assert!(unsafe { bitness_mismatch(GetCurrentProcess()) }.is_none());
    }

    #[test]
    fn the_native_machine_is_one_this_process_can_run_on() {
        // A 64-bit process runs only on a 64-bit system, which an x86 machine number would deny, and a
        // 32-bit one runs on any of the three.
        let native = native_machine().expect("IsWow64Process2 must answer for our own process");
        let possible: &[IMAGE_FILE_MACHINE] = if cfg!(target_pointer_width = "64") {
            &[IMAGE_FILE_MACHINE_AMD64, IMAGE_FILE_MACHINE_ARM64]
        } else {
            &[IMAGE_FILE_MACHINE_I386, IMAGE_FILE_MACHINE_AMD64, IMAGE_FILE_MACHINE_ARM64]
        };
        assert!(possible.iter().any(|m| m.0 == native), "machine {native:#06x}");
    }

    #[test]
    fn machine_labels_never_guess_at_an_unknown_machine() {
        assert_eq!(machine_label(IMAGE_FILE_MACHINE_I386.0), "x86");
        assert_eq!(machine_label(IMAGE_FILE_MACHINE_AMD64.0), "x64");
        assert_eq!(machine_label(IMAGE_FILE_MACHINE_ARM64.0), "arm64");
        assert_eq!(machine_label(0xBEEF), "an unrecognised machine");
    }

    /// The machine comes out of a PE header, and anything that is not one gives none.
    #[test]
    fn the_machine_is_read_from_a_pe_header() {
        use super::pe_machine;
        let own = std::fs::read(std::env::current_exe().expect("the test binary")).expect("readable");
        // SAFETY: the pseudo-handle of this process.
        let core = unsafe { super::process_machine(GetCurrentProcess()) }.expect("this process's machine");
        assert_eq!(pe_machine(&own), Some(core));
        assert_eq!(pe_machine(b"MZ"), None);
        assert_eq!(pe_machine(b"not a program at all, long enough to hold an offset........"), None);
        let mut header = vec![0u8; 0x48];
        header[..2].copy_from_slice(b"MZ");
        header[0x3C] = 0x40;
        header[0x40..0x44].copy_from_slice(b"PE\0\0");
        header[0x44..0x46].copy_from_slice(&0x14Cu16.to_le_bytes());
        assert_eq!(pe_machine(&header), Some(0x14C));
        // An offset that leads to anything but the PE signature is no header either: a 16-bit program
        // starts with MZ too, and its machine field would be two bytes of something else.
        header[0x40..0x44].copy_from_slice(b"NE\0\0");
        assert_eq!(pe_machine(&header), None, "a header without the PE signature was read");
        header[0x40..0x44].copy_from_slice(b"PE\0\0");
        header[0x3C] = 0xFF;
        assert_eq!(pe_machine(&header), None, "an offset past the bytes is no header");
    }
}
