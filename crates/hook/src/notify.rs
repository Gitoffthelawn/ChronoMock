//! Telling the program that its zone or its time changed: its C runtimes, which read the zone once and
//! keep it, and its windows.

use std::cell::Cell;
use std::ffi::c_void;

use chrono_ctl::{Cov, mark_zone_not_read_again};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
use windows::Win32::System::Threading::{GetCurrentProcessId, OpenThread, THREAD_SET_CONTEXT};
use windows::core::{PCSTR, s};

use crate::log;
use crate::flags::{read_flag, set_flag};
use crate::originals::NtQueueApcFn;

/// The shared C runtimes of Microsoft, whose time functions read the zone on their first call and keep it
/// (`__tzset` in the Universal CRT, Windows SDK 10.0.28000 `ucrt/time/tzset.cpp`). The start-up code of a
/// program's libraries runs before the hook (ADR-25), and one that asks for the time there leaves the runtime
/// with this machine's zone, whose daylight saving rules `localtime` then applies to the session's date
/// (ADR-27). Each one here was measured to keep the zone so and to take the session's after `_tzset`.
const SHARED_C_RUNTIMES: [PCSTR; 6] = [
    s!("ucrtbase.dll"),
    s!("ucrtbased.dll"),
    s!("msvcrt.dll"),
    s!("msvcr120.dll"),
    s!("msvcr110.dll"),
    s!("msvcr100.dll"),
];

thread_local! {
    /// Raised while the hook has the program's C runtimes read the zone again (`read_zone_again`), so the
    /// zone queries that makes are not counted as the program's (rule 4).
    static READING_ZONE_AGAIN: Cell<bool> = const { Cell::new(false) };
}

/// Whether this call of a zone channel is the hook's own, made by `read_zone_again`, and so not counted.
pub(crate) fn zone_read_again() -> bool {
    read_flag(&READING_ZONE_AGAIN) == Some(true)
}

/// Have the shared C runtimes the program has loaded read the zone again (ADR-27). Queued on the main
/// thread, which makes the call once the park lets it go and before the program's entry point, in the
/// program's own state of each runtime. Made here, under the loader lock, `_tzset` would wait for the
/// runtime's time lock, which a thread the start-up code started can hold while the system's
/// `GetTimeZoneInformation` waits for the loader lock to read the zone's names. With no shared runtime
/// loaded there is nothing to do. Without the main thread (a sandboxed process can be refused its own
/// thread) or the queue, the process's coverage slot says so, and the core warns (rule 4).
///
/// # Safety
/// Called from `install` only, once every detour is live, so the zone the runtimes read is the session's.
/// `cov`, when there is one, must be this process's live slot, and `main` the id `main_thread_id` gave.
pub(crate) unsafe fn refresh_c_runtime_zones(cov: Option<*mut Cov>, main: Option<u32>) { unsafe {
    if !SHARED_C_RUNTIMES.iter().any(|runtime| GetModuleHandleA(*runtime).is_ok()) {
        return;
    }
    let thread = main.and_then(|id| OpenThread(THREAD_SET_CONTEXT, false, id).ok());
    let queued = thread.is_some_and(|thread| {
        let queue = GetModuleHandleA(s!("ntdll.dll")).ok().and_then(|ntdll| GetProcAddress(ntdll, s!("NtQueueApcThread")));
        let queued = queue.is_some_and(|queue| {
            let queue = std::mem::transmute::<unsafe extern "system" fn() -> isize, NtQueueApcFn>(queue);
            let routine = read_zone_again as unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void);
            queue(thread, routine as *const c_void, std::ptr::null(), std::ptr::null(), std::ptr::null()) >= 0
        });
        let _ = CloseHandle(thread);
        queued
    });
    if !queued {
        log("[chrono_hook] the zone was not read again - a C runtime may keep the one it read before the hook");
        if let Some(c) = cov {
            mark_zone_not_read_again(c);
        }
    }
}}

/// Each shared C runtime the program has loaded reads the zone again through `_tzset`, which reads it
/// whether it was read before or not, from the zone channel: the session's while the session runs, this
/// machine's once the hook has let the program go (ADR-27). The call `refresh_c_runtime_zones` queues on
/// the main thread, with the three arguments the dispatcher passes and nothing in them, and the one the
/// watcher makes when it lets the program go. The library is pinned, so it is still here.
unsafe extern "system" fn read_zone_again(_: *mut c_void, _: *mut c_void, _: *mut c_void) { unsafe {
    let _own = set_flag(&READING_ZONE_AGAIN, true);
    for runtime in SHARED_C_RUNTIMES {
        if let Some(tzset) = GetModuleHandleA(runtime).ok().and_then(|module| GetProcAddress(module, s!("_tzset"))) {
            // `_tzset` takes nothing and returns nothing, in the C calling convention.
            std::mem::transmute::<unsafe extern "system" fn() -> isize, unsafe extern "C" fn()>(tzset)();
        }
    }
}}

/// The clock of a running program has changed under it: its C runtimes read the zone again (ADR-27), and
/// its windows are told the time changed (ADR-30). Once the hook has let the program go, and once it has
/// joined a program that was running already (ADR-40).
pub(crate) unsafe fn tell_running_program() { unsafe {
    read_zone_again(std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
    tell_windows_time_changed();
}}

/// `tell_running_program` on a thread of its own, for a program let go on a detour's path (`start_watcher`).
pub(crate) unsafe extern "system" fn tell_running_program_thread(_: *mut c_void) -> u32 { unsafe {
    tell_running_program();
    0
}}

/// `WM_TIMECHANGE` (winuser.h): the message a window gets when the time has changed.
const WM_TIMECHANGE: u32 = 0x001E;

/// `EnumWindows`, `GetWindowThreadProcessId` and `PostMessageW` as user32 exports them (winuser.h).
type EnumWindowsFn = unsafe extern "system" fn(unsafe extern "system" fn(*mut c_void, isize) -> i32, isize) -> i32;
type WindowOwnerFn = unsafe extern "system" fn(*mut c_void, *mut u32) -> u32;
type PostMessageFn = unsafe extern "system" fn(*mut c_void, u32, usize, isize) -> i32;

/// What `tell_window` needs for each window `EnumWindows` hands it.
struct TimeChange {
    pid: u32,
    owner: WindowOwnerFn,
    post: PostMessageFn,
}

/// Tell this process's own top-level windows that the time changed, as Windows does when its own clock is set:
/// when the session jumps to another date (ADR-36), and once the program is let go (ADR-30), when its wall is
/// back on the real clock and its zone channel answers with this machine's zone. A program that shows the date
/// or counts to one works it out again on that message. So does one that keeps its zone, as the
/// WebView2 browser does for the pages it runs. Measured 2026-11-17: the page of a WebView2 application that
/// outlived a session at +05:30 kept the borrowed `Asia/Calcutta` (ADR-26) after the session, and was on
/// this machine's zone 0.7 s after its browser got the message. Posted, never sent, so no window of the
/// program runs on this thread. Only through the user32 the program has already loaded: a program without
/// it has no window, and the hook never loads it itself.
pub(crate) unsafe fn tell_windows_time_changed() { unsafe {
    let Ok(user32) = GetModuleHandleA(s!("user32.dll")) else {
        return;
    };
    let (Some(each), Some(owner), Some(post)) = (
        GetProcAddress(user32, s!("EnumWindows")),
        GetProcAddress(user32, s!("GetWindowThreadProcessId")),
        GetProcAddress(user32, s!("PostMessageW")),
    ) else {
        return;
    };
    // SAFETY: the three exports have the signatures winuser.h gives them, which the three types copy.
    // `GetModuleHandleA` takes no reference to user32, so this relies on the program keeping the library it
    // loaded itself through the call, as `read_zone_again` relies on it for the C runtimes.
    let change = TimeChange {
        pid: GetCurrentProcessId(),
        owner: std::mem::transmute::<unsafe extern "system" fn() -> isize, WindowOwnerFn>(owner),
        post: std::mem::transmute::<unsafe extern "system" fn() -> isize, PostMessageFn>(post),
    };
    let each = std::mem::transmute::<unsafe extern "system" fn() -> isize, EnumWindowsFn>(each);
    each(tell_window, &raw const change as isize);
}}

/// One window `EnumWindows` hands `tell_windows_time_changed`: told the time changed when this process owns
/// it. Goes on to the next window either way.
unsafe extern "system" fn tell_window(window: *mut c_void, change: isize) -> i32 { unsafe {
    // SAFETY: `change` is the address of the `TimeChange` local `tell_windows_time_changed` hands
    // `EnumWindows`, which calls this before it returns, so the local is still there and only read.
    let change = &*(change as *const TimeChange);
    let mut pid = 0u32;
    (change.owner)(window, &raw mut pid);
    if pid == change.pid {
        (change.post)(window, WM_TIMECHANGE, 0, 0);
    }
    1
}}
