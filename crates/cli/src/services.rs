//! The Windows services of a session, on the core's side (ADR-40): taken in before the target starts, watched
//! while the session runs, and given back at its end - with every step told to the client.

use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use chrono_core::SessionSpec;
use chrono_mech::services::{
    Change, Installed, Manager, Member, NoPlan, NotBack, NotDone, NotIn, Plan, ServiceGuardLock, ServicesInSession, Step,
    WhyNotBack,
};
use chrono_mech::{PrepareError, SharedClock};
use chrono_proto::{Event, ServiceNews, ServicesSpec, PROTOCOL_VERSION};

use crate::cli::Bitness;
use crate::events::emit;
use crate::output::diag;
use crate::pe::{StartsAs, MACHINE_AMD64, MACHINE_I386};
use crate::service_guard::Guard;
use crate::service_keys::{
    no_plan, not_done, KEY_BEING_PUT_BACK, KEY_CALLED_OFF, KEY_LEFT_OUT, KEY_NOT_BACK, KEY_NO_GUARD, KEY_OFF_CLOCK,
    KEY_PLAN_CHANGED,
};
use crate::start::SESSION_BUSY_EXIT;
use crate::wire::Commands;

/// How often the client hears about a step that lasts. It takes a core that is quiet for fifteen seconds for
/// one that hangs, and a service is given longer than that to stop.
const BEAT: Duration = Duration::from_secs(3);

/// The services installed on this computer, with the processor each runs as.
pub(crate) fn installed() -> Result<Installed, NotDone> {
    Manager::open()?.installed(&machine_of_file)
}

/// The processor a program starts as, from its file.
fn machine_of_file(program: &Path) -> Option<u16> {
    match crate::pe::starts_as(program)? {
        StartsAs::X86 => Some(MACHINE_I386),
        StartsAs::X64 => Some(MACHINE_AMD64),
        StartsAs::System => chrono_mech::native_machine(),
    }
}

/// The processor of a core of this bitness.
pub(crate) fn machine_of_core(core: Bitness) -> u16 {
    match core {
        Bitness::X86 => MACHINE_I386,
        Bitness::X64 => MACHINE_AMD64,
    }
}

/// How long a session of services alone goes on with none of them running. Windows starts a service that
/// failed again after a minute, where the service says nothing else, and a person who restarts one takes
/// less.
const RESTART_WAIT: Duration = Duration::from_secs(90);

/// Why no session came of its services, with what could not be put back.
pub(crate) struct NoServices {
    pub(crate) key: &'static str,
    /// The code the core exits with (docs/08 section 8).
    pub(crate) code: i32,
    pub(crate) residue: Vec<String>,
}

impl From<&'static str> for NoServices {
    fn from(key: &'static str) -> NoServices {
        NoServices { key, code: 2, residue: Vec::new() }
    }
}

/// The services of this session, or none of them.
#[derive(Default)]
pub(crate) struct SessionServices {
    inside: Option<ServicesInSession>,
    guard: Option<Guard>,
    /// One was started again during the session and ran on the real clock.
    went_off: bool,
    /// Something they need stays on the real clock.
    left_out: bool,
    /// Since when none of them runs.
    all_stopped: Option<Instant>,
}

impl SessionServices {
    /// Work out what goes in, stop it and start it on a clock made for it. The tester has agreed to a list of
    /// services, and when that is not what it comes to any more nothing is touched.
    pub(crate) fn take_in(
        asked: &ServicesSpec,
        (spec, engine): (&SessionSpec, chrono_mech::engine::EngineAsk),
        hook: &Path,
        commands: &mut Commands,
    ) -> Result<(SharedClock, SessionServices), NoServices> {
        // Services that make no session are refused whatever else goes on here.
        agreed_plan(asked)?;
        let clock = SharedClock::for_services(spec, engine).map_err(no_clock)?;
        nobody_puts_services_back()?;
        // Read again, because which of them run is what they are put back to. From here on no other session
        // stops or starts one.
        let plan = agreed_plan(asked)?;
        let left_out = !plan.left_out().is_empty();
        let guard = Guard::start(&plan).map_err(no_guard)?;
        crate::interrupt::asks_for_the_end();
        let taken = told(|tell| ServicesInSession::take_in(plan, &clock, hook, &mut || commands.end_asked(), tell));
        match taken {
            Ok(inside) => {
                for (member, on_clock) in inside.on_clock() {
                    emit(&news(member, ServiceNews::OnClock).with_process(on_clock.pid, on_clock.late_ms).event());
                }
                let mut services = SessionServices { inside: Some(inside), guard: Some(guard), left_out, ..SessionServices::default() };
                // Called off while the last of them started: the program beside them is not to start either.
                if commands.end_asked() {
                    return Err(NoServices { residue: services.give_back(Some(&clock)), ..KEY_CALLED_OFF.into() });
                }
                Ok((clock, services))
            }
            Err(why) => {
                guard.done();
                Err(not_in(why))
            }
        }
    }

    pub(crate) fn inside(&self) -> Option<&ServicesInSession> {
        self.inside.as_ref()
    }

    /// Look at the services, put the ones that were started again on the clock, and tell what became of them.
    pub(crate) fn look(&mut self, clock: &SharedClock) {
        let Some(inside) = &mut self.inside else { return };
        for (member, change) in inside.changes() {
            let news = match change {
                Change::Stopped(code) => news(&member, ServiceNews::Stopped).with_reason(not_done(&NotDone::Ended(code))),
                // Told as the start in the session it is, because it can last longer than a client waits.
                Change::NewProcess(process) => match told(|tell| {
                    tell(Step::StartInSession, &member);
                    inside.join(clock, process)
                }) {
                    Ok(on_clock) => news(&member, ServiceNews::OnClock).with_process(on_clock.pid, on_clock.late_ms),
                    Err(why) => {
                        self.went_off = true;
                        news(&member, ServiceNews::OffClock).with_reason(not_done(&why))
                    }
                },
            };
            emit(&news.event());
        }
        self.all_stopped = if inside.any_runs() { None } else { self.all_stopped.or_else(|| Some(Instant::now())) };
    }

    /// Whether a session of these services alone goes on: one of them runs, or may be started again.
    pub(crate) fn may_go_on(&self) -> bool {
        self.inside.is_some() && self.all_stopped.is_none_or(|since| since.elapsed() < RESTART_WAIT)
    }

    /// Whether a service ran on the real clock while the session said it was in it.
    pub(crate) fn went_off_clock(&self) -> bool {
        self.went_off
    }

    /// What the services add to the warnings of the session.
    pub(crate) fn warnings(&self) -> Vec<String> {
        let keys = [(self.went_off, KEY_OFF_CLOCK), (self.left_out, KEY_LEFT_OUT)];
        keys.into_iter().filter(|(said, _)| *said).map(|(_, key)| key.to_string()).collect()
    }

    /// Stop the services and start the ones that ran before on the real clock. What comes back are the keys
    /// `ended` says what is left on the computer with, empty when every service is as it was. Without a clock
    /// the session never began, and the services stop on the real one.
    pub(crate) fn give_back(&mut self, clock: Option<&SharedClock>) -> Vec<String> {
        let mut residue = Vec::new();
        if let Some(inside) = self.inside.take() {
            residue = residue_of(told(|tell| inside.give_back(clock, tell)));
        }
        if let Some(guard) = self.guard.take() {
            guard.done();
        }
        residue
    }
}

impl Drop for SessionServices {
    /// Every way out that did not come through `give_back` still gives the services back.
    fn drop(&mut self) {
        let _ = self.give_back(None);
    }
}

/// What goes in as the computer is now, when it is what the tester agreed to.
fn agreed_plan(asked: &ServicesSpec) -> Result<Plan, NoServices> {
    let installed = installed().map_err(|why| refused(not_done(&why)))?;
    let core = machine_of_core(Bitness::this());
    let plan = Plan::for_services(&installed, &asked.chosen, Some(core)).map_err(|why| no_such_plan(&why))?;
    if plan.takes(&asked.agreed) { Ok(plan) } else { Err(KEY_PLAN_CHANGED.into()) }
}

/// Whether the services of a session that was cut off are all back. The core of that session is gone and its
/// clock with it, so nothing else would keep a new one from starting among them.
fn nobody_puts_services_back() -> Result<(), NoServices> {
    match ServiceGuardLock::take() {
        Ok(Some(_free)) => Ok(()),
        Ok(None) => Err(NoServices { code: SESSION_BUSY_EXIT, ..KEY_BEING_PUT_BACK.into() }),
        Err(why) => Err(no_guard(why)),
    }
}

fn no_guard(why: String) -> NoServices {
    diag!("chrono core: {why}");
    KEY_NO_GUARD.into()
}

/// Say on stderr what the words of Windows are, and give the client the key.
fn refused((key, detail): (&'static str, Option<String>)) -> NoServices {
    if let Some(detail) = detail {
        diag!("chrono core: {detail}");
    }
    key.into()
}

/// Name the service that stands in the way, where it is one, and say why.
fn no_such_plan(why: &NoPlan) -> NoServices {
    let reason = no_plan(why);
    let failed = match why {
        NoPlan::Barred { name, title, .. } => Some((name, title)),
        NoPlan::NotFound { said: name, .. } | NoPlan::NeedIsMissing { name, .. } => Some((name, name)),
        NoPlan::Circle(_) => None,
    };
    if let Some((name, title)) = failed {
        emit(&News::of(name, title, ServiceNews::Failed).with_reason(reason.clone()).event());
    }
    refused(reason)
}

fn no_clock(why: PrepareError) -> NoServices {
    let (code, key, _, detail) = crate::start::map_prepare_error(why);
    NoServices { code, ..refused((key, Some(detail))) }
}

fn not_in(why: NotIn) -> NoServices {
    match why {
        NotIn::Library(why) => refused(("service.no_library", Some(why))),
        NotIn::Service(failed) => {
            let (key, detail) = not_done(&failed.why);
            emit(&News::of(&failed.name, &failed.title, ServiceNews::Failed).with_reason((key, detail)).event());
            NoServices { residue: residue_of(failed.not_back), ..key.into() }
        }
    }
}

/// Tell which services are not as they were, and what `ended` says about it.
fn residue_of(not_back: Vec<NotBack>) -> Vec<String> {
    for one in &not_back {
        let (what, reason) = match &one.why {
            WhyNotBack::NotStopped(why) => (ServiceNews::NotStopped, not_done(why)),
            WhyNotBack::NotStarted(why) => (ServiceNews::NotStarted, not_done(why)),
            WhyNotBack::Needs(other) => (ServiceNews::NotStarted, ("service.need_not_back", Some(other.clone()))),
        };
        emit(&News::of(&one.name, &one.title, what).with_reason(reason).event());
    }
    if not_back.is_empty() { Vec::new() } else { vec![KEY_NOT_BACK.to_string()] }
}

/// An `Event::Service` being put together.
#[derive(Clone)]
struct News {
    name: String,
    title: String,
    news: ServiceNews,
    process: Option<(u32, Option<u64>)>,
    waited: Option<Duration>,
    reason: Option<(&'static str, Option<String>)>,
}

fn news(member: &Member, news: ServiceNews) -> News {
    News::of(&member.name, &member.title, news)
}

impl News {
    fn of(name: &str, title: &str, news: ServiceNews) -> News {
        News { name: name.into(), title: title.into(), news, process: None, waited: None, reason: None }
    }

    fn with_process(self, pid: u32, late_ms: Option<u64>) -> News {
        News { process: Some((pid, late_ms)), ..self }
    }

    fn with_reason(self, reason: (&'static str, Option<String>)) -> News {
        News { reason: Some(reason), ..self }
    }

    fn event(&self) -> Event {
        let (reason_key, detail) = self.reason.clone().unzip();
        Event::Service {
            v: PROTOCOL_VERSION,
            name: self.name.clone(),
            title: self.title.clone(),
            news: self.news,
            pid: self.process.map(|(pid, _)| pid),
            late_ms: self.process.and_then(|(_, late_ms)| late_ms),
            waited_ms: self.waited.map(|waited| u64::try_from(waited.as_millis()).unwrap_or(u64::MAX)),
            reason_key: reason_key.map(str::to_string),
            detail: detail.flatten(),
        }
    }
}

/// Run `work`, which says each step before it takes it, and tell the client of every step as it begins and
/// again while it lasts.
fn told<T>(work: impl FnOnce(&mut dyn FnMut(Step, &Member)) -> T) -> T {
    let (steps, begun) = mpsc::channel::<News>();
    std::thread::scope(|scope| {
        scope.spawn(move || beat(&begun, BEAT, &|event| emit(event)));
        let mut tell = |step, member: &Member| {
            let what = match step {
                Step::Stop => ServiceNews::Stopping,
                Step::StartInSession => ServiceNews::Starting,
                Step::StartAgain => ServiceNews::StartingAgain,
            };
            let _ = steps.send(news(member, what));
        };
        let done = work(&mut tell);
        // The thread above ends when nobody can send to it any more.
        drop(steps);
        done
    })
}

/// Pass every step on as it begins, and again each `every` until the next one or the end.
fn beat(begun: &mpsc::Receiver<News>, every: Duration, pass_on: &dyn Fn(&Event)) {
    let mut current: Option<(News, Instant)> = None;
    loop {
        match begun.recv_timeout(every) {
            Ok(step) => {
                pass_on(&step.event());
                current = Some((step, Instant::now()));
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Some((step, since)) = &current {
                    pass_on(&News { waited: Some(since.elapsed()), ..step.clone() }.event());
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// A step is told once as it begins, and again with the time it has taken for as long as it lasts, so a
    /// service that takes a minute to stop never looks like a core that hangs.
    #[test]
    fn a_step_that_lasts_is_told_again_with_the_time_it_takes() {
        let (steps, begun) = mpsc::channel();
        let (heard, repeated) = mpsc::channel();
        let told = RefCell::new(Vec::new());
        // The step lasts until it was told again, however long this computer takes for that.
        let sender = std::thread::spawn(move || {
            steps.send(News::of("db", "The database", ServiceNews::Stopping)).expect("heard");
            repeated.recv().expect("a step that lasts is told again");
            steps.send(News::of("db", "The database", ServiceNews::Starting)).expect("heard");
        });
        beat(&begun, Duration::from_millis(20), &|event| {
            told.borrow_mut().push(event.clone());
            if matches!(event, Event::Service { waited_ms: Some(_), .. }) {
                let _ = heard.send(());
            }
        });
        sender.join().expect("the sender ends");
        let told = told.into_inner();
        let of = |event: &Event| match event {
            Event::Service { news, waited_ms, .. } => (*news, *waited_ms),
            other => panic!("not about a service: {other:?}"),
        };
        assert_eq!(of(&told[0]), (ServiceNews::Stopping, None));
        let again: Vec<u64> = told.iter().map(of).filter(|(news, _)| *news == ServiceNews::Stopping).filter_map(|(_, waited)| waited).collect();
        assert!(!again.is_empty() && again.is_sorted(), "{again:?}");
        assert!(told.iter().map(of).any(|said| said == (ServiceNews::Starting, None)));
    }

    /// The longest silence is well under the fifteen seconds a client waits before it gives a core up.
    #[test]
    fn a_client_hears_of_a_long_step_before_it_gives_up() {
        assert!(BEAT.as_secs() * 3 < crate::run::DRIVER_IDLE_TIMEOUT_SECS);
    }

    #[test]
    fn the_processor_of_a_program_is_read_from_its_file() {
        let own = std::env::current_exe().expect("this test's own file");
        assert_eq!(machine_of_file(&own), Some(machine_of_core(Bitness::this())));
        assert_eq!(machine_of_file(Path::new("no-such-program.exe")), None);
    }
}
