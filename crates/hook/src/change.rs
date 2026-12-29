//! Hearing that the session's clock changed: a jump or a change of speed (ADR-36).
//!
//! The clock itself needs no hearing, every read of it goes to the control block. What was set before the change
//! does: the timers (`follow`), the threads in a long sleep (`sleep`), and the windows of the program, which
//! Windows would tell of a change of its own clock.

use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

use chrono_ctl::armed::Clocks;
use chrono_ctl::names::Reach;
use chrono_ctl::{change_count, change_event, Ctl, read_changes, CHANGE_EVENTS};
use windows::core::PCWSTR;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Threading::{OpenEventW, SYNCHRONIZATION_SYNCHRONIZE};

use crate::log;
use crate::block::{ctl_ptr, still_ours};
use crate::clock::{clocks_in_the_block, real_quit, session_clocks};
use crate::follow::set_again;
use crate::notify::tell_windows_time_changed;

/// The events the core announces a change on, open for as long as the process lives. Unset when they could not
/// all be opened, and the watcher then looks at the block once a second instead of being woken.
static EVENTS: OnceLock<[usize; CHANGE_EVENTS]> = OnceLock::new();

/// Which change the session stood at when this process joined it, and how many of them were jumps by then.
/// Every timer the hook knows was set later.
static JOINED_AT: AtomicU32 = AtomicU32::new(0);
static JUMPS_AT_JOINING: AtomicU32 = AtomicU32::new(0);

/// Open the events of the session this process has joined, which stand beside its block (`reach`).
///
/// # Safety
/// Called from `install` only, with `ctl` the session's mapped block, before a detour is live.
pub(crate) unsafe fn hear_changes(ctl: *const Ctl, reach: Reach) { unsafe {
    let (change, jumps) = read_changes(ctl);
    JOINED_AT.store(change, Ordering::Relaxed);
    JUMPS_AT_JOINING.store(jumps, Ordering::Relaxed);
    let mut events = [0usize; CHANGE_EVENTS];
    for (event, name) in events.iter_mut().zip(reach.names().changes) {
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
    /// The last one it has taken in, and how many of the ones up to it were jumps.
    seen: u32,
    jumps: u32,
    /// The clocks as they stood then, which run on unchanged until the next change.
    clocks: Option<Clocks>,
    /// Whether the events work. An application can close a handle that is not its own by mistake.
    heard: bool,
}

/// How long the watcher waits at most when it cannot be woken by a change.
const UNHEARD_POLL_MS: u32 = 1_000;

/// How long at most when it can. The events are few and taken in turn, so a process held up while the session
/// changed four times finds the one it waits for put down again (`chrono_ctl::names::SessionNames::changes`).
/// Without a look of its own its timers would keep the old speed until the next change, which may never come.
pub(crate) const LOOK_ANYWAY_MS: u32 = 10_000;

impl Changes {
    /// From the moment the process joined, so a change made before the watcher ran is taken in as well.
    pub(crate) fn since_joining() -> Changes {
        Changes {
            seen: JOINED_AT.load(Ordering::Relaxed),
            jumps: JUMPS_AT_JOINING.load(Ordering::Relaxed),
            clocks: session_clocks(),
            heard: true,
        }
    }

    /// The session's clocks now, whether its core still runs or not. From the last look when the block has
    /// another session's by now (R2-S6), so a timer that is still to be let go is never left at the old speed.
    pub(crate) fn last_clocks(&self) -> Option<Clocks> {
        clocks_in_the_block().or_else(|| self.clocks.map(|clocks| clocks.run_on(real_quit())))
    }

    /// What to wait on for the next change.
    pub(crate) fn next(&self) -> Option<HANDLE> {
        event_after(self.seen).filter(|_| self.heard)
    }

    /// The event no longer answers, so it is not waited on again.
    pub(crate) fn go_deaf(&mut self) {
        self.heard = false;
    }

    /// The longest the watcher may wait before it looks by itself.
    pub(crate) fn poll_ms(&self) -> u32 {
        if self.next().is_some() { LOOK_ANYWAY_MS } else { UNHEARD_POLL_MS }
    }

    /// Take in a change made since the last look: set the application's timers again, and tell its windows when
    /// the date jumped. False when there was none.
    pub(crate) fn take_in(&mut self) -> bool {
        let Some((now, jumps)) = changes_now().filter(|&(now, _)| now != self.seen) else {
            return false;
        };
        // Taken as seen before the timers are set, so a change made in the meantime is found by the next look.
        self.seen = now;
        let jumped = std::mem::replace(&mut self.jumps, jumps) != jumps;
        self.clocks = session_clocks().or(self.clocks);
        set_again(session_clocks);
        if jumped {
            // SAFETY: the watcher is the hook's own thread and holds no lock.
            unsafe { tell_windows_time_changed() };
        }
        true
    }
}

/// The session's last change and how many jumps it has made, `None` as `change_now` is.
fn changes_now() -> Option<(u32, u32)> {
    let ctl = ctl_ptr()? as *const Ctl;
    // SAFETY: the block stays mapped for as long as the process lives.
    let changes = unsafe { read_changes(ctl) };
    still_ours(ctl).then_some(changes)
}
