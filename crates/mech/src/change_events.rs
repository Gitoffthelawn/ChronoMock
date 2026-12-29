//! Telling the processes of a session that its clock has changed: a jump or a change of speed (ADR-36).
//!
//! The clock itself needs no telling, because every read of it goes to the control block. A timer the
//! application has already set does: Windows holds it as a real delay, and somebody in the process has to
//! work that delay out again. The hook waits for these events and does it.

use chrono_ctl::names::Reach;
use chrono_ctl::{change_count, change_event, Ctl, CHANGE_EVENTS};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Threading::{CreateEventW, ResetEvent, SetEvent};

/// The events a session announces its changes on, taken in turn (`SessionNames::changes`). Empty when they
/// could not all be made: the hook then looks at the block once a second instead of being woken.
pub(crate) struct ChangeEvents(Vec<HANDLE>);

impl ChangeEvents {
    /// Make the events, or take over the ones an application of an earlier session still holds open, and put
    /// all of them down. Called with the session lock held, before a process of this session can wait on one.
    pub(crate) fn make(reach: Reach) -> ChangeEvents {
        let mut events = ChangeEvents(Vec::with_capacity(CHANGE_EVENTS));
        for name in reach.names().changes {
            // SAFETY: a NUL-terminated name that lives for ever, and a handle this value closes.
            let made = unsafe { CreateEventW(None, true, false, PCWSTR(name.as_ptr())) };
            match made {
                Ok(event) if unsafe { ResetEvent(event) }.is_ok() => events.0.push(event),
                Ok(event) => {
                    // SAFETY: made just above and kept nowhere.
                    let _ = unsafe { CloseHandle(event) };
                    return ChangeEvents(Vec::new());
                }
                Err(_) => return ChangeEvents(Vec::new()),
            }
        }
        events
    }

    /// The events, for their access lists.
    pub(crate) fn handles(&self) -> &[HANDLE] {
        &self.0
    }

    /// Make the change `write` writes to the block, and announce it.
    ///
    /// The event of the change after this one is put down first. It still stands from the last time round, and
    /// a process that sees this change waits on it next.
    ///
    /// # Safety
    /// `ctl` must point to the live block of this session, and `write` must change its anchor exactly once.
    pub(crate) unsafe fn announce<R>(&self, ctl: *const Ctl, write: impl FnOnce() -> R) -> R {
        // SAFETY: the caller holds the block mapped.
        let change = unsafe { change_count(ctl) }.wrapping_add(1);
        if let Some(&after) = self.0.get(change_event(change.wrapping_add(1))) {
            // SAFETY: an event this value holds open.
            let _ = unsafe { ResetEvent(after) };
        }
        let written = write();
        if let Some(&event) = self.0.get(change_event(change)) {
            // SAFETY: as above.
            let _ = unsafe { SetEvent(event) };
        }
        written
    }
}

impl Drop for ChangeEvents {
    fn drop(&mut self) {
        for event in self.0.drain(..) {
            // SAFETY: made in `make` and closed here alone.
            let _ = unsafe { CloseHandle(event) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono_ctl::write_anchor;
    use windows::Win32::Foundation::WAIT_OBJECT_0;
    use windows::Win32::System::Threading::WaitForSingleObject;

    /// Events without a name, so a session running on this machine is not disturbed by the test.
    fn unnamed() -> ChangeEvents {
        let one = || unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.expect("an event without a name");
        ChangeEvents((0..CHANGE_EVENTS).map(|_| one()).collect())
    }

    fn stands(events: &ChangeEvents, change: u32) -> bool {
        // SAFETY: a look at an event the test holds open.
        unsafe { WaitForSingleObject(events.0[change_event(change)], 0) == WAIT_OBJECT_0 }
    }

    /// A process that has seen change `n` waits for the event of `n + 1`: it is down until that change is
    /// made, up right after it, and still up for a process that comes to it late, two changes further on.
    #[test]
    fn each_change_wakes_the_processes_that_have_seen_the_one_before() {
        let events = unnamed();
        // SAFETY: a block of the test's own, zeroed as a new section is.
        let mut block = unsafe { Box::<Ctl>::new_zeroed().assume_init() };
        let ctl = &raw mut *block;
        for round in 1..=3 * CHANGE_EVENTS as i64 {
            // SAFETY: as above.
            let seen = unsafe { change_count(ctl) };
            assert!(!stands(&events, seen + 1), "round {round}: the event of a change nobody made stands");
            // SAFETY: as above, one write for one announcement.
            unsafe { events.announce(ctl, || write_anchor(ctl, round, round, 60)) };
            assert_eq!(unsafe { change_count(ctl) }, seen + 1);
            assert!(stands(&events, seen + 1), "round {round}: the change was not announced");
            if round > 2 {
                assert!(stands(&events, seen - 1), "round {round}: a process two changes behind would sleep on");
            }
        }
    }

    /// Without events nothing is announced and the change is made all the same.
    #[test]
    fn a_session_without_events_still_changes_its_clock() {
        // SAFETY: a block of the test's own, zeroed as a new section is.
        let mut block = unsafe { Box::<Ctl>::new_zeroed().assume_init() };
        let ctl = &raw mut *block;
        // SAFETY: as above, one write for one announcement.
        unsafe { ChangeEvents(Vec::new()).announce(ctl, || write_anchor(ctl, 7, 7, 1)) };
        assert_eq!(unsafe { change_count(ctl) }, 1);
    }
}
