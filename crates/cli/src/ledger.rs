//! What a running native session keeps account of between its start verdict and its end.

use std::collections::HashSet;

use chrono_core::{Verdict, verdict_from_coverage};
use chrono_mech::{FamilyMember, OutsideStarts, RunningCopy, UncoveredChild};
use chrono_proto::{Event, PROTOCOL_VERSION};

use crate::events::{emit_coverage, sleep_to_announce};
use crate::output::diag;

/// What the session loop accumulates between the start verdict and the closing account: the family
/// verdict as processes join, the pids it has seen, the children the hook never followed into, and
/// whether either clock ever stood at the end of its range.
///
/// One value rather than five variables, because `close_session` took every one of them as its own
/// argument, and the embedded-engine channel (docs/09) adds its own share to the same account.
pub(crate) struct SessionLedger {
    pub(crate) family: Verdict,
    pub(crate) family_pids: HashSet<u32>,
    /// Children the hook did NOT follow into, named as they are spawned (SLOWNIK `uncoveredChild`).
    /// Polled at the child cadence for the same reason children are: a short-lived one has to be
    /// asked its name while it is still there.
    pub(crate) uncovered_children: Vec<UncoveredChild>,
    /// Did the fake clock ever stand on the last instant this build can represent (R2-X2)? Sticky:
    /// that the clock STOOD on the edge stays true for this session even if a later jump moves it
    /// back, because the readings taken while it stood there were clamped.
    pub(crate) clock_clamped: bool,
    /// Sticky for the same reason as the wall flag: readings taken while the duration axis stood
    /// there were held, and a later re-anchor does not make them untrue.
    pub(crate) duration_clamped: bool,
    /// The processes the session went on for once the target had closed (ADR-16), noted the first
    /// time the target is seen gone. `None` while it runs, empty when nothing outlived it.
    pub(crate) followed: Option<Vec<FamilyMember>>,
    /// Processes both the hook's ring and the process tree under an elevated host reported. Each is in
    /// the list once and in both counts, so the total has to give one back.
    pub(crate) duplicated: u32,
    /// The pids the process tree named and still shows, so a ring entry for the same process is
    /// recognised. A process that has left the tree is forgotten: the system hands its pid on.
    pub(crate) unhooked_pids: HashSet<u32>,
    /// How much of the machine's sleep during the session the log has already been told about (R5-P1).
    pub(crate) slept_announced_ms: i64,
    /// Whether an absolute deadline had been converted when the session jumped or changed speed (R5-D2,
    /// R5-D35) - the one case in which such a deadline can fire at a moment the application did not mean.
    pub(crate) absolute_due_before_move: bool,
    /// Whether a process of the family has shown a visible window (ADR-4, 2026-11-11). Looked for at every
    /// heartbeat until the first one, then no more: one is enough to say the tester had the application.
    pub(crate) window_seen: bool,
    /// The copies of a windowed program of the family running outside it, looked for when the family
    /// ended on its own without ever showing a window - where its work most likely went.
    pub(crate) copies_outside: Vec<RunningCopy>,
    /// Whether those copies were to be looked for and the process list could not be read, so the report
    /// cannot say whether the work went to a copy - which it says, rather than nothing.
    pub(crate) copy_search_failed: bool,
    /// The watch for programs of the application that Windows starts for it, looked at once a second. `None`
    /// until the session begins.
    pub(crate) outside: Option<OutsideStarts>,
    /// Whether the last such look could not read the process list. What the earlier ones found stands, and
    /// the report says that it may be short.
    pub(crate) outside_unread: bool,
}

impl SessionLedger {
    /// Seed the family roll-up with the parent's verdict. Each child's verdict folds in as it joins.
    pub(crate) fn new(parent: Verdict) -> Self {
        SessionLedger {
            family: parent,
            family_pids: HashSet::new(),
            uncovered_children: Vec::new(),
            clock_clamped: false,
            duration_clamped: false,
            followed: None,
            duplicated: 0,
            unhooked_pids: HashSet::new(),
            slept_announced_ms: 0,
            absolute_due_before_move: false,
            window_seen: false,
            copies_outside: Vec::new(),
            copy_search_failed: false,
            outside: None,
            outside_unread: false,
        }
    }

    /// Look once for a program of the application that Windows started for it (`OutsideStarts`).
    pub(crate) fn look_outside(&mut self, session: &chrono_mech::Session) {
        if let Some(watch) = &mut self.outside {
            let look = session.look_outside(watch);
            self.outside_looked(look);
        }
    }

    /// One look is over. A process list that could not be read is told to the log when that begins, and the
    /// next look may well read it.
    fn outside_looked(&mut self, look: Result<(), String>) {
        if let (Err(why), false) = (&look, self.outside_unread) {
            diag!("chrono core: the process list could not be read, so a program this application has Windows start for it was not looked for: {why}");
        }
        self.outside_unread = look.is_err();
    }

    /// Look for a visible window of the family, until one is seen (ADR-4, 2026-11-11). The children the
    /// hook never entered count too: a window the tester saw is one, whichever process drew it. Whose a
    /// process is, the session decides by identity, not by a pid it noted once (`family_shows_window`).
    pub(crate) fn look_for_window(&mut self, session: &chrono_mech::Session) {
        if !self.window_seen {
            self.window_seen = session.family_shows_window(&self.uncovered_children);
        }
    }

    /// The family ended on its own. When it never showed a window, a copy of one of its windowed programs
    /// running outside it is where its work most likely went (ADR-4, 2026-11-11). A session the tester
    /// stopped is not asked: an application cut off has handed nothing on, and `run_session` calls this
    /// only on the way out that the family took by itself.
    pub(crate) fn note_family_ended(&mut self, session: &chrono_mech::Session) {
        self.family_ended(|unhooked| session.running_copies(unhooked));
    }

    /// `note_family_ended` with the search passed in, so what the ledger does with each answer is tested
    /// without a session: a window seen asks nothing, copies found are kept, and a process list that
    /// could not be read is remembered for the report instead of told to the log alone.
    fn family_ended(&mut self, search: impl FnOnce(&[UncoveredChild]) -> Result<Vec<RunningCopy>, String>) {
        if self.window_seen {
            return;
        }
        match search(&self.uncovered_children) {
            Ok(copies) => self.copies_outside = copies,
            Err(why) => {
                diag!(
                    "chrono core: the process list could not be read, so a copy of the application running outside the session was not looked for: {why}"
                );
                self.copy_search_failed = true;
            }
        }
    }

    /// The `host_slept` event the log owes for this sample, when the machine slept at least
    /// [`SLEPT_REPORTED_MS`] since the last one it was told about (R5-P1, R5-D34). The heartbeat stands on
    /// a clock that counts sleep, so the first beat after a wake-up comes at once and carries it.
    pub(crate) fn host_slept_news(&mut self, st: &chrono_mech::SessionState) -> Option<Event> {
        let slept = sleep_to_announce(self.slept_announced_ms, st.host_slept_ms)?;
        self.slept_announced_ms = st.host_slept_ms;
        Some(Event::HostSlept {
            v: PROTOCOL_VERSION,
            slept_ms: slept as u64,
            total_slept_ms: st.host_slept_ms as u64,
        })
    }

    /// The session jumped or changed speed, with `absolute_dues` deadlines converted in the family so far.
    pub(crate) fn note_clock_moved(&mut self, absolute_dues: u64) {
        self.absolute_due_before_move |= absolute_dues > 0;
    }

    /// Poll for children that joined and for children the hook could not follow into, and keep
    /// the watch on the processes the session lasts for current.
    ///
    /// The child poll reads the registry first thing (it has to know which parents have ended), so the
    /// family it leaves is the one the session went on for, and the launched process is asked before it.
    pub(crate) fn poll(&mut self, session: &mut chrono_mech::Session) {
        fold_children(session, &mut self.family, &mut self.family_pids);
        let launched_ended = ended_before(session, chrono_mech::Session::is_alive, |session| {
            self.take_ring_children(session.poll_uncovered_children());
        });
        if self.followed.is_none() && launched_ended {
            self.followed = Some(session.living_family());
        }
    }

    /// Take in the children the hook's ring named. The process tree under an elevated host may have named
    /// one first. Named twice would be counted twice, so the second naming is dropped and the count gives
    /// the duplicate back. Only a process the TREE named, and still shows, is compared: two children of the
    /// ring may share a pid, because the system hands a pid on once its process is gone, and so may a ring
    /// child and a process the tree named earlier.
    pub(crate) fn take_ring_children(&mut self, children: Vec<UncoveredChild>) {
        for child in children {
            if self.unhooked_pids.contains(&child.pid) {
                self.duplicated += 1;
            } else {
                self.uncovered_children.push(child);
            }
        }
    }

    /// Take in the processes the process tree under an elevated host named: ones the hook never saw
    /// start, listed with the children it saw and could not follow into. `present` is every pid the tree
    /// shows now, so a process that has left it stops being compared against the ring.
    pub(crate) fn adopt_unhooked(&mut self, named: Vec<UncoveredChild>, present: &HashSet<u32>) {
        self.unhooked_pids.retain(|pid| present.contains(pid));
        self.unhooked_pids.extend(named.iter().map(|c| c.pid));
        self.uncovered_children.extend(named);
    }

    /// Note whether either clock stands at the end of its range in this sample.
    pub(crate) fn sample(&mut self, st: &chrono_mech::SessionState) {
        self.clock_clamped |= st.clock_at_range_end();
        self.duration_clamped |= st.duration_at_range_end();
    }

    /// Every pid the session knows of: the parent, the children the hook entered, and the children
    /// it did not - the family an engine's debugging port is looked for in (docs/09 section 12.9).
    pub(crate) fn family(&self, parent: u32) -> Vec<u32> {
        std::iter::once(parent)
            .chain(self.family_pids.iter().copied())
            .chain(self.uncovered_children.iter().map(|c| c.pid))
            .collect()
    }

    /// The processes the hook is in: the application itself, and what it started that the hook followed
    /// into. These are the ones that can hold the WebView2 client library - the engine's own processes
    /// (the uncovered children) carry the engine, not the client.
    pub(crate) fn hosts(&self, parent: u32) -> Vec<u32> {
        std::iter::once(parent).chain(self.family_pids.iter().copied()).collect()
    }
}

/// Whether the launched process had ended, asked BEFORE `then` reads the registry - the order the family
/// is asked in everywhere (R4-N11). A child the hook follows signs in while its parent is still inside
/// the call that creates it, so a launched process seen ended here left every child it started in the
/// registry `then` reads. Asked after it, a launcher that started the application and ended in between
/// was seen ended next to a registry read from before the child, and the session went on for the
/// application without the report saying so.
fn ended_before<S>(session: &mut S, alive: fn(&S) -> bool, then: impl FnOnce(&mut S)) -> bool {
    let ended = !alive(session);
    then(session);
    ended
}

/// Poll for children that joined, emit each one's coverage, and fold their verdicts into the
/// running family verdict (tracking distinct pids for the family size). Called at every poll
/// point so the family roll-up sees every process - parent and children alike.
pub(crate) fn fold_children(
    session: &mut chrono_mech::Session,
    family: &mut Verdict,
    pids: &mut HashSet<u32>,
) {
    for (pid, cov) in session.poll_new_coverage() {
        // Children carry no driver-side runtime warning - the parent's coverage already reported the
        // runtime for the family, and a runtime warning is not summed across processes (rule 4).
        emit_coverage(pid, &cov, &[]);
        *family = family.combine(verdict_from_coverage(&cov));
        pids.insert(pid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::reported_sleep_ms;

    /// R5-P1, R5-D34. A sleep of the machine reaches the log once, when it is at least a second long, and
    /// each later one on its own - never the same sleep twice, never a resume of a fraction of a second.
    #[test]
    fn a_sleep_of_the_machine_is_announced_once_and_only_from_a_second_up() {
        assert_eq!(sleep_to_announce(0, 0), None, "no sleep");
        assert_eq!(sleep_to_announce(0, 999), None, "under a second is a resume, not a sleep worth a line");
        assert_eq!(sleep_to_announce(0, 1_000), Some(1_000));
        assert_eq!(sleep_to_announce(0, 28_800_000), Some(28_800_000), "eight hours");
        // Already announced: nothing new until the next sleep, which is told on its own.
        assert_eq!(sleep_to_announce(28_800_000, 28_800_000), None);
        assert_eq!(sleep_to_announce(28_800_000, 28_800_500), None);
        assert_eq!(sleep_to_announce(28_800_000, 28_860_000), Some(60_000));
        // The verdict carries the total from the same threshold, and nothing below it.
        assert_eq!(reported_sleep_ms(999), 0);
        assert_eq!(reported_sleep_ms(1_000), 1_000);
    }

    /// R5-D35. The ledger remembers whether a deadline had been converted when the clock moved: a move with
    /// none converted yet says nothing, and a later move with none new does not take back an earlier one.
    #[test]
    fn a_converted_deadline_counts_only_when_the_clock_moved_after_it() {
        let mut ledger = SessionLedger::new(Verdict::Works);
        ledger.note_clock_moved(0);
        assert!(!ledger.absolute_due_before_move, "a move with nothing converted yet");
        ledger.note_clock_moved(3);
        assert!(ledger.absolute_due_before_move);
        ledger.note_clock_moved(0);
        assert!(ledger.absolute_due_before_move, "a later move does not take it back");
    }

    /// A launcher that signs a child in and ends between two looks: running and alone at the first look,
    /// ended with the child in the registry from the second on. Each look counts itself, and the registry
    /// read says whether it saw the child.
    struct LauncherWorld {
        looks: std::cell::Cell<u32>,
        registry_saw_child: Option<bool>,
    }

    fn launcher_runs(world: &LauncherWorld) -> bool {
        let look = world.looks.get();
        world.looks.set(look + 1);
        look == 0
    }

    fn read_registry(world: &mut LauncherWorld) {
        let look = world.looks.get();
        world.looks.set(look + 1);
        world.registry_saw_child = Some(look >= 1);
    }

    /// The family the session went on for is noted from a registry read taken after the launched process
    /// was seen ended (R4-N11), so it holds every child the launcher started. The same world asked registry
    /// first notes an ended launcher over a read from before its child, and the report stayed silent that
    /// the session went on for the application.
    #[test]
    fn a_launcher_seen_ended_is_noted_with_every_child_it_started() {
        let mut world = LauncherWorld { looks: std::cell::Cell::new(0), registry_saw_child: None };
        assert!(!ended_before(&mut world, launcher_runs, read_registry), "the launcher still ran at the first look");
        assert_eq!(world.registry_saw_child, Some(true), "the registry is read every time");
        assert!(ended_before(&mut world, launcher_runs, read_registry));
        assert_eq!(world.registry_saw_child, Some(true), "an ended launcher was noted over a registry without its child");

        let mut world = LauncherWorld { looks: std::cell::Cell::new(0), registry_saw_child: None };
        read_registry(&mut world);
        let ended = !launcher_runs(&world);
        assert!(ended && world.registry_saw_child == Some(false), "this world does not reproduce the race the order is there for");
    }

    /// The tree and the hook's ring may name the same process. It is listed once and the total gives the
    /// second naming back, and a ring child the tree never named is listed as always.
    #[test]
    fn a_process_named_by_both_the_tree_and_the_ring_is_listed_once() {
        let named = |pid| UncoveredChild { pid, parent_pid: 42, image: Some("engine.exe".into()), command_line: None };
        let mut ledger = SessionLedger::new(Verdict::Works);
        ledger.adopt_unhooked(vec![named(77)], &pids(&[77]));

        ledger.take_ring_children(vec![named(77), named(88)]);

        assert_eq!(ledger.uncovered_children.iter().map(|c| c.pid).collect::<Vec<_>>(), [77, 88]);
        assert_eq!(ledger.duplicated, 1);
        // Two ring children that share a pid are two processes: only the tree's names are compared.
        ledger.take_ring_children(vec![named(88), named(88)]);
        assert_eq!(ledger.uncovered_children.len(), 4);
        assert_eq!(ledger.duplicated, 1);
    }

    fn pids(of: &[u32]) -> HashSet<u32> {
        of.iter().copied().collect()
    }

    /// The system hands a pid on once its process is gone. The tree named 77 and 77 left the tree, so a ring
    /// child that has the same pid is another process: it is listed and nothing is given back, where
    /// comparing against every pid the tree ever named would drop it as a duplicate.
    #[test]
    fn a_ring_child_that_has_the_pid_of_a_process_gone_from_the_tree_is_a_new_process() {
        let named = |pid| UncoveredChild { pid, parent_pid: 42, image: Some("engine.exe".into()), command_line: None };
        let mut ledger = SessionLedger::new(Verdict::Works);
        ledger.adopt_unhooked(vec![named(77)], &pids(&[77]));
        ledger.adopt_unhooked(Vec::new(), &pids(&[]));

        ledger.take_ring_children(vec![named(77)]);

        assert_eq!(ledger.duplicated, 0, "a different process is not a duplicate");
        assert_eq!(ledger.uncovered_children.iter().map(|c| c.pid).collect::<Vec<_>>(), [77, 77]);
    }

    /// What the process tree names under an elevated host is listed with the children the hook could not
    /// follow into, and its pids are in the family a debugging port is looked for in.
    #[test]
    fn processes_named_by_the_tree_join_the_family_and_the_uncovered_list() {
        let mut ledger = SessionLedger::new(Verdict::Works);
        let named = |pid| UncoveredChild { pid, parent_pid: 42, image: Some("engine.exe".into()), command_line: None };
        ledger.adopt_unhooked(vec![named(77), named(78)], &pids(&[77, 78]));

        assert_eq!(ledger.uncovered_children.len(), 2);
        let family = ledger.family(42);
        assert!(family.contains(&42) && family.contains(&77) && family.contains(&78), "{family:?}");
        assert!(!ledger.hosts(42).contains(&77), "an engine's process is not a host: it carries no client library");
    }

    /// A look that could not read the process list is a fact for the report only while it is the last one:
    /// the next look finds what still runs. It never takes the watch away, with what the watch has found.
    #[test]
    fn a_look_outside_that_failed_is_remembered_until_one_succeeds() {
        let mut ledger = SessionLedger::new(Verdict::Works);
        ledger.outside_looked(Err("snapshot refused".into()));
        assert!(ledger.outside_unread, "an unread process list was told to the log alone");
        ledger.outside_looked(Ok(()));
        assert!(!ledger.outside_unread);
    }

    /// The ledger at the family's end: a window seen asks for no copies at all, copies found are kept, and
    /// a process list that could not be read is kept for the report rather than lost in the log.
    #[test]
    fn the_ledger_looks_for_copies_only_when_no_window_was_seen() {
        let copy = || vec![RunningCopy { pid: 4600, image: "app.exe".into() }];

        let mut seen = SessionLedger::new(Verdict::Works);
        seen.window_seen = true;
        seen.family_ended(|_| panic!("a family that showed a window was searched for copies"));
        assert!(seen.copies_outside.is_empty() && !seen.copy_search_failed);

        let mut found = SessionLedger::new(Verdict::Works);
        found.uncovered_children.push(UncoveredChild { pid: 4300, parent_pid: 42, image: Some("helper.exe".into()), command_line: None });
        found.family_ended(|unhooked| {
            assert_eq!(unhooked.iter().map(|c| c.pid).collect::<Vec<_>>(), vec![4300], "the children were not passed on");
            Ok(copy())
        });
        assert_eq!(found.copies_outside, copy());
        assert!(!found.copy_search_failed);

        let mut unread = SessionLedger::new(Verdict::Works);
        unread.family_ended(|_| Err("snapshot refused".into()));
        assert!(unread.copies_outside.is_empty());
        assert!(unread.copy_search_failed, "an unread process list was told to the log alone");
    }
}
