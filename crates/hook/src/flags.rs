//! The per-thread flags that tell a call of the application from one Windows makes inside another.
//!
//! A thread can run without the storage every `thread_local!` of the hook lives in: one the loader is
//! ending, past the point where it freed that storage (`LdrShutdownThread`), or one started without it.
//! The compiled read of a thread-local goes through the TEB's `ThreadLocalStoragePointer`, which is null
//! then, so the read faulted inside the detour. Measured 2026-10-28 on two real programs: a helper process
//! of one died of the fault, and the other hung at its start for good, because the heap called a hooked
//! wait while it freed that very storage, the fault's handler asked the same heap for memory, and the heap
//! lock was the thread's own (`TEB+0x58` read 0 on the hung thread, the core gave up after 10 s). Every
//! flag read and write below asks `thread_has_tls` first. A thread without the storage cannot tell a
//! cascade from an application call, so its call goes to the system as it came: unscaled is wrong by one
//! rate, a cascade scaled at every level is wrong by its power, and a fault is worse than both.

use std::cell::Cell;
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread::LocalKey;

use chrono_ctl::bump_calls_without_storage;
use windows::Win32::System::Threading::GetCurrentThreadId;

use crate::block::live_cov;

/// Whether this thread has the thread-local storage of this module: the TEB's vector and this module's
/// slot in it. The same two reads the compiler makes for a `thread_local!`, made first so they never fault.
#[inline]
pub(crate) fn thread_has_tls() -> bool {
    unsafe extern "C" {
        static _tls_index: u32;
    }
    let vector: *const *const u8;
    // SAFETY: one pointer-sized field of this thread's own TEB, which every thread has -
    // `ThreadLocalStoragePointer`, at 0x58 from gs on x64 and 0x2C from fs on x86, the address the
    // compiled thread-local reads start from.
    #[cfg(target_arch = "x86_64")]
    unsafe {
        core::arch::asm!("mov {}, qword ptr gs:[0x58]", out(reg) vector, options(nostack, readonly, preserves_flags));
    }
    #[cfg(target_arch = "x86")]
    unsafe {
        core::arch::asm!("mov {}, dword ptr fs:[0x2C]", out(reg) vector, options(nostack, readonly, preserves_flags));
    }
    // SAFETY: a vector that is there holds one slot per module with thread-locals, `_tls_index` this one's.
    !vector.is_null() && unsafe { !(*vector.add(_tls_index as usize)).is_null() }
}

/// The flag on this thread, or None on a thread without thread-local storage to hold it (`thread_has_tls`).
pub(crate) fn read_flag(flag: &'static LocalKey<Cell<bool>>) -> Option<bool> {
    thread_has_tls().then(|| flag.get())
}

/// Puts a thread-local flag of the wait and timer detours back to what it was when it was set.
///
/// Back to what it was, not down: a guard taken inside another's span leaves the outer one standing.
pub(crate) struct FlagRestore {
    flag: &'static LocalKey<Cell<bool>>,
    /// None when the thread had no thread-local storage to set the flag in, so there is nothing to put back.
    was: Option<bool>,
}

impl Drop for FlagRestore {
    fn drop(&mut self) {
        if let Some(was) = self.was
            && thread_has_tls()
        {
            self.flag.set(was);
        }
    }
}

/// Set `flag` to `up` until the returned guard drops. On a thread without thread-local storage, nothing.
pub(crate) fn set_flag(flag: &'static LocalKey<Cell<bool>>, up: bool) -> FlagRestore {
    FlagRestore { flag, was: thread_has_tls().then(|| flag.replace(up)) }
}

/// The call that starts a cascade raises the flag and gets its guard, a call inside one gets None - and
/// so does a call on a thread without thread-local storage, which cannot tell the two apart.
fn enter_once(flag: &'static LocalKey<Cell<bool>>) -> Option<FlagRestore> {
    match read_flag(flag) {
        Some(false) => Some(set_flag(flag, true)),
        _ => None,
    }
}

/// `enter_once` for a wait, object-wait or timer detour, which counts what it lets by: a None there means
/// a cascade, counted at its top already, except on a thread without thread-local storage, where it means
/// a call that ran unscaled and uncounted. That one is counted apart, so the report says a part of the
/// application ran on the real clock (`wait.thread_without_storage`) instead of looking complete (rule 4).
///
/// Not on the thread that loaded the hook: that one is the injector's, ran none of the application's code,
/// and is the very thread measured losing its storage as it ended (2026-10-28) - counting it would name a
/// gap in the application that the hook's own start made.
pub(crate) fn enter_detour(flag: &'static LocalKey<Cell<bool>>) -> Option<FlagRestore> {
    let entered = enter_once(flag);
    // SAFETY: GetCurrentThreadId reads this thread's TEB and takes no argument.
    if entered.is_none() && !thread_has_tls() && unsafe { GetCurrentThreadId() } != LOADER_THREAD.load(Ordering::Relaxed) {
        note_without_storage();
    }
    entered
}

/// The thread `DllMain` ran on - the one the injector started to load the hook (`enter_detour`).
pub(crate) static LOADER_THREAD: AtomicU32 = AtomicU32::new(0);

/// Count one hooked call passed through for want of thread-local storage (`enter_detour`).
fn note_without_storage() {
    if let Some(p) = live_cov() {
        unsafe { bump_calls_without_storage(p) }
    }
}

/// Run the original of a wait with `flag` down when the wait is alertable, so an APC that Windows runs
/// inside it enters the detours as the application call it is (R4-N7).
///
/// Only the innermost hooked wait on a path does this, the one whose original makes the kernel wait:
/// a detour above it lowering the flag would count the cascade below it a second time. Which detours
/// those are is measured, not assumed (`tools/probes/pcascade`, both bitnesses).
pub(crate) fn wait_runs_application<R>(flag: &'static LocalKey<Cell<bool>>, alertable: bool, wait: impl FnOnce() -> R) -> R {
    let _back = alertable.then(|| set_flag(flag, false));
    wait()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    thread_local! {
        static CASCADE: Cell<bool> = const { Cell::new(false) };
    }

    /// The path a Sleep takes, measured on both bitnesses (R4/10b): Sleep -> SleepEx -> NtDelayExecution,
    /// whose original is the kernel wait. An APC Windows runs inside an alertable one is the
    /// application's code, so a Sleep in it is entered as a call of its own, and its own cascade still
    /// passes through. Until R4/10b the flag stood through the kernel wait and the APC's Sleep was taken
    /// for a cascade: unscaled and uncounted (R4-N7).
    #[test]
    fn a_wait_inside_an_alertable_kernel_wait_is_the_applications_own() {
        let sleep = enter_once(&CASCADE);
        assert!(sleep.is_some(), "the application's Sleep is not a cascade");
        assert!(enter_once(&CASCADE).is_none(), "SleepEx reached from Sleep is a cascade");
        assert!(enter_once(&CASCADE).is_none(), "NtDelayExecution reached from SleepEx is a cascade");
        let mut apc_ran = false;
        wait_runs_application(&CASCADE, true, || {
            let apc_sleep = enter_once(&CASCADE);
            assert!(apc_sleep.is_some(), "a Sleep inside an APC was taken for a cascade");
            assert!(enter_once(&CASCADE).is_none(), "the APC's own cascade counted twice");
            drop(apc_sleep);
            assert!(!CASCADE.get(), "the APC's Sleep left the flag up inside the kernel wait");
            apc_ran = true;
        });
        assert!(apc_ran);
        assert!(CASCADE.get(), "back in Windows' code after the kernel wait, the cascade flag is up again");
        drop(sleep);
        assert!(!CASCADE.get(), "the application's Sleep returned with the flag up");
    }

    /// A wait that is not alertable runs no application code, so its cascade keeps the flag: a hooked
    /// wait reached under it is still the same application call.
    #[test]
    fn a_wait_that_is_not_alertable_keeps_its_cascade() {
        let wait = enter_once(&CASCADE);
        wait_runs_application(&CASCADE, false, || {
            assert!(enter_once(&CASCADE).is_none(), "a non-alertable kernel wait lowered the cascade flag");
        });
        drop(wait);
        assert!(!CASCADE.get());
    }

    /// An exception out of an APC unwinds past every frame between the APC and its handler. Whether
    /// those frames put their flags back (they do under unwinding with cleanups) or not (the injected
    /// detours have none, measured: the APC's exception left the old flag up for good), the thread ends
    /// with the flag down, so its next Sleep is scaled and counted (R4-N7).
    #[test]
    fn an_exception_out_of_an_apc_leaves_the_thread_outside_any_wait() {
        // Cleanups skipped: no frame puts anything back, so the flag stays what the APC saw.
        let sleep = enter_once(&CASCADE).expect("top level");
        assert!(enter_once(&CASCADE).is_none());
        let seen_by_the_apc = wait_runs_application(&CASCADE, true, || CASCADE.get());
        assert!(!seen_by_the_apc, "an exception out of the APC would leave the cascade flag up for good");
        drop(sleep);

        // Cleanups run: a real unwind through the same helpers.
        let unwound = std::panic::catch_unwind(|| {
            let _sleep = enter_once(&CASCADE);
            wait_runs_application(&CASCADE, true, || panic!("an exception out of an APC"));
        });
        assert!(unwound.is_err());
        assert!(!CASCADE.get(), "an unwind with cleanups left the cascade flag up");
    }

    /// Replace this thread's thread-local vector in its TEB, returning the one it had - so a test can stand
    /// on a thread the loader has taken the storage from. Nothing between two calls may touch a thread-local.
    pub(crate) fn swap_tls_vector(new: *const *const u8) -> *const *const u8 {
        let old: *const *const u8;
        // SAFETY: this thread's own TEB field, read and written back by the same test.
        #[cfg(target_arch = "x86_64")]
        unsafe {
            core::arch::asm!("mov {old}, qword ptr gs:[0x58]", "mov qword ptr gs:[0x58], {new}", old = out(reg) old, new = in(reg) new, options(nostack, preserves_flags));
        }
        #[cfg(target_arch = "x86")]
        unsafe {
            core::arch::asm!("mov {old}, dword ptr fs:[0x2C]", "mov dword ptr fs:[0x2C], {new}", old = out(reg) old, new = in(reg) new, options(nostack, preserves_flags));
        }
        old
    }

    /// 2026-10-28: a thread the loader is ending, or one started without thread-local storage, has no
    /// vector in its TEB, or no slot for this module in it. A detour there faulted on its first flag, and
    /// under the heap lock the fault's handler hung the thread for good. Without the storage every flag
    /// helper does nothing and every cascade entry passes the call by, and the thread reads its flags again
    /// once the storage is back. Both shapes are taken from this thread for a moment, so a fault here is
    /// the bug itself, not a failed assertion.
    #[test]
    fn a_thread_without_thread_local_storage_passes_every_flag_by() {
        let gone = swap_tls_vector(core::ptr::null());
        let no_vector = (thread_has_tls(), read_flag(&CASCADE), enter_once(&CASCADE).is_some());
        drop(set_flag(&CASCADE, true));
        swap_tls_vector(gone);
        assert_eq!(no_vector, (false, None, false), "no vector: no storage, no flag, no entry");
        assert!(thread_has_tls(), "the vector is back");
        assert!(!CASCADE.get(), "a flag was written while the thread had nowhere to keep it");

        // A vector without this module's slot - every slot empty, this one's included.
        let index = unsafe {
            unsafe extern "C" {
                static _tls_index: u32;
            }
            _tls_index as usize
        };
        let empty = [core::ptr::null::<u8>(); 64];
        assert!(index < empty.len(), "this test binary's TLS index {index} fits the stand-in vector");
        let gone = swap_tls_vector(empty.as_ptr());
        let no_slot = (thread_has_tls(), read_flag(&CASCADE), enter_once(&CASCADE).is_some());
        drop(set_flag(&CASCADE, true));
        swap_tls_vector(gone);
        assert_eq!(no_slot, (false, None, false), "no slot: no storage, no flag, no entry");
        assert!(!CASCADE.get());

        let entered = enter_once(&CASCADE);
        assert!(entered.is_some() && CASCADE.get(), "with the storage back the thread enters as before");
    }
}
