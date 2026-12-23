//! The start of a WebView2 browser by this process: the switches the session asks for are written on its
//! command line, because that is the one place the application cannot lose them (ADR-33).

use chrono_ctl::command_line::{read_command_line, COMMAND_LINE_MAX, PROCESS_COMMAND_LINE_INFORMATION};
use chrono_ctl::engine::{asks_for_debugging, data_folder, is_webview2_browser, names_browser, same_folder, EngineAsk};
use chrono_ctl::{mark_engine_already_running, mark_engine_given_switches, read_core_created, read_engine_ask};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::core::s;

use crate::block::{ctl_ptr, live_cov};
use crate::load::process_created;
use crate::log;
use crate::watch::session_over;

/// The start of a WebView2 browser this process is about to make.
pub(crate) struct BrowserStart {
    /// The command line to start it with instead of the caller's, NUL-terminated, when that one lacks a switch
    /// of a session.
    line: Option<Vec<u16>>,
    /// A browser from outside this session already runs for the same data folder, and the page opens there.
    already_running: bool,
}

impl BrowserStart {
    /// The command line to start the browser with, where `cmd` is the caller's. Good for as long as this lives.
    pub(crate) fn line(&mut self, cmd: *mut u16) -> *mut u16 {
        self.line.as_deref_mut().map_or(cmd, <[u16]>::as_mut_ptr)
    }

    /// Record what the report says about the start, once the process was created: one that failed opened no
    /// page anywhere and gave nobody a switch.
    pub(crate) fn succeeded(&self) {
        let Some(cov) = live_cov() else { return };
        // SAFETY: `live_cov` hands out this process's own slot of a block that is mapped while the session is on.
        unsafe {
            if self.already_running {
                mark_engine_already_running(cov);
            }
            if self.line.is_some() {
                mark_engine_given_switches(cov);
            }
        }
    }
}

/// What to start this process with, when it is a WebView2 browser. `None` for every other start, which goes
/// on untouched. A line that would grow past what a process can be started with stays the caller's: the engine
/// starts without the switch, its pages are not reached, and the report says so.
///
/// Asked after the session has ended as well. Nothing is asked of a browser then, but one the session
/// started may still run, and WebView2 opens a page in it only for a line with the same switches.
///
/// The switches go at the END. Ahead of the engine's own they would have to be put after the program's
/// name, and a name with spaces and no quotes cannot be told from its arguments.
///
/// # Safety
/// `app` and `cmd` are the parameters of a process creation call: each null or a NUL-terminated string.
pub(crate) unsafe fn webview2_line(app: *const u16, cmd: *const u16) -> Option<BrowserStart> { unsafe {
    let line = text(cmd)?;
    if !is_webview2_browser(text(app), line) {
        return None;
    }
    let session = ctl_ptr().filter(|_| !session_over());
    let ask = session.map_or_else(EngineAsk::default, |ctl| read_engine_ask(ctl));
    let running = data_folder(line).and_then(|folder| running_browser(folder));
    // One without a debugging switch was started outside the session, and so was one older than the session's
    // core, whatever it carries: a session that has ended leaves its browser with the application.
    let from_outside = |browser: &RunningBrowser| {
        let older = |created: u64| session.is_some_and(|ctl| created < read_core_created(ctl));
        !asks_for_debugging(&browser.line) || browser.created.is_some_and(older)
    };
    let already_running = ask.open_port && running.as_ref().is_some_and(from_outside);
    let mut longer = line.to_vec();
    for switch in ask.to_write(line, running.as_ref().map(|browser| browser.line.as_slice())) {
        longer.push(u16::from(b' '));
        longer.extend(switch.encode_utf16());
    }
    let lacked = longer.len() > line.len();
    longer.push(0);
    let fits = longer.len() <= COMMAND_LINE_MAX;
    if lacked && !fits {
        log("[chrono_hook] a WebView2 command line has no room for the session's switches - its pages are not reached");
    }
    Some(BrowserStart { line: (lacked && fits).then_some(longer), already_running })
}}

/// A WebView2 browser that is already there: its command line, and when it was created.
struct RunningBrowser {
    line: Vec<u16>,
    created: Option<u64>,
}

/// The WebView2 browser already running for a data folder, when there is one. A browser this user may not ask
/// about is taken for none, as is a process list the system will not give: the line is then written as for a
/// browser that starts afresh.
unsafe fn running_browser(folder: &[u16]) -> Option<RunningBrowser> { unsafe {
    let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
    let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    let mut step = Process32FirstW(snapshot, &mut entry);
    let mut found = None;
    while step.is_ok() && found.is_none() {
        let name = entry.szExeFile.split(|&unit| unit == 0).next().unwrap_or(&[]);
        if names_browser(name) {
            found = browser_of(entry.th32ProcessID).filter(|browser| {
                is_webview2_browser(None, &browser.line) && data_folder(&browser.line).is_some_and(|its| same_folder(its, folder))
            });
        }
        step = Process32NextW(snapshot, &mut entry);
    }
    let _ = CloseHandle(snapshot);
    found
}}

/// `NtQueryInformationProcess` as ntdll exports it, resolved by name like the entry points the hook detours.
type NtQueryInformationProcessFn = unsafe extern "system" fn(HANDLE, u32, *mut core::ffi::c_void, u32, *mut u32) -> i32;

unsafe fn browser_of(pid: u32) -> Option<RunningBrowser> { unsafe {
    let ntdll = GetModuleHandleA(s!("ntdll.dll")).ok()?;
    let entry = GetProcAddress(ntdll, s!("NtQueryInformationProcess"))?;
    let query: NtQueryInformationProcessFn = core::mem::transmute(entry);
    let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
    let mut returned = 0u32;
    let line = read_command_line(|block, size| query(process, PROCESS_COMMAND_LINE_INFORMATION, block, size, &mut returned));
    let created = process_created(process);
    let _ = CloseHandle(process);
    Some(RunningBrowser { line: line?, created })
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
