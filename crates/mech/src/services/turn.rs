//! Taking the services of a plan into a session, and giving them back (ADR-40).
//!
//! Whatever goes wrong on the way, the services end up doing what they did before: the ones that ran run
//! again on the real clock, in the order they start in, and the ones that were stopped are stopped. One that
//! cannot be brought back is named with the reason, and nothing that needs it is tried in vain.
//!
//! The steps are written against [`Computer`], so that their order and the way back are tested on one that is
//! made up, with a failure at any point.

use std::collections::BTreeMap;

use super::plan::{Member, Plan};
use super::scm::NotDone;
use crate::handoff::fold_case;

/// What is done to a service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// It is asked to stop, before the session or at its end.
    Stop,
    /// It is started on the session's clock.
    StartInSession,
    /// It is started again on the real clock.
    StartAgain,
}

/// The computer the services are on.
pub(super) trait Computer {
    /// The code the service stopped with, or `None` when it is not stopped.
    fn stopped_with(&mut self, name: &str) -> Result<Option<u32>, NotDone>;
    /// Stop it and wait until it has stopped. One that is stopped already is left so.
    fn stop(&mut self, name: &str) -> Result<(), NotDone>;
    /// Start it as it was before the session, and wait until it reports that it runs.
    fn start_again(&mut self, name: &str) -> Result<(), NotDone>;
}

/// Why the session did not get its services. They were put back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotTaken {
    /// The first service that failed, and not the ones that failed because of it.
    pub name: String,
    pub title: String,
    pub step: Step,
    pub why: NotDone,
    pub not_back: Vec<NotBack>,
}

/// A service that is not doing what it did before the session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotBack {
    pub name: String,
    pub title: String,
    pub why: WhyNotBack,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WhyNotBack {
    /// Windows could not stop it, so it runs on with what the session left in it.
    NotStopped(NotDone),
    /// Windows could not start it again.
    NotStarted(NotDone),
    /// This one, which it needs, is not back.
    Needs(String),
    /// Somebody stopped it during the session, and it is left the way they wanted it.
    StoppedMeanwhile,
}

/// Stop the services of the plan that run, and start them all on the session's clock with `start`, which
/// comes back once the service reports that it runs.
///
/// `ask` hears each step before it is taken, because one can take minutes, and can call the whole thing off.
/// The steps of the way back are told to it too, and those it cannot stop.
pub(super) fn take_in<C: Computer, OnClock>(
    plan: &Plan,
    computer: &mut C,
    start: &mut dyn FnMut(&mut C, &Member) -> Result<OnClock, NotDone>,
    ask: &mut dyn FnMut(Step, &Member) -> Result<(), NotDone>,
) -> Result<Vec<(Member, OnClock)>, NotTaken> {
    let failed = |member: &Member, step, why, not_back| NotTaken {
        name: member.name.clone(),
        title: member.title.clone(),
        step,
        why,
        not_back,
    };
    for member in plan.stopping().filter(|member| member.was_running) {
        if let Err(why) = ask(Step::Stop, member).and_then(|()| computer.stop(&member.name)) {
            let mut tell = only_told(ask);
            return Err(failed(member, Step::Stop, why, start_again(plan, computer, BTreeMap::new(), &mut tell)));
        }
    }
    let mut on_clock = Vec::new();
    for member in plan.starting() {
        match ask(Step::StartInSession, member).and_then(|()| start(computer, member)) {
            Ok(known) => on_clock.push((member.clone(), known)),
            Err(why) => {
                let mut tell = only_told(ask);
                let left = stop_all(plan, computer, &mut tell);
                return Err(failed(member, Step::StartInSession, why, start_again(plan, computer, left, &mut tell)));
            }
        }
    }
    Ok(on_clock)
}

/// The way back is told and not asked about: the services have to be as they were whatever the answer.
fn only_told(ask: &mut dyn FnMut(Step, &Member) -> Result<(), NotDone>) -> impl FnMut(Step, &Member) {
    |step, member| {
        let _ = ask(step, member);
    }
}

/// Stop the services of the plan and start the ones that ran before the session again, on the real clock.
/// What comes back is what is not as it was.
///
/// One that is stopped by now with no error was stopped by somebody during the session. It is left stopped:
/// they wanted it so, and the session does not overrule them.
pub(super) fn give_back<C: Computer>(plan: &Plan, computer: &mut C, tell: &mut dyn FnMut(Step, &Member)) -> Vec<NotBack> {
    let mut left = BTreeMap::new();
    for member in plan.starting().filter(|member| member.was_running) {
        if computer.stopped_with(&member.name) == Ok(Some(0)) {
            left.insert(fold_case(&member.name), WhyNotBack::StoppedMeanwhile);
        }
    }
    let not_stopped = stop_all(plan, computer, tell);
    left.extend(not_stopped);
    start_again(plan, computer, left, tell)
}

/// The same after a core that was gone in the middle of taking the services in or of giving them back. A
/// service that is stopped then was stopped by that core, so all that ran before the session are started.
pub(super) fn put_back<C: Computer>(plan: &Plan, computer: &mut C, tell: &mut dyn FnMut(Step, &Member)) -> Vec<NotBack> {
    let left = stop_all(plan, computer, tell);
    start_again(plan, computer, left, tell)
}

/// Stop every service of the plan, and say which did not.
fn stop_all<C: Computer>(plan: &Plan, computer: &mut C, tell: &mut dyn FnMut(Step, &Member)) -> BTreeMap<String, WhyNotBack> {
    let mut left = BTreeMap::new();
    for member in plan.stopping() {
        if matches!(computer.stopped_with(&member.name), Ok(Some(_))) {
            continue;
        }
        tell(Step::Stop, member);
        if let Err(why) = computer.stop(&member.name) {
            left.insert(fold_case(&member.name), WhyNotBack::NotStopped(why));
        }
    }
    left
}

/// Start the services that run after the session, each once what it needs is back. The ones in `left` stay as
/// they are, for the reason given there.
fn start_again<C: Computer>(
    plan: &Plan,
    computer: &mut C,
    mut left: BTreeMap<String, WhyNotBack>,
    tell: &mut dyn FnMut(Step, &Member),
) -> Vec<NotBack> {
    let mut not_back = Vec::new();
    for member in plan.starting() {
        let key = fold_case(&member.name);
        if !member.runs_after && !left.contains_key(&key) {
            continue;
        }
        let missing = member.needs.iter().find(|need| {
            // One that would not stop still runs, so what needs it can start.
            left.get(&fold_case(need)).is_some_and(|why| !matches!(why, WhyNotBack::NotStopped(_)))
        });
        if let (None, Some(missing)) = (left.get(&key), missing) {
            left.insert(key.clone(), WhyNotBack::Needs(missing.clone()));
        }
        if !left.contains_key(&key) && !matches!(computer.stopped_with(&member.name), Ok(None)) {
            tell(Step::StartAgain, member);
            match computer.start_again(&member.name) {
                Ok(()) | Err(NotDone::RunsAlready) => {}
                Err(why) => {
                    left.insert(key.clone(), WhyNotBack::NotStarted(why));
                }
            }
        }
        if let Some(why) = left.get(&key) {
            not_back.push(NotBack { name: member.name.clone(), title: member.title.clone(), why: why.clone() });
        }
    }
    not_back
}

#[cfg(test)]
mod tests {
    use super::super::plan::{Installed, Service, State};
    use super::*;
    use proptest::prelude::*;

    /// A made-up computer that keeps the two rules of Windows: a service that a running one needs does not
    /// stop, and one starts only after everything it needs. `fails` are the numbers of the calls that fail.
    struct MadeUp {
        services: Vec<Service>,
        /// Which run on the session's clock.
        on_clock: Vec<bool>,
        codes: Vec<u32>,
        fails: Vec<usize>,
        calls: usize,
        log: Vec<String>,
    }

    impl MadeUp {
        fn new(services: Vec<Service>, fails: Vec<usize>) -> MadeUp {
            let count = services.len();
            MadeUp { services, on_clock: vec![false; count], codes: vec![0; count], fails, calls: 0, log: Vec::new() }
        }

        fn at(&self, name: &str) -> usize {
            self.services.iter().position(|service| service.name.eq_ignore_ascii_case(name)).expect("a service of the plan")
        }

        fn runs(&self, at: usize) -> bool {
            self.services[at].state == State::Running
        }

        fn call(&mut self, what: &str, name: &str) -> Result<usize, NotDone> {
            self.calls += 1;
            self.log.push(format!("{what} {name}"));
            if self.fails.contains(&self.calls) { Err(NotDone::TookTooLong) } else { Ok(self.at(name)) }
        }

        fn begin(&mut self, at: usize) {
            for need in self.services[at].needs.clone() {
                assert!(self.runs(self.at(&need)), "Windows would start {need} by itself, unseen");
            }
            assert!(!self.runs(at), "it runs already");
            self.services[at].state = State::Running;
        }

        fn running(&self) -> Vec<bool> {
            (0..self.services.len()).map(|at| self.runs(at)).collect()
        }

        fn start_on_clock(&mut self, member: &Member) -> Result<(), NotDone> {
            let at = self.call("session", &member.name)?;
            self.begin(at);
            self.on_clock[at] = true;
            Ok(())
        }
    }

    impl Computer for MadeUp {
        fn stopped_with(&mut self, name: &str) -> Result<Option<u32>, NotDone> {
            let at = self.at(name);
            Ok((!self.runs(at)).then_some(self.codes[at]))
        }

        fn stop(&mut self, name: &str) -> Result<(), NotDone> {
            let at = self.call("stop", name)?;
            for service in self.services.iter().filter(|service| service.state == State::Running) {
                let needs_it = service.needs.iter().any(|need| need.eq_ignore_ascii_case(name));
                if needs_it {
                    return Err(NotDone::StillNeeded);
                }
            }
            self.services[at].state = State::Stopped;
            self.on_clock[at] = false;
            Ok(())
        }

        fn start_again(&mut self, name: &str) -> Result<(), NotDone> {
            let at = self.call("again", name)?;
            self.begin(at);
            Ok(())
        }
    }

    fn service(name: &str, needs: &[&str], state: State) -> Service {
        Service {
            name: name.into(),
            title: name.to_uppercase(),
            needs: needs.iter().map(|need| need.to_string()).collect(),
            any_of: Vec::new(),
            state,
            machine: None,
            program: None,
            barred: None,
        }
    }

    fn stack() -> Vec<Service> {
        vec![
            service("cache", &[], State::Stopped),
            service("db", &[], State::Running),
            service("server", &["db", "cache"], State::Running),
            service("web", &["server"], State::Running),
        ]
    }

    fn plan_of(services: &[Service], chosen: &[&str]) -> Plan {
        let chosen: Vec<String> = chosen.iter().map(|name| name.to_string()).collect();
        Plan::for_services(&Installed::new(services.iter().cloned()), &chosen, None).expect("a plan")
    }

    fn quiet() -> impl FnMut(Step, &Member) {
        |_, _| {}
    }

    fn taken_in(plan: &Plan, computer: &mut MadeUp) -> Result<Vec<(Member, ())>, NotTaken> {
        take_in(plan, computer, &mut MadeUp::start_on_clock, &mut |_, _| Ok(()))
    }

    /// The whole way there and back: the dependent ones stop first, everything starts from the database up,
    /// and the one that was stopped before the session is stopped after it.
    #[test]
    fn the_services_go_in_and_come_back() {
        let plan = plan_of(&stack(), &["db"]);
        let mut computer = MadeUp::new(stack(), vec![]);
        let mut told = Vec::new();
        let mut ask = |step, member: &Member| {
            told.push((step, member.name.clone()));
            Ok(())
        };
        let taken = take_in(&plan, &mut computer, &mut MadeUp::start_on_clock, &mut ask).expect("taken in");
        assert_eq!(taken.iter().map(|(member, ())| member.name.as_str()).collect::<Vec<_>>(), ["db", "cache", "server", "web"]);
        assert_eq!(computer.on_clock, [true; 4]);
        assert_eq!(told.first(), Some(&(Step::Stop, "web".into())));
        assert_eq!(told.len(), computer.log.len(), "every step is told");
        computer.log.clear();
        assert!(give_back(&plan, &mut computer, &mut quiet()).is_empty());
        let back = ["again db", "again cache", "again server", "again web"];
        assert_eq!(computer.log[..4], ["stop web", "stop server", "stop cache", "stop db"]);
        assert_eq!(computer.log[4..], back);
    }

    /// A service that was stopped and was named is running for the session alone.
    #[test]
    fn a_service_that_was_stopped_is_stopped_after_the_session() {
        let stopped = vec![service("db", &[], State::Stopped)];
        let plan = plan_of(&stopped, &["db"]);
        let mut computer = MadeUp::new(stopped, vec![]);
        taken_in(&plan, &mut computer).expect("taken in");
        assert_eq!(computer.on_clock, [true]);
        computer.fails = vec![computer.calls + 1];
        let not_back = give_back(&plan, &mut computer, &mut quiet());
        assert_eq!(not_back.first().map(|one| &one.why), Some(&WhyNotBack::NotStopped(NotDone::TookTooLong)));
        computer.fails.clear();
        assert!(give_back(&plan, &mut computer, &mut quiet()).is_empty());
        assert_eq!(computer.log, ["session db", "stop db", "stop db"]);
    }

    /// The database does not come up in the session: what was started is stopped, everything runs again, and
    /// the message names the database.
    #[test]
    fn a_service_that_does_not_start_sends_all_of_them_back() {
        let plan = plan_of(&stack(), &["db"]);
        let mut computer = MadeUp::new(stack(), vec![6]);
        let failed = taken_in(&plan, &mut computer).expect_err("the third start fails");
        assert_eq!((failed.name.as_str(), failed.step, failed.not_back.len()), ("server", Step::StartInSession, 0));
        assert_eq!(computer.running(), [true; 4], "the cache too, because Windows starts it for the server");
        assert_eq!(computer.on_clock, [false; 4]);
    }

    /// The tester changes their mind on the way, at any step. The services come back as they were, and the
    /// step that was called off was not taken.
    #[test]
    fn calling_it_off_at_any_step_brings_the_services_back() {
        let plan = plan_of(&stack(), &["db"]);
        for last in 0..7 {
            let mut computer = MadeUp::new(stack(), vec![]);
            let mut asked = 0;
            let mut ask = |_, _: &Member| {
                asked += 1;
                if asked > last { Err(NotDone::CalledOff) } else { Ok(()) }
            };
            let failed = take_in(&plan, &mut computer, &mut MadeUp::start_on_clock, &mut ask).expect_err("called off");
            assert_eq!((&failed.why, failed.not_back.len()), (&NotDone::CalledOff, 0), "after {last} steps");
            assert_eq!(computer.on_clock, [false; 4], "after {last} steps");
            // The cache was stopped, and runs from the first time Windows would have started it.
            let ran = computer.running();
            assert!(ran[1..].iter().all(|runs| *runs), "after {last} steps: {ran:?}");
        }
    }

    /// The database does not come back after the session. What needs it is not tried, and each is named.
    #[test]
    fn a_service_that_does_not_come_back_is_named_with_those_that_need_it() {
        let plan = plan_of(&stack(), &["db"]);
        let mut computer = MadeUp::new(stack(), vec![]);
        taken_in(&plan, &mut computer).expect("taken in");
        computer.fails = vec![computer.calls + 5];
        let not_back = give_back(&plan, &mut computer, &mut quiet());
        let said: Vec<(&str, &WhyNotBack)> = not_back.iter().map(|one| (one.name.as_str(), &one.why)).collect();
        let (needs_db, needs_server) = (WhyNotBack::Needs("db".into()), WhyNotBack::Needs("server".into()));
        assert_eq!(said, [("db", &WhyNotBack::NotStarted(NotDone::TookTooLong)), ("server", &needs_db), ("web", &needs_server)]);
    }

    /// The core is gone at any step of the way in or out. What puts the services back then does not take one
    /// the core had stopped for one that somebody wanted stopped.
    #[test]
    fn a_core_that_is_gone_on_the_way_leaves_nothing_stopped() {
        let plan = plan_of(&stack(), &["db"]);
        for last in 0..14 {
            let mut computer = MadeUp::new(stack(), vec![]);
            let mut steps = 0;
            let mut gone_after = |_, _: &Member| {
                steps += 1;
                assert!(steps <= last, "the core is gone");
            };
            let way = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut ask = |step, member: &Member| {
                    gone_after(step, member);
                    Ok(())
                };
                take_in(&plan, &mut computer, &mut MadeUp::start_on_clock, &mut ask).expect("taken in");
                give_back(&plan, &mut computer, &mut gone_after);
            }));
            assert!(way.is_err(), "{last} steps is less than the whole way");
            assert!(put_back(&plan, &mut computer, &mut quiet()).is_empty(), "after {last} steps");
            assert_eq!((computer.running(), &computer.on_clock[..]), (vec![true; 4], &[false; 4][..]), "after {last} steps");
        }
    }

    /// Somebody stopped the site during the session, so it stays stopped. The server crashed, which nobody
    /// asked for, so it is started again.
    #[test]
    fn a_service_somebody_stopped_stays_stopped_and_a_crashed_one_does_not() {
        let plan = plan_of(&stack(), &["db"]);
        let mut computer = MadeUp::new(stack(), vec![]);
        taken_in(&plan, &mut computer).expect("taken in");
        for (name, code) in [("web", 0), ("server", 1067)] {
            let at = computer.at(name);
            computer.services[at].state = State::Stopped;
            computer.codes[at] = code;
        }
        let not_back = give_back(&plan, &mut computer, &mut quiet());
        assert_eq!(not_back.iter().map(|one| (one.name.as_str(), &one.why)).collect::<Vec<_>>(), [("web", &WhyNotBack::StoppedMeanwhile)]);
        assert_eq!(computer.running(), [true, true, true, false]);
    }

    const MANY: usize = 7;

    /// Services where each needs only ones before it, as any that can start at all are.
    fn any_stack() -> impl Strategy<Value = Vec<Service>> {
        prop::collection::vec((prop::collection::vec(any::<prop::sample::Index>(), 0..3), any::<bool>()), 1..MANY).prop_map(|all| {
            let mut services: Vec<Service> = Vec::new();
            for (at, (needs, runs)) in all.into_iter().enumerate() {
                let needs: Vec<String> = if at == 0 { Vec::new() } else { needs.iter().map(|need| format!("s{}", need.index(at))).collect() };
                let needs: Vec<&str> = needs.iter().map(String::as_str).collect();
                services.push(service(&format!("s{at}"), &needs, if runs { State::Running } else { State::Stopped }));
            }
            services
        })
    }

    proptest! {
        /// Whatever fails and wherever, no service ends up otherwise than it was without being named, none is
        /// left on the session's clock unless it would not stop, and Windows never has to start one unseen
        /// (`MadeUp` stops the test when it would).
        #[test]
        fn whatever_fails_the_services_are_as_they_were_or_named(
            services in any_stack(), chosen in prop::collection::vec(any::<prop::sample::Index>(), 1..3),
            fails in prop::collection::vec(1usize..30, 0..3),
        ) {
            let chosen: Vec<String> = chosen.iter().map(|at| format!("s{}", at.index(services.len()))).collect();
            let plan = Plan::for_services(&Installed::new(services.iter().cloned()), &chosen, None).expect("a plan");
            let mut computer = MadeUp::new(services, fails);
            let before = computer.running();
            let not_back = match taken_in(&plan, &mut computer) {
                Ok(taken) => {
                    prop_assert_eq!(taken.len(), plan.starting().count());
                    prop_assert!(taken.iter().all(|(member, ())| computer.on_clock[computer.at(&member.name)]));
                    give_back(&plan, &mut computer, &mut quiet())
                }
                Err(failed) => failed.not_back,
            };
            for (at, was) in before.iter().enumerate() {
                let name = &computer.services[at].name;
                let runs_after = plan.starting().find(|member| member.name == *name).map_or(*was, |member| member.runs_after);
                let as_it_should = computer.runs(at) == runs_after && !computer.on_clock[at];
                prop_assert!(as_it_should || not_back.iter().any(|one| one.name == *name), "{} is not as it was", name);
            }
        }
    }
}
