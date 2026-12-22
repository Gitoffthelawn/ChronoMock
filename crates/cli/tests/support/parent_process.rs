//! The process that started this one, for probes that end the core.
//!
//! Included by each test file that needs it, so a helper no test calls shows up as dead code there.

use std::ffi::c_void;

/// `PROCESS_BASIC_INFORMATION`. The two 32-bit fields are pointer-wide here because the structure pads
/// them to that on 64-bit Windows, and on 32-bit a pointer is 32 bits anyway, so one layout serves both.
#[repr(C)]
#[derive(Default)]
struct BasicInformation {
    exit_status: isize,
    peb: usize,
    affinity: usize,
    base_priority: isize,
    pid: usize,
    parent_pid: usize,
}

#[cfg_attr(target_arch = "x86", link(name = "ntdll", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "ntdll", kind = "raw-dylib"))]
unsafe extern "system" {
    fn NtQueryInformationProcess(
        process: *mut c_void,
        class: u32,
        information: *mut c_void,
        length: u32,
        returned: *mut u32,
    ) -> i32;
}

#[cfg_attr(target_arch = "x86", link(name = "kernel32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "kernel32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn GetCurrentProcess() -> *mut c_void;
}

/// The pid of the process that started this one, when Windows says it.
pub(crate) fn parent_pid() -> Option<u32> {
    let mut info = BasicInformation::default();
    // SAFETY: class 0 is ProcessBasicInformation, and the buffer is that structure at its own size.
    let status = unsafe {
        NtQueryInformationProcess(
            GetCurrentProcess(),
            0,
            (&raw mut info).cast(),
            size_of::<BasicInformation>() as u32,
            std::ptr::null_mut(),
        )
    };
    if status != 0 {
        return None;
    }
    u32::try_from(info.parent_pid).ok()
}
