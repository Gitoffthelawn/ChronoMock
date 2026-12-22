//! Loading the hook into the suspended target, and what went wrong when it would not load.

use std::ffi::c_void;
use std::time::Instant;

use chrono_ctl::{Ctl, find_pid_slot};
use chrono_ctl::inject::{budget_left_ms, INJECT_TIMEOUT_MS};
use windows::Win32::Foundation::{CloseHandle, GetLastError, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::System::Diagnostics::Debug::WriteProcessMemory;
use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
use windows::Win32::System::Memory::{
    MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAllocEx, VirtualFreeEx,
};
use windows::Win32::System::Threading::{
    CreateRemoteThread, GetCurrentProcess, GetExitCodeProcess, GetExitCodeThread, LPTHREAD_START_ROUTINE,
    ResumeThread, WaitForSingleObject,
};
use windows::core::s;

use crate::{loader, park};
use crate::failure::{win32_detail, win32_reason, PrepareError};
use crate::identity::process_created;
use crate::machine::{machine_label, pe_machine, process_machine};

/// Let the target's main thread start the process and park before its entry point, then inject the hook
/// (ADR-25), with Windows's error window off while the target starts and loads, and back the way the
/// target inherited it before its entry point (R4-S6, `loader::QuietLoader`). On `Ok` the target waits
/// parked for the caller to release it. On `Err` the caller ends the target, which has not reached its
/// entry point, so the mode is not given back on that road.
///
/// The start and the load share one budget, `INJECT_TIMEOUT_MS` (`budget_left_ms`): nothing reaches the
/// client while the core waits for either, and its watchdog counts them as one silence.
///
/// # Safety
/// `hproc` and `hthread` must be the handles `CreateProcessW` gave for a target of this process's bitness,
/// created suspended and never resumed, both still open, `dll_wide` a path ended by a zero, and `session`
/// the live block this core wrote and the target's pid.
pub(crate) unsafe fn inject(
    hproc: HANDLE,
    hthread: HANDLE,
    dll_wide: &[u16],
    session: (*const Ctl, u32),
) -> Result<park::Parking, PrepareError> { unsafe {
    let quiet = loader::QuietLoader::begin(hproc);
    let began = Instant::now();
    let parking = start_and_park(hproc, hthread)?;
    let spent = u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX);
    let Some(limit_ms) = budget_left_ms(spent) else {
        return Err(PrepareError::Inject(format!(
            "the target's start used all of the {INJECT_TIMEOUT_MS} ms allowed for starting it and loading the hook, \
             so the hook was not loaded - a library's start-up code is slow, or waiting"
        )));
    };
    load_hook(hproc, dll_wide, limit_ms, session)?;
    if let Some(quiet) = quiet {
        quiet.end().map_err(PrepareError::Inject)?;
    }
    Ok(parking)
}}

/// Resume the target's main thread with the park put on it, and wait until it has started the process
/// and parked before the entry point (ADR-25). A target its loader ends during the start - a missing or
/// refusing import - is named by the loader's status, as before the park (R4-S6).
///
/// # Safety
/// As `inject`: the creator's handles to a target of this process's bitness, created suspended and never
/// resumed.
unsafe fn start_and_park(hproc: HANDLE, hthread: HANDLE) -> Result<park::Parking, PrepareError> { unsafe {
    let parking = park::Parking::put_on(hproc, hthread).map_err(PrepareError::Inject)?;
    // ResumeThread returns the thread's previous suspend count, or u32::MAX (-1) on failure.
    if ResumeThread(hthread) == u32::MAX {
        return Err(PrepareError::Inject(win32_detail(
            "ResumeThread",
            &windows::core::Error::from_thread(),
        )));
    }
    match parking.wait(hproc, INJECT_TIMEOUT_MS) {
        park::Park::Parked => Ok(parking),
        park::Park::TargetEnded(code) => Err(PrepareError::EndedLoading(code)),
        park::Park::TargetEndedUnread => Err(PrepareError::Inject(
            "the target ended while Windows was starting it, and its exit code could not be read".into(),
        )),
        park::Park::TimedOut => Err(PrepareError::Inject(format!(
            "the target's start did not finish within the {INJECT_TIMEOUT_MS} ms allowed for starting it and \
             loading the hook - a library's start-up code is waiting, or a loader lock"
        ))),
        park::Park::WaitFailed => Err(PrepareError::Inject("waiting for the target's start failed".into())),
    }
}}

/// Manual LoadLibrary injection: write the DLL path into the target, whose main thread has started the
/// process and is parked before its entry point (ADR-25), and run `LoadLibraryW` there on a remote
/// thread, waiting for it at most `limit_ms` - what the target's start left of the injection's budget.
/// Returns `Err` on any failure, INCLUDING a `LoadLibraryW` that returned NULL in the target - the caller
/// then terminates the still-parked target rather than let an unhooked process run reading real time
/// (H-2) - and a target that ended before the hook got its turn (R4-S6). A remote thread that did not
/// end in time is an `Err` too, also when the target signed in to the session (`session`, the block and
/// the target's pid) and only the thread's end is stuck: whatever holds it may hold the loader lock, and
/// the program would stop at the first thing it loads or the first thread it starts or ends.
unsafe fn load_hook(hproc: HANDLE, dll_wide: &[u16], limit_ms: u32, session: (*const Ctl, u32)) -> Result<(), PrepareError> { unsafe {
    let bytes = dll_wide.len() * 2;
    let remote = VirtualAllocEx(hproc, None, bytes, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
    if remote.is_null() {
        return Err(PrepareError::Inject(win32_detail("VirtualAllocEx", &windows::core::Error::from_thread())));
    }
    // Free the remote page on EVERY failure below, not just the write error (L-6). The target is still
    // alive here (the caller terminates it on `Err`), so an un-freed page would leak in its address space.
    let fail = |msg: String| -> PrepareError {
        let _ = VirtualFreeEx(hproc, remote, 0, MEM_RELEASE);
        PrepareError::Inject(msg)
    };
    if let Err(e) = WriteProcessMemory(hproc, remote, dll_wide.as_ptr() as *const c_void, bytes, None) {
        return Err(fail(win32_detail("WriteProcessMemory", &e)));
    }
    let k32 = match GetModuleHandleA(s!("kernel32.dll")) {
        Ok(h) => h,
        Err(e) => return Err(fail(win32_detail("GetModuleHandleA", &e))),
    };
    let loadlib = match GetProcAddress(k32, s!("LoadLibraryW")) {
        Some(f) => f,
        None => return Err(fail("no LoadLibraryW export".into())),
    };
    let start: LPTHREAD_START_ROUTINE = Some(std::mem::transmute::<
        unsafe extern "system" fn() -> isize,
        unsafe extern "system" fn(*mut c_void) -> u32,
    >(loadlib));
    let hthread = match CreateRemoteThread(hproc, None, 0, start, Some(remote as *const c_void), 0, None) {
        Ok(h) => h,
        Err(e) => return Err(fail(win32_detail("CreateRemoteThread", &e))),
    };

    // Bounded wait (M-1): a hung DllMain (loader lock) must not hang prepare forever. The thread alone is
    // enough to wait on: a target that ends takes its threads with it, so the thread is signalled no
    // later than the process.
    let waited = WaitForSingleObject(hthread, limit_ms);
    let wait_error = GetLastError();
    let wait = match waited {
        WAIT_OBJECT_0 => loader::Wait::ThreadDone,
        WAIT_TIMEOUT => loader::Wait::TimedOut,
        _ => loader::Wait::Failed,
    };
    // Signalled first, then the code: read the other way round, a target that ends between the two
    // reads would be a signalled process with the code of a live one.
    let signalled = WaitForSingleObject(hproc, 0) == WAIT_OBJECT_0;
    let mut process_code: u32 = 0;
    let process = loader::ProcessAfter {
        signalled,
        code: GetExitCodeProcess(hproc, &mut process_code).is_ok().then_some(process_code),
    };
    // Only a finished thread's code is a result - a running one reads 259.
    let mut thread_code: u32 = 0;
    let thread_code = (wait == loader::Wait::ThreadDone && GetExitCodeThread(hthread, &mut thread_code).is_ok())
        .then_some(thread_code);
    let (ctl, pid) = session;
    let outcome = loader::signed_in_after_all(loader::outcome(wait, process, thread_code), || {
        find_pid_slot(ctl, pid, process_created(hproc)).is_some()
    });
    if loader::page_released_safely(outcome) {
        let _ = VirtualFreeEx(hproc, remote, 0, MEM_RELEASE);
    }
    let _ = CloseHandle(hthread);

    match outcome {
        loader::Outcome::Loaded => Ok(()),
        // Two causes give the same NULL since R4-D18: the library did not load, or it loaded, found a
        // control block it could not confirm as this live session's, and unloaded itself. The target
        // keeps the loader's reason to itself, so the two this side can establish are asked here, on
        // this path only (R5-D3): a file the core cannot open, and a file built for another machine.
        loader::Outcome::LibraryNotLoaded => Err(PrepareError::Inject(match hook_library_problem(dll_wide) {
            Some(problem) => format!("LoadLibraryW returned NULL in the target - {problem}"),
            None => "LoadLibraryW returned NULL in the target (the hook DLL failed to load, or would not join a \
                     session it could not confirm)"
                .into(),
        })),
        loader::Outcome::TargetEnded(code) => Err(PrepareError::EndedLoading(code)),
        loader::Outcome::TargetEndedUnread => Err(PrepareError::Inject(
            "the target ended while Windows was loading it, and its exit code could not be read".into(),
        )),
        loader::Outcome::TimedOut => Err(PrepareError::Inject(format!(
            "the hook did not load within the {limit_ms} ms left of the {INJECT_TIMEOUT_MS} ms allowed for \
             starting the target and loading the hook - the target's loading is stuck (a library's start-up \
             code waiting, or a loader lock)"
        ))),
        loader::Outcome::ThreadEndStuck => Err(PrepareError::Inject(format!(
            "the hook loaded and joined the session, but the thread that loaded it did not end within the \
             {limit_ms} ms left of the {INJECT_TIMEOUT_MS} ms allowed for starting the target and loading the \
             hook, so the target was closed before it ran its own code - code the target runs whenever a \
             thread ends, in one of its libraries or in the program itself, is waiting or holding a lock"
        ))),
        loader::Outcome::WaitFailed => Err(PrepareError::Inject(win32_detail(
            "waiting for the remote LoadLibraryW thread",
            &windows::core::Error::from_hresult(wait_error.to_hresult()),
        ))),
    }
}}

/// What this side can establish about a hook library `LoadLibraryW` would not load in the target: that
/// the core cannot open it either (removed, blocked by antivirus, access denied), or that it is built
/// for another machine than this core and its target run as - a package with mixed files. `None` when
/// neither holds, and the plain message stands.
fn hook_library_problem(dll_wide: &[u16]) -> Option<String> {
    use std::io::Read;
    use std::os::windows::ffi::OsStringExt;
    let path = std::ffi::OsString::from_wide(dll_wide.strip_suffix(&[0]).unwrap_or(dll_wide));
    let mut header = [0u8; 1024];
    let read = std::fs::File::open(&path).and_then(|mut file| file.read(&mut header));
    let read = match read {
        Ok(n) => n,
        Err(e) => {
            let code = e.raw_os_error().unwrap_or(0) as u32;
            let error = windows::core::Error::from_hresult(windows::Win32::Foundation::WIN32_ERROR(code).to_hresult());
            return Some(format!("the hook library could not be opened{}", win32_reason(&error)));
        }
    };
    let library = pe_machine(&header[..read])?;
    // SAFETY: the pseudo-handle of this process.
    let core = unsafe { process_machine(GetCurrentProcess()) }?;
    (library != core).then(|| {
        format!(
            "the hook library is built for {}, but this core runs as {} - the files of the package are mixed",
            machine_label(library),
            machine_label(core)
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::SystemInformation::{IMAGE_FILE_MACHINE_AMD64, IMAGE_FILE_MACHINE_I386};


    /// A hook library `LoadLibraryW` would not load is examined this side (R5-D3): a file the core
    /// cannot open is named with its reason, one built for another machine is called a mixed package,
    /// and a library that is fine leaves the plain message standing.
    #[test]
    fn a_hook_library_that_would_not_load_is_examined() {
        use super::hook_library_problem;
        use crate::launch::to_wide;
        let dir = std::env::temp_dir().join(format!("chrono-hooklib-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a folder");

        let missing = dir.join("absent.dll");
        let said = hook_library_problem(&to_wide(&missing.to_string_lossy())).expect("a missing file is a problem");
        assert_eq!(said, "the hook library could not be opened - the file does not exist (0x80070002)");

        // SAFETY: the pseudo-handle of this process.
        let core = unsafe { super::process_machine(GetCurrentProcess()) }.expect("this process's machine");
        let other: u16 = if core == IMAGE_FILE_MACHINE_I386.0 { IMAGE_FILE_MACHINE_AMD64.0 } else { IMAGE_FILE_MACHINE_I386.0 };
        let mut header = vec![0u8; 0x48];
        header[..2].copy_from_slice(b"MZ");
        header[0x3C] = 0x40;
        header[0x40..0x44].copy_from_slice(b"PE\0\0");
        header[0x44..0x46].copy_from_slice(&other.to_le_bytes());
        let foreign = dir.join("foreign.dll");
        std::fs::write(&foreign, &header).expect("written");
        let said = hook_library_problem(&to_wide(&foreign.to_string_lossy())).expect("another machine is a problem");
        assert!(said.contains("the files of the package are mixed"), "{said}");

        let own = std::env::current_exe().expect("the test binary");
        assert_eq!(hook_library_problem(&to_wide(&own.to_string_lossy())), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
