//! Hearing that the session's clock changed: a jump or a change of speed (ADR-36).
//!
//! The clock itself needs no hearing, every read of it goes to the control block. What was set before the change
//! does: the timers (`follow`), the threads in a long sleep (`sleep`), and the windows of the program, which
//! Windows would tell of a change of its own clock.

use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

use chrono_ctl::{change_count, change_event, Ctl, fake_wall_at, read_anchor, CHANGE_EVENTS, CHANGE_EVENT_NAMES_W};
use windows::core::PCWSTR;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Threading::{OpenEventW, SYNCHRONIZATION_SYNCHRONIZE};

use crate::log;
use crate::block::{ctl_ptr, still_ours};
use crate::clock::session_clocks;
use crate::follow::set_again;
use crate::notify::tell_windows_time_changed;

/// The events the core announces a change on, open for as long as the process lives. Unset when they could not
/// all be opened, and the watcher then looks at the block once a second instead of being woken.
static EVENTS: OnceLock<[usize; CHANGE_EVENTS]> = OnceLock::new();

/// Which change the session stood at when this process joined it. Every timer the hook knows was set later.
static JOINED_AT: AtomicU32 = AtomicU32::new(0);

/// Open the events of the session this process has joined.
///
/// # Safety
/// Called from `install` only, with `ctl` the session's mapped block, before a detour is live.
pub(crate) unsafe fn hear_changes(ctl: *const Ctl) { unsafe {
    JOINED_AT.store(change_count(ctl), Ordering::Relaxed);
    let mut events = [0usize; CHANGE_EVENTS];
    for (event, name) in events.iter_mut().zip(&CHANGE_EVENT_NAMES_W) {
        let Ok(handle) = OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, false, PCWSTR(name.as_ptr())) else {
            log("[chrono_hook] could not open the events of the session - a change of its clock is seen within a second");
            return;
        };
        *event = handle.0 as usize;
    }
    let _ = EVENTS.set(events);
}}

/// The event the core puts up when it has made the change after `change`.
pub(crate) fn event_after(change: u32) -> Option<HANDLE> {
    EVENTS.get().map(|events| HANDLE(events[change_event(change.wrapping_add(1))] as *mut c_void))
}

/// Which change the session stands at now, `None` when there is no session of this process any more.
pub(crate) fn change_now() -> Option<u32> {
    let ctl = ctl_ptr()? as *const Ctl;
    // SAFETY: the block stays mapped for as long as the process lives.
    let change = unsafe { change_count(ctl) };
    still_ours(ctl).then_some(change)
}

/// What the watcher knows of the session's changes.
pub(crate) struct Changes {
    /// The last one it has taken in.
    seen: u32,
    /// The wall clock's anchor as of then.
    wall: Option<(i64, i64, i64)>,
    /// Whether the events work. An application can close a handle that is not its own by mistake.
    heard: bool,
}

/// How long the watcher waits at most when it cannot be woken by a change.
const UNHEARD_POLL_MS: u32 = 1_000;

impl Changes {
    /// From the moment the process joined, so a change made before the watcher ran is taken in as well.
    pub(crate) fn since_joining() -> Changes {
        Changes { seen: JOINED_AT.load(Ordering::Relaxed), wall: wall_anchor(), heard: true }
    }

    /// What to wait on for the next change.
    pub(crate) fn next(&self) -> Option<HANDLE> {
        event_after(self.seen).filter(|_| self.heard)
    }

    /// The event no longer answers, so it is not waited on again.
    pub(crate) fn go_deaf(&mut self) {
        self.heard = false;
    }

    /// The longest the watcher may wait before it looks, `None` when a change wakes it.
    pub(crate) fn poll_ms(&self) -> Option<u32> {
        self.next().is_none().then_some(UNHEARD_POLL_MS)
    }

    /// Take in a change made since the last look: set the application's timers again, and tell its windows when
    /// the date jumped. False when there was none.
    pub(crate) fn take_in(&mut self) -> bool {
        let Some(now) = change_now().filter(|&now| now != self.seen) else {
            return false;
        };
        // Taken as seen before the timers are set, so a change made in the meantime is found by the next look.
        self.seen = now;
        let before = std::mem::replace(&mut self.wall, wall_anchor());
        set_again(session_clocks);
        if let (Some(before), Some(after)) = (before, self.wall)
            && jumped(before, after)
        {
            // SAFETY: the watcher is the hook's own thread and holds no lock.
            unsafe { tell_windows_time_changed() };
        }
        true
    }
}

fn wall_anchor() -> Option<(i64, i64, i64)> {
    let ctl = ctl_ptr()? as *const Ctl;
    // SAFETY: the block stays mapped for as long as the process lives.
    let anchor = unsafe { read_anchor(ctl) };
    still_ours(ctl).then_some(anchor)
}

/// Whether the date moved by itself between two anchors of the wall clock. A change of speed starts the new
/// anchor exactly where the old one had come to (`chrono_ctl::rebase`).
fn jumped(before: (i64, i64, i64), after: (i64, i64, i64)) -> bool {
    let (fake, real, m) = before;
    fake_wall_at(fake, real, after.1, m) != after.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono_ctl::{rebase, write_anchor};

    /// A change of speed, freezing and going on are no jump of the date, and a jump is one, at any speed.
    #[test]
    fn only_a_jump_of_the_date_is_a_jump() {
        // SAFETY: a block of the test's own, zeroed as a new section is, for every use below.
        let mut block = unsafe { Box::<Ctl>::new_zeroed().assume_init() };
        let ctl = &raw mut *block;
        unsafe { write_anchor(ctl, 1_000_000_000, 50, 1) };
        let mut real = 50;
        for m in [60, 0, 1, 1_000] {
            let before = unsafe { read_anchor(ctl) };
            real += 12_345;
            unsafe { rebase(ctl, m, || real, || real) };
            let after = unsafe { read_anchor(ctl) };
            assert!(!jumped(before, after), "a change to x{m} was taken for a jump");
            unsafe { write_anchor(ctl, after.0 + 10_000_000, real, m) };
            assert!(jumped(after, unsafe { read_anchor(ctl) }), "a jump of one second at x{m} was missed");
        }
    }
}
