//! Late module arrival: installing a channel whose module the application loads after `DllMain`.
//!
//! `make_hook` resolves user32 / winmm / ws2_32 at `DllMain` time and treats a missing module as
//! "the target cannot call this". For a runtime that arrives LATER that assumption is false, and it
//! was measured false: a video player and a flash runtime both ran with winmm mapped while their
//! `timeGetTime` and `timeSetEvent` channels were never installed - and the report did not say so,
//! because a channel from an optional module that fails to install is dropped from the report
//! entirely rather than listed as uncovered. Under x60 that left `timeGetTime` 138 694 ms adrift
//! from `GetTickCount`, two clocks that both mean "milliseconds since boot".
//!
//! Eight channels can land here: `timeGetTime`, `SetTimer` and `SetCoalescableTimer` are SCALED (their absence
//! is a hole in the acceleration, not just in the audit), `timeSetEvent`, both message waits and the socket
//! wait are observed. Those seven ride the `scale_duration` opt-in, and `KillTimer` comes with the two window
//! timers, so the hook knows which ones are still there. The eighth is the frame time stamp of dxgi,
//! scaled under `scale_qpc`: it is hooked at an address the core found, not at an export (`late_target`,
//! ADR-34). The connection observer used to be here too, on ws2_32's `connect`, and left this list when it
//! moved to ntdll, which is never late.
//!
//! WHY THE INSTALL RUNS ON THE WATCHER THREAD AND NOT WHERE THE MODULE ARRIVES
//! ---------------------------------------------------------------------------
//! Both plausible triggers - a detour on the loader, or `LdrRegisterDllNotification` - deliver their
//! signal UNDER THE LOADER LOCK, and neither can install from there. Microsoft's own note on the
//! notification callback is blunt: "It is unsafe for the notification callback to call functions in
//! ANY other module other than itself", which rules out even `GetProcAddress`. Our hygiene guard says
//! the same thing from the other side: a detour may not allocate, and resolving a channel formats
//! diagnostics. And `MH_EnableHook` freezes every thread in the process, which is the one thing that
//! must not happen while another thread sits in the loader.
//!
//! So the install is asynchronous no matter which trigger is chosen - and once that is settled, a
//! signal buys nothing that a bounded wait does not, while `LdrRegisterDllNotification` would add an
//! undocumented entry point that ships with "may be changed or removed from Windows without further
//! notice". The watcher already waits on the core's handle for the whole session - it now waits with a
//! timeout instead of forever, and looks around each time it expires.
//!
//! The consequence is a race that is NOT an oversight: between the module arriving and the hook
//! landing, the target's calls run real. That window is the price of not freezing threads inside the
//! loader, and the audit is what makes it honest.

use std::ffi::{c_void, CString};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use chrono_ctl::{
    CHANNEL_COUNT, CHANNELS, ChannelDef, ChannelModule, Ctl, IDX_GFS, IDX_MWFMO, IDX_MWFMOEX, IDX_SETCTIMER,
    IDX_SETTIMER, IDX_TIMEGETTIME, IDX_TIMESETEVENT, IDX_WSAWFME, read_frame_stats, read_installed, read_late_installed,
    set_channels_installed, set_failed_channels, set_late_installed,
};
use minhook::{MH_STATUS, MinHook};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_PIN, GetModuleHandleA, GetModuleHandleExA, GetModuleHandleExW, GetProcAddress,
};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::core::{PCSTR, PCWSTR, s};

use crate::log;
use crate::block::{ctl_ptr, DETACHED, live_cov, still_ours};
use crate::duration::{h_frame_stats, h_timegettime};
use crate::follow::{find_window_question, kills_are_seen};
use crate::install::headers_of;
use crate::originals::{
    O_FRAME_STATS, O_KILLTIMER, O_MWFMO, O_MWFMOEX, O_QPC, O_SETCTIMER, O_SETTIMER, O_TIMEGETTIME, O_TIMESETEVENT,
    O_WSAWFME,
};
use crate::timers::{h_killtimer, h_setctimer, h_settimer, h_timesetevent};
use crate::waits::{h_mwfmo, h_mwfmoex, h_wsawfme};

/// Channels whose module was absent at `DllMain` and which the session still wants. Filled ONCE by
/// `install` from what it could not resolve, then cleared bit by bit as each one is settled. Zero
/// means the watcher can go back to blocking forever, which is the steady state of a target whose
/// modules were all present at startup.
pub(crate) static LATE_TODO: AtomicU64 = AtomicU64::new(0);

/// Channels whose module and export were there and whose detour could not be made or switched on, at
/// startup or in the late scan. Published to `Cov::failed_channels`, by `install` with the installed
/// mask and by the watcher after each scan that added to it.
///
/// Without it, a failed detour in an optional module read in the report exactly like a module the
/// application never loaded - no line at all - while the application called the real function. A
/// missing export is left out on purpose: then the application cannot call the function either.
pub(crate) static HOOK_FAILED: AtomicU64 = AtomicU64::new(0);

/// Has `install` published its coverage mask yet.
///
/// This is R1, and it is a real ordering hazard rather than a theoretical one: `install` enables the
/// detours BEFORE it stores `pending`, a detour calls `detached()`, and `detached()` is what spawns
/// this watcher. So the watcher can exist while the mask is still unwritten, and a late bit ORed in
/// during that gap would be erased by the plain volatile store that follows. The watcher simply does
/// not touch the Cov until this flag says the store has happened.
pub(crate) static INSTALL_DONE: AtomicBool = AtomicBool::new(false);

/// The slot a channel's trampoline goes into, whatever function type it holds - so the late channels
/// stand in one table ([`late_site`]) although each slot has a type of its own (R5-A11).
trait Trampoline: Sync {
    fn is_set(&self) -> bool;
    /// # Safety
    /// `original` must be the trampoline MinHook made for this slot's function.
    unsafe fn set_from(&self, original: *mut c_void);
}

impl<T: Copy + Send + Sync> Trampoline for OnceLock<T> {
    fn is_set(&self) -> bool {
        self.get().is_some()
    }

    unsafe fn set_from(&self, original: *mut c_void) {
        // SAFETY: the caller hands the trampoline for this slot's function type, a function pointer
        // the size of `*mut c_void`.
        let _ = self.set(unsafe { std::mem::transmute_copy::<*mut c_void, T>(&original) });
    }
}

/// Each channel whose module may arrive after `DllMain`, with its detour and the slot for its
/// trampoline: the one table the late scan installs from (R5-A11). `None` for every other channel. A
/// test holds it to `chrono_ctl::LATE_CHANNELS` both ways, so a channel added to a module that may arrive late
/// without a site here fails there instead of being owed for ever.
fn late_site(idx: usize) -> Option<(*mut c_void, &'static dyn Trampoline)> {
    let site: (*mut c_void, &'static dyn Trampoline) = match idx {
        IDX_MWFMO => (h_mwfmo as *const () as *mut c_void, &O_MWFMO),
        IDX_MWFMOEX => (h_mwfmoex as *const () as *mut c_void, &O_MWFMOEX),
        IDX_SETTIMER => (h_settimer as *const () as *mut c_void, &O_SETTIMER),
        IDX_SETCTIMER => (h_setctimer as *const () as *mut c_void, &O_SETCTIMER),
        IDX_TIMESETEVENT => (h_timesetevent as *const () as *mut c_void, &O_TIMESETEVENT),
        IDX_TIMEGETTIME => (h_timegettime as *const () as *mut c_void, &O_TIMEGETTIME),
        IDX_WSAWFME => (h_wsawfme as *const () as *mut c_void, &O_WSAWFME),
        IDX_GFS => (h_frame_stats as *const () as *mut c_void, &O_FRAME_STATS),
        _ => return None,
    };
    Some(site)
}

/// Is there still a channel worth looking for.
pub(crate) fn late_pending() -> bool {
    LATE_TODO.load(Ordering::Relaxed) != 0
}

/// Get a handle to an already-loaded module and PIN it for the life of the process.
///
/// Pinning, not a plain `GetModuleHandleA`, and the reason is correctness rather than convenience.
/// A hook is bytes written into the module's own code: if the target later calls `FreeLibrary` and
/// the module unmaps, those bytes go with it while our coverage mask still claims the channel is
/// substituted - the audit would be lying (untouchable rule 4), and a call through a stale trampoline
/// is worse than a lie. `GET_MODULE_HANDLE_EX_FLAG_PIN` is documented as keeping the module loaded
/// "until the process is terminated, no matter how many times FreeLibrary is called".
///
/// This is NOT the force-load that `make_hook` deliberately avoids. We never bring in a module the
/// target did not want - `GetModuleHandleExA` fails for a module that was never loaded, and we simply
/// look again later. We only refuse to let go of one the target already chose to load.
pub(crate) unsafe fn pin_module(name: PCSTR) -> Option<HMODULE> { unsafe {
    let mut h = HMODULE::default();
    match GetModuleHandleExA(GET_MODULE_HANDLE_EX_FLAG_PIN, name, &mut h) {
        Ok(()) if !h.is_invalid() => Some(h),
        _ => None,
    }
}}

/// [`pin_module`] for the copy in the system folder and no other, where a process may hold two libraries of one
/// name. `name` is what [`ChannelModule::late_dll`] answers: ASCII, with its NUL.
unsafe fn pin_system_module(name: &[u8]) -> Option<HMODULE> { unsafe {
    let mut path = [0u16; 320];
    let folder = GetSystemDirectoryW(Some(&mut path)) as usize;
    let rest = path.get_mut(folder..).filter(|rest| folder != 0 && rest.len() > name.len())?;
    rest[0] = u16::from(b'\\');
    for (to, from) in rest[1..].iter_mut().zip(name) {
        *to = u16::from(*from);
    }
    let mut h = HMODULE::default();
    match GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_PIN, PCWSTR(path.as_ptr()), &mut h) {
        Ok(()) if !h.is_invalid() => Some(h),
        _ => None,
    }
}}

/// The module a late channel lives in, pinned, once the application has loaded it.
///
/// `dxgi.dll` is the one looked for in the system folder. The overlays and wrappers games are used with come as
/// a `dxgi.dll` beside the program, which may load the system's own behind it, and by name alone the first of
/// the two answers. While the application's is the only one, the channel is reported as not covered and stays
/// owed: that library may answer for the frame time stamp itself, and the system's may still come. When it
/// does, the channel is no longer a failed one.
unsafe fn late_module(ch: &ChannelDef) -> Option<HMODULE> { unsafe {
    let name = ch.module.late_dll()?;
    if ch.module != ChannelModule::Dxgi {
        return pin_module(PCSTR(name.as_ptr()));
    }
    GetModuleHandleA(PCSTR(name.as_ptr())).ok()?;
    let system = pin_system_module(name);
    match system {
        Some(_) => HOOK_FAILED.fetch_and(!ch.bit, Ordering::Relaxed),
        None => HOOK_FAILED.fetch_or(ch.bit, Ordering::Relaxed),
    };
    system
}}

/// Where a late channel's function lies in its module, or `None` with the reason in the log. A missing export
/// is nothing to report, because then the application cannot call the function either. A frame time stamp that
/// is not hooked is one it can call, so that goes into `HOOK_FAILED` (ADR-34).
///
/// # Safety
/// `module` must be a live, pinned module handle.
unsafe fn late_target(module: HMODULE, ch: &ChannelDef) -> Option<usize> { unsafe {
    if ch.module == ChannelModule::Dxgi {
        let found = frame_stats_in(module, ctl_ptr().map(|ctl| ctl as *const Ctl), O_QPC.get().is_some());
        if let Err(why) = found {
            HOOK_FAILED.fetch_or(ch.bit, Ordering::Relaxed);
            log(&format!("[chrono_hook] late: {} is not hooked, {why}", ch.name));
        }
        return found.ok();
    }
    let Ok(cname) = CString::new(ch.export()) else {
        log(&format!("[chrono_hook] late: bad channel name: {}", ch.name));
        return None;
    };
    let export = GetProcAddress(module, PCSTR(cname.as_ptr() as *const u8));
    if export.is_none() {
        log(&format!("[chrono_hook] late: no export: {}", ch.export()));
    }
    export.map(|function| function as *const () as usize)
}}

/// Where the frame time stamp lies in the `dxgi.dll` loaded as `module`, or why it must not be hooked there.
///
/// `counter_hooked` says whether the counter is on the session. A trampoline kept is enough to know: `install`
/// switches its detours on together or not at all. Without the counter the detour would leave every stamp as
/// it came, and the report would list as covered a channel that covers nothing.
///
/// The site comes from the control block, so it is used only when the block is still this session's after the
/// read, like a clock value (`still_ours`).
///
/// # Safety
/// `module` must be a live module handle and `ctl` a mapped control block.
unsafe fn frame_stats_in(module: HMODULE, ctl: Option<*const Ctl>, counter_hooked: bool) -> Result<usize, &'static str> { unsafe {
    if !counter_hooked {
        return Err("because the counter its stamps are put on is not");
    }
    let ctl = ctl.ok_or("because there is no session to ask where it lies")?;
    let site = read_frame_stats(ctl);
    if !still_ours(ctl) {
        return Err("because the session has ended");
    }
    site.address_in(module.0 as usize, headers_of(module)).ok_or("because the core did not say where this dxgi.dll keeps it")
}}

/// Resolve, create and record ONE late channel's detour. Mirrors `make_hook`, with two differences
/// that both come from running after startup instead of during it.
///
/// The bit leaves `LATE_TODO` whether or not this succeeds. The module is present by the time we get
/// here, so a missing export is a permanent answer, not a temporary one - retrying it every 100 ms
/// for the rest of the session would burn the target's CPU to re-learn the same no (R6).
///
/// The trampoline is stored in `slot` BEFORE anything enables the detour, exactly as `make_hook`
/// does. Reversing that would let a detour fire with no original to call (R4). A created detour goes
/// into `created` with its channel bit and address, for `enable_late`, and one that cannot be created
/// goes into `HOOK_FAILED`.
///
/// # Safety
/// `detour` must be correct for `slot`, and `module` must be a live, pinned module handle.
unsafe fn late_one(
    created: &mut Vec<(u64, usize)>,
    module: HMODULE,
    idx: usize,
    detour: *mut c_void,
    slot: &dyn Trampoline,
) { unsafe {
    let ch = &CHANNELS[idx];
    LATE_TODO.fetch_and(!ch.bit, Ordering::Relaxed);
    if slot.is_set() {
        return; // already installed at DllMain time - nothing owed here
    }
    let Some(target) = late_target(module, ch) else {
        return;
    };
    match MinHook::create_hook(target as *mut c_void, detour) {
        Ok(original) => {
            slot.set_from(original);
            created.push((ch.bit, target));
        }
        Err(e) => {
            HOOK_FAILED.fetch_or(ch.bit, Ordering::Relaxed);
            log(&format!("[chrono_hook] late: create_hook {} failed: {e:?}", ch.name));
        }
    }
}}

/// The bit `KillTimer` goes through a batch under. It is no channel, so the bit is none of theirs and is taken
/// out of what the batch answers.
const KILL_BIT: u64 = 1 << 63;
const _: () = assert!(CHANNEL_COUNT < 63);

/// Create the detour on `KillTimer`, once user32 is there and before the ones that set window timers: a batch
/// that fails goes on one by one in this order, and a timer the application killed unseen must never be set
/// again (ADR-36).
///
/// # Safety
/// `user32` must be the live, pinned handle of user32.
unsafe fn late_kill(created: &mut Vec<(u64, usize)>, user32: HMODULE) { unsafe {
    if O_KILLTIMER.get().is_some() {
        return;
    }
    find_window_question(user32);
    let Some(target) = GetProcAddress(user32, s!("KillTimer")).map(|function| function as *const () as usize) else {
        return;
    };
    match MinHook::create_hook(target as *mut c_void, h_killtimer as *const () as *mut c_void) {
        Ok(original) => {
            O_KILLTIMER.set_from(original);
            created.push((KILL_BIT, target));
        }
        Err(e) => log(&format!("[chrono_hook] late: create_hook KillTimer failed: {e:?}")),
    }
}}

/// One look for modules that arrived after `DllMain`, and an install for whatever is now reachable.
///
/// Ordering is the whole safety argument here (R2). Every module handle and every export address is
/// resolved, and every trampoline built, BEFORE a single hook is enabled - because `MH_EnableHook`
/// freezes all other threads, and calling into the loader while threads are frozen is how a hooking
/// library deadlocks a process. Enabling is the last step, one freeze for the whole batch and one per
/// detour only when the batch fails (`enable_late`), so a failure leaves the ones that went live
/// counted, the ones that did not recorded, and the ones installed at startup untouched (R4-W7).
pub(crate) unsafe fn late_scan() { unsafe {
    if !INSTALL_DONE.load(Ordering::Acquire) {
        return; // install has not published its mask yet (R1)
    }
    if DETACHED.load(Ordering::SeqCst) {
        LATE_TODO.store(0, Ordering::Relaxed);
        return; // the session is over - never install into a target that went back to real time
    }
    let todo = LATE_TODO.load(Ordering::Relaxed);
    if todo == 0 {
        return;
    }

    let failed_before = HOOK_FAILED.load(Ordering::Relaxed);
    let mut created: Vec<(u64, usize)> = Vec::new();
    // Each channel still owed, its module pinned by name and its detour from the one table. A module the
    // application has not loaded yet leaves its channels owed for the next look.
    for (idx, ch) in CHANNELS.iter().enumerate() {
        if todo & ch.bit == 0 {
            continue;
        }
        let Some(m) = late_module(ch) else { continue };
        if matches!(idx, IDX_SETTIMER | IDX_SETCTIMER) {
            late_kill(&mut created, m);
        }
        match late_site(idx) {
            Some((detour, slot)) => late_one(&mut created, m, idx, detour, slot),
            // A late channel with no site: a test holds this to never, and should it happen the channel
            // is reported as not covered rather than looked for at every poll for ever.
            None => {
                LATE_TODO.fetch_and(!ch.bit, Ordering::Relaxed);
                HOOK_FAILED.fetch_or(ch.bit, Ordering::Relaxed);
                log(&format!("[chrono_hook] late: no site for {}", ch.name));
            }
        }
    }

    // Only what went live may be claimed, and what did not is recorded: a failed detour in a module the
    // application loaded is a channel it calls on the real clock, and the audit lists it as not covered
    // instead of reading it as a module that never arrived.
    let (newly, failed) =
        enable_late(&created, |batch| queue_and_apply(batch), |bit, target| enable_one_late(bit, target));
    if newly & KILL_BIT != 0 {
        kills_are_seen();
    }
    let (newly, failed) = (newly & !KILL_BIT, failed & !KILL_BIT);
    let failed_now = HOOK_FAILED.fetch_or(failed, Ordering::Relaxed) | failed;
    if let Some(c) = live_cov() {
        if newly != 0 {
            // The late mask FIRST, the coverage mask second. The mechanism reads the two as an
            // intersection, so this order cannot produce a warning about a channel the report does not
            // list - and the other order could not either. Stated rather than left to luck.
            set_late_installed(c, read_late_installed(c) | newly);
            // OR, never a plain store: `install` owns the startup bits and this thread owns the late
            // ones. Read-modify-write is safe here because this is the only writer after INSTALL_DONE.
            set_channels_installed(c, read_installed(c) | newly);
        }
        // A whole-mask write, safe for the same reason. The mechanism asks it only about channels the
        // installed mask does not hold, so the order of the two writes cannot show a live channel as
        // failed once both have landed.
        if failed_now != failed_before {
            set_failed_channels(c, failed_now);
        }
    }
    if newly != 0 {
        log(&format!("[chrono_hook] late: installed 0x{newly:x}"));
    }
}}

/// Enable the late detours with one freeze, and one at a time only when that fails (R4-W7). Answers the
/// bits that went live and the bits that did not.
///
/// One freeze for the batch because each costs tens of milliseconds - measured at about 42 ms on the
/// owner's machine, most of it MinHook's snapshot of every thread in the system - and a detour switched
/// on after it leaves its channel on the real clock that much longer. Six detours one by one took about
/// 257 ms. Not `enable_all_hooks`, though: a take-back through `disable_all_hooks` would also switch off
/// every detour `install` enabled at startup. `batch` is MinHook's queue, which applies only what was
/// queued, and `one` is the fallback for a batch that stopped part-way.
fn enable_late(
    created: &[(u64, usize)],
    batch: impl FnOnce(&[(u64, usize)]) -> bool,
    mut one: impl FnMut(u64, usize) -> bool,
) -> (u64, u64) {
    let attempted = created.iter().fold(0, |mask, &(bit, _)| mask | bit);
    if attempted == 0 {
        return (0, 0);
    }
    if batch(created) {
        return (attempted, 0);
    }
    let live = created.iter().filter(|&&(bit, target)| one(bit, target)).fold(0, |mask, &(bit, _)| mask | bit);
    (live, attempted & !live)
}

/// The batch half of `enable_late`: queue every late detour, then apply the queue under one freeze.
///
/// The queue stops at the first detour it cannot write and leaves the ones before it live
/// (`MH_ApplyQueued`, minhook-0.9.0 `hook.c`), which is why a failure goes on to each detour's own enable
/// rather than being read as "none of them". A detour that could not be queued is not applied here, and
/// its own enable reaches it the same way.
///
/// # Safety
/// Every address must be a detour `late_one` created.
unsafe fn queue_and_apply(created: &[(u64, usize)]) -> bool { unsafe {
    created.iter().all(|&(_, target)| MinHook::queue_enable_hook(target as *mut c_void).is_ok())
        && MinHook::apply_queued().is_ok()
}}

/// The fallback half of `enable_late`: one detour's own enable, after a batch that failed part-way.
///
/// "Already on" is a detour the batch switched on before it stopped, and it is live. Counting it as
/// failed would do worse than put a wrong line in the report: the take-out below, applied by the next
/// module's batch, would switch off a detour the coverage mask claims. A detour that really failed is
/// taken out of the queue for the same reason, so no later batch switches it on behind the mask's back.
///
/// # Safety
/// `target` must be a detour `late_one` created.
unsafe fn enable_one_late(bit: u64, target: usize) -> bool { unsafe {
    let answer = MinHook::enable_hook(target as *mut c_void);
    if went_live(&answer) {
        return true;
    }
    let _ = MinHook::queue_disable_hook(target as *mut c_void);
    log(&format!("[chrono_hook] late: enable_hook for channel bit 0x{bit:x} failed: {answer:?}"));
    false
}}

/// Whether one detour's own enable left it live: switched on now, or already on.
fn went_live(answer: &Result<(), MH_STATUS>) -> bool {
    matches!(answer, Ok(()) | Err(MH_STATUS::MH_ERROR_ENABLED))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    use chrono_ctl::frame_stats::{FrameStatsSite, ImageBuild};
    use chrono_ctl::{LATE_CHANNELS, write_frame_stats};
    use windows::Win32::Foundation::FreeLibrary;
    use windows::Win32::System::LibraryLoader::LoadLibraryW;

    /// R5-A11: every channel whose module may arrive late has a site in the late table, and the table holds
    /// nothing else. A channel added to one of those modules joins `LATE_CHANNELS` by itself (it is read off
    /// the channel table), so without a site here it would be owed to the watcher for ever.
    #[test]
    fn every_late_channel_has_a_site_and_the_table_holds_only_late_channels() {
        for (idx, ch) in CHANNELS.iter().enumerate() {
            assert_eq!(late_site(idx).is_some(), LATE_CHANNELS & ch.bit != 0, "{}", ch.name);
        }
        assert_eq!(LATE_CHANNELS.count_ones(), 8, "eight channels live in a module that may arrive late");
    }

    /// Late detours go on in one batch, one freeze for all of them. Only a batch that fails falls back to
    /// each detour's own enable, where a failure in the middle neither stops the ones after it nor gets
    /// its own channel counted, and comes back as failed so the audit can list it (R4-W7).
    #[test]
    fn late_detours_go_on_in_one_batch_and_one_by_one_only_when_it_fails() {
        let created = [(0b001, 10), (0b010, 20), (0b100, 30)];
        let tried = Cell::new(0);
        let one = |_bit, target| {
            tried.set(tried.get() + 1);
            target != 20
        };

        let batched = Cell::new(0);
        let whole = enable_late(&created, |b| { batched.set(b.len()); true }, one);
        assert_eq!(whole, (0b111, 0), "a batch that went through claims every detour in it");
        assert_eq!((batched.get(), tried.get()), (3, 0), "one batch of three, no detour on its own");

        let split = enable_late(&created, |_| false, one);
        assert_eq!(split, (0b101, 0b010), "only the two that went live are claimed, the third is failed");
        assert_eq!(tried.get(), 3, "a failure does not stop the ones after it");

        let called = Cell::new(false);
        assert_eq!(enable_late(&[], |_| { called.set(true); true }, one), (0, 0));
        assert!(!called.get(), "nothing created, nothing to freeze the threads for");
    }

    /// A game may carry a `dxgi.dll` of its own beside the system's. The stamp is hooked in the system's, and
    /// while only the other one is there the channel counts as not covered.
    #[test]
    fn the_frame_time_stamp_is_looked_for_in_the_system_library() {
        let ch = &CHANNELS[IDX_GFS];
        let system = std::path::PathBuf::from(std::env::var_os("SystemRoot").expect("SystemRoot")).join("System32");
        let folder = std::env::temp_dir().join(format!("chrono-own-dxgi-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("a folder for the program's own library");
        let own = folder.join("dxgi.dll");
        std::fs::copy(system.join("version.dll"), &own).expect("any library will do for the program's own");
        let load = |path: &std::path::Path| {
            let wide: Vec<u16> = path.to_string_lossy().encode_utf16().chain([0]).collect();
            // SAFETY: two libraries of Windows, one of them under another name.
            unsafe { LoadLibraryW(PCWSTR(wide.as_ptr())) }.expect("the library loads")
        };
        let failed = || HOOK_FAILED.load(Ordering::Relaxed) & ch.bit != 0;
        // SAFETY: both modules stay loaded, the one of the program's own until it is freed at the end.
        unsafe {
            assert_eq!(late_module(ch), None, "nothing of that name is loaded yet");
            assert!(!failed(), "a program without Direct3D misses nothing");
            let own = load(&own);
            assert_eq!(late_module(ch), None, "the program's own is not where the stamp is hooked");
            assert!(failed(), "a program that may read its stamps elsewhere is told so");
            let real = load(&system.join("dxgi.dll"));
            assert_eq!(late_module(ch), Some(real), "and once the system's is there, it is found behind the other");
            assert!(!failed(), "found, it is no longer a channel that failed");
            let _ = FreeLibrary(own);
        }
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// The stamp is hooked where the core said, and only with the counter on the session beside it. This test
    /// program stands in for the library: any loaded image has a build of its own.
    #[test]
    fn the_frame_time_stamp_is_hooked_only_beside_the_counter() {
        // SAFETY: the handle of this program, loaded for as long as it runs, and a block of the test's own.
        unsafe {
            let program = GetModuleHandleA(PCSTR::null()).expect("this program is loaded");
            let build = ImageBuild::of(headers_of(program)).expect("its headers name a build");
            // Zeroed where it lies: the block is larger than the stack of a test thread.
            let mut block = Box::<Ctl>::new_zeroed().assume_init();
            let ctl = &raw mut *block;
            assert!(frame_stats_in(program, Some(ctl), true).is_err(), "the core could not tell where it lies");
            write_frame_stats(ctl, FrameStatsSite { offset: 0x1000, build });
            assert_eq!(frame_stats_in(program, Some(ctl), true), Ok(program.0 as usize + 0x1000));
            assert!(frame_stats_in(program, Some(ctl), false).is_err(), "the stamp would stay real and count as covered");
            assert!(frame_stats_in(program, None, true).is_err(), "no session");
        }
    }

    /// After a batch that stopped part-way, a detour it already switched on answers "already enabled" to
    /// its own enable, and that is live. Read as failed, its channel would be reported uncovered and taken
    /// out of the queue, and the next batch would switch it off under a mask that claims it.
    #[test]
    fn a_detour_the_batch_already_switched_on_counts_as_live() {
        assert!(went_live(&Ok(())));
        assert!(went_live(&Err(MH_STATUS::MH_ERROR_ENABLED)));
        assert!(!went_live(&Err(MH_STATUS::MH_ERROR_MEMORY_PROTECT)));
        assert!(!went_live(&Err(MH_STATUS::MH_ERROR_NOT_CREATED)));
    }
}
