//! `chrono __guard`: puts the Windows services of a session back when the core is gone before it could
//! (ADR-40).
//!
//! A core that is ended in the middle of a session leaves its services on a clock nobody drives, and one
//! ended while it restarts them leaves them stopped. Nothing of this program is installed, so there is
//! nobody else to notice. So before the first service is stopped the core starts this second process, which
//! has no window and does nothing but read: the plan first, then a word at every turn of the session. A
//! core that ends in order says so. When the words stop without that one, the services are put back here.
//!
//! The words come through a pipe, which Windows closes for a process that is gone however it went.

use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::time::{Duration, Instant};

use chrono_mech::services::{put_back, Member, Plan, Why};
use serde::{Deserialize, Serialize};
use windows::Win32::System::Threading::{
    CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, PROCESS_CREATION_FLAGS,
};

/// The guard's one answer: it has the plan.
const READY: &str = "ready";
/// The services are in the session.
const INSIDE: &str = "inside";
/// The core is about to give them back.
const LEAVING: &str = "leaving";
/// The core has given them back, or never stopped one.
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
        let words = child.stdin.take().ok_or("the guard has no input")?;
        let answers = child.stdout.take().ok_or("the guard has no output")?;
        let mut guard = Guard { child, words };
        let plan = serde_json::to_string(&to_guard(plan)).map_err(|e| e.to_string())?;
        guard.say(&plan);
        let mut answer = String::new();
        match BufReader::new(answers).read_line(&mut answer) {
            Ok(_) if answer.trim() == READY => Ok(guard),
            Ok(_) => Err("the guard ended before it had the plan".into()),
            Err(e) => Err(format!("the guard did not answer: {e}")),
        }
    }

    /// A word that does not arrive finds a guard that is gone, and there is nothing to be done about that in
    /// the middle of a session. The core itself gives the services back at its end.
    fn say(&mut self, word: &str) {
        let _ = writeln!(self.words, "{word}").and_then(|()| self.words.flush());
    }

    pub(crate) fn inside(&mut self) {
        self.say(INSIDE);
    }

    pub(crate) fn leaving(&mut self) {
        self.say(LEAVING);
    }

    /// Let the guard go, with nothing left to do.
    pub(crate) fn done(mut self) {
        self.say(DONE);
        let Guard { mut child, words } = self;
        drop(words);
        let began = Instant::now();
        while matches!(child.try_wait(), Ok(None)) && began.elapsed() < END_WAIT {
            std::thread::sleep(Duration::from_millis(10));
        }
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

/// What the words of the core come to.
#[derive(Debug, PartialEq, Eq)]
enum Left {
    /// The core ended in order.
    InOrder,
    /// It is gone. `on_the_way` says it was while it was restarting the services.
    Gone { on_the_way: bool },
}

/// Read the words of the core to their end.
fn listen(words: impl BufRead) -> Left {
    let mut on_the_way = true;
    for word in words.lines() {
        match word.as_deref().map(str::trim) {
            Ok(DONE) => return Left::InOrder,
            Ok(INSIDE) => on_the_way = false,
            Ok(LEAVING) => on_the_way = true,
            Ok(_) => {}
            Err(_) => break,
        }
    }
    Left::Gone { on_the_way }
}

/// The hidden mode itself. Its exit code is for a test: nobody waits for it when the core is gone.
pub(crate) fn guard_mode() -> i32 {
    let mut words = BufReader::new(std::io::stdin());
    let mut first = String::new();
    let plan = match words.read_line(&mut first).map(|_| serde_json::from_str::<Vec<Kept>>(&first)) {
        Ok(Ok(kept)) => from_core(kept),
        _ => return 1,
    };
    crate::output::out!("{READY}\n");
    match listen(words) {
        Left::InOrder => 0,
        Left::Gone { on_the_way } => i32::from(!put_back(&plan, on_the_way).is_empty()),
    }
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

    /// The core is gone when the words end, and only its last word says otherwise. A service the core has
    /// stopped itself must not be taken for one somebody stopped, so where it was gone is told apart.
    #[test]
    fn the_words_say_whether_and_where_the_core_was_lost() {
        let cases = [
            ("", Left::Gone { on_the_way: true }),
            ("inside\n", Left::Gone { on_the_way: false }),
            ("inside\nleaving\n", Left::Gone { on_the_way: true }),
            ("inside\nleaving\ndone\n", Left::InOrder),
            ("done\n", Left::InOrder),
            ("inside\nlea", Left::Gone { on_the_way: false }),
        ];
        for (words, left) in cases {
            assert_eq!(listen(words.as_bytes()), left, "{words:?}");
        }
    }

    proptest! {
        /// Whatever comes, a guard that was not told that all is done puts the services back.
        #[test]
        fn nothing_but_the_last_word_lets_the_guard_go(words in proptest::collection::vec(any::<u8>(), 0..200)) {
            let said_done = words.split(|&byte| byte == b'\n').any(|line| String::from_utf8_lossy(line).trim() == DONE);
            prop_assume!(!said_done);
            prop_assert_ne!(listen(words.as_slice()), Left::InOrder);
        }
    }
}
