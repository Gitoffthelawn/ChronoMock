//! The services of one session on this computer: taken in, watched while the session runs, and given back.

use std::collections::BTreeMap;
use std::os::windows::io::{FromRawHandle, IntoRawHandle, OwnedHandle};
use std::path::Path;
use std::time::{Duration, Instant};

use chrono_core::{Coverage, SessionSpec};
use chrono_ctl::{cov_at, read_installed};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE};

use super::catch::{join_late, start_on_clock, OnClock};
use super::library::ServiceLibrary;
use super::plan::{Member, Plan, State};
use super::scm::{Manager, NotDone, OpenService};
use super::turn::{self, Computer, NotBack, NotTaken, Step};
use crate::access::DebugRight;
use crate::attach::process_created_at;
use crate::coverage::gather_coverage;
use crate::failure::{win32_detail, PrepareError};
use crate::handoff::fold_case;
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

/// What happened to a service while the session ran.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Happened {
    /// It stopped, with this code. 0 is a service somebody stopped.
    Stopped(u32),
    /// It was started again, by Windows or by somebody, and it is back on the clock.
    Back(OnClock),
    /// It was started again and runs on the real clock.
    OffTheClock(NotDone),
}

/// A service of the session and the process it runs in.
struct Kept {
    member: Member,
    /// The process that was seen last, and when it was created. `None` while the service is stopped.
    process: Option<(u32, Option<u64>)>,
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
        let mut opened = Opened::all(&plan).map_err(NotIn::Service)?;
        let library = ServiceLibrary::copy_of(hook).map_err(NotIn::Library)?;
        let dll_wide = to_wide(&library.file().to_string_lossy());
        let mut start = |opened: &mut Opened, member: &Member| {
            start_on_clock(clock, opened.service(&member.name)?, &member.name, &dll_wide)
        };
        let on_clock = turn::take_in(&plan, &mut opened, &mut start, ask).map_err(NotIn::Service)?;
        let kept = on_clock
            .iter()
            .map(|(member, known)| Kept { member: member.clone(), process: Some((known.pid, Some(known.created))) })
            .collect();
        Ok(ServicesInSession { plan, opened, kept, on_clock, dll_wide, looked: Instant::now(), _library: library })
    }

    /// The services, each with the process it runs in and how it got on the clock, in the order they started.
    pub fn on_clock(&self) -> &[(Member, OnClock)] {
        &self.on_clock
    }

    /// Look at the services, at most twice a second, and say what happened to them since the last look. One
    /// that was started again has a new process, which is put on the clock here.
    pub fn look(&mut self, clock: &SharedClock) -> Vec<(Member, Happened)> {
        if self.looked.elapsed() < LOOK_EVERY {
            return Vec::new();
        }
        self.looked = Instant::now();
        let mut news = Vec::new();
        for kept in &mut self.kept {
            // A question that fails is asked again at the next look.
            let Ok(doing) = self.opened.service(&kept.member.name).and_then(OpenService::doing) else { continue };
            let process = doing.pid.map(|pid| (pid, process_created_at(pid)));
            if process == kept.process {
                continue;
            }
            let happened = match process {
                None if doing.state == State::Stopped => Happened::Stopped(doing.code),
                None => continue,
                Some((pid, _)) => {
                    let _right = DebugRight::switched_on();
                    match join_late(clock, pid, &self.dll_wide) {
                        Ok(on_clock) => Happened::Back(on_clock),
                        Err(why) => Happened::OffTheClock(why),
                    }
                }
            };
            kept.process = process;
            news.push((kept.member.clone(), happened));
        }
        news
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
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, false, first.pid)
            .map(|process| OwnedHandle::from_raw_handle(process.0))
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

/// Put the services of a plan back when the core that took them is gone. `on_the_way` says that it was gone
/// while it was taking them in or giving them back.
pub fn put_back(plan: &Plan, on_the_way: bool) -> Vec<NotBack> {
    let mut opened = match Opened::all(plan) {
        Ok(opened) => opened,
        Err(failed) => return vec![NotBack { name: failed.name, title: failed.title, why: turn::WhyNotBack::NotStopped(failed.why) }],
    };
    let mut quiet = |_, _: &Member| {};
    if on_the_way { turn::put_back(plan, &mut opened, &mut quiet) } else { turn::give_back(plan, &mut opened, &mut quiet) }
}

/// The services of a plan, each opened to be stopped and started.
struct Opened(BTreeMap<String, OpenService>);

impl Opened {
    /// Every one of them, or the first this core may not stop and start.
    fn all(plan: &Plan) -> Result<Opened, NotTaken> {
        let failed = |member: &Member, why| NotTaken {
            name: member.name.clone(),
            title: member.title.clone(),
            step: Step::Stop,
            why,
            not_back: Vec::new(),
        };
        let mut opened = BTreeMap::new();
        let Some(first) = plan.starting().next() else { return Ok(Opened(opened)) };
        let manager = Manager::open().map_err(|why| failed(first, why))?;
        for member in plan.starting() {
            let service = manager.to_restart(&member.name).map_err(|why| failed(member, why))?;
            opened.insert(fold_case(&member.name), service);
        }
        Ok(Opened(opened))
    }

    fn service(&self, name: &str) -> Result<&OpenService, NotDone> {
        self.0.get(&fold_case(name)).ok_or(NotDone::Gone)
    }
}

impl Computer for Opened {
    fn stopped_with(&mut self, name: &str) -> Result<Option<u32>, NotDone> {
        let doing = self.service(name)?.doing()?;
        Ok((doing.state == State::Stopped).then_some(doing.code))
    }

    fn stop(&mut self, name: &str) -> Result<(), NotDone> {
        self.service(name)?.stop()
    }

    fn start_again(&mut self, name: &str) -> Result<(), NotDone> {
        let service = self.service(name)?;
        service.start()?;
        service.wait_until(State::Running).map(|_| ())
    }
}
