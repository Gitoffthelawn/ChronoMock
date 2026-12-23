//! Creating one channel's detour: where it goes, and whether every caller of the channel passes there.

use std::ffi::{c_void, CString};
use std::sync::OnceLock;
use std::sync::atomic::Ordering;

use chrono_ctl::{ChannelModule, CHANNELS, indirect_jump_slot};
use minhook::MinHook;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
use windows::core::{PCSTR, s};

use crate::log;
use crate::late::{HOOK_FAILED, pin_module};

/// Where a channel's detour goes, and whether every caller of the channel passes through that address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DetourSite {
    at: usize,
    every_caller: bool,
}

/// Where a channel's detour goes, from where its kernel32 entry leads (`side`, `None` for a channel
/// of any other kind, whose detour stands on its own entry).
///
/// One body under both names (`KernelBaseSide::Same`: a forwarder already resolved to kernelbase, or
/// a stub one indirect jump away) is detoured in kernelbase, where both paths meet. Otherwise the
/// detour stays on kernel32's entry, and what that covers depends on the kind:
/// - `KernelBaseBehindKernel32` with two bodies (`Separate`): the callers that go through kernel32
///   keep the session clock, but the callers that reach kernelbase through the api-set - the dynamic
///   C runtime among them - read the real one. The site does not cover every caller, so the channel
///   is reported uncovered. Until R5 (P4) the bit was set and the report said covered.
/// - `KernelBaseAndKernel32` with two bodies: kernel32's half, and `make_kernelbase_copy_hook` takes
///   kernelbase's and settles the bit.
/// - `Absent`: kernelbase has no export of that name for the api-set to reach.
///
/// Staying on kernel32 is the safety argument. An entry of a shape nobody measured keeps the detour
/// exactly where it was before the move into kernelbase, and `make_hook` does the same when the detour
/// cannot be created at the site. So the worst a Windows build we have never seen can do is the old
/// coverage, never less - and since R5 the audit says so instead of claiming the channel.
fn detour_site(module: ChannelModule, entry: usize, side: Option<KernelBaseSide>) -> DetourSite {
    match (module, side) {
        (_, Some(KernelBaseSide::Same(own))) => DetourSite { at: own, every_caller: true },
        (ChannelModule::KernelBaseBehindKernel32, Some(KernelBaseSide::Separate(_))) => {
            DetourSite { at: entry, every_caller: false }
        }
        _ => DetourSite { at: entry, every_caller: true },
    }
}

/// Whether a detour created at `placed` may set its channel's coverage bit: only when it stands at
/// a site every caller passes. A detour that could not be made in kernelbase and went onto kernel32's
/// entry instead keeps the kernel32 callers on the session clock, while the callers that reach
/// kernelbase through the api-set run past it - so the audit says uncovered (R5, P4).
fn claims_every_caller(site: DetourSite, placed: usize) -> bool {
    site.every_caller && placed == site.at
}

/// What kernelbase holds under a kernel32 export's name, seen from kernel32's entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KernelBaseSide {
    /// Kernel32's entry IS kernelbase's export (a forwarder `GetProcAddress` already resolved) or one
    /// indirect jump away from it, so one detour at this address sees both paths.
    Same(usize),
    /// Kernelbase's export is a different body from the one kernel32's entry runs.
    Separate(usize),
    /// Kernelbase is not loaded or does not export the name. Already logged.
    Absent,
}

/// Where kernelbase's export of `name` stands relative to kernel32's `entry`. The slot read cannot
/// fault: it is the very pointer the CPU loads whenever it executes this entry.
///
/// # Safety
/// `entry` must be the address of a function exported by kernel32 in this process.
unsafe fn kernelbase_side(entry: usize, name: PCSTR, label: &str) -> KernelBaseSide { unsafe {
    let Ok(kernelbase) = GetModuleHandleA(s!("kernelbase.dll")) else {
        log(&format!("[chrono_hook] kernelbase not loaded, {label} stays on kernel32"));
        return KernelBaseSide::Absent;
    };
    let Some(own) = GetProcAddress(kernelbase, name) else {
        log(&format!("[chrono_hook] kernelbase does not export {label}, it stays on kernel32"));
        return KernelBaseSide::Absent;
    };
    let own = own as *const () as usize;
    if entry == own {
        return KernelBaseSide::Same(own);
    }
    let code = core::ptr::read_unaligned(entry as *const [u8; 12]);
    if let Some(slot) = indirect_jump_slot(&code, entry, cfg!(target_pointer_width = "64"))
        && core::ptr::read_unaligned(slot as *const usize) == own
    {
        return KernelBaseSide::Same(own);
    }
    KernelBaseSide::Separate(own)
}}

/// The second detour of a `ChannelModule::KernelBaseAndKernel32` channel: kernelbase's own copy, for
/// the callers that reach it through the api-set. `make_hook` has placed the first one already, on
/// kernel32's entry, or on kernelbase's export when the two are one body, and then there is nothing
/// left to do here.
///
/// The channel counts as covered only when BOTH bodies are detoured, so this function never sets the
/// bit and takes it back when the copy cannot be detoured (`settle_second_body`). The failure of either
/// is logged, and the other one's callers keep their detour, but the audit reports the channel as
/// uncovered, because one of its two sets of callers reads the real tick count.
///
/// # Safety
/// `detour` must be correct for `slot`, and `slot` must not be the first detour's.
pub(crate) unsafe fn make_kernelbase_copy_hook<T: Copy>(
    pending: &mut u64,
    k32: HMODULE,
    idx: usize,
    detour: *mut c_void,
    slot: &OnceLock<T>,
) { unsafe {
    let ch = &CHANNELS[idx];
    let Ok(cname) = CString::new(ch.export()) else {
        return;
    };
    let name = PCSTR(cname.as_ptr() as *const u8);
    let Some(entry) = GetProcAddress(k32, name) else {
        return; // make_hook logged the missing export
    };
    let KernelBaseSide::Separate(own) = kernelbase_side(entry as *const () as usize, name, ch.name) else {
        return;
    };
    let created = match MinHook::create_hook(own as *mut c_void, detour) {
        Ok(original) => {
            let _ = slot.set(std::mem::transmute_copy::<*mut c_void, T>(&original));
            true
        }
        Err(e) => {
            log(&format!(
                "[chrono_hook] create_hook {} in kernelbase failed: {e:?}, a caller that goes through \
                 the api-set is not covered, so the channel is reported uncovered",
                ch.name
            ));
            false
        }
    };
    *pending = settle_second_body(*pending, ch.bit, created);
}}

/// The coverage mask once the second detour of a two-body channel has been attempted.
///
/// The bit is the audit's claim that every caller of the channel reads the session's clock, and with
/// two bodies that holds only when both are detoured. So the second body never sets the bit (a first
/// body that failed leaves it clear) and takes it back when it fails itself - the two cases where one
/// of the two sets of callers keeps reading the real tick count while the report would say covered.
fn settle_second_body(pending: u64, bit: u64, created: bool) -> u64 {
    if created { pending } else { pending & !bit }
}

/// Resolve, create, and record one channel's detour. Best-effort: a missing export
/// or a failed hook logs and leaves the bit unset (honest partial), never aborts the
/// rest. The export name and module come from `CHANNELS[idx]` - single source.
///
/// The bit goes into `pending`, NOT into this process's `Cov`: `MinHook::create_hook` only
/// PREPARES a trampoline, and the detour goes live only at `enable_all_hooks`. `install`
/// publishes `pending` to the `Cov` after that call succeeds, so a target whose hooks were
/// prepared but never enabled (an AV blocking the code-section write, a CFG conflict) reports
/// zero covered channels instead of a full set that never ran - rule 4, the audit never claims
/// a channel it did not cover.
///
/// # Safety
/// `detour` must be correct for `slot`.
pub(crate) unsafe fn make_hook<T: Copy>(
    pending: &mut u64,
    k32: HMODULE,
    ntdll: HMODULE,
    idx: usize,
    detour: *mut c_void,
    slot: &OnceLock<T>,
) { unsafe {
    let ch = &CHANNELS[idx];
    let module = match ch.module {
        // Resolved in kernel32 first either way. The second kind then follows the entry into
        // kernelbase below, once there is an address to follow.
        ChannelModule::Kernel32
        | ChannelModule::KernelBaseBehindKernel32
        | ChannelModule::KernelBaseAndKernel32 => k32,
        ChannelModule::Ntdll => ntdll,
        // Never asked for here: its function is no export, and only the late scan knows its address
        // (`late::late_target`), whether the module came with the program or after it.
        ChannelModule::Dxgi => return,
        // user32 may be absent in a console or service target, winmm too, and ws2_32 in a target that
        // never touches the network - each is resolved here by its name (`ChannelModule::late_dll`) rather
        // than force-loaded, because forcing a DLL the target never needed would change its behavior.
        // Absent -> honest partial, and the late scan looks again. Pinned when present, as the late scan
        // does (R5, P27): a module the target frees later would take our detour bytes with it while the
        // mask still claims the channel.
        ChannelModule::User32 | ChannelModule::Winmm | ChannelModule::Ws2_32 => {
            let pinned = match ch.module.late_dll() {
                Some(dll) => pin_module(PCSTR(dll.as_ptr())),
                None => None,
            };
            match pinned {
                Some(h) => h,
                None => {
                    log(&format!("[chrono_hook] {:?} not loaded, skipping: {}", ch.module, ch.name));
                    return;
                }
            }
        }
        // kernelbase is present in every Win32 process (kernel32 is built on it), so this lookup is
        // not the lazy "maybe absent" case the three above are - it is where the exports actually
        // live. A failure here is a real gap, and the audit reports it as one rather than dropping
        // the channel, because the target certainly CAN call these.
        ChannelModule::KernelBase => match GetModuleHandleA(s!("kernelbase.dll")) {
            Ok(h) => h,
            Err(_) => {
                log(&format!("[chrono_hook] kernelbase not loaded, skipping: {}", ch.name));
                return;
            }
        },
    };
    let cname = match CString::new(ch.export()) {
        Ok(c) => c,
        Err(_) => {
            log(&format!("[chrono_hook] bad channel name: {}", ch.name));
            return;
        }
    };
    let target = match GetProcAddress(module, PCSTR(cname.as_ptr() as *const u8)) {
        Some(f) => f,
        None => {
            log(&format!("[chrono_hook] no export: {}", ch.export()));
            return;
        }
    };
    let entry = target as *const () as usize;
    let name = PCSTR(cname.as_ptr() as *const u8);
    let side = match ch.module {
        ChannelModule::KernelBaseBehindKernel32 | ChannelModule::KernelBaseAndKernel32 => {
            Some(kernelbase_side(entry, name, ch.name))
        }
        _ => None,
    };
    let site = detour_site(ch.module, entry, side);
    if !site.every_caller {
        log(&format!(
            "[chrono_hook] kernel32's {} does not lead to kernelbase, so it stays hooked on kernel32, a \
             caller that goes through the api-set is not covered, and the channel is reported uncovered",
            ch.name
        ));
    }
    // A detour that cannot be created in kernelbase (a prologue MinHook cannot relocate, another
    // hooking library there first) retries on kernel32's entry, which is where it stood before the
    // move. Without this the channel would install nowhere, and the kernel32 callers it covered
    // before would lose it - the one outcome the move promises never to cause. It does not claim the
    // channel, though: the api-set callers go straight to kernelbase (`claims_every_caller`).
    let mut placed = site.at;
    let created = match MinHook::create_hook(site.at as *mut c_void, detour) {
        Err(e) if site.at != entry => {
            log(&format!(
                "[chrono_hook] create_hook {} in kernelbase failed: {e:?}, retrying on kernel32's entry - \
                 a caller that goes through the api-set is not covered, so the channel is reported uncovered",
                ch.name
            ));
            placed = entry;
            MinHook::create_hook(entry as *mut c_void, detour)
        }
        other => other,
    };
    match created {
        Ok(original) => {
            let _ = slot.set(std::mem::transmute_copy::<*mut c_void, T>(&original));
            if claims_every_caller(site, placed) {
                *pending |= ch.bit;
            }
        }
        Err(e) => {
            // The module and the export are there, so the application can call this and will reach the
            // real function. Recorded, because for an optional module nothing else tells this apart from
            // a module it never loaded.
            HOOK_FAILED.fetch_or(ch.bit, Ordering::Relaxed);
            log(&format!("[chrono_hook] create_hook {} failed: {e:?}", ch.name));
        }
    }
}}

/// Enable every created detour, or take back the ones that went live when that fails (R4-W7).
///
/// MinHook enables the detours one by one, with every other thread frozen, and stops at the first one
/// it cannot write, leaving the ones before it live (`EnableAllHooksLL`, minhook-0.9.0 `hook.c`). Those
/// would put part of the application on the session's clock while the audit, which publishes nothing
/// after a failure, says none of it is. Disabling writes the original bytes back and keeps every
/// trampoline, so a detour that somehow stayed live still has an original to call (`remove_hook` would
/// free them). The answer names what happened, for the log.
pub(crate) fn enable_or_take_back<E: std::fmt::Debug>(
    enable: impl FnOnce() -> Result<(), E>,
    disable: impl FnOnce() -> Result<(), E>,
) -> Result<(), String> {
    let Err(e) = enable() else {
        return Ok(());
    };
    Err(match disable() {
        Ok(()) => format!("enable_all_hooks: {e:?}, every detour that went live was taken back"),
        Err(d) => format!(
            "enable_all_hooks: {e:?}, and taking the live ones back failed too ({d:?}), so part of the \
             application may read the session's clock while the audit reports no channel"
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    use chrono_ctl::{IDX_GSTAFT, IDX_GTC64};

    /// A failed enable takes back whatever went live, a clean one takes nothing back, and a take-back
    /// that fails too says so (R4-W7).
    #[test]
    fn a_failed_enable_takes_back_whatever_went_live() {
        let taken_back = Cell::new(0);
        let take_back = || {
            taken_back.set(taken_back.get() + 1);
            Ok::<(), i32>(())
        };
        assert!(enable_or_take_back(|| Ok::<(), i32>(()), take_back).is_ok());
        assert_eq!(taken_back.get(), 0, "a clean enable takes nothing back");
        assert!(enable_or_take_back(|| Err::<(), i32>(5), take_back).is_err());
        assert_eq!(taken_back.get(), 1, "a failed enable takes back what went live, once");
        let both = enable_or_take_back(|| Err::<(), i32>(5), || Err::<(), i32>(6)).unwrap_err();
        assert!(both.contains("failed too"), "a take-back that fails is named: {both}");
    }

    /// A two-body channel is covered only when both bodies are detoured. Either one failing leaves a
    /// set of callers on the real tick count, so the bit must end up clear - including when the
    /// second body is the one that went live.
    #[test]
    fn a_two_body_channel_is_covered_only_when_both_bodies_are_detoured() {
        let bit = CHANNELS[IDX_GTC64].bit;
        let other = CHANNELS[IDX_GSTAFT].bit;

        assert_eq!(settle_second_body(bit | other, bit, true), bit | other, "both bodies detoured");
        assert_eq!(settle_second_body(bit | other, bit, false), other, "the second body failed");
        assert_eq!(settle_second_body(other, bit, true), other, "the first body failed, the second went live");
        assert_eq!(settle_second_body(other, bit, false), other, "neither body detoured");
    }

    /// A channel is claimed only by a detour that every caller passes (R5, P4). Kernel32's entry is
    /// such a site when kernelbase has nothing else under the name, and not when the api-set callers
    /// reach a body of their own - a separate one, or the kernelbase export a failed detour fell back
    /// from. Those callers read the real clock, and the report used to say covered.
    #[test]
    fn a_channel_is_claimed_only_by_a_detour_every_caller_passes() {
        use ChannelModule::{Kernel32, KernelBaseAndKernel32, KernelBaseBehindKernel32};
        const ENTRY: usize = 0x1000;
        const OWN: usize = 0x2000;
        let claimed = |module, side, fell_back: bool| {
            let site = detour_site(module, ENTRY, side);
            claims_every_caller(site, if fell_back { ENTRY } else { site.at })
        };
        let same_stub = Some(KernelBaseSide::Same(OWN));
        let same_forwarder = Some(KernelBaseSide::Same(ENTRY));
        let separate = Some(KernelBaseSide::Separate(OWN));
        let absent = Some(KernelBaseSide::Absent);

        assert_eq!(detour_site(KernelBaseBehindKernel32, ENTRY, same_stub).at, OWN, "one body is detoured in kernelbase");
        assert!(claimed(KernelBaseBehindKernel32, same_stub, false), "the meeting point covers both paths");
        assert!(claimed(KernelBaseBehindKernel32, same_forwarder, false), "a forwarder is kernelbase's own export");
        assert!(!claimed(KernelBaseBehindKernel32, separate, false), "two bodies, only kernel32's detoured, claimed");
        assert!(!claimed(KernelBaseBehindKernel32, same_stub, true), "a detour that fell back to the stub claimed");
        assert!(!claimed(KernelBaseAndKernel32, same_stub, true), "a two-body kind that fell back to the stub claimed");
        assert!(claimed(KernelBaseBehindKernel32, absent, false), "no kernelbase export, kernel32 is every caller");
        assert!(
            claimed(KernelBaseAndKernel32, separate, false),
            "kernel32's half of a two-body channel - the second detour settles the bit"
        );
        assert!(claimed(Kernel32, None, false), "a plain kernel32 channel");
    }
}
