//! One session at a time: the lock a core holds for as long as its session lives, and who holds it now.

use chrono_ctl::names::Reach;
use chrono_ctl::{Ctl, ctl_size, header_is_ours, read_core_pid};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows::Win32::System::Memory::{
    FILE_MAP_READ, MapViewOfFile, MEMORY_MAPPED_VIEW_ADDRESS, OpenFileMappingW, UnmapViewOfFile,
};
use windows::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};

use crate::failure::{win32_detail, PrepareError};

/// Exclusive right to run a session, held for the session's whole life. Closing the handle is
/// enough to give the lock up - deliberately no `ReleaseMutex`, because mutex ownership is per
/// THREAD and the core does not promise that `prepare` and `end` run on the same one, whereas
/// closing a handle is safe from any thread and the kernel drops ownership when the last handle
/// goes (a killed core included). Held in `Session` so every early `return Err` in `prepare`
/// releases it by `Drop` - a lock that leaked on an error path would lock the machine out of
/// starting a session until the core exits.
pub(crate) struct SessionLock(HANDLE);

impl Drop for SessionLock {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// The pid of the core running the session named in the control block, or 0 when there is none to
/// read (no section yet, or a core that has not published its pid). Used only to name the other
/// session in a refusal message - the refusal itself comes from the lock, never from this value.
///
/// # Safety
/// Maps and unmaps the control section - safe to call with no session running.
unsafe fn read_active_core_pid(reach: Reach) -> u32 { unsafe {
    // Read access only. This function reads a single u32 and has never written anything, so asking
    // for write was a right we could not use - and the block it opens belongs to a session that is
    // still running.
    let Ok(hmap) = OpenFileMappingW(FILE_MAP_READ.0, false, windows::core::PCWSTR(reach.names().block.as_ptr()))
    else {
        return 0;
    };
    let view = MapViewOfFile(hmap, FILE_MAP_READ, 0, 0, ctl_size());
    // A block we do not recognise has no pid of ours in it, whatever sits at that offset. Returning
    // 0 makes the caller say "another session's core is starting or running" instead of naming a
    // number read out of a stranger's memory as though it were a Chrono Mock process (rule 6).
    let pid = if view.Value.is_null() || !header_is_ours(view.Value as *const Ctl) {
        0
    } else {
        read_core_pid(view.Value as *const Ctl)
    };
    if !view.Value.is_null() {
        let _ = UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: view.Value });
    }
    let _ = CloseHandle(hmap);
    pid
}}

/// Take the session lock, or report who holds it. A named mutex rather than inference from the
/// control block's contents: the previous design read `core_pid`, which `prepare` writes LAST, so
/// a core still initializing published 0 and a second core read that as "orphan" and zeroed a LIVE
/// session's anchor - the target then saw 1601-01-01, frozen, with no error at all (untouchable
/// rules 2 and 3). The kernel releases a mutex when its owner dies, kill -9 included, so an
/// abandoned lock is exactly the orphan signal, with no pid guessing and no pid-reuse hazard.
///
/// # Safety
/// Calls the Win32 synchronization APIs.
pub(crate) unsafe fn take_session_lock(reach: Reach) -> Result<SessionLock, PrepareError> { unsafe {
    let h = CreateMutexW(None, false, windows::core::PCWSTR(reach.names().lock.as_ptr()))
        .map_err(|e| PrepareError::Control(win32_detail("CreateMutexW", &e)))?;
    let lock = SessionLock(h);
    if lock_is_ours(WaitForSingleObject(h, 0)) {
        Ok(lock)
    } else {
        Err(PrepareError::SessionActive(read_active_core_pid(reach)))
    }
}}

/// Whether a zero-timeout wait on the session mutex left US holding it. `WAIT_OBJECT_0` is the
/// plain case. `WAIT_ABANDONED` also means ours: the previous owner died without releasing, which
/// is precisely the orphan case we want to reclaim rather than refuse - the whole reason the lock
/// beats reading a pid out of shared memory. Anything else (`WAIT_TIMEOUT`, a failed wait) means a
/// live core holds it, and refusing is the safe direction.
fn lock_is_ours(state: windows::Win32::Foundation::WAIT_EVENT) -> bool {
    state == WAIT_OBJECT_0 || state == WAIT_ABANDONED
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::WAIT_TIMEOUT;

    /// S-3 regression. The session lock decides orphan-versus-live, and an abandoned mutex (the
    /// owner died, kill -9 included) must read as OURS - the old design inferred this from a
    /// `core_pid` that `prepare` writes LAST, so a core still initializing looked like an orphan
    /// and a second core zeroed its anchor mid-session (the target then read 1601-01-01, frozen,
    /// with no error - untouchable rules 2 and 3).
    #[test]
    fn abandoned_lock_is_ours_and_a_held_one_is_not() {
        assert!(lock_is_ours(WAIT_OBJECT_0), "a free lock is ours");
        assert!(lock_is_ours(WAIT_ABANDONED), "a dead owner's lock is ours - that is the orphan");
        assert!(!lock_is_ours(WAIT_TIMEOUT), "a live core holding it must refuse us");
        assert!(!lock_is_ours(windows::Win32::Foundation::WAIT_FAILED), "a failed wait refuses too");
    }
}
