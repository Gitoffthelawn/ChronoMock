//! The start of a WebView2 browser by this process: the switches the session asks for are written on its
//! command line, because that is the one place the application cannot lose them (ADR-33).

use chrono_ctl::command_line::{read_command_line, COMMAND_LINE_MAX, PROCESS_COMMAND_LINE_INFORMATION};
use chrono_ctl::engine::{asks_for_debugging, data_folder, is_webview2_browser, names_browser, same_folder, EngineAsk};
use chrono_ctl::{mark_engine_already_running, mark_engine_given_switches, read_engine_ask};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::core::s;

use crate::block::{ctl_ptr, live_cov};
use crate::log;
use crate::watch::session_over;

/// The command line to start this process with instead of `cmd`, when it is a WebView2 browser whose line
/// lacks a switch of a session. `None` for every other start - the caller's own line then goes on
/// untouched - and for a line that would grow past what a process can be started with: the engine starts
/// without the switch, its pages are not reached, and the report says so.
///
/// Asked after the session has ended as well. Nothing is asked of a browser then, but one the session
/// started may still run, and WebView2 opens a page in it only for a line with the same switches.
///
/// The switches go at the END. Ahead of the engine's own they would have to be put after the program's
/// name, and a name with spaces and no quotes cannot be told from its arguments.
///
/// # Safety
/// `app` and `cmd` are the parameters of a process creation call: each null or a NUL-terminated string.
pub(crate) unsafe fn webview2_line(app: *const u16, cmd: *const u16) -> Option<Vec<u16>> { unsafe {
    let line = text(cmd)?;
    if !is_webview2_browser(text(app), line) {
        return None;
    }
    let ask = ctl_ptr().filter(|_| !session_over()).map_or_else(EngineAsk::default, |ctl| read_engine_ask(ctl));
    let running = data_folder(line).and_then(|folder| running_browser(folder));
    if ask.open_port
        && running.as_deref().is_some_and(|running| !asks_for_debugging(running))
        && let Some(cov) = live_cov()
    {
        mark_engine_already_running(cov);
    }
    let mut switches = ask.to_write(line, running.as_deref()).peekable();
    switches.peek()?;
    let mut out = line.to_vec();
    for switch in switches {
        out.push(u16::from(b' '));
        out.extend(switch.encode_utf16());
    }
    out.push(0);
    if out.len() > COMMAND_LINE_MAX {
        log("[chrono_hook] a WebView2 command line has no room for the session's switches - its pages are not reached");
        return None;
    }
    if let Some(cov) = live_cov() {
        mark_engine_given_switches(cov);
    }
    Some(out)
}}

/// The command line of the WebView2 browser already running for a data folder, when there is one. A browser
/// this user may not ask about is taken for none, as is a process list the system will not give: the line is
/// then written as for a browser that starts afresh.
unsafe fn running_browser(folder: &[u16]) -> Option<Vec<u16>> { unsafe {
    let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
    let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    let mut step = Process32FirstW(snapshot, &mut entry);
    let mut found = None;
    while step.is_ok() && found.is_none() {
        let name = entry.szExeFile.split(|&unit| unit == 0).next().unwrap_or(&[]);
        if names_browser(name) {
            found = command_line_of(entry.th32ProcessID)
                .filter(|line| is_webview2_browser(None, line) && data_folder(line).is_some_and(|its| same_folder(its, folder)));
        }
        step = Process32NextW(snapshot, &mut entry);
    }
    let _ = CloseHandle(snapshot);
    found
}}

/// `NtQueryInformationProcess` as ntdll exports it, resolved by name like the entry points the hook detours.
type NtQueryInformationProcessFn = unsafe extern "system" fn(HANDLE, u32, *mut core::ffi::c_void, u32, *mut u32) -> i32;

unsafe fn command_line_of(pid: u32) -> Option<Vec<u16>> { unsafe {
    let ntdll = GetModuleHandleA(s!("ntdll.dll")).ok()?;
    let entry = GetProcAddress(ntdll, s!("NtQueryInformationProcess"))?;
    let query: NtQueryInformationProcessFn = core::mem::transmute(entry);
    let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
    let mut returned = 0u32;
    let line = read_command_line(|block, size| query(process, PROCESS_COMMAND_LINE_INFORMATION, block, size, &mut returned));
    let _ = CloseHandle(process);
    line
}}

/// The string at `p` without its terminator, or `None` for a null one, one longer than any command line and
/// one at an odd address, which no caller hands over and a slice cannot be made of.
///
/// # Safety
/// `p` must be null or point to a NUL-terminated UTF-16 string that outlives the borrow.
unsafe fn text<'a>(p: *const u16) -> Option<&'a [u16]> { unsafe {
    if p.is_null() || !p.is_aligned() {
        return None;
    }
    let length = (0..COMMAND_LINE_MAX).find(|&at| p.add(at).read() == 0)?;
    Some(core::slice::from_raw_parts(p, length))
}}
