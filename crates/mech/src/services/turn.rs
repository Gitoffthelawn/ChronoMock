//! Taking the services of a plan into a session, and giving them back (ADR-40).
//!
//! Whatever goes wrong on the way, the services end up doing what they did before: the ones that ran run
//! again on the real clock, in the order they start in, and the ones that were stopped are stopped. That goes
//! for one that stopped by itself during the session or was stopped by somebody too: Windows says of both that
//! they ended with no error, so there is no telling them apart. One that cannot be brought back is named with
//! the reason, and nothing that needs it is tried in vain.
//!
//! A service that did not stop in the time it was given may still do so a moment later. So before one is
//! started again it is waited for until it is not on its way anywhere, and only then is it clear whether it
//! runs.
//!
//! The steps are written against [`Computer`], so that their order and the way back are tested on one that is
//! made up, with a failure at any point.

use std::collections::BTreeMap;

use super::plan::{Member, Plan, State};
use super::scm::NotDone;
use crate::case::fold_case;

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
    /// What the service is doing at the moment.
    fn stands(&mut self, name: &str) -> Result<State, NotDone>;
    /// Wait until it is not on its way anywhere, and say what it is doing then.
    fn settled(&mut self, name: &str) -> Result<State, NotDone>;
    /// Stop it and wait until it has stopped. One that is stopped already is left so.
    fn stop(&mut self, name: &str) -> Result<(), NotDone>;
    /// Start it as it was before the session, and wait until it reports that it runs. One that somebody has
    /// started meanwhile is waited for the same way.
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
}

/// Stop the services of the plan that run, and start them all on the session's clock with `start`, which
/// comes back once the service reports that it runs.
///
/// `called_off` is asked before each step whether the session is still wanted. `tell` hears each one that is
/// taken before it is, because one can take minutes. The way back is told and not asked about: the services
/// have to be as they were whatever the answer.
pub(super) fn take_in<C: Computer, OnClock>(
    plan: &Plan,
    computer: &mut C,
    start: &mut dyn FnMut(&mut C, &Member) -> Result<OnClock, NotDone>,
    called_off: &mut dyn FnMut() -> bool,
    tell: &mut dyn FnMut(Step, &Member),
) -> Result<Vec<(Member, OnClock)>, NotTaken> {
    let failed = |member: &Member, step, why, not_back| NotTaken {
        name: member.name.clone(),
        title: member.title.clone(),
        step,
        why,
        not_back,
    };
    let mut go_on = |step, member: &Member, tell: &mut dyn FnMut(Step, &Member)| {
        if called_off() {
            return Err(NotDone::CalledOff);
        }
        tell(step, member);
        Ok(())
    };
    for member in plan.stopping().filter(|member| member.was_running) {
        if let Err(why) = go_on(Step::Stop, member, tell).and_then(|()| computer.stop(&member.name)) {
            return Err(failed(member, Step::Stop, why, start_again(plan, computer, BTreeMap::new(), tell)));
        }
    }
    let mut on_clock = Vec::new();
    for member in plan.starting() {
        match go_on(Step::StartInSession, member, tell).and_then(|()| start(computer, member)) {
            Ok(known) => on_clock.push((member.clone(), known)),
            Err(why) => {
                let left = stop_all(plan, computer, tell);
                return Err(failed(member, Step::StartInSession, why, start_again(plan, computer, left, tell)));
            }
        }
    }
    Ok(on_clock)
}

/// Stop the services of the plan and start the ones that ran before the session again, on the real clock.
/// What comes back is what is not as it was. It goes from wherever they are, so it is also the way back from a
/// core that was gone at any point of its own.
pub(super) fn give_back<C: Computer>(plan: &Plan, computer: &mut C, tell: &mut dyn FnMut(Step, &Member)) -> Vec<NotBack> {
    let not_stopped = stop_all(plan, computer, tell);
    start_again(plan, computer, not_stopped, tell)
}

/// Stop every service of the plan, and say which did not and why.
///
/// One that takes too long keeps everything it needs from stopping, so all of them get a second turn then: by
/// that time it may have come to its end.
fn stop_all<C: Computer>(plan: &Plan, computer: &mut C, tell: &mut dyn FnMut(Step, &Member)) -> BTreeMap<String, NotDone> {
    let not_stopped = stop_each(plan, computer, tell);
    if not_stopped.values().any(|why| *why == NotDone::TookTooLong) { stop_each(plan, computer, tell) } else { not_stopped }
}

fn stop_each<C: Computer>(plan: &Plan, computer: &mut C, tell: &mut dyn FnMut(Step, &Member)) -> BTreeMap<String, NotDone> {
    let mut not_stopped = BTreeMap::new();
    for member in plan.stopping() {
        if computer.stands(&member.name) == Ok(State::Stopped) {
            continue;
        }
        tell(Step::Stop, member);
        if let Err(why) = computer.stop(&member.name) {
            not_stopped.insert(fold_case(&member.name), why);
        }
    }
    not_stopped
}

/// Start the services that run after the session, each once what it needs is back, and say which of the plan
/// are not as they were. `not_stopped` are the ones that did not stop when they were asked to.
fn start_again<C: Computer>(
    plan: &Plan,
    computer: &mut C,
    mut not_stopped: BTreeMap<String, NotDone>,
    tell: &mut dyn FnMut(Step, &Member),
) -> Vec<NotBack> {
    let mut not_back: Vec<NotBack> = Vec::new();
    for member in plan.starting() {
        let refused = not_stopped.remove(&fold_case(&member.name));
        if !member.runs_after && refused.is_none() {
            continue;
        }
        let why = match (computer.settled(&member.name), refused) {
            // Also one that stopped after all, later than it was given time for.
            (Ok(State::Stopped), _) if !member.runs_after => None,
            (Ok(State::Stopped), _) => match missing(member, &not_back) {
                Some(missing) => Some(WhyNotBack::Needs(missing)),
                None => {
                    tell(Step::StartAgain, member);
                    computer.start_again(&member.name).err().map(WhyNotBack::NotStarted)
                }
            },
            // It is still on its way down, and nobody can start it, nor anything that needs it.
            (Err(NotDone::TookTooLong), _) if member.runs_after => Some(WhyNotBack::NotStarted(NotDone::TookTooLong)),
            (_, Some(why)) => Some(WhyNotBack::NotStopped(why)),
            (Ok(_), None) => None,
            (Err(why), None) => Some(WhyNotBack::NotStarted(why)),
        };
        if let Some(why) = why {
            not_back.push(NotBack { name: member.name.clone(), title: member.title.clone(), why });
        }
    }
    not_back
}

/// The first service `member` needs that does not run. One that would not stop does, so what needs it can
/// start.
fn missing(member: &Member, not_back: &[NotBack]) -> Option<String> {
    let is_down = |need: &str| {
        let down = not_back.iter().filter(|one| !matches!(one.why, WhyNotBack::NotStopped(_)));
        down.map(|one| fold_case(&one.name)).any(|name| name == fold_case(need))
    };
    member.needs.iter().find(|need| is_down(need)).cloned()
}

#[cfg(test)]
mod tests {
    use super::super::plan::{Installed, Service, State};
    use super::*;
    use proptest::prelude::*;

    /// How a call fails.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum How {
        /// Nothing comes of it.
        Refused,
        /// The service does what it was asked to, after nobody waited for it any more.
        Late,
        /// The service begins to, and never comes to an end.
        Never,
    }

    /// A made-up computer that keeps the two rules of Windows: a service that a running one needs does not
    /// stop, and one starts only after everything it needs. `fails` are the calls that fail, by their number.
    struct MadeUp {
        services: Vec<Service>,
        /// Which run on the session's clock.
        on_clock: Vec<bool>,
        /// Where a service that is on its way gets, once it is waited for. `None` for one that never does.
        gets_to: Vec<Option<State>>,
        /// The ones nobody may ask or tell anything.
        shut: Vec<String>,
        fails: Vec<(usize, How)>,
        calls: usize,
        log: Vec<String>,
    }

    impl MadeUp {
        fn new(services: Vec<Service>, fails: Vec<(usize, How)>) -> MadeUp {
            let count = services.len();
            let (on_clock, gets_to) = (vec![false; count], vec![None; count]);
            MadeUp { services, on_clock, gets_to, shut: Vec::new(), fails, calls: 0, log: Vec::new() }
        }

        fn at(&self, name: &str) -> usize {
            self.services.iter().position(|service| service.name.eq_ignore_ascii_case(name)).expect("a service of the plan")
        }

        fn runs(&self, at: usize) -> bool {
            self.services[at].state == State::Running
        }

        /// The service a call is about, and how the call fails when it is one of those.
        fn call(&mut self, what: &str, name: &str) -> Result<(usize, Option<How>), NotDone> {
            self.open(name)?;
            self.calls += 1;
            self.log.push(format!("{what} {name}"));
            let how = self.fails.iter().find(|(call, _)| *call == self.calls).map(|(_, how)| *how);
            if how == Some(How::Refused) { Err(NotDone::Failed("refused".into())) } else { Ok((self.at(name), how)) }
        }

        fn open(&self, name: &str) -> Result<(), NotDone> {
            if self.shut.iter().any(|shut| shut == name) { Err(NotDone::NotAllowed) } else { Ok(()) }
        }

        /// Bring a service to where it was asked to go, or on the way there.
        fn go(&mut self, at: usize, to: State, how: Option<How>) -> Result<(), NotDone> {
            let Some(how) = how else {
                self.services[at].state = to;
                return Ok(());
            };
            self.services[at].state = State::Changing;
            self.gets_to[at] = (how == How::Late).then_some(to);
            Err(NotDone::TookTooLong)
        }

        fn begin(&mut self, at: usize, how: Option<How>) -> Result<(), NotDone> {
            for need in self.services[at].needs.clone() {
                let need_at = self.at(&need);
                if self.open(&need).is_err() {
                    self.services[need_at].state = State::Running;
                }
                assert!(self.runs(need_at), "Windows would start {need} by itself, unseen");
            }
            assert_eq!(self.services[at].state, State::Stopped, "only a stopped service starts");
            self.go(at, State::Running, how)
        }

        fn running(&self) -> Vec<bool> {
            (0..self.services.len()).map(|at| self.runs(at)).collect()
        }

        fn start_on_clock(&mut self, member: &Member) -> Result<(), NotDone> {
            let (at, how) = self.call("session", &member.name)?;
            self.on_clock[at] = true;
            self.begin(at, how)
        }
    }

    impl Computer for MadeUp {
        fn stands(&mut self, name: &str) -> Result<State, NotDone> {
            self.open(name)?;
            let at = self.at(name);
            Ok(self.services[at].state)
        }

        fn settled(&mut self, name: &str) -> Result<State, NotDone> {
            let at = self.at(name);
            if self.stands(name)? == State::Changing {
                self.services[at].state = self.gets_to[at].ok_or(NotDone::TookTooLong)?;
                self.on_clock[at] &= self.runs(at);
            }
            Ok(self.services[at].state)
        }

        fn stop(&mut self, name: &str) -> Result<(), NotDone> {
            let (at, how) = self.call("stop", name)?;
            if self.settled(name)? == State::Stopped {
                return Ok(());
            }
            let not_stopped = self.services.iter().filter(|service| service.state != State::Stopped);
            let need_it = not_stopped.filter(|service| service.needs.iter().any(|need| need.eq_ignore_ascii_case(name)));
            let need_it: Vec<String> = need_it.map(|service| service.name.clone()).collect();
            if !need_it.is_empty() {
                return Err(NotDone::StillNeeded(need_it));
            }
            self.go(at, State::Stopped, how)?;
            self.on_clock[at] = false;
            Ok(())
        }

        fn start_again(&mut self, name: &str) -> Result<(), NotDone> {
            let (at, how) = self.call("again", name)?;
            self.begin(at, how)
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
        take_in(plan, computer, &mut MadeUp::start_on_clock, &mut || false, &mut quiet())
    }

    /// The whole way there and back: the dependent ones stop first, everything starts from the database up,
    /// and the one that was stopped before the session is stopped after it.
    #[test]
    fn the_services_go_in_and_come_back() {
        let plan = plan_of(&stack(), &["db"]);
        let mut computer = MadeUp::new(stack(), vec![]);
        let mut told = Vec::new();
        let mut tell = |step, member: &Member| told.push((step, member.name.clone()));
        let taken = take_in(&plan, &mut computer, &mut MadeUp::start_on_clock, &mut || false, &mut tell).expect("taken in");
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
        computer.fails = vec![(computer.calls + 1, How::Refused)];
        let not_back = give_back(&plan, &mut computer, &mut quiet());
        assert!(matches!(not_back.first(), Some(NotBack { why: WhyNotBack::NotStopped(_), .. })), "{not_back:?}");
        computer.fails.clear();
        assert!(give_back(&plan, &mut computer, &mut quiet()).is_empty());
        assert_eq!(computer.log, ["session db", "stop db", "stop db"]);
    }

    /// The database does not come up in the session: what was started is stopped, everything runs again, and
    /// the message names the database.
    #[test]
    fn a_service_that_does_not_start_sends_all_of_them_back() {
        let plan = plan_of(&stack(), &["db"]);
        let mut computer = MadeUp::new(stack(), vec![(6, How::Refused)]);
        let failed = taken_in(&plan, &mut computer).expect_err("the third start fails");
        assert_eq!((failed.name.as_str(), failed.step, failed.not_back.len()), ("server", Step::StartInSession, 0));
        assert_eq!(computer.running(), [true; 4], "the cache too, because Windows starts it for the server");
        assert_eq!(computer.on_clock, [false; 4]);
    }

    /// The tester changes their mind on the way, at any step. The services come back as they were, the step
    /// that was called off was not taken, and every step of the way back is told like those before it.
    #[test]
    fn calling_it_off_at_any_step_brings_the_services_back() {
        let plan = plan_of(&stack(), &["db"]);
        for last in 0..7 {
            let mut computer = MadeUp::new(stack(), vec![]);
            let (mut asked, mut told) = (0, Vec::new());
            let mut called_off = || {
                asked += 1;
                asked > last
            };
            let mut tell = |step, member: &Member| {
                let word = match step {
                    Step::Stop => "stop",
                    Step::StartInSession => "session",
                    Step::StartAgain => "again",
                };
                told.push(format!("{word} {}", member.name));
            };
            let failed = take_in(&plan, &mut computer, &mut MadeUp::start_on_clock, &mut called_off, &mut tell).expect_err("called off");
            assert_eq!(told, computer.log, "after {last} steps");
            assert!(last == 0 || told.len() > last, "nothing of the way back was told after {last} steps: {told:?}");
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
        computer.fails = vec![(computer.calls + 5, How::Never)];
        assert_eq!(said(&give_back(&plan, &mut computer, &mut quiet())), [("db", not_started()), ("server", needs("db")), ("web", needs("server"))]);
    }

    /// The names and the reasons.
    fn said(not_back: &[NotBack]) -> Vec<(&str, WhyNotBack)> {
        not_back.iter().map(|one| (one.name.as_str(), one.why.clone())).collect()
    }

    fn not_started() -> WhyNotBack {
        WhyNotBack::NotStarted(NotDone::TookTooLong)
    }

    fn needs(name: &str) -> WhyNotBack {
        WhyNotBack::Needs(name.into())
    }

    /// The server takes longer to stop than it is given, so there is no session. It stops a moment later all
    /// the same, and must not stay so: it ran before.
    #[test]
    fn a_service_that_stops_after_its_time_is_started_again() {
        let plan = plan_of(&stack(), &["db"]);
        let mut computer = MadeUp::new(stack(), vec![(2, How::Late)]);
        let failed = taken_in(&plan, &mut computer).expect_err("the second stop takes too long");
        assert_eq!((failed.name.as_str(), &failed.why, failed.not_back.len()), ("server", &NotDone::TookTooLong, 0));
        assert_eq!(computer.running()[1..], [true; 3]);
        // And the same at the end of a session that went well.
        let mut computer = MadeUp::new(stack(), vec![]);
        taken_in(&plan, &mut computer).expect("taken in");
        computer.fails = vec![(computer.calls + 2, How::Late)];
        assert_eq!(said(&give_back(&plan, &mut computer, &mut quiet())), []);
        assert_eq!((computer.running(), &computer.on_clock[..]), (vec![true; 4], &[false; 4][..]));
    }

    /// The server never comes to the end of its stop. Nothing can start it then, nor what needs it, and both
    /// are named.
    #[test]
    fn a_service_that_hangs_while_it_stops_is_named_with_those_that_need_it() {
        let plan = plan_of(&stack(), &["db"]);
        let mut computer = MadeUp::new(stack(), vec![(2, How::Never)]);
        let failed = taken_in(&plan, &mut computer).expect_err("the second stop never ends");
        assert_eq!(said(&failed.not_back), [("server", not_started()), ("web", needs("server"))]);
    }

    /// The process that puts the services back may not touch one of them. The others are put back, and with
    /// them that one: Windows starts what a service needs by itself.
    #[test]
    fn a_service_nobody_may_touch_keeps_no_other_from_coming_back() {
        let plan = plan_of(&stack(), &["db"]);
        let mut computer = MadeUp::new(stack(), vec![]);
        for service in &mut computer.services {
            service.state = State::Stopped;
        }
        computer.shut = vec!["db".into()];
        assert_eq!(said(&give_back(&plan, &mut computer, &mut quiet())), [("db", WhyNotBack::NotStopped(NotDone::NotAllowed))]);
        assert_eq!(computer.running(), [true; 4]);
    }

    /// The core is gone at any step of the way in or out, and what puts the services back goes on from there.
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
                take_in(&plan, &mut computer, &mut MadeUp::start_on_clock, &mut || false, &mut gone_after).expect("taken in");
                give_back(&plan, &mut computer, &mut gone_after);
            }));
            assert!(way.is_err(), "{last} steps is less than the whole way");
            assert!(give_back(&plan, &mut computer, &mut quiet()).is_empty(), "after {last} steps");
            assert_eq!((computer.running(), &computer.on_clock[..]), (vec![true; 4], &[false; 4][..]), "after {last} steps");
        }
    }

    /// A server that ends itself because of the date of the session ran before it, so it runs after it.
    #[test]
    fn a_service_that_stopped_during_the_session_runs_again_after_it() {
        let plan = plan_of(&stack(), &["db"]);
        let mut computer = MadeUp::new(stack(), vec![]);
        taken_in(&plan, &mut computer).expect("taken in");
        for name in ["web", "server"] {
            let at = computer.at(name);
            computer.services[at].state = State::Stopped;
            computer.on_clock[at] = false;
        }
        assert_eq!(said(&give_back(&plan, &mut computer, &mut quiet())), []);
        assert_eq!(computer.running(), [true; 4]);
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

    fn any_failure() -> impl Strategy<Value = How> {
        prop_oneof![Just(How::Refused), Just(How::Late), Just(How::Never)]
    }

    proptest! {
        /// Whatever fails and wherever, no service ends up otherwise than it was without being named, none is
        /// left on the session's clock unless it would not stop, and Windows never has to start one unseen
        /// (`MadeUp` stops the test when it would).
        #[test]
        fn whatever_fails_the_services_are_as_they_were_or_named(
            services in any_stack(), chosen in prop::collection::vec(any::<prop::sample::Index>(), 1..3),
            fails in prop::collection::vec((1usize..30, any_failure()), 0..3),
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
                let state = if runs_after { State::Running } else { State::Stopped };
                let as_it_should = computer.services[at].state == state && !computer.on_clock[at];
                prop_assert!(as_it_should || not_back.iter().any(|one| one.name == *name), "{} is not as it was", name);
            }
        }
    }
}
