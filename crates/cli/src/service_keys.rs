//! The keys for what stands in the way of a Windows service in a session (ADR-40), each with what goes with
//! it: the words of Windows, or the names the key is about. The words for the tester are in `describe`.

use chrono_mech::services::{Barred, NoPlan, NotDone};

/// The services to restart are not the ones the tester agreed to any more.
pub(crate) const KEY_PLAN_CHANGED: &str = "service.plan_changed";

/// A service was started again during the session and ran on the real clock.
pub(crate) const KEY_OFF_CLOCK: &str = "service.off_clock";

/// Something the services need stays on the real clock, because the tester did not choose it.
pub(crate) const KEY_LEFT_OUT: &str = "service.left_out";

/// The services of a session that was cut off are still being put back.
pub(crate) const KEY_BEING_PUT_BACK: &str = "service.being_put_back";

/// The process that would put the services back is not there.
pub(crate) const KEY_NO_GUARD: &str = "service.no_guard";

/// The tester ended the session before it had begun.
pub(crate) const KEY_CALLED_OFF: &str = "service.called_off";

/// The target is an application on Chromium, whose session is another mechanism than the services' one.
pub(crate) const KEY_CHROMIUM: &str = "service.chromium";

/// After the session a service is not as it was before it.
pub(crate) const KEY_NOT_BACK: &str = "service.not_back";

/// What Windows answered in place of doing what it was asked.
pub(crate) fn not_done(why: &NotDone) -> (&'static str, Option<String>) {
    match why {
        NotDone::NotAllowed => ("service.not_allowed", None),
        NotDone::Gone => ("service.gone", None),
        NotDone::StillNeeded(by) => ("service.still_needed", (!by.is_empty()).then(|| by.join(", "))),
        NotDone::RunsAlready => ("service.runs_already", None),
        NotDone::TookTooLong => ("service.took_too_long", None),
        NotDone::Ended(code) => ("service.ended", Some(code.to_string())),
        NotDone::EndedLeaving(programs) => ("service.ended_leaving", Some(programs.join(", "))),
        NotDone::OtherBitness => ("service.other_bitness", None),
        NotDone::Refused(why) => {
            let (key, meaning) = crate::attached::refusal(*why);
            (key, Some(meaning.to_string()))
        }
        NotDone::CalledOff => (KEY_CALLED_OFF, None),
        NotDone::Failed(words) => ("service.failed", Some(words.clone())),
    }
}

/// Why the services do not make a session, before anything was stopped.
pub(crate) fn no_plan(why: &NoPlan) -> (&'static str, Option<String>) {
    match why {
        NoPlan::NotFound { said, close } if close.is_empty() => ("service.not_found", Some(said.clone())),
        NoPlan::NotFound { said, close } => ("service.not_found", Some(format!("{said} - close to it: {}", close.join(", ")))),
        NoPlan::Barred { title, barred, .. } => (barred_key(*barred), Some(title.clone())),
        NoPlan::NeedIsMissing { name, missing } => ("service.need_missing", Some(format!("{name} needs {missing}"))),
        NoPlan::Circle(names) => ("service.circle", Some(names.join(", "))),
    }
}

/// Why a service cannot be in a session.
pub(crate) fn barred_key(barred: Barred) -> &'static str {
    match barred {
        Barred::PartOfWindows => "service.part_of_windows",
        Barred::SharesItsProcess => "service.shares_process",
        Barred::Protected => "service.protected",
        Barred::Disabled => "service.disabled",
        Barred::Driver => "service.driver",
        Barred::CannotStop => "service.cannot_stop",
        Barred::Restricted => "service.restricted",
        Barred::Unreadable => "service.unreadable",
        Barred::OtherBitness => "service.other_bitness",
        Barred::Paused => "service.paused",
        Barred::Changing => "service.changing",
    }
}
