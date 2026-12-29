//! `chrono __guard`: puts the Windows services of a session back when the core is gone before it could
//! (ADR-40).
//!
//! A core that is ended in the middle of a session leaves its services on a clock nobody drives, and one
//! ended while it restarts them leaves them stopped. Nothing of this program is installed, so there is
//! nobody else to notice. So before the first service is stopped the core starts this second process, which
//! has no window and does nothing but read: the plan first, then one word, with which a core that ends in
//! order lets it go. When the pipe ends without that word, the services are put back here, from wherever the
//! core had them.
//!
//! Windows closes the pipe of a process that is gone however it went.
//!
//! One guard works at a time. It holds a lock from before the first service is stopped until it ends, and no
//! session with services begins while another has it.

use std::io::{BufRead, BufReader, Write};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::time::{Duration, Instant};

use chrono_mech::ends_with_its_starter;
use chrono_mech::services::{put_back, Member, Plan, ServiceGuardLock, Why};
use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{SetHandleInformation, HANDLE, HANDLE_FLAGS, HANDLE_FLAG_INHERIT};
use windows::Win32::System::Threading::{
    CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, PROCESS_CREATION_FLAGS,
};

use crate::output::diag;

/// The guard's one answer: it has the plan.
const READY: &str = "ready";
/// The same from a guard that Windows ends with whoever started Chrono Mock.
const READY_IN_A_JOB: &str = "ready in a job";
/// The core's one word: it has given the services back, or never stopped one.
const DONE: &str = "done";

/// How long the core waits for the guard to end after the last word, so that no process of this program is
/// left when the core has said that the session ended.
const END_WAIT: Duration = Duration::from_secs(2);

/// A service of the plan, as it goes to the guard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Kept {
    name: String,
    title: String,
    needs: Vec<String>,
    was_running: bool,
    runs_after: bool,
}

/// The guard of this session, as the core holds it.
pub(crate) struct Guard {
    child: Child,
    words: ChildStdin,
}

impl Guard {
    /// Start the guard and give it the plan. It answers once it has read it, so from here on the services
    /// are put back whatever becomes of this process.
    pub(crate) fn start(plan: &Plan) -> Result<Guard, String> {
        let exe = crate::own_path::own_exe().map_err(|e| format!("this program could not be located: {e}"))?;
        keep_the_client_to_this_process();
        let start = |more: PROCESS_CREATION_FLAGS| {
            Command::new(&exe)
                .arg("__guard")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .creation_flags((CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP | more).0)
                .spawn()
        };
        // Out of a job that would end it together with this core, where the job allows that.
        let mut child = start(CREATE_BREAKAWAY_FROM_JOB)
            .or_else(|_| start(PROCESS_CREATION_FLAGS::default()))
            .map_err(|e| format!("the guard could not be started: {e}"))?;
        let mut words = child.stdin.take().ok_or("the guard has no input")?;
        let answers = child.stdout.take().ok_or("the guard has no output")?;
        let plan = serde_json::to_string(&to_guard(plan)).map_err(|e| e.to_string())?;
        say(&mut words, &plan);
        let mut answer = String::new();
        BufReader::new(answers).read_line(&mut answer).map_err(|e| format!("the guard did not answer: {e}"))?;
        match answer.trim() {
            READY => {}
            // Not refused: a build agent starts everything so, and its sessions mostly end in order.
            READY_IN_A_JOB => diag!(
                "chrono core: whatever started Chrono Mock ends every program it started when it closes, and with them the one that puts the services back if the session breaks off - after that, check the services in services.msc"
            ),
            _ => return Err("the guard ended without an answer".into()),
        }
        Ok(Guard { child, words })
    }

    /// Let the guard go, with nothing left to do.
    pub(crate) fn done(self) {
        let Guard { mut child, mut words } = self;
        say(&mut words, DONE);
        drop(words);
        let began = Instant::now();
        while matches!(child.try_wait(), Ok(None)) && began.elapsed() < END_WAIT {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

/// A word that does not arrive finds a guard that is gone, and there is nothing to be done about that: the core
/// itself gives the services back at its end.
fn say(words: &mut ChildStdin, word: &str) {
    let _ = writeln!(words, "{word}").and_then(|()| words.flush());
}

/// Keep this core's ends of the pipes to its client out of every process it starts from here on.
///
/// The standard library starts a process with everything here that can be inherited, and a client learns that
/// the core is gone from the end of its output. A guard that held a copy would keep that output open for as
/// long as it puts the services back, and the client would wait for a core that is not there.
fn keep_the_client_to_this_process() {
    for handle in [std::io::stdin().as_raw_handle(), std::io::stdout().as_raw_handle(), std::io::stderr().as_raw_handle()] {
        not_inherited(HANDLE(handle));
    }
}

/// A handle that is not there, or is a console's, has nothing to be kept, and the call says no.
fn not_inherited(handle: HANDLE) {
    // SAFETY: a flag of a handle this process owns, or a refusal.
    unsafe {
        let _ = SetHandleInformation(handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0));
    }
}

fn to_guard(plan: &Plan) -> Vec<Kept> {
    plan.starting()
        .map(|member| Kept {
            name: member.name.clone(),
            title: member.title.clone(),
            needs: member.needs.clone(),
            was_running: member.was_running,
            runs_after: member.runs_after,
        })
        .collect()
}

fn from_core(kept: Vec<Kept>) -> Plan {
    Plan::of_members(kept.into_iter().map(|one| Member {
        name: one.name,
        title: one.title,
        // Asked only of a plan the tester still has to agree to.
        why: Why::Chosen,
        needs: one.needs,
        was_running: one.was_running,
        runs_after: one.runs_after,
    }))
}

/// Wait for the core's word or for its end, and say whether the word came.
fn ends_in_order(words: impl BufRead) -> bool {
    words.lines().map_while(Result::ok).any(|word| word.trim() == DONE)
}

/// The hidden mode itself. Its exit code is for a test: nobody waits for it when the core is gone.
pub(crate) fn guard_mode() -> i32 {
    let mut words = BufReader::new(std::io::stdin());
    let mut first = String::new();
    let plan = match words.read_line(&mut first).map(|_| serde_json::from_str::<Vec<Kept>>(&first)) {
        Ok(Ok(kept)) => from_core(kept),
        _ => return 1,
    };
    let Ok(Some(_mine)) = ServiceGuardLock::take() else { return 1 };
    crate::output::out!("{}\n", if ends_with_its_starter() { READY_IN_A_JOB } else { READY });
    if ends_in_order(words) { 0 } else { i32::from(!put_back(&plan).is_empty()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn kept(name: &str, needs: &[&str]) -> Kept {
        Kept {
            name: name.into(),
            title: format!("The {name}"),
            needs: needs.iter().map(|need| need.to_string()).collect(),
            was_running: true,
            runs_after: true,
        }
    }

    /// What the guard puts back is the plan the core has, in its order.
    #[test]
    fn the_plan_arrives_as_it_was_sent() {
        let sent = vec![kept("db", &[]), kept("server", &["db"])];
        let line = serde_json::to_string(&sent).expect("a line");
        assert!(!line.contains('\n'), "one line, whatever is in it");
        let plan = from_core(serde_json::from_str(&line).expect("the plan"));
        assert_eq!(to_guard(&plan), sent);
    }

    /// The core is gone when the pipe ends, and only its word says otherwise.
    #[test]
    fn the_guard_is_let_go_by_one_word_alone() {
        for (words, in_order) in [("", false), ("do", false), ("something else\n", false), ("done\n", true), ("done", true)] {
            assert_eq!(ends_in_order(words.as_bytes()), in_order, "{words:?}");
        }
    }

    /// A handle a process would inherit is not one after this, and a missing one is no trouble.
    #[test]
    fn a_handle_is_kept_out_of_the_processes_started_later() {
        use windows::Win32::Foundation::GetHandleInformation;
        let file = std::fs::File::open(std::env::current_exe().expect("this test")).expect("its own file");
        let handle = HANDLE(file.as_raw_handle());
        let inherited = || {
            let mut flags = 0u32;
            // SAFETY: the file is open for as long as the test runs.
            unsafe { GetHandleInformation(handle, &mut flags) }.expect("the flags");
            flags & HANDLE_FLAG_INHERIT.0 != 0
        };
        // SAFETY: as above.
        unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT) }.expect("a handle to pass on");
        assert!(inherited(), "the test would prove nothing");
        not_inherited(handle);
        assert!(!inherited());
        not_inherited(HANDLE::default());
    }

    proptest! {
        /// Whatever comes, a guard that was not told that all is done puts the services back.
        #[test]
        fn nothing_but_the_last_word_lets_the_guard_go(words in proptest::collection::vec(any::<u8>(), 0..200)) {
            let said_done = words.split(|&byte| byte == b'\n').any(|line| String::from_utf8_lossy(line).trim() == DONE);
            prop_assume!(!said_done);
            prop_assert!(!ends_in_order(words.as_slice()));
        }
    }
}
