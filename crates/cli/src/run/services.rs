//! `--service`: the Windows services of a run, worked out and agreed to before the core is started (ADR-40).
//!
//! Restarting a service cuts off whoever is connected to it, so nothing is stopped before the tester has seen
//! the whole list, with the services that have to go in beside the ones they named, and has said yes: at the
//! question, or with `--restart-services` where nobody is there to answer one.

use std::io::{IsTerminal, Write};
use std::path::Path;

use chrono_mech::services::{LeftOut, Member, NoPlan, Plan, Why};
use chrono_proto::{Event, ServiceNews, ServicesSpec};

use super::args::RunArgs;
use super::core_choice::{self, CoreChoice};
use crate::cdp::{escape_target_text, sanitise_target_text};
use crate::describe::describe_service;
use crate::output::diag;
use crate::service_keys::{no_plan, not_done, KEY_CHROMIUM};
use crate::services::{installed, machine_of_core};

/// What a run with services tells the core about them, and the core that leads it. `core` comes back as it
/// was for a run without any. The code and the words come back for a run that ends here.
pub(super) fn for_run(
    ra: &RunArgs,
    own_exe: &Path,
    core: CoreChoice,
    chromium: bool,
) -> Result<(CoreChoice, Option<ServicesSpec>), (i32, String)> {
    if ra.services.is_empty() {
        return Ok((core, None));
    }
    let Worked { core, plan } = work_out(ra, own_exe, core, chromium).map_err(|refused| (refused.code, refused.said))?;
    let agreed = agreed(ra, &plan)?;
    // From here on the restart is under way, so Ctrl+C ends the session and not this command.
    crate::interrupt::asks_for_the_end();
    diag!("chrono: Ctrl+C ends the session and puts the services back on the real clock");
    Ok((core, Some(agreed)))
}

/// The services of a run and the core that leads it.
pub(super) struct Worked {
    pub(super) core: CoreChoice,
    pub(super) plan: Plan,
}

/// Why the services make no session. Nothing was stopped.
pub(super) struct Refused {
    /// The exit code of the run that ends here.
    pub(super) code: i32,
    /// What it says on the terminal.
    pub(super) said: String,
    /// The same for a reader that is not a person: the key, and what goes with it.
    pub(super) key: &'static str,
    pub(super) detail: Option<String>,
    /// The service the refused one goes in with, when nobody named it.
    pub(super) goes_in_with: Option<String>,
}

/// Work out which services the run restarts. `core` is the one chosen for the target. Without a target the
/// first service named says which one is needed.
pub(super) fn work_out(ra: &RunArgs, own_exe: &Path, core: CoreChoice, chromium: bool) -> Result<Worked, Refused> {
    if chromium {
        // The core refuses it too. Said here before the tester agrees to a restart that will not come.
        let said = describe_service(KEY_CHROMIUM).to_string();
        return Err(Refused { code: 2, said, key: KEY_CHROMIUM, detail: None, goes_in_with: None });
    }
    let installed = installed().map_err(|why| {
        let (key, detail) = not_done(&why);
        let said = format!("the services of this computer could not be read: {}", words((key, detail.clone())));
        Refused { code: 3, said, key, detail, goes_in_with: None }
    })?;
    let core = if ra.target.is_empty() {
        let first = ra.services.first().and_then(|said| installed.find(said));
        core_choice::choose_for_machine(own_exe, first.and_then(|service| service.machine))
    } else {
        core
    };
    let plan = Plan::for_services(&installed, &ra.services, Some(machine_of_core(core.bitness)));
    plan.map(|plan| Worked { core, plan }).map_err(|why| refusal(&why))
}

/// A reason as a sentence, with what goes with it.
fn words((key, detail): (&'static str, Option<String>)) -> String {
    let said = describe_service(key);
    match detail {
        Some(detail) => format!("{said} ({})", escape_target_text(&detail)),
        None => said.to_string(),
    }
}

fn refusal(why: &NoPlan) -> Refused {
    let (which, goes_in_with) = match why {
        NoPlan::Barred { why: Why::Needs(other), .. } => ("which it needs", Some(other.clone())),
        NoPlan::Barred { why: Why::NeededBy(other), .. } => ("which needs it", Some(other.clone())),
        _ => ("", None),
    };
    let drawn_in = goes_in_with.as_deref().map_or_else(String::new, |other| {
        format!(" - it goes in with {}, {which}", sanitise_target_text(other))
    });
    let (key, detail) = no_plan(why);
    let said = format!(
        "{}{drawn_in}. No service was stopped. `chrono services` lists the ones a session can take",
        words((key, detail.clone()))
    );
    Refused { code: 2, said, key, detail, goes_in_with }
}

/// What a run knows before it may restart anything.
#[derive(Clone, Copy)]
struct Consent {
    elevated: bool,
    /// `--restart-services`.
    given: bool,
    /// Somebody is at the terminal who sees the question and can answer it.
    can_be_asked: bool,
}

impl Consent {
    fn of(ra: &RunArgs) -> Consent {
        Consent {
            elevated: chrono_mech::process_elevated(std::process::id()) == Some(true),
            given: ra.restart_services,
            can_be_asked: !ra.commands && std::io::stdin().is_terminal() && std::io::stderr().is_terminal(),
        }
    }

    /// Whether the services may be restarted, or the words of a run that ends here. `ask` shows the list and
    /// brings the answer. It is called only where nothing else has decided.
    fn settle(self, show: impl FnOnce(), ask: impl FnOnce() -> bool) -> Result<(), &'static str> {
        if !self.elevated {
            return Err("stopping and starting a Windows service takes administrator rights - open the terminal as administrator and run this again");
        }
        if self.given {
            return Ok(());
        }
        show();
        if !self.can_be_asked {
            return Err("no service was stopped, because nobody can be asked here - add --restart-services to agree to the restarts above");
        }
        if ask() { Ok(()) } else { Err("no service was stopped, and nothing was started") }
    }
}

/// Ask the tester to agree to the restart, or take `--restart-services` for the answer. What comes back is
/// what the core is told, or the code and the words of a run that ends here.
pub(super) fn agreed(ra: &RunArgs, plan: &Plan) -> Result<ServicesSpec, (i32, String)> {
    let show = || restart_lines(plan).iter().for_each(|line| diag!("{line}"));
    Consent::of(ra).settle(show, says_yes).map_err(|why| (1, why.to_string()))?;
    let agreed = plan.starting().map(|member| member.name.clone()).collect();
    Ok(ServicesSpec { chosen: ra.services.clone(), agreed })
}

/// Whether a typed line agrees. Anything but a plain yes does not.
fn is_yes(answer: &str) -> bool {
    matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

fn says_yes() -> bool {
    // On the line the answer is typed on, so not through `diag!`. A question nobody can see gets no answer.
    let mut asked = std::io::stderr().lock();
    let _ = write!(asked, "Restart them now? [y/N] ").and_then(|()| asked.flush());
    drop(asked);
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer).is_ok() && is_yes(&answer)
}

/// What the run does to the services, for the question before it and for the dry run.
pub(super) fn restart_lines(plan: &Plan) -> Vec<String> {
    let mut lines = vec!["These Windows services are stopped, and started again on the session clock in this order:".to_string()];
    lines.extend(plan.starting().enumerate().map(|(at, member)| format!("  {}. {}", at + 1, member_line(member))));
    lines.push("When the session ends they are stopped and started again on the real clock. Whoever is connected to them is cut off both times.".into());
    lines.extend(plan.left_out().iter().map(left_out_line));
    lines
}

fn member_line(member: &Member) -> String {
    let why = match &member.why {
        Why::Chosen => String::new(),
        Why::Needs(other) => {
            format!(" - it runs and needs {}, so it cannot stay up while that is stopped", sanitise_target_text(other))
        }
        Why::NeededBy(other) => format!(" - {} needs it", sanitise_target_text(other)),
    };
    let after = match (member.was_running, member.runs_after) {
        (true, _) => "",
        (false, true) => " - stopped now, and running after the session, because a service that runs again needs it",
        (false, false) => " - stopped now, and stopped again after the session",
    };
    format!("{}{why}{after}", named(&member.title, &member.name))
}

fn left_out_line(left: &LeftOut) -> String {
    format!(
        "{} stays on the real clock, although {} needs it, because it was not named - add --service \"{}\" to take it in",
        named(&left.title, &left.name),
        sanitise_target_text(&left.needed_by),
        escape_target_text(&left.name)
    )
}

/// A service by the name people see, with the one commands take beside it when it is another one. Whoever made
/// the service chose both, so neither goes to a terminal as it is.
pub(crate) fn named(title: &str, name: &str) -> String {
    let (title, name) = (sanitise_target_text(title), sanitise_target_text(name));
    if title.is_empty() || title == name { name } else { format!("{title} ({name})") }
}

/// What a terminal shows while the services are restarted, `None` for an event about something else.
pub(super) fn progress_line(event: &Event) -> Option<String> {
    let Event::Service { name, title, news, waited_ms, .. } = event else { return None };
    let service = named(title, name);
    let doing = match news {
        ServiceNews::Stopping => "stopping",
        ServiceNews::Starting => "starting on the session clock:",
        ServiceNews::StartingAgain => "starting again on the real clock:",
        _ => return Some(format!("chrono: {}", news_line(event)?)),
    };
    Some(match waited_ms {
        Some(ms) => format!("chrono: still {doing} {service}, {} s", ms / 1000),
        None => format!("chrono: {doing} {service}"),
    })
}

/// What came of a service, `None` for a step on the way and for an event about something else.
pub(crate) fn news_line(event: &Event) -> Option<String> {
    let Event::Service { name, title, news, pid, late_ms, reason_key, detail, .. } = event else { return None };
    let service = named(title, name);
    let said = match news {
        ServiceNews::Stopping | ServiceNews::Starting | ServiceNews::StartingAgain => return None,
        ServiceNews::OnClock => {
            let process = pid.map_or_else(String::new, |pid| format!(" (process {pid})"));
            let late = late_ms.map_or_else(String::new, |ms| format!(" - it joined {ms} ms after it had started, and read the real clock until then"));
            format!("{service}: on the session clock{process}{late}")
        }
        ServiceNews::Stopped => format!("{service}: stopped during the session"),
        ServiceNews::OffClock => format!("{service}: started again during the session, on the REAL clock"),
        ServiceNews::Failed => format!("{service}: could not be put on the session clock"),
        ServiceNews::NotStopped => format!("{service}: could NOT be stopped after the session"),
        ServiceNews::NotStarted => format!("{service}: could NOT be started again after the session"),
    };
    let why = reason_key.as_deref().map_or_else(String::new, |key| {
        let known = describe_service(key);
        let detail = detail.as_deref().map_or_else(String::new, |detail| format!(" ({})", escape_target_text(detail)));
        format!(" - {}{detail}", if known.is_empty() { key } else { known })
    });
    Some(format!("{said}{why}"))
}

/// What services alone cannot stand with. `about_a_start` is the first flag given that says how a program is
/// started, and there is none to start.
pub(super) fn check_alone(about_a_start: Option<&'static str>) -> Result<(), String> {
    match about_a_start {
        Some(flag) => Err(format!("{flag} says how a program is started, and this session is of services alone - name the program too, or leave out {flag}")),
        None => Ok(()),
    }
}

/// The flags about services that cannot stand as they were given.
pub(super) fn check_flags(services: &[String], restart: bool) -> Result<(), String> {
    if restart && services.is_empty() {
        return Err("--restart-services needs --service (it agrees to the restart of the services named there)".into());
    }
    if services.iter().any(|said| said.trim().is_empty()) {
        return Err("--service needs the name of a Windows service".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run::args::parse_run_args;
    use chrono_mech::services::{Installed, Service, State};
    use proptest::prelude::*;

    fn parsed(words: &[&str]) -> Result<RunArgs, String> {
        parse_run_args(&words.iter().map(|word| word.to_string()).collect::<Vec<_>>())
    }

    fn service(name: &str, needs: &[&str], state: State) -> Service {
        Service {
            name: name.into(),
            title: format!("The {name}"),
            needs: needs.iter().map(|need| need.to_string()).collect(),
            any_of: Vec::new(),
            state,
            machine: None,
            program: None,
            barred: None,
        }
    }

    /// Whoever made a service named it, so what they put there does not reach the terminal as a command.
    #[test]
    fn a_service_is_shown_by_both_names_and_neither_commands_the_terminal() {
        assert_eq!(named("The server", "server"), "The server (server)");
        assert_eq!(named("", "server"), "server");
        assert_eq!(named("server", "server"), "server");
        assert_eq!(named("The\x1b[2J", "server\n"), "The\\u{001b}[2J (server\\n)");
    }

    /// The same for every other place a name comes to: who needs whom, the reason of a refusal, and the news.
    #[test]
    fn no_name_in_the_lines_about_services_commands_the_terminal() {
        let installed = Installed::new([
            service("base\x1b[1m", &[], State::Running),
            service("db\x1b[2J", &["base\x1b[1m"], State::Running),
            service("server\x1b[3J", &["db\x1b[2J"], State::Running),
        ]);
        let plan = Plan::for_services(&installed, &["db\x1b[2J".into()], None).expect("a plan");
        let mut said = restart_lines(&plan);
        let barred = [service("db\x1b[2J", &[], State::Running), Service {
            barred: Some(chrono_mech::services::Barred::Disabled),
            ..service("server\x1b[3J", &["db\x1b[2J"], State::Running)
        }];
        let why = Plan::for_services(&Installed::new(barred), &["db\x1b[2J".into()], None).expect_err("the server cannot go in");
        said.push(refusal(&why).said);
        said.extend(news_line(&news(ServiceNews::NotStarted, None, Some(("service.need_not_back", "db\x1b[2J")))));
        let said = said.join("\n");
        // Two of `db`, three in the line of the server, four about what stays out, two in the refusal, one in the news.
        assert_eq!(said.matches("\\u{001b}[").count(), 12, "{said}");
        assert!(!said.contains('\x1b'), "{said}");
    }

    /// Services alone start no program, so a flag that says how one is started is refused and not passed over.
    #[test]
    fn services_alone_take_no_flag_about_starting_a_program() {
        let about_a_start: [&[&str]; 6] =
            [&["--args", "--x"], &["--cwd", "C:/work"], &["--elevated-embedded"], &["--no-gecko-sandbox"], &["--powershell", "7"], &["--allow-script"]];
        for flag in about_a_start {
            let words = [&["--service", "db"], flag].concat();
            let why = parsed(&words).err().unwrap_or_else(|| panic!("{words:?} was taken"));
            assert!(why.contains(flag[0]) && why.contains("services alone"), "{words:?}: {why}");
        }
        assert!(parsed(&["app.exe", "--service", "db", "--args", "--x", "--cwd", "C:/work"]).is_ok(), "a program beside them is started");
    }

    /// The services stand beside a program, beside a running one, and on their own.
    #[test]
    fn services_need_no_program_beside_them_and_keep_their_order() {
        let ra = parsed(&["--service", "db", "--service", "My server", "--at", "+1d"]).expect("services alone");
        assert!(ra.target.is_empty() && !ra.restart_services);
        assert_eq!(ra.services, ["db", "My server"]);
        assert_eq!(parsed(&["app.exe", "--service", "db", "--restart-services"]).expect("beside a program").target, "app.exe");
        assert!(parsed(&["--attach", "4321", "--service", "db"]).is_ok());
        for words in [&["app.exe", "--restart-services"][..], &["app.exe", "--service", " "], &["app.exe", "--service"], &["--restart-services"]] {
            assert!(parsed(words).is_err(), "{words:?} was taken");
        }
    }

    /// The question names every service that will be cut off, why one nobody named is among them, and what
    /// stays out.
    #[test]
    fn the_question_names_everything_that_will_be_restarted_and_what_will_not() {
        let installed = Installed::new([
            service("base", &[], State::Running),
            service("db", &["base"], State::Running),
            service("server", &["db"], State::Running),
            service("spare", &["db"], State::Stopped),
        ]);
        let plan = Plan::for_services(&installed, &["db".into(), "spare".into()], None).expect("a plan");
        let said = restart_lines(&plan).join("\n");
        assert!(said.contains("1. The db (db)\n"), "{said}");
        assert!(said.contains("The server (server) - it runs and needs db"), "{said}");
        assert!(said.contains("The spare (spare) - stopped now, and stopped again after the session"), "{said}");
        assert!(said.contains("The base (base) stays on the real clock, although db needs it"), "{said}");
        assert!(!said.contains("The base (base) -"), "what is left out is not in the list of what restarts: {said}");
    }

    /// Rule 7: nothing is restarted by itself. Over every state of the run, it is agreed to only by the flag or
    /// by a yes somebody gave after they were shown the list.
    #[test]
    fn nothing_is_restarted_without_a_yes() {
        for state in 0..16u8 {
            let [elevated, given, can_be_asked, yes] = [1, 2, 4, 8].map(|bit| state & bit != 0);
            let (shown, asked) = (std::cell::Cell::new(false), std::cell::Cell::new(false));
            let settled = Consent { elevated, given, can_be_asked }.settle(
                || shown.set(true),
                || {
                    assert!(shown.get(), "asked before the list was shown");
                    asked.set(true);
                    yes
                },
            );
            assert_eq!(settled.is_ok(), elevated && (given || (can_be_asked && yes)), "{elevated} {given} {can_be_asked} {yes}");
            assert_eq!(asked.get(), elevated && !given && can_be_asked);
        }
        for (typed, agrees) in [("y\r\n", true), (" YES ", true), ("", false), ("\n", false), ("n", false), ("yes please", false)] {
            assert_eq!(is_yes(typed), agrees, "{typed:?}");
        }
    }

    #[test]
    fn a_refusal_says_whose_fault_it_is_and_that_nothing_was_stopped() {
        let barred = Service { barred: Some(chrono_mech::services::Barred::Disabled), ..service("server", &["db"], State::Running) };
        let installed = Installed::new([service("db", &[], State::Running), barred]);
        let why = Plan::for_services(&installed, &["db".into()], None).expect_err("the server cannot go in");
        let refused = refusal(&why);
        let said = &refused.said;
        assert!(said.contains("The server") && said.contains("goes in with db") && said.contains("No service was stopped"), "{said}");
        assert_eq!(
            (refused.code, refused.key, refused.detail.as_deref(), refused.goes_in_with.as_deref()),
            (2, "service.disabled", Some("The server"), Some("db"))
        );
    }

    fn news(news: ServiceNews, waited_ms: Option<u64>, reason: Option<(&str, &str)>) -> Event {
        Event::Service {
            v: 1,
            name: "db".into(),
            title: "The database".into(),
            news,
            pid: None,
            late_ms: None,
            waited_ms,
            reason_key: reason.map(|(key, _)| key.to_string()),
            detail: reason.map(|(_, detail)| detail.to_string()),
        }
    }

    #[test]
    fn a_step_is_shown_as_it_goes_and_only_what_came_of_it_is_reported() {
        assert_eq!(progress_line(&news(ServiceNews::Stopping, None, None)).as_deref(), Some("chrono: stopping The database (db)"));
        assert_eq!(progress_line(&news(ServiceNews::Stopping, Some(12_400), None)).as_deref(), Some("chrono: still stopping The database (db), 12 s"));
        assert_eq!(news_line(&news(ServiceNews::Stopping, None, None)), None);
        let failed = news_line(&news(ServiceNews::NotStarted, None, Some(("service.ended", "1067")))).expect("news");
        assert!(failed.contains("could NOT be started again") && failed.contains("(1067)"), "{failed}");
        let newer = news_line(&news(ServiceNews::Failed, None, Some(("service.from_a_newer_core", "x")))).expect("news");
        assert!(newer.contains("service.from_a_newer_core"), "a key this version does not know is shown as it came: {newer}");
    }

    proptest! {
        /// Whatever is typed as the name of a service, the flags are taken or refused with words.
        #[test]
        fn any_name_is_taken_as_it_is_or_refused(name in "\\PC{0,40}") {
            match parsed(&["--service", &name]) {
                Ok(ra) => prop_assert_eq!(&ra.services, &[name]),
                Err(why) => {
                    prop_assert!(name.trim().is_empty() || name.starts_with("--"), "{:?}: {}", name, why);
                    prop_assert!(why.contains("--service"));
                }
            }
        }
    }
}
