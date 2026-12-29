//! Who a process is: its executable, its command line, its parent, when it was created, and whether it
//! still runs.

use std::ffi::c_void;
use std::os::windows::io::AsRawHandle;

use chrono_ctl::command_line::{read_command_line, PROCESS_COMMAND_LINE_INFORMATION};
use windows::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED, FILETIME, HANDLE, WAIT_TIMEOUT};
use windows::Win32::Storage::FileSystem::GetLongPathNameW;
use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
use windows::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW, WaitForSingleObject,
};
use windows::core::{PCWSTR, PWSTR, s};

use crate::access::open_process;
use crate::launch::to_wide;

/// A process this session's family spawned and the hook did not follow into: it ran on the real
/// clock for as long as it lived, whatever it read. `image` is the executable's file name and
/// `command_line` what it was started with, both when the child was still there to ask and `None`
/// when it had already gone. The command line is raw text from the target's world - the core reads
/// the one token it needs out of it and never forwards the rest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UncoveredChild {
    pub pid: u32,
    pub parent_pid: u32,
    pub image: Option<String>,
    pub command_line: Option<String>,
}

/// A process nothing reported, named the way the hook's own unfollowed children are: its image and
/// command line as they stand now, `None` for whatever a process that has gone will not say. The
/// session names the processes of an elevated WebView2 host's engine this way, because the hook never
/// saw them start (docs/09 section 12.19).
pub fn name_unhooked(pid: u32, parent_pid: u32) -> UncoveredChild {
    let (image, command_line) = describe_process(pid);
    UncoveredChild { pid, parent_pid, image, command_line }
}

/// The file name of a running process's executable and its command line, or `(None, None)` when
/// the process cannot be opened - which is the ordinary outcome for a child that has already exited,
/// and the honest one for a process this user's token may not query. Limited-information access is
/// enough for both and is granted for a lower-integrity child (a sandboxed renderer) by a
/// medium-integrity parent. One open for the two questions, because the answers describe the same
/// instant: a child found alive for its name is asked for its command line in the same breath.
pub(crate) fn describe_process(pid: u32) -> (Option<String>, Option<String>) {
    unsafe {
        let Ok(process) = open_process(pid, PROCESS_QUERY_LIMITED_INFORMATION) else {
            return (None, None);
        };
        let h = HANDLE(process.as_raw_handle());
        (image_name_of(h), command_line_of(h))
    }
}

/// # Safety
/// `h` must be an open process handle with at least limited query access.
pub(crate) unsafe fn image_name_of(h: HANDLE) -> Option<String> { unsafe {
    let full = image_path_of(h)?;
    let name = full.rsplit(['\\', '/']).next().unwrap_or(&full);
    Some(name.to_string())
}}

/// The full path of a process's executable, with no short (8.3) name in it: two processes of one file
/// give one path, however each was started.
///
/// # Safety
/// `h` must be an open process handle with at least limited query access.
pub(crate) unsafe fn image_path_of(h: HANDLE) -> Option<String> { unsafe {
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    QueryFullProcessImageNameW(h, PROCESS_NAME_FORMAT(0), PWSTR(buf.as_mut_ptr()), &mut len).ok()?;
    let path = String::from_utf16_lossy(&buf[..len as usize]);
    Some(without_short_names(&path).unwrap_or(path))
}}

/// `path` with every short (8.3) name in it written out. Windows gives the path of a process the way its
/// program was named at the start, links followed and short names left as they were (measured 2026-12-23
/// in a temporary folder named `RUNNER~1`). `None` when the disk cannot be asked, or the file is gone.
fn without_short_names(path: &str) -> Option<String> {
    let given = to_wide(path);
    let mut long = vec![0u16; given.len().max(512)];
    loop {
        // SAFETY: the string is NUL-terminated and the buffer goes with its length. The call writes at most
        // that much, and answers the length it wrote or, when that is more, the room it needs.
        let length = unsafe { GetLongPathNameW(PCWSTR(given.as_ptr()), Some(&mut long)) } as usize;
        match length {
            0 => return None,
            _ if length < long.len() => return Some(String::from_utf16_lossy(&long[..length])),
            _ => long.resize(length + 1, 0),
        }
    }
}

/// `NtQueryInformationProcess` as ntdll exports it. Resolved by name at the call, like the hook
/// resolves the Nt entry points it detours: the function is documented, the information class used
/// below is not, and a build must not fail on either.
pub(crate) type NtQueryInformationProcessFn =
    unsafe extern "system" fn(HANDLE, u32, *mut c_void, u32, *mut u32) -> i32;

/// The command line the process was started with, or `None` when the system will not say
/// ([`read_command_line`]).
///
/// # Safety
/// `h` must be an open process handle with at least limited query access.
pub(crate) unsafe fn command_line_of(h: HANDLE) -> Option<String> { unsafe {
    let ntdll = GetModuleHandleA(s!("ntdll.dll")).ok()?;
    let entry = GetProcAddress(ntdll, s!("NtQueryInformationProcess"))?;
    let query: NtQueryInformationProcessFn = std::mem::transmute(entry);
    let mut returned: u32 = 0;
    let units = read_command_line(|block, size| query(h, PROCESS_COMMAND_LINE_INFORMATION, block, size, &mut returned))?;
    Some(String::from_utf16_lossy(&units))
}}

/// `PROCESS_BASIC_INFORMATION` as Microsoft Learn lays it out for `NtQueryInformationProcess` with
/// `ProcessBasicInformation` (class 0): `InheritedFromUniqueProcessId` is the parent process.
#[repr(C)]
struct ProcessBasicInformation {
    exit_status: i32,
    peb_base_address: *mut c_void,
    affinity_mask: usize,
    base_priority: i32,
    unique_process_id: usize,
    inherited_from_unique_process_id: usize,
}

/// The pid of the process that started `pid` - its declared parent - or `None` when it cannot be
/// asked (the process is gone, or does not grant even a limited query). One open and one query, with
/// no snapshot of the system's processes: a question asked of one process, about one process.
pub fn process_parent(pid: u32) -> Option<u32> {
    // SAFETY: the handle is closed on every path out, the entry point is checked before it is called,
    // and the buffer is the structure the information class writes, at its own size.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let parent = parent_of(process);
        let _ = CloseHandle(process);
        parent
    }
}

/// # Safety
/// `h` must be an open process handle with at least limited query access.
pub(crate) unsafe fn parent_of(h: HANDLE) -> Option<u32> { unsafe {
    let ntdll = GetModuleHandleA(s!("ntdll.dll")).ok()?;
    let entry = GetProcAddress(ntdll, s!("NtQueryInformationProcess"))?;
    let query: NtQueryInformationProcessFn = std::mem::transmute(entry);
    let mut info = std::mem::MaybeUninit::<ProcessBasicInformation>::zeroed();
    let size = std::mem::size_of::<ProcessBasicInformation>() as u32;
    let mut returned = 0u32;
    if query(h, 0, info.as_mut_ptr().cast(), size, &mut returned) < 0 {
        return None;
    }
    u32::try_from(info.assume_init().inherited_from_unique_process_id).ok()
}}

/// Whether a process with this pid is still running. "Already signalled" means gone, and so does a pid
/// nothing answers to. A process that refuses the open is running: it exists and will not let this one
/// wait on it - one that runs as administrator, or as another user (R5-P24). It used to read as gone,
/// so the orphan sweep removed the profile of a live elevated session and a session took an elevated
/// member of its family for ended. PID reuse is a hazard in the usual direction: a recycled pid reads
/// as alive, so a caller deciding whether to clean something up errs toward leaving it - never toward
/// destroying something that belongs to a live process. The mechanism layer owns this because it is
/// the only layer that touches the OS (docs/07), so the CDP driver in `cli` borrows it rather than
/// growing its own Win32 dependency.
pub fn process_is_alive(pid: u32) -> bool {
    unsafe {
        match OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            Ok(h) => {
                let alive = WaitForSingleObject(h, 0) == WAIT_TIMEOUT;
                let _ = CloseHandle(h);
                alive
            }
            Err(e) => open_error_means_alive(e.code()),
        }
    }
}

/// What a process that cannot be opened is taken for. "Access denied" means it exists and will not
/// answer, so it is alive: the question decides whether to delete something, and a guess must never
/// destroy what a live session owns. Any other failure is a pid nothing answers to. The one rule for
/// every such question in this crate - `policy_value` asks it too (R5-P24).
pub(crate) fn open_error_means_alive(code: windows::core::HRESULT) -> bool {
    code == ERROR_ACCESS_DENIED.to_hresult()
}

/// When the process behind `handle` was created, as one FILETIME number, or `None` when the handle
/// does not allow the question (it needs `PROCESS_QUERY_LIMITED_INFORMATION`). The system time at
/// creation, unaffected by later changes to the system clock (MS Learn, `GetProcessTimes` and
/// `PsGetProcessCreateTimeQuadPart`), which is what makes it a process's identity next to a pid that
/// the system recycles.
///
/// # Safety
/// `handle` must be a process handle, or the pseudo-handle of this process.
pub(crate) unsafe fn process_created(handle: HANDLE) -> Option<u64> { unsafe {
    let (mut created, mut exited, mut kernel, mut user) =
        (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user).ok()?;
    Some(((created.dwHighDateTime as u64) << 32) | created.dwLowDateTime as u64)
}}

/// When the process `pid` was created, which with the pid names it for good. `None` when it has ended or may
/// not be asked.
pub fn process_created_at(pid: u32) -> Option<u64> {
    // SAFETY: the handle is this function's own and lives through the question.
    unsafe {
        let process = open_process(pid, PROCESS_QUERY_LIMITED_INFORMATION).ok()?;
        process_created(HANDLE(process.as_raw_handle()))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Whether a process is gone within five seconds - ending a job is the kernel's to schedule.
    pub(crate) fn gone_soon(pid: u32) -> bool {
        (0..50).any(|_| {
            let gone = !process_is_alive(pid);
            if !gone {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            gone
        })
    }

    /// A drive can be set to keep no short names. The short form is then the long one, and this shows nothing
    /// there: `tests/started_outside.rs` runs in a folder with a short name on the runners of CI.
    #[test]
    fn a_short_name_is_written_out() {
        use windows::Win32::Storage::FileSystem::GetShortPathNameW;
        let folder = std::env::temp_dir().join(format!("chrono a folder with a long name {}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("a folder of the test's own");
        let long = without_short_names(&folder.to_string_lossy()).expect("the folder is there");
        let mut short = [0u16; 1024];
        let given = to_wide(&long);
        // SAFETY: the string is NUL-terminated and the buffer goes with its length.
        let length = unsafe { GetShortPathNameW(PCWSTR(given.as_ptr()), Some(&mut short)) } as usize;
        let short = String::from_utf16_lossy(&short[..length]);
        let written_out = without_short_names(&short);
        std::fs::remove_dir(&folder).expect("the test's folder goes");
        assert!(long.ends_with(&*folder.file_name().expect("it has a name").to_string_lossy()), "{long}");
        assert_eq!(written_out.as_deref(), Some(&*long), "from {short}");
        assert_eq!(without_short_names(&short), None, "a folder that is gone");
    }

    /// A process started here names this one as its parent, and a pid nobody holds names none.
    #[test]
    fn a_process_names_the_one_that_started_it_as_its_parent() {
        let system_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let path = format!(r"{system_root}\System32\PING.EXE");
        let args = ["-n".to_string(), "30".into(), "127.0.0.1".into()];
        let target = crate::Target { path: &path, args: &args, cwd: None, env: &[], stdio: crate::TargetStdio::Discarded, script: Default::default() };
        let child = crate::launch_plain(&target).expect("ping launches");
        assert_eq!(super::process_parent(child.pid), Some(std::process::id()));
        assert_eq!(super::process_parent(u32::MAX - 5), None);
    }

    /// This thread without the debug privilege, until dropped: an elevated shell enables it, and a
    /// thread that holds it opens any process whatever its DACL. A copy of the process token on this
    /// thread alone, so the tests running beside it keep theirs.
    struct NoDebugPrivilege(HANDLE);

    impl NoDebugPrivilege {
        fn on_this_thread() -> NoDebugPrivilege {
            use windows::Win32::Foundation::LUID;
            use windows::Win32::Security::{
                AdjustTokenPrivileges, ImpersonateSelf, LookupPrivilegeValueW, SecurityImpersonation, LUID_AND_ATTRIBUTES,
                SE_DEBUG_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_PRIVILEGES_ATTRIBUTES, TOKEN_QUERY,
            };
            use windows::Win32::System::Threading::{GetCurrentThread, OpenThreadToken};
            let mut luid = LUID::default();
            // SAFETY: every out-parameter is a local of this frame or the guard's own handle. The guard
            // exists from the moment the thread impersonates, so a call that fails after it - and
            // panics the test - still sends the thread back to the process token and closes the handle
            // (CodeRabbit on #110).
            unsafe {
                ImpersonateSelf(SecurityImpersonation).expect("a token of this thread's own");
                let mut guard = NoDebugPrivilege(HANDLE::default());
                OpenThreadToken(GetCurrentThread(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, true, &mut guard.0).expect("that token");
                LookupPrivilegeValueW(None, SE_DEBUG_NAME, &mut luid).expect("the debug privilege's id");
                let off = TOKEN_PRIVILEGES {
                    PrivilegeCount: 1,
                    Privileges: [LUID_AND_ATTRIBUTES { Luid: luid, Attributes: TOKEN_PRIVILEGES_ATTRIBUTES(0) }],
                };
                AdjustTokenPrivileges(guard.0, false, Some(&off), 0, None, None).expect("the privilege switched off");
                guard
            }
        }
    }

    impl Drop for NoDebugPrivilege {
        fn drop(&mut self) {
            // SAFETY: the thread goes back to the process token, then the copy's handle, when there is
            // one, is closed once.
            unsafe {
                let _ = windows::Win32::Security::RevertToSelf();
                if !self.0.is_invalid() {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    /// A process that cannot be opened is alive only when access was denied: it exists and will not say.
    /// Any other failure is a pid nothing answers to.
    #[test]
    fn a_process_that_will_not_answer_is_alive_and_one_that_does_not_exist_is_not() {
        use windows::Win32::Foundation::{ERROR_INVALID_PARAMETER, ERROR_NOT_FOUND};
        assert!(open_error_means_alive(ERROR_ACCESS_DENIED.to_hresult()));
        assert!(!open_error_means_alive(ERROR_INVALID_PARAMETER.to_hresult()), "what OpenProcess says for a pid nobody has");
        assert!(!open_error_means_alive(ERROR_NOT_FOUND.to_hresult()));
    }

    /// R5-P24: a process that refuses to be opened is running, not gone. The child here is started
    /// with an empty DACL, so nobody without the debug privilege enabled may open it - the shape of an
    /// elevated or another user's process seen from an ordinary one. The open was taken for "gone",
    /// which removed the profile of a live elevated Chromium session and ended a session's watch on an
    /// elevated member of its family. The handle `CreateProcessW` hands back keeps full access, so the
    /// test ends its own child.
    #[test]
    fn a_process_that_refuses_to_be_opened_is_alive_until_it_ends() {
        use windows::core::{PCWSTR, PWSTR};
        use windows::Win32::Security::{
            InitializeAcl, InitializeSecurityDescriptor, SetSecurityDescriptorDacl, ACL, ACL_REVISION, PSECURITY_DESCRIPTOR,
            SECURITY_ATTRIBUTES, SECURITY_DESCRIPTOR,
        };
        use windows::Win32::System::SystemServices::SECURITY_DESCRIPTOR_REVISION;
        use windows::Win32::System::Threading::{
            CreateProcessW, TerminateProcess, CREATE_NO_WINDOW, PROCESS_INFORMATION, STARTUPINFOW,
        };

        let system_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
        let app: Vec<u16> = format!(r"{system_root}\System32\PING.EXE").encode_utf16().chain([0]).collect();
        let mut line: Vec<u16> = "PING.EXE -n 30 127.0.0.1".encode_utf16().chain([0]).collect();
        let mut acl = ACL::default();
        let mut sd = SECURITY_DESCRIPTOR::default();
        let mut pi = PROCESS_INFORMATION::default();
        // SAFETY: the descriptor and the empty ACL live on this frame for the whole call, the ACL is
        // given its own size, and the process handles are closed below on every path that has them.
        unsafe {
            InitializeAcl(&mut acl, std::mem::size_of::<ACL>() as u32, ACL_REVISION).expect("an empty ACL");
            let psd = PSECURITY_DESCRIPTOR(std::ptr::from_mut(&mut sd).cast());
            InitializeSecurityDescriptor(psd, SECURITY_DESCRIPTOR_REVISION).expect("a security descriptor");
            SetSecurityDescriptorDacl(psd, true, Some(&acl), false).expect("the empty DACL set on it");
            let sa = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: psd.0,
                bInheritHandle: false.into(),
            };
            let si = STARTUPINFOW { cb: std::mem::size_of::<STARTUPINFOW>() as u32, ..Default::default() };
            CreateProcessW(PCWSTR(app.as_ptr()), Some(PWSTR(line.as_mut_ptr())), Some(&sa), None, false, CREATE_NO_WINDOW, None, PCWSTR::null(), &si, &mut pi)
                .expect("ping starts");
            let _ordinary = NoDebugPrivilege::on_this_thread();
            let opened = OpenProcess(PROCESS_SYNCHRONIZE, false, pi.dwProcessId);
            let refused = match opened {
                Ok(h) => {
                    let _ = CloseHandle(h);
                    false
                }
                Err(_) => true,
            };
            let alive_while_running = super::process_is_alive(pi.dwProcessId);
            let _ = TerminateProcess(pi.hProcess, 1);
            let _ = WaitForSingleObject(pi.hProcess, 5_000);
            // The process object, and its empty DACL, lives as long as a handle to it does - the console
            // host of a console program holds one for a moment after the end - and the pid is free once
            // the last one closes. Until then the refusal reads as running, the safe side.
            let _ = CloseHandle(pi.hThread);
            let _ = CloseHandle(pi.hProcess);
            let alive_after = !gone_soon(pi.dwProcessId);
            assert!(refused, "the empty DACL must refuse the open, or this test proves nothing");
            assert!(alive_while_running, "a process that refuses the open is running, not gone");
            assert!(!alive_after, "and once it has ended it is gone");
        }
    }
}
