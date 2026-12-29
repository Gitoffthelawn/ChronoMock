//! The services of one session on this computer: taken in, watched while the session runs, and given back.

use std::collections::BTreeMap;
use std::os::windows::io::IntoRawHandle;
use std::path::Path;
use std::time::{Duration, Instant};

use chrono_core::{Coverage, SessionSpec};
use chrono_ctl::{cov_at, read_installed};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Threading::{PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE};

use super::catch::{join_late, start_on_clock, OnClock};
use super::library::ServiceLibrary;
use super::plan::{Member, Plan, State};
use super::scm::{Manager, NotDone, OpenService};
use super::turn::{self, Computer, NotBack, NotTaken, Step};
use crate::access::{open_process, DebugRight};
use crate::attach::process_created_at;
use crate::coverage::gather_coverage;
use crate::failure::{win32_detail, PrepareError};
use crate::case::fold_case;
use crate::identity::image_path_of;
use crate::launch::to_wide;
use crate::prepare::Prepared;
use crate::session::{Root, Session};
use crate::shared_clock::SharedClock;

/// How often the services are looked at while the session runs.
const LOOK_EVERY: Duration = Duration::from_millis(500);

/// Why no session came of its services. Every one of them is as it was, but for those `NotTaken` names.
#[derive(Debug)]
pub enum NotIn {
    /// The hook could not be put where the services can load it from. Nothing was stopped.
    Library(String),
    /// A service failed, or the tester called it off.
    Service(NotTaken),
}

/// What a look at the services found changed about one of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// It stopped, with this code.
    Stopped(u32),
    /// It was started again, by Windows or by somebody, and runs in this process, which is on the real clock
    /// until it joins ([`ServicesInSession::join`]).
    NewProcess(u32),
}

/// A process as a look at its service saw it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Seen {
    pid: u32,
    /// When it was created, which tells it from another that is given its number later. `None` when Windows
    /// did not say.
    created: Option<u64>,
}

impl Seen {
    /// Whether `now` is the process seen here. The number alone decides when one of the two has no time: a
    /// service that runs on must not be taken for one that was started again because a question about it was
    /// refused.
    fn is_still(self, now: Seen) -> bool {
        self.pid == now.pid && self.created.zip(now.created).is_none_or(|(then, now)| then == now)
    }
}

/// A service of the session and the process it runs in.
struct Kept {
    member: Member,
    /// The process that was seen last. `None` while the service is stopped.
    process: Option<Seen>,
}

/// The services of a session, on its clock.
pub struct ServicesInSession {
    plan: Plan,
    opened: Opened,
    kept: Vec<Kept>,
    on_clock: Vec<(Member, OnClock)>,
    /// The path of the hook the services load, ended by a zero.
    dll_wide: Vec<u16>,
    looked: Instant,
    /// Removed once the services have let go of it, so after everything else.
    _library: ServiceLibrary,
}

impl ServicesInSession {
    /// Stop the services of the plan that run and start them all on `clock`, which has to run at the speed of
    /// the real one: Windows gives a service half a minute of real time to start, and a service measures its
    /// own start by the clock it has. `ask` hears each step before it is taken and can call it off.
    pub fn take_in(
        plan: Plan,
        clock: &SharedClock,
        hook: &Path,
        ask: &mut dyn FnMut(Step, &Member) -> Result<(), NotDone>,
    ) -> Result<ServicesInSession, NotIn> {
        // Everything that can be refused is asked for before the first service is stopped.
        let mut opened = Opened::each_of(&plan);
        if let Some(refused) = opened.refused(&plan) {
            return Err(NotIn::Service(refused));
        }
        let library = ServiceLibrary::copy_of(hook).map_err(NotIn::Library)?;
        let dll_wide = to_wide(&library.file().to_string_lossy());
        let mut start = |opened: &mut Opened, member: &Member| {
            start_on_clock(clock, opened.service(&member.name)?, &member.name, &dll_wide)
        };
        let on_clock = turn::take_in(&plan, &mut opened, &mut start, ask).map_err(NotIn::Service)?;
        let kept = on_clock
            .iter()
            .map(|(member, known)| Kept { member: member.clone(), process: Some(Seen { pid: known.pid, created: Some(known.created) }) })
            .collect();
        Ok(ServicesInSession { plan, opened, kept, on_clock, dll_wide, looked: Instant::now(), _library: library })
    }

    /// The services, each with the process it runs in and how it got on the clock, in the order they started.
    pub fn on_clock(&self) -> &[(Member, OnClock)] {
        &self.on_clock
    }

    /// Look at the services, at most twice a second, and say what changed about them since the last look.
    pub fn changes(&mut self) -> Vec<(Member, Change)> {
        if self.looked.elapsed() < LOOK_EVERY {
            return Vec::new();
        }
        self.looked = Instant::now();
        let mut news = Vec::new();
        for kept in &mut self.kept {
            // A question that fails is asked again at the next look.
            let Ok(doing) = self.opened.service(&kept.member.name).and_then(OpenService::doing) else { continue };
            let process = doing.pid.map(|pid| Seen { pid, created: process_created_at(pid) });
            let change = match (kept.process, process) {
                (Some(then), Some(now)) if then.is_still(now) => continue,
                (_, Some(now)) => Change::NewProcess(now.pid),
                (Some(_), None) if doing.state == State::Stopped => Change::Stopped(doing.code),
                (_, None) => continue,
            };
            kept.process = process;
            news.push((kept.member.clone(), change));
        }
        news
    }

    /// Put the new process of a service on the clock. It can take as long as a load is given and longer than a
    /// client waits for a word of the core, so whoever calls says meanwhile what goes on.
    pub fn join(&self, clock: &SharedClock, pid: u32) -> Result<OnClock, NotDone> {
        // Held to the end: the account of the process is read from its token, which this right opens too.
        let _right = DebugRight::switched_on();
        join_late(clock, pid, &self.dll_wide)
    }

    /// Whether any of the services still runs, as they were at the last look.
    pub fn any_runs(&self) -> bool {
        self.kept.iter().any(|kept| kept.process.is_some())
    }

    /// Stop the services on the clock they have been reading, and start the ones that ran before the session
    /// on the real one. What comes back is what is not as it was. `clock` is `None` when it is gone already,
    /// and the services are on the real one.
    pub fn give_back(mut self, clock: Option<&SharedClock>, tell: &mut dyn FnMut(Step, &Member)) -> Vec<NotBack> {
        // At the speed of the real clock, as they were started: a service measures its own end by it too.
        if let Some(clock) = clock.filter(|clock| clock.state().multiplier != 1) {
            clock.set_multiplier(1);
        }
        turn::give_back(&self.plan, &mut self.opened, tell)
    }
}

/// A session on its services alone, with no program beside them. It is named after the first of the services
/// the tester chose, and lasts while any of them runs.
pub fn of_services_alone(clock: SharedClock, spec: &SessionSpec, services: &ServicesInSession) -> Result<Prepared, PrepareError> {
    clock.reach_speed_of(spec)?;
    let (_, first) = services
        .on_clock
        .iter()
        .find(|(member, _)| member.why == super::plan::Why::Chosen)
        .ok_or_else(|| PrepareError::Control("there is no service in the session".into()))?;
    // SAFETY: the handle is owned until the session takes it over, and the slot is one the registry gave.
    unsafe {
        let process = open_process(first.pid, PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE)
            .map_err(|e| PrepareError::Control(win32_detail("OpenProcess", &e)))?;
        let process = HANDLE(process.into_raw_handle());
        let coverage = first.slot.map_or_else(Coverage::default, |slot| {
            let cov = cov_at(clock.ctl(), slot);
            gather_coverage(cov, read_installed(cov), clock.scaled())
        });
        let reclaimed = clock.reclaimed();
        let image = image_path_of(process);
        let root = Root { pid: first.pid, slot: first.slot, process, image, joined: Some(first.created), of_services: true };
        Ok(Prepared {
            coverage,
            session: Session::begin(clock, root),
            vanished_lived_ms: None,
            reclaimed,
            start_job_note: None,
            running_before: Vec::new(),
        })
    }
}

/// Put the services of a plan back when the core that took them is gone. One that cannot be opened is named
/// among those that are not back, and the others are put back all the same.
pub fn put_back(plan: &Plan) -> Vec<NotBack> {
    turn::give_back(plan, &mut Opened::each_of(plan), &mut |_, _: &Member| {})
}

/// The services of a plan, each opened to be stopped and started, or why this process may not.
struct Opened(BTreeMap<String, Result<OpenService, NotDone>>);

impl Opened {
    fn each_of(plan: &Plan) -> Opened {
        let manager = Manager::open();
        let open = |member: &Member| manager.as_ref().map_err(NotDone::clone)?.to_restart(&member.name);
        Opened(plan.starting().map(|member| (fold_case(&member.name), open(member))).collect())
    }

    /// The first service that could not be opened, for a session that has touched none of them yet.
    fn refused(&self, plan: &Plan) -> Option<NotTaken> {
        plan.starting().find_map(|member| {
            let why = self.service(&member.name).err()?;
            Some(NotTaken { name: member.name.clone(), title: member.title.clone(), step: Step::Stop, why, not_back: Vec::new() })
        })
    }

    fn service(&self, name: &str) -> Result<&OpenService, NotDone> {
        self.0.get(&fold_case(name)).ok_or(NotDone::Gone)?.as_ref().map_err(NotDone::clone)
    }
}

impl Computer for Opened {
    fn stands(&mut self, name: &str) -> Result<State, NotDone> {
        Ok(self.service(name)?.doing()?.state)
    }

    fn settled(&mut self, name: &str) -> Result<State, NotDone> {
        Ok(self.service(name)?.settled()?.state)
    }

    fn stop(&mut self, name: &str) -> Result<(), NotDone> {
        self.service(name)?.stop()
    }

    fn start_again(&mut self, name: &str) -> Result<(), NotDone> {
        let service = self.service(name)?;
        match service.start() {
            // Somebody else has started it since it was seen stopped.
            Ok(()) | Err(NotDone::RunsAlready) => {}
            Err(why) => return Err(why),
        }
        service.wait_until(State::Running).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::super::plan::Why;
    use super::super::turn::WhyNotBack;
    use super::*;

    /// A question about a process that is refused does not make it another process, and another process under
    /// the same number does.
    #[test]
    fn a_process_that_does_not_say_when_it_was_created_is_known_by_its_number() {
        let seen = |pid, created| Seen { pid, created };
        assert!(seen(5, Some(10)).is_still(seen(5, Some(10))));
        assert!(seen(5, Some(10)).is_still(seen(5, None)));
        assert!(seen(5, None).is_still(seen(5, Some(10))));
        assert!(!seen(5, Some(10)).is_still(seen(5, Some(11))));
        assert!(!seen(5, Some(10)).is_still(seen(6, Some(10))));
        assert!(!seen(5, None).is_still(seen(6, None)));
    }

    /// The process that puts the services back names each one it cannot reach. It used to stop at the first,
    /// and left the ones it could reach as they were. No service of this computer has these names.
    #[test]
    fn a_service_that_cannot_be_opened_does_not_keep_the_rest_from_being_put_back() {
        let member = |name: &str, needs: &[&str]| Member {
            name: name.into(),
            title: name.to_uppercase(),
            why: Why::Chosen,
            needs: needs.iter().map(|need| need.to_string()).collect(),
            was_running: true,
            runs_after: true,
        };
        let (db, server) = ("ChronoProbe no such database", "ChronoProbe no such server");
        let plan = Plan::of_members([member(db, &[]), member(server, &[db])]);
        let named: Vec<(String, WhyNotBack)> = put_back(&plan).into_iter().map(|one| (one.name, one.why)).collect();
        let gone = || WhyNotBack::NotStopped(NotDone::Gone);
        assert_eq!(named, [(db.to_string(), gone()), (server.to_string(), gone())]);
        assert_eq!(Opened::each_of(&plan).refused(&plan).map(|first| (first.name, first.why)), Some((db.to_string(), NotDone::Gone)));
    }
}
