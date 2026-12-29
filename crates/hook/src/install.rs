//! Joining the session: the checks that come before anything changes, and the install of every channel.

use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::Ordering;

use chrono_ctl::names::Reach;
use chrono_ctl::{
    Cov, cov_at_mut, Ctl, header_is_ours, IDX_CONNECT, IDX_FTLFT, IDX_GDTZI, IDX_GLT, IDX_GQCS, IDX_GQCSEX, IDX_GST, IDX_GSTAFT,
    IDX_GSTPAFT, IDX_GTC, IDX_GTC64, IDX_GTZI, IDX_GTZIFY, IDX_LFTFT, IDX_MWFMO, IDX_MWFMOEX, IDX_NTCUP,
    IDX_NTDELAY, IDX_NTQSI, IDX_NTQST, IDX_QIT, IDX_QITP, IDX_QPC, IDX_QUIT, IDX_QUITP, IDX_SCVCS,
    IDX_SCVSRW, IDX_SETCTIMER, IDX_SETTIMER, IDX_SLEEP, IDX_SLEEPEX, IDX_SOAW, IDX_STSL, IDX_STSLEX, IDX_SWT, IDX_SWTEX,
    IDX_TIMEGETTIME, IDX_TIMESETEVENT, IDX_TLTST, IDX_TLTSTEX, IDX_TPTIMER, IDX_TPTIMEREX, IDX_WFMO,
    IDX_WFMOEX, IDX_WFSO, IDX_WFSOEX, IDX_WOA, IDX_WSAWFME, image_subsystem, JoinsAs, late_channels_wanted, LoadGate,
    pass_load_gate, publish_pid, read_core_created, read_core_pid, read_ended, read_scale_dur,
    read_scale_qpc, read_tz_bias, read_zone_name, reserve_cov_slot, set_channels_installed, set_created,
    set_failed_channels, set_joined_as, set_subsystem,
};
use minhook::MinHook;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HMODULE};
use windows::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_PIN, GetModuleHandleA,
    GetModuleHandleExA, GetModuleHandleW, GetProcAddress,
};
use windows::Win32::System::Memory::{
    FILE_MAP_READ, FILE_MAP_WRITE, MapViewOfFile, MEM_COMMIT, MEMORY_BASIC_INFORMATION, MEMORY_MAPPED_VIEW_ADDRESS,
    OpenFileMappingW, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE, PAGE_EXECUTE_WRITECOPY, PAGE_GUARD,
    PAGE_READONLY, PAGE_READWRITE, PAGE_WRITECOPY, UnmapViewOfFile, VirtualQuery,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE, WaitForSingleObject,
};
use windows::core::{PCSTR, PCWSTR, s};

use crate::{log, token};
use crate::block::{COV_PTR, COV_SLOT, CTL_PTR, JOINED_AS, joined_as};
use crate::change::hear_changes;
use crate::children::{h_cpa, h_cpiw, h_cpw, h_ntcup};
use crate::clock::{read_session_clocks, SCALE_DUR};
use crate::connections::h_ntdiocf;
use crate::detour::{enable_or_take_back, make_hook, make_kernelbase_copy_hook};
use crate::duration::{
    h_qit, h_qitp, h_qpc, h_quit, h_quitp, h_tick, h_tick32, h_tick32_kb, h_tick_kb, h_timegettime,
};
use crate::follow::{find_questions, find_window_question, kills_are_seen};
use crate::late::{HOOK_FAILED, INSTALL_DONE, LATE_TODO, pin_module};
use crate::load::process_created;
use crate::notify::refresh_c_runtime_zones;
use crate::originals::{
    O_CPA, O_CPIW, O_CPW, O_EXIT, O_FTLFT, O_GDTZI, O_GLT, O_GQCS, O_GQCSEX, O_GST, O_GSTAFT, O_GSTPAFT, O_GTZI,
    O_GTZIFY, O_KILLTIMER, O_LFTFT, O_MWFMO, O_MWFMOEX, O_NTCANCEL, O_NTCUP, O_NTDELAY, O_NTDIOCF, O_NTQSI, O_NTQST, O_QIT,
    O_QITP, O_QPC, O_QUIT, O_QUITP, O_SCVCS, O_SCVSRW, O_SETCTIMER, O_SETTIMER, O_SLEEP, O_SLEEPEX, O_SOAW, O_STSL,
    O_STSLEX, O_SWT, O_SWTEX, O_TICK, O_TICK32, O_TICK32_KB, O_TICK_KB, O_TIMEGETTIME, O_TIMESETEVENT, O_TLTST,
    O_TLTSTEX, O_TPALLOC, O_TPGROUP, O_TPRELEASE, O_TPTIMER, O_TPTIMEREX, O_WFMO, O_WFMOEX, O_WFSO, O_WFSOEX, O_WOA,
    O_WSAWFME,
};
use crate::sleep::find_wait;
use crate::starts::h_exit;
use crate::timers::{
    h_killtimer, h_ntcancel, h_set_tp_timer, h_set_tp_timer_ex, h_setctimer, h_settimer, h_swt, h_swtex, h_timesetevent,
    h_tp_alloc, h_tp_group, h_tp_release,
};
use crate::waits::{
    h_gqcs, h_gqcsex, h_mwfmo, h_mwfmoex, h_ntdelay, h_scvcs, h_scvsrw, h_sleep, h_sleepex, h_soaw, h_wfmo, h_wfmoex, h_wfso,
    h_wfsoex, h_woa, h_wsawfme, WAIT_TIMEOUT_CODE,
};
use crate::wall::{h_glt, h_gst, h_gstaft, h_gstpaft, h_ntqsi, h_ntqst};
use crate::watch::{ensure_watcher, remember_core_and_main_thread};
use crate::zone::{
    h_ftlft, h_gdtzi, h_gtzi, h_gtzify, h_lftft, h_stsl, h_stslex, h_tltst, h_tltstex, SESSION_ZONE,
};

/// Why `install` gave up, split by what `DllMain` may still do about it.
pub(crate) enum InstallError {
    /// Nothing in this process has changed yet - no detour exists and nothing of ours is held - so the
    /// library may unload itself: `DllMain` answers FALSE, `LoadLibraryW` returns NULL, and whoever
    /// injected sees the load fail (MS Learn, `DllMain`). A parent that injected a child then counts it
    /// as a child that ran on the real clock, with its pid, which is the truth (R4-D18).
    Refused(String),
    /// Detours may exist. Unloading the library under them would leave jumps into freed code inside
    /// somebody else's application, so the library stays loaded, as it always did on a failure.
    Failed(String),
}

/// Why this process must not join the session the block describes, or `None` when it may (R4-D18).
///
/// A block is joinable only while its session is alive and is still the one that wrote it: the core
/// has not marked it ended, it names a core, that core can be opened and is still running, and the
/// process under that pid was created when the block says the core was. Each test is one way a block
/// outlives its session - an ordered end, a core that died, a pid the system gave to another process -
/// and in each the old hook joined anyway and kept the process on a clock nobody drove.
///
/// "Still running" is its own test because a killed core can still be OPENED: every process of its
/// session holds a handle to it for the watcher, which keeps the process object and its pid alive, and
/// asking that object for its creation time answers truthfully (measured, tools/probes/r4-6 case A2).
///
/// `created_now` is `None` when the core could not be asked (not opened, or the query failed), which
/// cannot confirm the session and so refuses too.
fn join_refusal(core: &CoreLook) -> Option<&'static str> {
    if core.ended {
        Some("the session this control block belongs to has ended")
    } else if core.pid == 0 {
        Some("the control block names no core")
    } else if !core.opened {
        Some("the core that wrote the control block is gone, or cannot be watched from this process")
    } else if !core.running {
        Some("the core that wrote the control block has exited")
    } else if core.created_now != Some(core.recorded_created) {
        Some("the process under the core's pid is not the core that wrote the control block")
    } else {
        None
    }
}

/// What `install` learned about the session's core, for `join_refusal`.
struct CoreLook {
    /// The block's end mark.
    ended: bool,
    /// The core's pid as the block records it.
    pid: u32,
    /// The core's creation time as the block records it.
    recorded_created: u64,
    /// Whether a process under that pid could be opened.
    opened: bool,
    /// Whether that process has not exited - a zero-length wait on it timed out.
    running: bool,
    /// Its creation time, when it could be read.
    created_now: Option<u64>,
}

unsafe extern "system" {
    /// MinHook's initialization, the same symbol the wrapper crate declares privately. Its status comes
    /// back as the plain number the C library returns, so a value outside the wrapper's enum can never
    /// be read into it.
    fn MH_Initialize() -> i32;
}

/// `MH_OK` in MinHook's status list.
const MH_OK: i32 = 0;

/// `MH_ERROR_ALREADY_INITIALIZED` in MinHook's status list.
const MH_ERROR_ALREADY_INITIALIZED: i32 = 1;

/// Whether MinHook stands ready after `MH_Initialize` answered `status`. Anything else - its private
/// heap could not be created - leaves no hook possible, and is a refusal before anything changed.
fn minhook_ready(status: i32) -> bool {
    status == MH_OK || status == MH_ERROR_ALREADY_INITIALIZED
}

/// Keep this library loaded until the process ends, whatever the application does (R4-N2).
///
/// A detour is a jump written into the system's own code, into this library. An application that
/// calls `FreeLibrary` on a module it finds loaded in itself - a plug-in host cleaning up, a tool that
/// unloads what it did not load - used to unmap the library under those jumps, and its next clock read
/// ran into freed memory (measured, `crates/cli/tests/hook_integrity.rs`). Pinned, a module "stays
/// loaded until the process is terminated, no matter how many times FreeLibrary is called" (MS Learn,
/// `GetModuleHandleExW`). The address is one of this library's functions, so no name is looked up.
///
/// A failure is a line in the log and not a refusal: the detours are not made yet, and a library that
/// cannot be pinned is exactly as safe as it was before this existed.
///
/// # Safety
/// Runs under the loader lock, in `install`. MS Learn's DLL best practices rule out any call that may
/// take that lock, and a module lookup likely does - but this thread already holds it, and `install`
/// has made the same kind of lookup (`GetModuleHandleA` on kernel32, ntdll, user32) from the start.
/// That a lookup re-entering a lock its own thread holds cannot deadlock is an assessment, not source.
unsafe fn pin_self() { unsafe {
    let mut module = HMODULE::default();
    let here = PCSTR(pin_self as *const () as *const u8);
    if let Err(e) =
        GetModuleHandleExA(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN, here, &mut module)
    {
        log(&format!(
            "[chrono_hook] could not pin the hook library ({e:?}), so an application that frees it loses its clock"
        ));
    }
}}

/// The subsystem this process's executable was built for, from its own image headers, or 0 when they
/// cannot be read. The loader maps the executable, headers first, before any library of the process runs.
///
/// The headers are read as far as the system says the pages from the image's start are mapped and
/// readable, never a fixed span: the PE header sits wherever the offset at 0x3C points, and an image whose
/// header lies past the first page is a console program like any other (measured on images with the
/// header at 0x1100, 0x8000 and 0x100000, all of which Windows runs). A header past the readable pages is
/// never touched and answers 0, which keeps the core's suspicion.
///
/// # Safety
/// Called from `install`, inside `DllMain`, where the executable's module is mapped.
unsafe fn own_subsystem() -> u32 { unsafe {
    match GetModuleHandleW(PCWSTR::null()) {
        Ok(module) if !module.is_invalid() => image_subsystem(headers_of(module)),
        _ => 0,
    }
}}

/// The bytes at the start of a loaded image, up to the end of the region of memory they lie in. Empty when
/// that region cannot be read.
///
/// # Safety
/// `module` must be a loaded image that stays loaded for as long as the bytes are used.
pub(crate) unsafe fn headers_of<'image>(module: HMODULE) -> &'image [u8] { unsafe {
    let start = module.0 as *const u8;
    match readable_from(start) {
        0 => &[],
        // SAFETY: `readable_from` said the `span` bytes from `start` are one region of committed pages
        // that can be read, and the caller holds the image loaded.
        span => core::slice::from_raw_parts(start, span),
    }
}}

/// How many bytes from `start` lie in one region of committed pages that can be read, or 0 when the
/// system will not say or the pages cannot be read. A question about the address, which reads nothing at
/// it. Capped at `isize::MAX`, the most one slice may span.
///
/// # Safety
/// `start` may be any address. Nothing is read through it here.
unsafe fn readable_from(start: *const u8) -> usize { unsafe {
    let mut info = MEMORY_BASIC_INFORMATION::default();
    // SAFETY: a question about an address, which reads nothing at it and writes only `info`, a local of
    // the size passed.
    if VirtualQuery(Some(start.cast()), &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) == 0 {
        return 0;
    }
    let readable = PAGE_READONLY
        | PAGE_READWRITE
        | PAGE_WRITECOPY
        | PAGE_EXECUTE_READ
        | PAGE_EXECUTE_READWRITE
        | PAGE_EXECUTE_WRITECOPY;
    if info.State != MEM_COMMIT || (info.Protect & readable).0 == 0 || (info.Protect & PAGE_GUARD).0 != 0 {
        return 0;
    }
    // The region counts from the start of the page that holds `start`.
    let before = (start as usize).saturating_sub(info.BaseAddress as usize);
    info.RegionSize.saturating_sub(before).min(isize::MAX as usize)
}}

/// What `DllMain` answers for `DLL_PROCESS_ATTACH` after `install`: TRUE unless the install refused
/// before anything changed (see `InstallError`).
pub(crate) fn attach_answer(installed: &Result<(), InstallError>) -> i32 {
    match installed {
        Err(InstallError::Refused(_)) => 0,
        Ok(()) | Err(InstallError::Failed(_)) => 1,
    }
}

/// The duration axis, and the waits and timers that ride it, created only for a session that asked to
/// scale durations. One opt-in group, kept out of `install` so that the install stays readable.
///
/// The anchor lives in the shared Ctl: the core initialized it in
/// prepare (from the real GetTickCount64 / QUIT, before the target ran) and rebases it on every
/// set_multiplier, so a speed change never rewinds the axis (H-1). No per-process capture here - the
/// detours read it under the same seqlock as the wall multiplier. QPC stays real unless its own
/// opt-in asks otherwise (ADR-2) - timeGetTime rides this axis, sharing GetTickCount's base.
///
/// # Safety
/// Called from `install` only, under the same conditions as `make_hook`.
unsafe fn make_duration_hooks(pending: &mut u64, k32: HMODULE, ntdll: HMODULE) { unsafe {
    make_hook(pending, k32, ntdll, IDX_GTC64, h_tick as *const () as *mut c_void, &O_TICK);
    make_kernelbase_copy_hook(pending, k32, IDX_GTC64, h_tick_kb as *const () as *mut c_void, &O_TICK_KB);
    make_hook(pending, k32, ntdll, IDX_GTC, h_tick32 as *const () as *mut c_void, &O_TICK32);
    make_kernelbase_copy_hook(pending, k32, IDX_GTC, h_tick32_kb as *const () as *mut c_void, &O_TICK32_KB);
    make_hook(pending, k32, ntdll, IDX_QUIT, h_quit as *const () as *mut c_void, &O_QUIT);
    // The interrupt-time clocks (R5-F4), in kernelbase alone.
    make_hook(pending, k32, ntdll, IDX_QIT, h_qit as *const () as *mut c_void, &O_QIT);
    make_hook(pending, k32, ntdll, IDX_QITP, h_qitp as *const () as *mut c_void, &O_QITP);
    make_hook(pending, k32, ntdll, IDX_QUITP, h_quitp as *const () as *mut c_void, &O_QUITP);
    make_hook(pending, k32, ntdll, IDX_SLEEP, h_sleep as *const () as *mut c_void, &O_SLEEP);
    make_hook(pending, k32, ntdll, IDX_SLEEPEX, h_sleepex as *const () as *mut c_void, &O_SLEEPEX);
    make_hook(pending, k32, ntdll, IDX_WFSO, h_wfso as *const () as *mut c_void, &O_WFSO);
    make_hook(pending, k32, ntdll, IDX_WFSOEX, h_wfsoex as *const () as *mut c_void, &O_WFSOEX);
    make_hook(pending, k32, ntdll, IDX_WFMO, h_wfmo as *const () as *mut c_void, &O_WFMO);
    make_hook(pending, k32, ntdll, IDX_WFMOEX, h_wfmoex as *const () as *mut c_void, &O_WFMOEX);
    make_hook(pending, k32, ntdll, IDX_SOAW, h_soaw as *const () as *mut c_void, &O_SOAW);
    make_hook(pending, k32, ntdll, IDX_MWFMO, h_mwfmo as *const () as *mut c_void, &O_MWFMO);
    make_hook(pending, k32, ntdll, IDX_MWFMOEX, h_mwfmoex as *const () as *mut c_void, &O_MWFMOEX);
    // The four waits that used to be neither scaled nor observed. They ride the same opt-in as the
    // rest of the wait family: a session that did not ask for the duration axis is not watching
    // waits at all. Three resolve in kernelbase and the socket one in ws2_32, which is optional and
    // therefore also in the late scan (ADR-10) - without that entry this would repeat exactly
    // the gap ADR-10 was written to close.
    make_hook(pending, k32, ntdll, IDX_SCVSRW, h_scvsrw as *const () as *mut c_void, &O_SCVSRW);
    make_hook(pending, k32, ntdll, IDX_SCVCS, h_scvcs as *const () as *mut c_void, &O_SCVCS);
    make_hook(pending, k32, ntdll, IDX_WOA, h_woa as *const () as *mut c_void, &O_WOA);
    make_hook(pending, k32, ntdll, IDX_WSAWFME, h_wsawfme as *const () as *mut c_void, &O_WSAWFME);
    // The waits on a completion port, where Node.js and asyncio wait for their next timer (ADR-37).
    make_hook(pending, k32, ntdll, IDX_GQCS, h_gqcs as *const () as *mut c_void, &O_GQCS);
    make_hook(pending, k32, ntdll, IDX_GQCSEX, h_gqcsex as *const () as *mut c_void, &O_GQCSEX);
    make_hook(pending, k32, ntdll, IDX_SETTIMER, h_settimer as *const () as *mut c_void, &O_SETTIMER);
    make_hook(pending, k32, ntdll, IDX_SETCTIMER, h_setctimer as *const () as *mut c_void, &O_SETCTIMER);
    // Beside them, so a window timer the application kills is not set again by a change of speed (ADR-36).
    if let Some(user32) = pin_module(s!("user32.dll")) {
        find_window_question(user32);
        if let Some(kill) = GetProcAddress(user32, s!("KillTimer")) {
            make_plumbing_hook("KillTimer", kill as *const () as *mut c_void, h_killtimer as *const () as *mut c_void, &O_KILLTIMER);
        }
    }
    make_hook(pending, k32, ntdll, IDX_TIMESETEVENT, h_timesetevent as *const () as *mut c_void, &O_TIMESETEVENT);
    make_hook(pending, k32, ntdll, IDX_TIMEGETTIME, h_timegettime as *const () as *mut c_void, &O_TIMEGETTIME);
}}

/// The detours that carry an ABSOLUTE deadline (`chrono_ctl::DEADLINE_CHANNELS`), created in EVERY session
/// (R5-D2). A deadline the application computed from the fake clock is compared by the kernel with the real
/// one, which a plain date shift breaks as surely as an accelerated clock: a timer for "tomorrow 03:00" on a
/// clock at 2038 waited twelve real years in a session without `--scale-duration`. Without that flag these
/// detours convert the absolute deadline alone and leave every relative time as the application asked
/// (`relative_rate`).
///
/// # Safety
/// Called from `install` only, under the same conditions as `make_hook`.
unsafe fn make_deadline_hooks(pending: &mut u64, k32: HMODULE, ntdll: HMODULE) { unsafe {
    make_hook(pending, k32, ntdll, IDX_NTDELAY, h_ntdelay as *const () as *mut c_void, &O_NTDELAY);
    make_hook(pending, k32, ntdll, IDX_SWT, h_swt as *const () as *mut c_void, &O_SWT);
    make_hook(pending, k32, ntdll, IDX_SWTEX, h_swtex as *const () as *mut c_void, &O_SWTEX);
    make_hook(pending, k32, ntdll, IDX_TPTIMER, h_set_tp_timer as *const () as *mut c_void, &O_TPTIMER);
    make_hook(pending, k32, ntdll, IDX_TPTIMEREX, h_set_tp_timer_ex as *const () as *mut c_void, &O_TPTIMEREX);
    // The end of a kernel timer and the life of a thread-pool timer, which one has to be sure of to set it
    // again (ADR-36).
    if let Some(cancel) = GetProcAddress(ntdll, s!("NtCancelTimer")) {
        make_plumbing_hook("NtCancelTimer", cancel as *const () as *mut c_void, h_ntcancel as *const () as *mut c_void, &O_NTCANCEL);
    }
    if let Some(alloc) = GetProcAddress(ntdll, s!("TpAllocTimer")) {
        make_plumbing_hook("TpAllocTimer", alloc as *const () as *mut c_void, h_tp_alloc as *const () as *mut c_void, &O_TPALLOC);
    }
    if let Some(release) = GetProcAddress(ntdll, s!("TpReleaseTimer")) {
        make_plumbing_hook(
            "TpReleaseTimer", release as *const () as *mut c_void, h_tp_release as *const () as *mut c_void, &O_TPRELEASE,
        );
    }
    if let Some(group) = GetProcAddress(ntdll, s!("TpReleaseCleanupGroupMembers")) {
        make_plumbing_hook(
            "TpReleaseCleanupGroupMembers", group as *const () as *mut c_void, h_tp_group as *const () as *mut c_void, &O_TPGROUP,
        );
    }
}}

/// The wall clock and the session zone - the channels every session substitutes, whatever it asked for.
/// One group like the duration axis and the deadlines, kept out of `install` so that the install stays
/// under its pinned length.
///
/// # Safety
/// Called from `install` only, under the same conditions as `make_hook`.
unsafe fn make_wall_hooks(pending: &mut u64, k32: HMODULE, ntdll: HMODULE) { unsafe {
    make_hook(pending, k32, ntdll, IDX_GSTAFT, h_gstaft as *const () as *mut c_void, &O_GSTAFT);
    make_hook(pending, k32, ntdll, IDX_GSTPAFT, h_gstpaft as *const () as *mut c_void, &O_GSTPAFT);
    make_hook(pending, k32, ntdll, IDX_GST, h_gst as *const () as *mut c_void, &O_GST);
    make_hook(pending, k32, ntdll, IDX_GLT, h_glt as *const () as *mut c_void, &O_GLT);
    make_hook(pending, k32, ntdll, IDX_NTQST, h_ntqst as *const () as *mut c_void, &O_NTQST);
    make_hook(pending, k32, ntdll, IDX_NTQSI, h_ntqsi as *const () as *mut c_void, &O_NTQSI);
    make_hook(pending, k32, ntdll, IDX_GTZI, h_gtzi as *const () as *mut c_void, &O_GTZI);
    make_hook(pending, k32, ntdll, IDX_GDTZI, h_gdtzi as *const () as *mut c_void, &O_GDTZI);
    make_hook(pending, k32, ntdll, IDX_GTZIFY, h_gtzify as *const () as *mut c_void, &O_GTZIFY);
    make_hook(pending, k32, ntdll, IDX_STSL, h_stsl as *const () as *mut c_void, &O_STSL);
    make_hook(pending, k32, ntdll, IDX_STSLEX, h_stslex as *const () as *mut c_void, &O_STSLEX);
    make_hook(pending, k32, ntdll, IDX_FTLFT, h_ftlft as *const () as *mut c_void, &O_FTLFT);
    make_hook(pending, k32, ntdll, IDX_LFTFT, h_lftft as *const () as *mut c_void, &O_LFTFT);
    make_hook(pending, k32, ntdll, IDX_TLTST, h_tltst as *const () as *mut c_void, &O_TLTST);
    make_hook(pending, k32, ntdll, IDX_TLTSTEX, h_tltstex as *const () as *mut c_void, &O_TLTSTEX);
}}

/// The QPC axis (opt-in `scale_qpc`, ADR-2 reversal). SEPARATE from scale_duration because scaling QPC also
/// scales a target's QPC-timed rendering. It IS a coverage channel (R2-S3): installed through make_hook like
/// the rest, so a failure to install shows up as an uncovered channel instead of a debug string nobody
/// reads. The anchor lives in the shared Ctl (core initialized it in prepare, rebases on set_multiplier).
/// QueryPerformanceFrequency is left real.
///
/// R5-F5. On 32-bit Windows the system computes the two precise interrupt clocks through the EXPORTED QPC,
/// so with the QPC detour standing and the duration axis left real they followed the scaled counter: 199 s
/// off after a 3 s session at x60, and still off once the session had let the application go (measured,
/// tools/probes/r5/fala3/f5.ps1). They are hooked here to be answered real, through `own_clock`. Under
/// scale_duration `make_duration_hooks` has made them already, to be scaled.
///
/// # Safety
/// Called from `install` only, under the same conditions as `make_hook`.
unsafe fn make_qpc_hooks(pending: &mut u64, k32: HMODULE, ntdll: HMODULE) { unsafe {
    make_hook(pending, k32, ntdll, IDX_QPC, h_qpc as *const () as *mut c_void, &O_QPC);
    if !SCALE_DUR.load(Ordering::Relaxed) {
        make_hook(pending, k32, ntdll, IDX_QITP, h_qitp as *const () as *mut c_void, &O_QITP);
        make_hook(pending, k32, ntdll, IDX_QUITP, h_quitp as *const () as *mut c_void, &O_QUITP);
    }
}}

/// The session's control block, mapped into this process. Nothing closes it by itself: once the install is
/// past its last refusal it stays mapped, and its handle open, for as long as the process lives.
struct Block {
    mapping: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
}

impl Block {
    fn ctl(&self) -> *mut Ctl {
        self.view.Value as *mut Ctl
    }

    /// Leave the process as the install found it, for a refusal.
    ///
    /// # Safety
    /// Nothing may use the block after this, and no static may point at it yet.
    unsafe fn give_back(self, core: Option<HANDLE>) { unsafe {
        if let Some(h) = core {
            let _ = CloseHandle(h);
        }
        let _ = UnmapViewOfFile(self.view);
        let _ = CloseHandle(self.mapping);
    }}
}

/// The session this process is to join.
struct Found {
    block: Block,
    reach: Reach,
    look: CoreLook,
    /// The core, opened for the watcher.
    core: Option<HANDLE>,
    /// How this process joins, from the gate its load passed.
    joins_as: JoinsAs,
}

/// Find the live session this process belongs to, under each of the names a session can stand under, or say
/// why there is none. The names are tried in turn because the first can still hold the block of a session
/// that has ended, kept there by a program it left running.
///
/// The gate of the load is passed whatever the session's answer, and before it: a pending one is joined and
/// goes back to the parent when the load returns, refused or not, and one the parent abandoned is freed as
/// this hook refuses - a refusal for its session included, since nothing else would ever free it.
///
/// A session of the whole machine can reach a program of another person who is signed in, and that one can
/// have a session of their own on. So a gate that names this process goes before a session that only lives.
///
/// # Safety
/// Called from `install` only, before a detour exists in this process.
unsafe fn find_session(pid: u32, own_created: u64) -> Result<Found, InstallError> { unsafe {
    let mut why = String::new();
    let mut may_be: Option<Found> = None;
    for reach in Reach::ALL {
        let block = match map_block(reach) {
            Ok(block) => block,
            Err(said) => {
                why = join_words(&why, &said);
                continue;
            }
        };
        let (look, core) = look_at_core(block.ctl());
        let gate = pass_load_gate(block.ctl(), pid, own_created);
        let refusal = join_refusal(&look).or(late_refusal(gate));
        let joins_as = if let LoadGate::Joined(joins_as) = gate { joins_as } else { JoinsAs::default() };
        let found = Found { block, reach, look, core, joins_as };
        match belongs(gate, refusal.is_none()) {
            Belongs::Here => {
                if let Some(other) = may_be {
                    other.give_back();
                }
                return Ok(found);
            }
            Belongs::HereUnlessNamed if may_be.is_none() => may_be = Some(found),
            Belongs::HereUnlessNamed | Belongs::Elsewhere => {
                found.give_back();
                why = join_words(&why, refusal.unwrap_or_default());
            }
            Belongs::Nowhere => {
                found.give_back();
                if let Some(other) = may_be {
                    other.give_back();
                }
                return Err(InstallError::Refused(refusal.unwrap_or_default().into()));
            }
        }
    }
    may_be.ok_or(InstallError::Refused(why))
}}

impl Found {
    /// Leave the process as the install found it, for a session that is not joined.
    ///
    /// # Safety
    /// As [`Block::give_back`].
    unsafe fn give_back(self) { unsafe {
        self.block.give_back(self.core);
    }}
}

/// Whether this process belongs to the session of a block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Belongs {
    /// Whoever loaded the hook did it for this session.
    Here,
    /// The session lives, and nobody said that this process is for it: a program its core started itself.
    HereUnlessNamed,
    /// This session is over.
    Elsewhere,
    /// The load was for this session, which is over or did not wait for it. Another one was never meant.
    Nowhere,
}

/// Read it from the gate of the load and from whether the session can be joined.
fn belongs(gate: LoadGate, can_join: bool) -> Belongs {
    match (gate, can_join) {
        (LoadGate::Joined(_), true) => Belongs::Here,
        (LoadGate::Joined(_), false) | (LoadGate::Refused, _) => Belongs::Nowhere,
        (LoadGate::NotPending, true) => Belongs::HereUnlessNamed,
        (LoadGate::NotPending, false) => Belongs::Elsewhere,
    }
}

/// Two reasons as one line of the log, either of which may be empty.
fn join_words(first: &str, second: &str) -> String {
    if first.is_empty() { second.into() } else { format!("{first} - {second}") }
}

/// Map the control block of a session of this reach, and take it only when it is one this build wrote. The
/// error is a line for the log.
///
/// Read and write is all the block is opened for. The account of a service is granted no more (ADR-40).
///
/// # Safety
/// Called from `install` only.
unsafe fn map_block(reach: Reach) -> Result<Block, String> { unsafe {
    let mapping = OpenFileMappingW((FILE_MAP_READ | FILE_MAP_WRITE).0, false, PCWSTR(reach.names().block.as_ptr()))
        .map_err(|e| format!("OpenFileMappingW: {e:?}"))?;
    let view = MapViewOfFile(mapping, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, chrono_ctl::ctl_size());
    if view.Value.is_null() {
        // Close the mapping we opened a line ago. Once the view is mapped the handle is deliberately
        // kept for the process's life (the view outlives it either way), but on this path there is no
        // view - the handle would just sit there for as long as the target runs.
        let _ = CloseHandle(mapping);
        return Err("MapViewOfFile returned null".into());
    }
    let block = Block { mapping, view };
    // Before ANY field is read as a time. The section name is fixed and creatable by any process in
    // this session, so what is mapped here is not guaranteed to be the block our mechanism wrote -
    // and every number below decides either what the target's clock says (untouchable rule 2) or
    // what the audit reports about it (rule 4). Refusing is the honest outcome: the target then runs
    // on the real clock and the driver reports the injection as failed, rather than the target
    // silently running on a stranger's anchor while the report calls the session covered.
    if !header_is_ours(block.ctl()) {
        block.give_back(None);
        return Err("session control block is not this build's".into());
    }
    Ok(block)
}}

/// Look at the core of the session, and open it for the watcher when it can be opened.
///
/// Whether the session this block describes is alive, and is the one that wrote it (R4-D18). The
/// block outlives its core for as long as any process of the session keeps it mapped, so a process
/// that session left running can start a child long after the end - and that child used to find the
/// block, join it, and stay on a clock nobody drives, or on the NEXT session's clock once a new core
/// had reclaimed the block (measured before the fix, tools/probes/r4-6). All of it is decided
/// before a single detour exists, so a refusal leaves the process exactly as it found it.
///
/// The handle asks for `QUERY_LIMITED` beside `SYNCHRONIZE`: the creation time needs it, and so does
/// the exit code the watcher reads when a wait fails (R4-N6).
///
/// # Safety
/// `ctl` must point to the live block `map_block` took. No detour may exist in this process yet, so the
/// wait here is the real one and nothing counts it.
unsafe fn look_at_core(ctl: *const Ctl) -> (CoreLook, Option<HANDLE>) { unsafe {
    let pid = read_core_pid(ctl);
    let recorded_created = read_core_created(ctl);
    let ended = read_ended(ctl);
    let core = if pid == 0 {
        None
    } else {
        OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()
    };
    let look = CoreLook {
        ended,
        pid,
        recorded_created,
        opened: core.is_some(),
        running: core.is_some_and(|h| WaitForSingleObject(h, 0).0 == WAIT_TIMEOUT_CODE),
        created_now: core.and_then(|h| process_created(h)),
    };
    (look, core)
}}

/// This process's OWN coverage slot in the shared block, with its number, or `None` when none is left.
///
/// Its calls are attributed to it and never summed into the parent's report (rule 4). Reserved before any
/// detour is enabled, because a detour that fires needs somewhere to count - the PID that advertises this
/// slot is published at the very end of install, once the slot holds the truth.
///
/// The slot lives in `Ctl`, which the mechanism holds for the whole session, so this process's
/// evidence survives the process (S-9). It used to be a section named after our PID, kept alive
/// by our own handle alone, and a child shorter-lived than the mechanism's poll took its evidence
/// to the grave. That also means there is no CreateFileMapping call on this path any more, which
/// is work removed from DllMain and the loader lock.
///
/// Best-effort: if the registry is full the detours still substitute time (they read the shared
/// anchor via CTL_PTR), but this process reports no coverage and publishes no PID - the mechanism
/// simply never sees it, and never fabricates coverage.
///
/// # Safety
/// `ctl` must point to the live block `map_block` took, which stays mapped from here on.
unsafe fn take_cov_slot(ctl: *mut Ctl, own_created: u64) -> Option<(usize, *mut Cov)> { unsafe {
    let Some(slot) = reserve_cov_slot(ctl) else {
        log("[chrono_hook] PID registry full - this process runs uncovered in the audit");
        return None;
    };
    let cov = cov_at_mut(ctl, slot);
    // Which process this slot is, beyond a pid the system will hand out again once we are gone
    // (R4-N12). Before the pid is published, so the mechanism never reads one without the other.
    set_created(cov, own_created);
    // Whether this is a windowed or a console program, which lets the core tell a hand-off from a
    // console tool that simply ended (ADR-4, 2026-10-27).
    set_subsystem(cov, own_subsystem());
    // How it came in, which tells the core whether the session lasts for it (ADR-40).
    set_joined_as(cov, joined_as());
    let _ = COV_PTR.set(cov as usize);
    let _ = COV_SLOT.set(slot);
    Some((slot, cov))
}}

/// Create the detour of every channel this session asked for, and answer which were CREATED. The caller
/// publishes that to the Cov only after `enable_all_hooks` succeeds - until then no detour is live, and a
/// bit that says otherwise would be the audit lying (rule 4).
///
/// # Safety
/// Called from `install` only, under the same conditions as `make_hook`. `ctl` must point to its live block.
unsafe fn make_channel_hooks(ctl: *const Ctl, k32: HMODULE, ntdll: HMODULE) -> u64 { unsafe {
    let mut pending: u64 = 0;

    // The wall clock and the session zone, in every session - see `make_wall_hooks`.
    make_wall_hooks(&mut pending, k32, ntdll);

    // The absolute deadlines, in every session (R5-D2) - see `make_deadline_hooks`.
    make_deadline_hooks(&mut pending, k32, ntdll);

    // Duration axis (opt-in), with the waits and timers that ride it - see `make_duration_hooks`.
    if read_scale_dur(ctl) {
        make_duration_hooks(&mut pending, k32, ntdll);
    }

    // QPC axis (opt-in `scale_qpc`, ADR-2 reversal) - see `make_qpc_hooks`.
    if read_scale_qpc(ctl) {
        make_qpc_hooks(&mut pending, k32, ntdll);
    }

    // Direct process creation (ADR-3, observed): hook NtCreateUserProcess ALWAYS - not gated by
    // scale_duration, since process creation is watched regardless. It only counts a direct call and
    // forwards untouched - the SPAWNING guard keeps the CreateProcess* funnel from counting here.
    make_hook(&mut pending, k32, ntdll, IDX_NTCUP, h_ntcup as *const () as *mut c_void, &O_NTCUP);

    // Suspected time source (Etap 2, observed): watch network connections ALWAYS - the network is
    // watched regardless of scale_duration. The detour sits in ntdll, where every connection attempt
    // passes whichever API made it, only counts one (a suspected server time source we cannot cover)
    // and forwards untouched - the audit warns source.network_at_start.
    make_hook(&mut pending, k32, ntdll, IDX_CONNECT, h_ntdiocf as *const () as *mut c_void, &O_NTDIOCF);
    pending
}}

/// Child inheritance (ADR-3): hook CreateProcessW and CreateProcessA so the whole process tree joins the
/// session whichever spawn API the parent uses. Not coverage channels - plumbing, not time sources.
/// (CreateProcessA funnels through CreateProcessInternalW, not the W export, so the two never re-enter each
/// other. Both reach h_cpiw with SPAWNING raised.) The process's own exit comes with them, because it waits
/// for the starts these detours have under way (`starts`).
///
/// # Safety
/// Called from `install` only, under the same conditions as `make_hook`.
unsafe fn make_child_hooks(k32: HMODULE, ntdll: HMODULE) { unsafe {
    if let Some(exit) = GetProcAddress(ntdll, s!("RtlExitUserProcess")) {
        make_plumbing_hook("RtlExitUserProcess", exit as *const () as *mut c_void, h_exit as *const () as *mut c_void, &O_EXIT);
    }
    if let Some(cpw) = GetProcAddress(k32, s!("CreateProcessW")) {
        make_plumbing_hook("CreateProcessW", cpw as *const () as *mut c_void, h_cpw as *const () as *mut c_void, &O_CPW);
    }
    if let Some(cpa) = GetProcAddress(k32, s!("CreateProcessA")) {
        make_plumbing_hook("CreateProcessA", cpa as *const () as *mut c_void, h_cpa as *const () as *mut c_void, &O_CPA);
    }
    // The funnel under both, in kernelbase, for the paths that never meet kernel32's exports (h_cpiw).
    let kernelbase = GetModuleHandleA(s!("kernelbase.dll")).ok();
    if let Some(kernelbase) = kernelbase {
        token::find(kernelbase);
    }
    match kernelbase.and_then(|m| GetProcAddress(m, s!("CreateProcessInternalW"))) {
        Some(cpiw) => make_plumbing_hook(
            "CreateProcessInternalW", cpiw as *const () as *mut c_void, h_cpiw as *const () as *mut c_void, &O_CPIW,
        ),
        None => log("[chrono_hook] kernelbase has no CreateProcessInternalW, children started past kernel32 stay uncovered"),
    }
}}

/// Create a detour that is no coverage channel, so a failure is a line in the log and sets no bit anywhere.
///
/// # Safety
/// `detour` must have the signature of the function at `target`, and `T` has to be the pointer to it.
unsafe fn make_plumbing_hook<T: Copy>(name: &str, target: *mut c_void, detour: *mut c_void, slot: &OnceLock<T>) { unsafe {
    match MinHook::create_hook(target, detour) {
        Ok(original) => {
            let _ = slot.set(std::mem::transmute_copy::<*mut c_void, T>(&original));
        }
        Err(e) => log(&format!("[chrono_hook] create_hook {name} failed: {e:?}")),
    }
}}

/// Hand the watcher whatever this session WANTED from an optional module and did not get, and let it start. The
/// set is computed here rather than in the watcher so the opt-in gates are stated once: without
/// scale_duration the duration and observed-time channels are not wanted at all, nor is the frame time
/// stamp without scale_qpc, and looking for them later would install channels the session deliberately
/// did not ask for. A session with neither leaves the watcher nothing to look for.
///
/// `INSTALL_DONE` is released LAST, after the caller stored the installed mask, and that ordering is the
/// whole point of the flag (R1): until it is set the watcher will not touch the Cov, so a late bit
/// cannot be ORed in and then wiped by our own store.
///
/// # Safety
/// `ctl` must point to the live block of `install`.
unsafe fn leave_the_rest_to_the_watcher(ctl: *const Ctl, pending: u64) { unsafe {
    let wanted_late = late_channels_wanted(read_scale_dur(ctl), read_scale_qpc(ctl));
    LATE_TODO.store(wanted_late & !pending, Ordering::Relaxed);
    INSTALL_DONE.store(true, Ordering::Release);
}}

/// Install and enable every channel's detour, wiring this process to the shared anchor.
///
/// An ordinary target's program has not run here (P6, docs/06 ADR-3, ADR-25): the parent is created
/// `CREATE_SUSPENDED`, and children are forced `CREATE_SUSPENDED` in `h_cpw`/`h_cpa`. Its main thread starts
/// the process and parks before the entry point, and only then is the hook loaded. Not quite "no code of the
/// target has run" (R4-N20): the start-up code of its static imports and its TLS callbacks ran during the
/// start, on the real clock.
///
/// A program that was running before (`JoinsAs::running`, ADR-40) has threads anywhere in its own code. This
/// runs from `DLL_PROCESS_ATTACH` under the loader lock, and `MinHook::enable_all_hooks` suspends every other
/// thread while it writes, which holds together for two reasons, both read in MinHook's `hook.c`. A thread
/// stopped inside the bytes a detour replaces is moved to the same instruction in the trampoline. And from the
/// first thread stopped to the last one let go it makes system calls alone, `NtProtectVirtualMemory` and the
/// thread calls, so no lock a stopped thread holds is waited for: its list of threads is allocated before, on a
/// heap of its own, and the loader lock is this thread's. So nothing that takes a lock may be added there.
/// The watcher is made here for such a program (`ensure_watcher`).
pub(crate) unsafe fn install() -> Result<(), InstallError> { unsafe {
    let pid = GetCurrentProcessId();
    let own_created = process_created(GetCurrentProcess()).unwrap_or(0);
    let Found { block, reach, look, core, joins_as } = find_session(pid, own_created)?;
    let ctl = block.ctl();
    // MinHook's own state, made here where a failure can still be a refusal (R4-N1). The wrapper crate
    // makes this call itself inside its first `create_hook`, and answers every failure but "already
    // initialized" with a panic, which cannot unwind out of `DllMain` and ends the application instead.
    // Asked first, the wrapper then only ever sees "already initialized", which it ignores.
    let status = MH_Initialize();
    if !minhook_ready(status) {
        block.give_back(core);
        return Err(InstallError::Refused(format!("MH_Initialize answered {status}")));
    }
    // Past the last refusal, so a refused library still unloads (R4-N2).
    pin_self();
    let _ = CTL_PTR.set(ctl as usize);
    let _ = JOINED_AS.set(joins_as);
    let _ = SESSION_ZONE.set((read_tz_bias(ctl), read_zone_name(ctl)));
    // The session we joined, and what the watcher waits on, before any detour can start the watcher.
    let main = remember_core_and_main_thread(look.pid, core);

    let slot = take_cov_slot(ctl, own_created);
    let cov = slot.map(|(_, cov)| cov);

    // These two cannot realistically fail (both modules are mapped into every Win32 process before any
    // DLL of ours loads), but the `?` used to walk out past the coverage mapping created just above and
    // leak it. Name the failure and take the same exit as any other install error.
    let (k32, ntdll) = match (
        GetModuleHandleA(s!("kernel32.dll")),
        GetModuleHandleA(s!("ntdll.dll")),
    ) {
        (Ok(k), Ok(n)) => (k, n),
        (k, n) => {
            if let Some(c) = cov {
                set_channels_installed(c, 0);
            }
            // `Failed`, not `Refused`, though no detour exists yet: the statics above already point at
            // the block and the slot, and unwinding them for a failure that cannot realistically happen
            // is more code on the loader lock than the case is worth. The library stays loaded, unhooked.
            return Err(InstallError::Failed(format!("GetModuleHandleA: kernel32 {k:?}, ntdll {n:?}")));
        }
    };

    read_session_clocks(ctl);
    // What a change of the session's clock is heard and followed with (ADR-36), before a detour can set a timer.
    hear_changes(ctl, reach);
    find_questions(ntdll);
    find_wait(ntdll);

    let pending = make_channel_hooks(ctl, k32, ntdll);
    make_child_hooks(k32, ntdll);

    // Enable every prepared detour, THEN publish what is actually live. Until this call returns Ok,
    // the trampolines exist but no detour runs, so nothing may be claimed as covered. If it fails
    // (an AV blocking the write to the code section, a CFG conflict, another hooking library in the
    // process) the target keeps running on real time - DllMain cannot undo a load - so the honest
    // report is zero covered channels, which the mechanism turns into a failing verdict rather than
    // a silent "works" over a session that substituted nothing (rule 4).
    if let Err(why) = enable_or_take_back(|| MinHook::enable_all_hooks(), || MinHook::disable_all_hooks()) {
        if let Some(c) = cov {
            // Explicit, not merely "we never wrote": a reader that somehow saw this slot must read
            // zero covered channels, not a claim we cannot back. We also return without publishing
            // our PID, so the mechanism never looks at the slot at all.
            set_channels_installed(c, 0);
        }
        return Err(InstallError::Failed(why));
    }
    if O_KILLTIMER.get().is_some() {
        kills_are_seen();
    }
    if let Some(c) = cov {
        set_channels_installed(c, pending);
        set_failed_channels(c, HOOK_FAILED.load(Ordering::Relaxed));
    }
    // A C runtime that read the zone while the program's libraries started reads it again (ADR-27), on the
    // main thread, which is on its way out of the park. A running program's main thread may never take the
    // call, so its watcher makes it.
    if !joins_as.running {
        refresh_c_runtime_zones(cov, main);
    }

    leave_the_rest_to_the_watcher(ctl, pending);

    // Publish our PID LAST - after the coverage slot holds the installed mask and the detours are
    // live - so the mechanism never reads a pid whose slot is not yet filled in. Only if we actually
    // reserved a slot to report (best-effort above).
    if let Some((slot, _)) = slot {
        publish_pid(ctl, slot, pid);
    }
    if joins_as.running {
        ensure_watcher();
    }
    Ok(())
}}

/// Why a hook that comes late does not join (ADR-25): the process that started this one stopped waiting
/// for this load and let its program run, and counts it as running on the real clock - so the hook
/// refuses before anything changes rather than hook a program halfway through its run
/// (`chrono_ctl::pass_load_gate`, which frees the gate as it refuses).
fn late_refusal(gate: LoadGate) -> Option<&'static str> {
    (gate == LoadGate::Refused)
        .then_some("the process that started this one stopped waiting for this load and let its program run")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A block is joined only while its session is alive and is the one that wrote it (R4-D18). Each
    /// refusal is one way the block outlives its session, and the old hook joined in every one of them.
    #[test]
    fn a_block_is_joined_only_while_its_own_session_is_alive() {
        const WHEN: u64 = 0x01DC_3000_0000_0000;
        let live = || CoreLook {
            ended: false,
            pid: 4242,
            recorded_created: WHEN,
            opened: true,
            running: true,
            created_now: Some(WHEN),
        };
        assert_eq!(join_refusal(&live()), None, "a live session was refused");
        let cases: [(&str, CoreLook); 7] = [
            ("an ended session was joined", CoreLook { ended: true, ..live() }),
            ("a block naming no core was joined", CoreLook { pid: 0, opened: false, running: false, created_now: None, ..live() }),
            ("a core that cannot be opened was trusted", CoreLook { opened: false, running: false, created_now: None, ..live() }),
            ("a killed core, still open through its session's handles, was trusted", CoreLook { running: false, ..live() }),
            ("a recycled pid passed for the core that wrote the block", CoreLook { created_now: Some(WHEN + 1), ..live() }),
            ("a core whose creation time could not be read was trusted", CoreLook { created_now: None, ..live() }),
            ("a block with no recorded creation time was trusted", CoreLook { recorded_created: 0, ..live() }),
        ];
        for (failure, look) in cases {
            assert!(join_refusal(&look).is_some(), "{failure}");
        }
    }

    /// Of two sessions that both live, the one that loaded the hook is joined, wherever it is looked for. The
    /// first live one used to be, and that can be another person's.
    #[test]
    fn a_load_goes_to_the_session_it_was_made_for_and_to_no_other() {
        let named = LoadGate::Joined(JoinsAs { running: true, service: true });
        let cases = [
            (named, true, Belongs::Here),
            (named, false, Belongs::Nowhere),
            (LoadGate::Refused, true, Belongs::Nowhere),
            (LoadGate::Refused, false, Belongs::Nowhere),
            (LoadGate::NotPending, true, Belongs::HereUnlessNamed),
            (LoadGate::NotPending, false, Belongs::Elsewhere),
        ];
        for (gate, can_join, expected) in cases {
            assert_eq!(belongs(gate, can_join), expected, "{gate:?}, {can_join}");
        }
    }

    /// Only a refusal before anything changed unloads the library. A failure after the detours were
    /// created keeps it loaded, because unloading would leave them jumping into freed code.
    #[test]
    fn only_a_refusal_before_the_detours_unloads_the_library() {
        assert_eq!(attach_answer(&Ok(())), 1);
        assert_eq!(attach_answer(&Err(InstallError::Refused("ended".into()))), 0);
        assert_eq!(attach_answer(&Err(InstallError::Failed("enable_all_hooks".into()))), 1);
    }

    /// MinHook stands ready when it initialized now or had been already, and every other answer is a
    /// refusal - the wrapper crate would have panicked on it inside `DllMain` (R4-N1). The failures are
    /// MinHook's own codes: unknown, not initialized, and the heap it could not create.
    #[test]
    fn minhook_is_ready_only_when_it_initialized_or_already_had() {
        assert!(minhook_ready(MH_OK));
        assert!(minhook_ready(MH_ERROR_ALREADY_INITIALIZED));
        for failure in [-1, 2, 9, 10] {
            assert!(!minhook_ready(failure), "status {failure} left MinHook unusable and must refuse");
        }
    }
}
