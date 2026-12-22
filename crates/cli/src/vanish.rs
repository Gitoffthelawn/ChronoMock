//! A target that ended in the first moments of its session with nothing on the session clock left running (ADR-4):
//! whether that is a vanish at all, and the reason the tester is given.

use chrono_mech::UncoveredChild;
use chrono_proto::Event;

use crate::ledger::SessionLedger;

/// The target vanished inside the guard window with nothing it started left running where the session
/// could see it - most often a single-instance application handing its work to a copy already running (ADR-4).
const KEY_SINGLE_INSTANCE_SUSPECTED: &str = "target.single_instance_suspected";

/// The target vanished inside the guard window after starting a process the hook could not enter,
/// usually one of the other bitness, which runs on the real clock (ADR-16).
const KEY_HANDED_OFF_UNCOVERED: &str = "target.handed_off_uncovered";

/// The target was a Gecko launcher that started the application again without administrator rights,
/// outside the session (ADR-31).
const KEY_RESTARTED_WITHOUT_ADMIN: &str = "target.restarted_without_admin";

/// The target vanished inside the guard window with the exit code of a crash (`exit_status::ended_by_crash`).
/// It used to be reported as a suspected single-instance application, whose remedy - close the copy that
/// is running - does nothing for a program that crashes.
const KEY_TARGET_CRASHED: &str = "target.crashed";

/// `ended` with the exit code of a target that ended on its own. The other fields stay what the start
/// that did not become a running session gives them.
pub(crate) fn with_target_exit(mut ended: Event, code: Option<i32>) -> Event {
    if let Event::Ended { target_exit_code, .. } = &mut ended {
        *target_exit_code = code;
    }
    ended
}

/// Why a target vanished inside the guard window with nothing on the session clock left running, or
/// `None` when it did not vanish but ended. Asked only after the family was found gone, so a process it
/// started is either one the hook never entered or none at all.
///
/// The children this asks the hook's ring about go into `ledger` either way. The ring names each child
/// once, and a family that ended without vanishing goes on to its report, which has to name them.
pub(crate) fn vanish_reason_key(session: &mut chrono_mech::Session, ledger: &mut SessionLedger, restarts_without_admin: bool) -> Option<&'static str> {
    let children = session.poll_uncovered_children();
    let crashed = session.exit_code().is_some_and(crate::exit_status::ended_by_crash);
    let reason = vanish_reason(session.pid, &children, chrono_mech::process_is_alive, session.family_only_console(), crashed);
    ledger.take_ring_children(children);
    restarted_without_admin(reason, restarts_without_admin)
}

/// The reason for the vanish of a Gecko launcher the session knew would start the application again without
/// administrator rights (ADR-31): that, in place of the hand-off or the single-instance suspicion the vanish
/// looks like from the family alone. Through the shell, the application runs outside the family, and the
/// family looks like a single-instance application. Under a token of medium integrity, it runs as a child
/// the hook did not enter, and the family looks like a hand-off. Neither of their remedies helps. A crash that
/// left nothing running is still a crash. A launcher that crashed after starting the application without the
/// rights is a hand-off to `vanish_reason`, and is said as the restart: that is where the application runs,
/// and what the tester can change. A vanish of any other target keeps its reason.
fn restarted_without_admin(reason: Option<&'static str>, restarts_without_admin: bool) -> Option<&'static str> {
    match reason {
        Some(KEY_SINGLE_INSTANCE_SUSPECTED | KEY_HANDED_OFF_UNCOVERED) if restarts_without_admin => Some(KEY_RESTARTED_WITHOUT_ADMIN),
        other => other,
    }
}

/// The reason for a vanish, from the children the hook could not enter, from how the target ended and
/// from what the family was: a hand-off when one the target started is still running, whatever the family
/// was, because that child runs on the real clock. Then a crash, which a single-instance application is
/// not. Otherwise the single-instance suspicion ADR-4 was written for, which needs a windowed program in
/// the family (owner decision 2026-10-27, `Session::family_only_console`): a console tool that did its
/// work in a few milliseconds used to be reported as a session that never took effect. A console family
/// that crashed there ends its session the way any other does, and the session says the crash.
fn vanish_reason(
    root: u32,
    children: &[UncoveredChild],
    alive: impl Fn(u32) -> bool,
    only_console: bool,
    crashed: bool,
) -> Option<&'static str> {
    if children.iter().any(|c| c.parent_pid == root && alive(c.pid)) {
        Some(KEY_HANDED_OFF_UNCOVERED)
    } else if only_console {
        None
    } else if crashed {
        Some(KEY_TARGET_CRASHED)
    } else {
        Some(KEY_SINGLE_INSTANCE_SUSPECTED)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A target that vanished leaving a program it started running, one the hook could not enter,
    /// handed off to it - measured with a 64-bit launcher starting a 32-bit program, which the report
    /// called a single-instance application (ADR-16). Anything else is still the ADR-4 suspicion.
    #[test]
    fn a_vanish_that_left_an_uncovered_program_running_is_a_hand_off() {
        let child = |pid, parent_pid| UncoveredChild { pid, parent_pid, image: None, command_line: None };
        assert_eq!(vanish_reason(10, &[child(11, 10)], |_| true, false, false), Some(KEY_HANDED_OFF_UNCOVERED));
        // Ended already, started by another process of the family, or nothing started at all.
        let suspected = Some("target.single_instance_suspected");
        assert_eq!(vanish_reason(10, &[child(11, 10)], |_| false, false, false), suspected);
        assert_eq!(vanish_reason(10, &[child(12, 11)], |_| true, false, false), suspected);
        assert_eq!(vanish_reason(10, &[], |_| true, false, false), suspected);
    }

    /// A windowed target that crashed inside the guard window was reported as a suspected single-instance
    /// application, whose remedy - close the copy already running - does nothing for a crash. A program it
    /// started and left running still makes it a hand-off, and a console family still did not vanish.
    #[test]
    fn a_target_that_crashed_inside_the_guard_window_is_said_to_have_crashed() {
        let child = |pid, parent_pid| UncoveredChild { pid, parent_pid, image: None, command_line: None };
        assert_eq!(vanish_reason(10, &[], |_| true, false, true), Some(KEY_TARGET_CRASHED));
        assert_eq!(vanish_reason(10, &[child(11, 10)], |_| false, false, true), Some(KEY_TARGET_CRASHED));
        assert_eq!(vanish_reason(10, &[child(11, 10)], |_| true, false, true), Some(KEY_HANDED_OFF_UNCOVERED));
        assert_eq!(vanish_reason(10, &[], |_| true, true, true), None);
    }

    /// A Gecko launcher the session knew would start the application again without administrator rights
    /// was reported as a suspected single-instance application, 3 runs out of 3 (2026-11-18 and 2026-11-23),
    /// whose remedy - close the copy already running - does nothing. Its hand-off to a child the hook did not
    /// enter is the same restart. A crash, a session that ended, and every other target keep their reason.
    #[test]
    fn a_gecko_launcher_that_dropped_its_rights_is_said_to_have_restarted_without_them() {
        let restarted = Some(KEY_RESTARTED_WITHOUT_ADMIN);
        assert_eq!(restarted_without_admin(Some(KEY_SINGLE_INSTANCE_SUSPECTED), true), restarted);
        assert_eq!(restarted_without_admin(Some(KEY_HANDED_OFF_UNCOVERED), true), restarted);
        assert_eq!(restarted_without_admin(Some(KEY_TARGET_CRASHED), true), Some(KEY_TARGET_CRASHED));
        assert_eq!(restarted_without_admin(None, true), None);
        for reason in [Some(KEY_SINGLE_INSTANCE_SUSPECTED), Some(KEY_HANDED_OFF_UNCOVERED), Some(KEY_TARGET_CRASHED), None] {
            assert_eq!(restarted_without_admin(reason, false), reason, "a target the session did not expect to restart");
        }
        // Composed with `vanish_reason`: a launcher that crashed with nothing left running crashed, and one that
        // crashed after starting the application, which still runs where the hook did not enter it, restarted it.
        let child = |pid, parent_pid| UncoveredChild { pid, parent_pid, image: None, command_line: None };
        assert_eq!(restarted_without_admin(vanish_reason(10, &[], |_| true, false, true), true), Some(KEY_TARGET_CRASHED));
        assert_eq!(restarted_without_admin(vanish_reason(10, &[child(11, 10)], |_| true, false, true), true), restarted);
    }

    /// `ended` after a vanish carries the code the target ended with, and nothing else of it changes.
    #[test]
    fn the_end_of_a_vanish_carries_the_targets_exit_code() {
        let ended = with_target_exit(crate::events::ended_after_launch(vec![]), Some(0xC000_0005u32 as i32));
        let Event::Ended { target_exit_code, clean, elapsed_real_ms, .. } = ended else { panic!("not ended: {ended:?}") };
        assert_eq!(target_exit_code, Some(0xC000_0005u32 as i32));
        assert!(clean);
        assert_eq!(elapsed_real_ms, 0);
    }

    /// ADR-4, owner decision 2026-10-27. A family of console programs that ended inside the guard window
    /// is not a vanish - measured on four console tools that wrote the session's date and were told the
    /// session never took effect. A hand-off to an uncovered program still is, whatever the family was,
    /// because that program runs on the real clock.
    #[test]
    fn a_family_of_console_programs_that_ended_quickly_did_not_vanish() {
        let child = |pid, parent_pid| UncoveredChild { pid, parent_pid, image: None, command_line: None };
        assert_eq!(vanish_reason(10, &[], |_| true, true, false), None);
        assert_eq!(vanish_reason(10, &[child(11, 10)], |_| false, true, false), None, "its uncovered child ended too");
        assert_eq!(vanish_reason(10, &[child(11, 10)], |_| true, true, false), Some(KEY_HANDED_OFF_UNCOVERED));
    }
}
