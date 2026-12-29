//! A session on a program that was running before it (ADR-40): what of the target's description means
//! anything then, and the words for what stands in the way.

use chrono_mech::AttachRefusal;
use chrono_proto::{PowerShellChoice, RunningTarget, TargetSpec};

/// The program is a browser, or one built on Electron. Its pages keep time in processes Windows shuts every
/// other program out of, and the way in is a debugging port that is opened when the program starts.
pub(crate) const KEY_CHROMIUM: &str = "attach.chromium";

/// Why a session is `partial` when it covered everything the program asked for since it joined.
pub(crate) const KEY_COVERED_SINCE_JOINED: &str = "attach.covered_since_joined";

/// Make `target` say what is true of a program that runs already: its file, as the system knows it, and
/// nothing about how it is started, because the session does not start it.
pub(crate) fn as_it_runs(target: &mut TargetSpec, running: RunningTarget) {
    if let Some(path) = chrono_mech::process_image_path(running.pid) {
        target.path = path.display().to_string();
    }
    target.args.clear();
    target.cwd = None;
    target.elevated_embedded = false;
    target.gecko_sandbox = true;
    target.powershell = PowerShellChoice::Auto;
    target.allow_script = false;
    target.keep_window = false;
}

/// The key of a refusal, and what it means for the log.
pub(crate) fn refusal(why: AttachRefusal) -> (&'static str, &'static str) {
    match why {
        AttachRefusal::Gone => ("attach.gone", "nothing runs under that process number any more"),
        AttachRefusal::Replaced => {
            ("attach.replaced", "the program that was picked has ended, and Windows gave its process number to another one")
        }
        AttachRefusal::NotAllowed => (
            "attach.not_allowed",
            "Windows does not let this account into that program - it runs as administrator or under another account",
        ),
        AttachRefusal::Protected => ("attach.protected", "Windows protects that program from every other one"),
        AttachRefusal::Ours => ("attach.ours", "that is Chrono Mock itself, or the program that started it"),
        AttachRefusal::PartOfWindows => ("attach.part_of_windows", "that program is a part of Windows the whole computer depends on"),
        AttachRefusal::Packaged => ("attach.packaged", "that is an application Windows keeps in a container, where the session cannot be seen"),
        AttachRefusal::InAnEarlierSession => {
            ("attach.earlier_session", "that program was in a session before, and what the session left in it cannot be used again")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The path a client sends is a hint at most. What the process runs is asked of the process, and what
    /// only a start could use is dropped, so nothing downstream acts on it.
    #[test]
    fn a_running_program_is_described_by_what_it_runs() {
        let me = RunningTarget { pid: std::process::id(), created: None };
        let mut target: TargetSpec = serde_json::from_value(serde_json::json!({
            "path": "C:/somewhere/else.exe", "args": ["--x"], "cwd": "C:/nowhere", "elevated_embedded": true,
            "gecko_sandbox": false, "powershell": "7", "allow_script": true, "keep_window": true,
        }))
        .expect("a target");
        as_it_runs(&mut target, me);
        let own = std::env::current_exe().expect("this test's own file");
        assert_eq!(std::path::Path::new(&target.path).file_name(), own.file_name());
        assert!(target.args.is_empty() && target.cwd.is_none());
        assert!(!target.elevated_embedded && target.gecko_sandbox && !target.allow_script && !target.keep_window);
        assert_eq!(target.powershell, PowerShellChoice::Auto);
    }
}
