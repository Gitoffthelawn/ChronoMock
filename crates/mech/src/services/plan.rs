//! Which Windows services go into a session together, and in what order (ADR-40).
//!
//! Services lean on each other. Windows does not stop one while another that declares it needs it is running,
//! and starts whatever a service needs before the service itself. A session that took only the service the
//! tester named would be stopped by the first rule and surprised by the second, with half of a system on one
//! clock and half on the other. So before anything is stopped the whole set is worked out here: who goes in
//! and why, the order they start in, and which of them were running.
//!
//! Everything about it is read from this one plan - what the tester is asked to agree to, the start, the end,
//! the way back after a failure, and the guard that puts the services back when the core is gone.
//!
//! No system call is made here. The services come in as they were read ([`Service`]).

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use crate::case::fold_case;

/// One installed service, as the service manager and its process describe it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Service {
    /// The name the system knows it by, the way it was registered.
    pub name: String,
    /// The name people see in the list of services.
    pub title: String,
    /// The services it declares that it needs, by name.
    pub needs: Vec<String>,
    /// The services of the groups it declares that it needs. Such a need means that one of them runs after
    /// Windows has tried to start them all (MS Learn, `CreateServiceW`), so none is brought in for it: one
    /// that cannot be in a session, or does not start, would keep out a service that does without it.
    pub any_of: Vec<String>,
    pub state: State,
    /// The processor its program runs as, `None` when that is not known.
    pub machine: Option<u16>,
    /// The file of its program, `None` when that is not known.
    pub program: Option<PathBuf>,
    /// What keeps it out of a session whatever its state, or `None`.
    pub barred: Option<Barred>,
}

/// What a service is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum State {
    #[default]
    Stopped,
    Running,
    Paused,
    /// It is on its way to one of the others.
    Changing,
}

/// What keeps a service out of a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Barred {
    /// It is a part of Windows.
    PartOfWindows,
    /// Its process runs other services too, and all of them would change their clock.
    SharesItsProcess,
    /// Windows protects it from every other program.
    Protected,
    /// It is switched off, so Windows would not start it again.
    Disabled,
    /// It is a driver, which runs in no process.
    Driver,
    /// It runs and says that it cannot be stopped.
    CannotStop,
    /// Windows lets it write only where it is named itself, so it could not use the session's clock.
    Restricted,
    /// Windows does not say what its settings are.
    Unreadable,
    /// Its process is of the other bitness than the core.
    OtherBitness,
    /// It is paused, and starting it again would not bring it back the way it was.
    Paused,
    /// It is starting or stopping at this moment.
    Changing,
}

/// Why a service is in the plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Why {
    /// The tester named it.
    Chosen,
    /// It is running and needs this one of the plan, so it cannot keep running while that is stopped.
    Needs(String),
    /// It is stopped, and Windows would start it for this one of the plan - on the real clock, unseen.
    NeededBy(String),
}

/// One service of the plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    pub name: String,
    pub title: String,
    pub why: Why,
    /// The other members it needs, which have to run before it.
    pub needs: Vec<String>,
    /// Whether it was running before the session.
    pub was_running: bool,
    /// Whether it runs after the session: it did before, or Windows starts it for one that did.
    pub runs_after: bool,
}

/// The services a session takes, in the order they start in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    members: Vec<Member>,
    left_out: Vec<LeftOut>,
}

/// A service that one of the plan needs and that stays on the real clock, because the tester did not name it.
/// It runs already, or Windows starts it with the others of its group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftOut {
    pub name: String,
    pub title: String,
    pub needed_by: String,
}

/// Why there is no plan. Nothing was stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoPlan {
    /// No service has this name, and these are close to it.
    NotFound { said: String, close: Vec<String> },
    /// This service cannot go into a session. `why` it was to go says whether the tester named it.
    Barred { name: String, title: String, barred: Barred, why: Why },
    /// A service of the plan needs one that is not installed, so Windows would refuse to start it.
    NeedIsMissing { name: String, missing: String },
    /// These need each other in a circle. Windows does not let one be made, but the registry can hold one.
    Circle(Vec<String>),
}

/// Every installed service, by its name the way Windows compares names.
#[derive(Debug, Default)]
pub struct Installed(BTreeMap<String, Service>);

impl Installed {
    pub fn new(services: impl IntoIterator<Item = Service>) -> Installed {
        Installed(services.into_iter().map(|service| (fold_case(&service.name), service)).collect())
    }

    pub fn iter(&self) -> impl Iterator<Item = &Service> {
        self.0.values()
    }

    fn get(&self, name: &str) -> Option<&Service> {
        self.0.get(&fold_case(name))
    }

    /// The service `said` means: its name, or the name people see when only one service has it.
    pub fn find(&self, said: &str) -> Option<&Service> {
        let said = said.trim();
        self.get(said).or_else(|| {
            let wanted = fold_case(said);
            let mut titled = self.iter().filter(|service| fold_case(&service.title) == wanted);
            titled.next().filter(|_| titled.next().is_none())
        })
    }

    /// Up to five names that hold what was said, for the answer to a name nothing has.
    fn close_to(&self, said: &str) -> Vec<String> {
        let said = fold_case(said.trim());
        if said.is_empty() {
            return Vec::new();
        }
        let holds = |text: &str| {
            let text = fold_case(text);
            text.contains(&said) || (text.chars().count() > 2 && said.contains(&text))
        };
        self.iter().filter(|service| holds(&service.name) || holds(&service.title)).take(5).map(|service| service.name.clone()).collect()
    }
}

impl Plan {
    /// Work out the plan for the services the tester named, in the order they were named. The order matters
    /// where the services declare nothing: it is the one they start in. `core` is the processor the core that
    /// is to lead the session runs as.
    pub fn for_services(installed: &Installed, chosen: &[String], core: Option<u16>) -> Result<Plan, NoPlan> {
        let mut why: BTreeMap<String, Why> = BTreeMap::new();
        // The members in the order they were taken in, which is the one they are placed in below.
        let mut taken: Vec<&Service> = Vec::new();
        for said in chosen {
            let service = installed
                .find(said)
                .ok_or_else(|| NoPlan::NotFound { said: said.trim().to_string(), close: installed.close_to(said) })?;
            if why.insert(fold_case(&service.name), Why::Chosen).is_none() {
                taken.push(service);
            }
        }
        let mut next = 0;
        while let Some(&member) = taken.get(next) {
            next += 1;
            for (service, reason) in drawn_in(installed, member)? {
                if let std::collections::btree_map::Entry::Vacant(place) = why.entry(fold_case(&service.name)) {
                    place.insert(reason);
                    taken.push(service);
                }
            }
        }
        for service in &taken {
            if let Some(barred) = what_bars(service, core) {
                let why = why[&fold_case(&service.name)].clone();
                return Err(NoPlan::Barred { name: service.name.clone(), title: service.title.clone(), barred, why });
            }
        }
        let mut members: Vec<Member> = in_starting_order(installed, &taken)?
            .into_iter()
            .map(|service| Member {
                name: service.name.clone(),
                title: service.title.clone(),
                why: why[&fold_case(&service.name)].clone(),
                needs: service.needs.iter().filter(|need| why.contains_key(&fold_case(need))).cloned().collect(),
                was_running: service.state == State::Running,
                runs_after: service.state == State::Running,
            })
            .collect();
        // From the last one down, so that what a service needs is seen after the service.
        let mut needed: BTreeSet<String> = BTreeSet::new();
        for member in members.iter_mut().rev() {
            member.runs_after |= needed.contains(&fold_case(&member.name));
            if let Some(service) = installed.get(&member.name).filter(|_| member.runs_after) {
                needed.extend(before(installed, service).iter().map(|need| fold_case(need)));
            }
        }
        Ok(Plan { members, left_out: left_out(installed, &taken) })
    }

    /// The services in the order they start in: each after everything it needs.
    pub fn starting(&self) -> impl DoubleEndedIterator<Item = &Member> {
        self.members.iter()
    }

    /// The services in the order they stop in: each before everything it needs.
    pub fn stopping(&self) -> impl Iterator<Item = &Member> {
        self.members.iter().rev()
    }

    /// The plan these members were, in the order they start in: one that was worked out and agreed to before,
    /// handed to the process that puts the services back when the core is gone.
    pub fn of_members(members: impl IntoIterator<Item = Member>) -> Plan {
        Plan { members: members.into_iter().collect(), left_out: Vec::new() }
    }

    /// What services of the plan use that stays on the real clock.
    pub fn left_out(&self) -> &[LeftOut] {
        &self.left_out
    }

    /// Whether the plan takes the services named here and no other, whatever their order: the ones the tester
    /// agreed to have restarted. A service installed or started since would be another one.
    pub fn takes(&self, agreed: &[String]) -> bool {
        let taken: BTreeSet<String> = self.members.iter().map(|member| fold_case(&member.name)).collect();
        taken == agreed.iter().map(|name| fold_case(name.trim())).collect()
    }
}

impl Service {
    /// What keeps it out of a session as it is now, whichever core leads that.
    pub fn cannot_go_in(&self) -> Option<Barred> {
        what_bars(self, None)
    }
}

/// What keeps a service out of a session led by a core of the processor `core`, as it is now.
fn what_bars(service: &Service, core: Option<u16>) -> Option<Barred> {
    let of_the_other = service.machine.zip(core).is_some_and(|(theirs, ours)| theirs != ours);
    service.barred.or(match service.state {
        State::Paused => Some(Barred::Paused),
        State::Changing => Some(Barred::Changing),
        State::Stopped | State::Running => of_the_other.then_some(Barred::OtherBitness),
    })
}

/// The services that go in because `member` does: the ones running that need it, through any number of others,
/// and the ones it needs that are stopped.
///
/// Those of Windows are left out of the second kind. Windows starts its own when they are needed, and they
/// have nothing to do with the clock of the application.
fn drawn_in<'a>(installed: &'a Installed, member: &Service) -> Result<Vec<(&'a Service, Why)>, NoPlan> {
    let mut drawn: Vec<(&Service, Why)> = needing(installed, member)
        .into_iter()
        .filter(|service| service.state != State::Stopped)
        .map(|service| (service, Why::Needs(member.name.clone())))
        .collect();
    for need in &member.needs {
        let service = installed
            .get(need)
            .ok_or_else(|| NoPlan::NeedIsMissing { name: member.name.clone(), missing: need.clone() })?;
        let of_windows = matches!(service.barred, Some(Barred::PartOfWindows | Barred::Driver));
        if service.state == State::Stopped && !of_windows {
            drawn.push((service, Why::NeededBy(member.name.clone())));
        }
    }
    Ok(drawn)
}

/// Every service that needs `member`, itself or through others, whatever state those are in: one that has
/// crashed does not stop the ones that need it.
fn needing<'a>(installed: &'a Installed, member: &Service) -> Vec<&'a Service> {
    leading_to(installed, member, &|service, name| service.needs.iter().any(|need| fold_case(need) == name))
}

/// What Windows starts before `service`, by name: all it needs, and the services of the groups it needs. One
/// of a group that leads back to `service` is not among them, because it starts after it.
fn before(installed: &Installed, service: &Service) -> Vec<String> {
    let mut names = service.needs.clone();
    if !service.any_of.is_empty() {
        let uses = |service: &Service, name: &str| service.needs.iter().chain(&service.any_of).any(|need| fold_case(need) == name);
        let mut after: BTreeSet<String> = BTreeSet::from([fold_case(&service.name)]);
        after.extend(leading_to(installed, service, &uses).iter().map(|service| fold_case(&service.name)));
        names.extend(service.any_of.iter().filter(|one| !after.contains(&fold_case(one))).cloned());
    }
    names
}

/// Every service that leads to `member`, itself or through others, where `uses` says whether one leads to a
/// name.
fn leading_to<'a>(installed: &'a Installed, member: &Service, uses: &dyn Fn(&Service, &str) -> bool) -> Vec<&'a Service> {
    let mut seen: BTreeSet<String> = BTreeSet::from([fold_case(&member.name)]);
    let mut found: Vec<&Service> = Vec::new();
    let mut todo = vec![fold_case(&member.name)];
    while let Some(needed) = todo.pop() {
        for service in installed.iter().filter(|service| uses(service, &needed)) {
            let name = fold_case(&service.name);
            if seen.insert(name.clone()) {
                found.push(service);
                todo.push(name);
            }
        }
    }
    found
}

/// The members with each after everything it needs, and otherwise in the order they were taken in. That is
/// what Windows does when it is asked to start them one by one.
fn in_starting_order<'a>(installed: &'a Installed, taken: &[&'a Service]) -> Result<Vec<&'a Service>, NoPlan> {
    let members: BTreeSet<String> = taken.iter().map(|service| fold_case(&service.name)).collect();
    let mut placed: BTreeSet<String> = BTreeSet::new();
    let mut order: Vec<&Service> = Vec::new();
    for &first in taken {
        // The way down from `first` to the service being placed, each with what is still to be placed before
        // it. A list and not a function that calls itself: its depth is the registry's to choose.
        let mut way: Vec<(&Service, std::vec::IntoIter<String>)> = vec![(first, before(installed, first).into_iter())];
        while let Some((service, needs)) = way.last_mut() {
            let name = fold_case(&service.name);
            match needs.next().map(|need| fold_case(&need)) {
                Some(need) if members.contains(&need) && !placed.contains(&need) => {
                    if let Some(from) = way.iter().position(|(on_the_way, _)| fold_case(&on_the_way.name) == need) {
                        return Err(NoPlan::Circle(way[from..].iter().map(|(service, _)| service.name.clone()).collect()));
                    }
                    if let Some(service) = installed.get(&need) {
                        way.push((service, before(installed, service).into_iter()));
                    }
                }
                Some(_) => {}
                None => {
                    if let Some((service, _)) = way.pop()
                        && placed.insert(name)
                    {
                        order.push(service);
                    }
                }
            }
        }
    }
    Ok(order)
}

/// What the members need that runs beside them, was not named, and is neither theirs nor a part of Windows.
fn left_out(installed: &Installed, taken: &[&Service]) -> Vec<LeftOut> {
    let members: BTreeSet<String> = taken.iter().map(|service| fold_case(&service.name)).collect();
    let mut said: BTreeSet<String> = BTreeSet::new();
    let mut out = Vec::new();
    for member in taken {
        let of_groups = member.any_of.iter().map(|one| (one, true));
        for (need, of_a_group) in member.needs.iter().map(|need| (need, false)).chain(of_groups) {
            let Some(service) = installed.get(need) else { continue };
            let name = fold_case(&service.name);
            let of_windows = matches!(service.barred, Some(Barred::PartOfWindows | Barred::Driver));
            let is_started = of_a_group && service.barred != Some(Barred::Disabled);
            let runs = service.state != State::Stopped || is_started;
            if runs && !of_windows && !members.contains(&name) && said.insert(name) {
                out.push(LeftOut {
                    name: service.name.clone(),
                    title: service.title.clone(),
                    needed_by: member.name.clone(),
                });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn service(name: &str, needs: &[&str], state: State) -> Service {
        Service {
            name: name.into(),
            title: format!("The {name} service"),
            needs: needs.iter().map(|need| need.to_string()).collect(),
            any_of: Vec::new(),
            state,
            machine: Some(CORE),
            program: None,
            barred: None,
        }
    }

    const CORE: u16 = 0x8664;
    const OTHER: u16 = 0x014C;

    fn barred(name: &str, state: State, barred: Barred) -> Service {
        Service { barred: Some(barred), ..service(name, &[], state) }
    }

    fn plan(services: &[Service], chosen: &[&str]) -> Result<Plan, NoPlan> {
        let chosen: Vec<String> = chosen.iter().map(|name| name.to_string()).collect();
        Plan::for_services(&Installed::new(services.iter().cloned()), &chosen, Some(CORE))
    }

    fn names<'a>(members: impl Iterator<Item = &'a Member>) -> Vec<&'a str> {
        members.map(|member| member.name.as_str()).collect()
    }

    use State::{Changing, Paused, Running, Stopped};

    /// A database, a server that needs it and a site that needs the server: naming the database takes all
    /// three, from the last to the first on the way down and the other way on the way up.
    #[test]
    fn what_needs_a_chosen_service_goes_in_with_it_however_far_away() {
        let all = [service("site", &["server"], Running), service("server", &["DB"], Running), service("db", &["RpcSs"], Running),
            barred("RpcSs", Running, Barred::PartOfWindows), service("other", &[], Running)];
        let taken = plan(&all, &["db"]).expect("a plan");
        assert_eq!(names(taken.starting()), ["db", "server", "site"]);
        assert_eq!(names(taken.stopping()), ["site", "server", "db"]);
        assert_eq!(names(running_after(&taken)), ["db", "server", "site"]);
        let why: Vec<&Why> = taken.starting().map(|member| &member.why).collect();
        assert_eq!(why, [&Why::Chosen, &Why::Needs("db".into()), &Why::Needs("db".into())]);
        assert!(taken.left_out().is_empty(), "a part of Windows is not worth a word");
    }

    /// The three of them with nothing declared, which is how it often is: they start in the order they were
    /// named. A need that is declared goes before that order, and a name said twice counts once.
    #[test]
    fn where_nothing_is_declared_the_order_is_the_testers() {
        let loose = [service("db", &[], Running), service("server", &[], Running), service("web", &[], Running)];
        assert_eq!(names(plan(&loose, &["web", "db", "server"]).expect("a plan").starting()), ["web", "db", "server"]);
        let tied = [service("db", &[], Running), service("server", &["db"], Running), service("web", &[], Running)];
        let taken = plan(&tied, &["web", "server", "DB", "The db service"]).expect("a plan");
        assert_eq!(names(taken.starting()), ["web", "db", "server"]);
        assert!(taken.starting().all(|member| member.why == Why::Chosen));
    }

    fn running_after(plan: &Plan) -> impl Iterator<Item = &Member> {
        plan.starting().filter(|member| member.runs_after)
    }

    /// A stopped service Windows would start by itself goes in. It runs after the session only when one that
    /// ran before needs it, because Windows starts it for that one then too. One that is stopped and only
    /// needs a chosen one stays as it is.
    #[test]
    fn a_service_goes_back_to_what_it_was_doing() {
        let with_server = |state| [service("cache", &[], Stopped), service("server", &["cache"], state), service("report", &["server"], Stopped)];
        let taken = plan(&with_server(Running), &["server"]).expect("a plan");
        assert_eq!(names(taken.starting()), ["cache", "server"]);
        assert_eq!(names(running_after(&taken)), ["cache", "server"]);
        assert_eq!(taken.starting().next().map(|member| member.why.clone()), Some(Why::NeededBy("server".into())));
        let taken = plan(&with_server(Stopped), &["server"]).expect("a plan");
        assert_eq!((names(taken.starting()), names(running_after(&taken))), (vec!["cache", "server"], vec![]));
    }

    /// A service a member uses and nobody named keeps the real clock, and that is said.
    #[test]
    fn a_running_service_the_tester_did_not_name_is_left_and_named() {
        let all = [service("db", &[], Running), service("server", &["db"], Running)];
        let taken = plan(&all, &["server"]).expect("a plan");
        assert_eq!(names(taken.starting()), ["server"]);
        let left: Vec<(&str, &str)> = taken.left_out().iter().map(|left| (left.name.as_str(), left.needed_by.as_str())).collect();
        assert_eq!(left, [("db", "server")]);
    }

    /// A need for a group brings nobody in. Those of the group that run beside the service are named, and with
    /// them one that is stopped, because Windows starts it. One that is switched off it does not. The tester
    /// can name any of them, and it then starts first and runs on after a session the service ran before.
    #[test]
    fn the_services_of_a_group_are_named_and_go_in_when_the_tester_says_so() {
        let of_the_group = ["db", "old", "off"].map(String::from).to_vec();
        let all = [
            service("db", &[], Running),
            service("old", &["server2"], Stopped),
            barred("off", Stopped, Barred::Disabled),
            Service { any_of: of_the_group.clone(), ..service("server", &[], Running) },
            Service { any_of: of_the_group, ..service("server2", &[], Stopped) },
        ];
        let taken = plan(&all, &["server"]).expect("a plan");
        let left: Vec<&str> = taken.left_out().iter().map(|left| left.name.as_str()).collect();
        assert_eq!((names(taken.starting()), left), (vec!["server"], vec!["db", "old"]));
        let taken = plan(&all, &["server", "db"]).expect("a plan");
        assert_eq!(names(taken.starting()), ["db", "server"]);
        // `old` needs `server2`, which needs any of the group `old` is in: that one starts without it.
        let taken = plan(&all, &["server", "old"]).expect("no circle");
        assert_eq!(names(taken.starting()), ["server2", "old", "server"]);
        assert_eq!(names(running_after(&taken)), ["server2", "old", "server"]);
    }

    /// One that cannot go in stops the whole plan and is named with the reason it was to go in, because half
    /// of a system on the session's clock is worse than none.
    #[test]
    fn a_service_that_cannot_go_in_stops_the_plan() {
        let shared = Service { needs: vec!["db".into()], ..barred("audit", Running, Barred::SharesItsProcess) };
        let refused = plan(&[service("db", &[], Running), shared.clone()], &["db"]);
        assert!(matches!(&refused, Err(NoPlan::Barred { name, barred: Barred::SharesItsProcess, why: Why::Needs(of), .. })
            if name == "audit" && of == "db"), "{refused:?}");
        let asleep = Service { state: Stopped, ..shared };
        assert!(plan(&[service("db", &[], Running), asleep], &["db"]).is_ok(), "a stopped one is not touched");
        let paused = plan(&[service("db", &[], Paused)], &["db"]);
        assert!(matches!(paused, Err(NoPlan::Barred { barred: Barred::Paused, why: Why::Chosen, .. })), "{paused:?}");
        let on_its_way = plan(&[service("db", &[], Changing)], &["db"]);
        assert!(matches!(on_its_way, Err(NoPlan::Barred { barred: Barred::Changing, .. })), "{on_its_way:?}");
        let other = Service { machine: Some(OTHER), ..service("server", &["db"], Running) };
        let mixed = plan(&[service("db", &[], Running), other], &["db"]);
        assert!(matches!(mixed, Err(NoPlan::Barred { barred: Barred::OtherBitness, .. })), "{mixed:?}");
        let unknown = Service { machine: None, ..service("db", &[], Stopped) };
        assert!(plan(&[unknown], &["db"]).is_ok(), "what is not known refuses nothing");
        let off = plan(&[barred("cache", Stopped, Barred::Disabled), service("db", &["cache"], Running)], &["db"]);
        assert!(matches!(off, Err(NoPlan::Barred { barred: Barred::Disabled, why: Why::NeededBy(_), .. })), "{off:?}");
        let gone = plan(&[service("db", &["cache"], Running)], &["db"]);
        assert_eq!(gone, Err(NoPlan::NeedIsMissing { name: "db".into(), missing: "cache".into() }));
    }

    #[test]
    fn a_circle_is_refused_with_the_services_in_it() {
        let all = [service("a", &["b"], Running), service("b", &["c"], Running), service("c", &["b"], Running)];
        assert_eq!(plan(&all, &["b"]), Err(NoPlan::Circle(vec!["b".into(), "c".into()])));
        // One that only uses them goes in alone, and nothing of the circle is started or stopped.
        assert_eq!(plan(&all, &["a"]).map(|taken| taken.starting().count()), Ok(1));
        let itself = [service("a", &["a"], Running)];
        assert_eq!(plan(&itself, &["a"]), Err(NoPlan::Circle(vec!["a".into()])));
    }

    #[test]
    fn a_name_nothing_has_is_answered_with_the_ones_close_to_it() {
        let all = [service("database-x64-17", &[], Running), service("server", &[], Running)];
        let missed = plan(&all, &[" database "]);
        assert_eq!(missed, Err(NoPlan::NotFound { said: "database".into(), close: vec!["database-x64-17".into()] }));
        assert_eq!(plan(&all, &[""]), Err(NoPlan::NotFound { said: String::new(), close: vec![] }));
        let twins = [Service { title: "Twin".into(), ..service("a", &[], Running) }, Service { title: "twin".into(), ..service("b", &[], Running) }];
        assert!(matches!(plan(&twins, &["Twin"]), Err(NoPlan::NotFound { .. })), "two services of one title are not told apart");
    }

    /// The tester agrees to a list of services. One that started meanwhile and needs one of them makes it
    /// another list, and so does one that is not in it any more.
    #[test]
    fn a_plan_that_grew_is_not_the_one_agreed_to() {
        let before = [service("db", &[], Running), service("server", &["db"], Stopped)];
        let after = [service("db", &[], Running), service("server", &["db"], Running)];
        let (small, grown) = (plan(&before, &["db"]).expect("a plan"), plan(&after, &["db"]).expect("a plan"));
        let agreed = |names: &[&str]| names.iter().map(|name| name.to_string()).collect::<Vec<_>>();
        assert!(small.takes(&agreed(&["DB"])) && !grown.takes(&agreed(&["db"])));
        assert!(grown.takes(&agreed(&["server", "db"])), "in whatever order it was said");
        assert!(!small.takes(&agreed(&["db", "server"])) && !small.takes(&[]));
    }

    const MANY: usize = 12;

    /// Whether one service leads to another over anything it needs, its groups included.
    fn leads(all: &Installed, from: &str, to: &str) -> bool {
        let (mut todo, mut seen) = (vec![fold_case(from)], BTreeSet::new());
        while let Some(name) = todo.pop() {
            if name == fold_case(to) {
                return true;
            }
            if let Some(service) = all.get(&name).filter(|_| seen.insert(name.clone())) {
                todo.extend(service.needs.iter().chain(&service.any_of).map(|need| fold_case(need)));
            }
        }
        false
    }

    /// Any set of services: who needs whom at random, circles, needs for oneself and for services that are not
    /// there included, in any state, and any groups.
    fn any_services() -> impl Strategy<Value = Vec<Service>> {
        let one = (
            (prop::collection::vec(0..MANY + 1, 0..4), prop::collection::vec(0..MANY, 0..2)),
            prop::sample::select(vec![Running, Running, Running, Stopped, Paused, Changing]),
            prop::option::weighted(0.1, prop::sample::select(vec![Barred::PartOfWindows, Barred::Disabled, Barred::Driver])),
        );
        prop::collection::vec(one, 1..MANY).prop_map(|all| {
            type Needs = (Vec<usize>, Vec<usize>);
            let named = |at: Vec<usize>| at.into_iter().map(|at| format!("s{at}")).collect();
            let one = |(at, ((needs, any_of), state, barred)): (usize, (Needs, State, Option<Barred>))| Service {
                name: format!("S{at}"),
                title: format!("Service {at}"),
                needs: named(needs),
                any_of: named(any_of),
                state,
                machine: None,
                program: None,
                barred,
            };
            all.into_iter().enumerate().map(one).collect()
        })
    }

    proptest! {
        /// Whatever the services are, there is an answer, and a plan keeps every promise: each member starts
        /// after all it needs that go in as well, every one named is there, nothing in it is barred, nothing
        /// that runs and needs a member is left behind, and nothing Windows would start unseen.
        #[test]
        fn a_plan_keeps_its_promises_for_any_services(
            all in any_services(), chosen in prop::collection::vec(0..MANY, 1..4),
        ) {
            let installed = Installed::new(all.iter().cloned());
            let chosen: Vec<String> = chosen.into_iter().map(|at| format!("S{at}")).collect();
            let Ok(taken) = Plan::for_services(&installed, &chosen, Some(CORE)) else { return Ok(()) };
            let order: Vec<String> = taken.starting().map(|member| fold_case(&member.name)).collect();
            let at = |name: &str| order.iter().position(|member| *member == fold_case(name));
            prop_assert_eq!(order.iter().collect::<BTreeSet<_>>().len(), order.len(), "a service is in it twice");
            for name in &chosen {
                prop_assert!(at(name).is_some(), "{} was named and is not in it", name);
            }
            for service in &all {
                let place = at(&service.name);
                let needs_a_member = service.needs.iter().any(|need| at(need).is_some());
                if place.is_none() {
                    prop_assert!(service.state == Stopped || !needs_a_member, "{} runs on without what it needs", &service.name);
                    continue;
                }
                prop_assert!(service.barred.is_none() && matches!(service.state, Running | Stopped));
                for need in &service.needs {
                    prop_assert!(at(need).is_none_or(|need| Some(need) < place), "{} starts before {}", &service.name, need);
                    let needed = installed.get(need).expect("a plan with a need that is missing");
                    let windows_starts_it = needed.state == Stopped && needed.barred.is_none();
                    prop_assert!(!windows_starts_it || at(need).is_some(), "{} would be started unseen", need);
                }
                for one in service.any_of.iter().filter_map(|one| installed.get(one)) {
                    let first = at(&one.name).is_none_or(|one| Some(one) < place);
                    prop_assert!(first || leads(&installed, &one.name, &service.name), "{} starts before {} of its group", &service.name, &one.name);
                    let said = at(&one.name).is_some() || taken.left_out().iter().any(|left| left.name == one.name);
                    prop_assert!(said || one.barred.is_some(), "{} would be started unseen", &one.name);
                }
            }
            let back: Vec<&str> = names(taken.stopping());
            prop_assert_eq!(back.into_iter().rev().collect::<Vec<_>>(), names(taken.starting()));
            for member in taken.starting() {
                let ran = installed.get(&member.name).is_some_and(|service| service.state == Running);
                let starts = |other: &Member| {
                    let other = installed.get(&other.name).expect("a member is a service");
                    let is_it = |need: &&String| fold_case(need) == fold_case(&member.name);
                    let of_a_group = other.any_of.iter().find(is_it).is_some_and(|one| !leads(&installed, one, &other.name));
                    other.needs.iter().any(|need| is_it(&need)) || of_a_group
                };
                let needed_by_one = running_after(&taken).any(starts);
                prop_assert_eq!(member.runs_after, ran || needed_by_one, "{}", &member.name);
            }
        }

        /// Services that declare nothing start in the order they were named, whatever it is.
        #[test]
        fn the_testers_order_stands_where_nothing_is_declared(order in Just((0..MANY).collect::<Vec<_>>()).prop_shuffle()) {
            let all: Vec<Service> = (0..MANY).map(|at| service(&format!("S{at}"), &[], Running)).collect();
            let chosen: Vec<String> = order.iter().map(|at| format!("S{at}")).collect();
            let taken = Plan::for_services(&Installed::new(all), &chosen, None).expect("a plan");
            prop_assert_eq!(names(taken.starting()), chosen.iter().map(String::as_str).collect::<Vec<_>>());
        }
    }
}
