//! `chrono services`: the Windows services of this computer, and which of them a session can take (ADR-40).

use chrono_mech::services::{Barred, Installed, Service, State};

use crate::describe::describe_service;
use crate::output::{diag, out, outln, Stream};
use crate::run::services::named;
use crate::service_keys::{barred_key, not_done};

/// The schema of the list as JSON (rule 17: its keys are public names).
const SCHEMA: &str = "chronomock.services/1";

#[derive(Debug, Default, PartialEq, Eq)]
struct Asked {
    /// Part of a name to look for. Without one the parts of Windows are left out.
    filter: Option<String>,
    json: bool,
}

fn parse(args: &[String]) -> Result<Asked, String> {
    let mut asked = Asked::default();
    for arg in args {
        match arg.as_str() {
            "--json" => asked.json = true,
            flag if flag.starts_with("--") => return Err(format!("unknown flag '{flag}'")),
            word if asked.filter.is_none() => asked.filter = Some(word.trim().to_string()),
            word => return Err(format!("unexpected argument '{word}' - put a name with spaces in quotation marks")),
        }
    }
    asked.filter = asked.filter.filter(|word| !word.is_empty());
    Ok(asked)
}

/// `chrono services [part of a name] [--json]`. Exit 0 when the services could be read, whatever the list
/// holds, 1 for a bad argument and 3 when Windows did not give them.
pub(crate) fn services_run(args: &[String]) -> i32 {
    let asked = match parse(args) {
        Ok(asked) => asked,
        Err(why) => {
            diag!("chrono services: {why}");
            crate::cli::print_services_usage(Stream::Err);
            return 1;
        }
    };
    let installed = match crate::services::installed() {
        Ok(installed) => installed,
        Err(why) => {
            let (key, detail) = not_done(&why);
            diag!("chrono services: {} {}", describe_service(key), detail.unwrap_or_default());
            return 3;
        }
    };
    let (listed, left_out) = listed(&installed, asked.filter.as_deref());
    if asked.json {
        outln!("{}", as_json(&listed));
    } else {
        out!("{}", as_text(&listed, left_out, asked.filter.as_deref()));
    }
    0
}

/// The services to list, by the name people see, and how many parts of Windows were left out.
fn listed<'a>(installed: &'a Installed, filter: Option<&str>) -> (Vec<&'a Service>, usize) {
    let filter = filter.map(str::to_lowercase);
    let holds = |text: &str, part: &str| text.to_lowercase().contains(part);
    let (mut listed, left_out): (Vec<&Service>, Vec<&Service>) = installed
        .iter()
        .filter(|service| filter.as_deref().is_none_or(|part| holds(&service.name, part) || holds(&service.title, part)))
        .partition(|service| filter.is_some() || !matches!(service.barred, Some(Barred::PartOfWindows | Barred::Driver)));
    listed.sort_by_key(|service| (service.title.to_lowercase(), service.name.to_lowercase()));
    (listed, left_out.len())
}

fn state_word(state: State) -> &'static str {
    match state {
        State::Stopped => "stopped",
        State::Running => "running",
        State::Paused => "paused",
        State::Changing => "changing",
    }
}

fn as_text(listed: &[&Service], left_out: usize, filter: Option<&str>) -> String {
    let mut text = String::from("Chrono Mock - Windows services\n");
    for service in listed {
        text.push_str(&format!("\n  {}\n      {}", named(&service.title, &service.name), state_word(service.state)));
        if !service.needs.is_empty() {
            text.push_str(&format!(", needs {}", service.needs.join(", ")));
        }
        text.push('\n');
        if let Some(barred) = service.cannot_go_in() {
            text.push_str(&format!("      cannot be in a session: {}\n", describe_service(barred_key(barred))));
        }
    }
    text.push('\n');
    match (listed.is_empty(), filter) {
        (true, Some(part)) => text.push_str(&format!("No service has '{part}' in its name.\n")),
        (true, None) => text.push_str("No service here comes from anything but Windows.\n"),
        (false, _) => text.push_str("The name in brackets is the one --service takes.\n"),
    }
    if left_out > 0 {
        text.push_str(&format!(
            "{left_out} services and drivers of Windows are not listed, because they stay on the real clock. Add part of a name to look for one.\n"
        ));
    }
    text
}

#[derive(serde::Serialize)]
struct ListJson<'a> {
    schema: &'static str,
    services: Vec<ServiceJson<'a>>,
}

#[derive(serde::Serialize)]
struct ServiceJson<'a> {
    /// The name `--service` takes.
    name: &'a str,
    title: &'a str,
    /// `stopped` / `running` / `paused` / `changing`.
    state: &'static str,
    /// The file of its program, or null when Windows does not say.
    program: Option<String>,
    needs: &'a [String],
    /// The key of why a session cannot take it now, or null when it can.
    refusal_key: Option<&'static str>,
}

fn as_json(listed: &[&Service]) -> String {
    let services = listed
        .iter()
        .map(|service| ServiceJson {
            name: &service.name,
            title: &service.title,
            state: state_word(service.state),
            program: service.program.as_ref().map(|program| program.display().to_string()),
            needs: &service.needs,
            refusal_key: service.cannot_go_in().map(barred_key),
        })
        .collect();
    serde_json::to_string(&ListJson { schema: SCHEMA, services }).unwrap_or_else(|_| format!("{{\"schema\":\"{SCHEMA}\"}}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn service(name: &str, title: &str, barred: Option<Barred>) -> Service {
        Service {
            name: name.into(),
            title: title.into(),
            needs: vec!["RPCSS".into()],
            any_of: Vec::new(),
            state: State::Running,
            machine: None,
            program: None,
            barred,
        }
    }

    fn some() -> Installed {
        Installed::new([
            service("srv", "My server", None),
            service("Spooler", "Print Spooler", Some(Barred::PartOfWindows)),
            service("disk", "Disk", Some(Barred::Driver)),
            service("old", "An old one", Some(Barred::Disabled)),
        ])
    }

    /// Without a word the list is of what a tester may have come for, with the reason beside one that cannot
    /// go in. A word finds everything, so nobody is left wondering why a service they see is not there.
    #[test]
    fn parts_of_windows_show_only_when_asked_for() {
        let installed = some();
        let (all, left_out) = listed(&installed, None);
        assert_eq!(all.iter().map(|service| service.name.as_str()).collect::<Vec<_>>(), ["old", "srv"]);
        assert_eq!(left_out, 2);
        let text = as_text(&all, left_out, None);
        assert!(text.contains("My server (srv)\n      running, needs RPCSS\n"), "{text}");
        assert!(text.contains("cannot be in a session: ") && text.contains("2 services and drivers"), "{text}");
        let (found, left_out) = listed(&installed, Some("SPOOL"));
        assert_eq!((found.len(), left_out), (1, 0));
        assert!(as_text(&[], 0, Some("nothing")).contains("No service has 'nothing'"));
    }

    #[test]
    fn the_json_gives_every_field_and_the_key_of_a_refusal() {
        let installed = some();
        let doc: serde_json::Value = serde_json::from_str(&as_json(&listed(&installed, None).0)).expect("a document");
        assert_eq!(doc["schema"], SCHEMA);
        assert_eq!(doc["services"][0]["refusal_key"], "service.disabled");
        assert_eq!(doc["services"][1]["name"], "srv");
        for field in ["title", "state", "program", "needs", "refusal_key"] {
            assert!(doc["services"][1].get(field).is_some(), "{field} is there even when it says nothing");
        }
    }

    #[test]
    fn the_arguments_are_one_word_and_json() {
        let said = |words: &[&str]| parse(&words.iter().map(|word| word.to_string()).collect::<Vec<_>>());
        assert_eq!(said(&[]), Ok(Asked::default()));
        assert_eq!(said(&["sql", "--json"]), Ok(Asked { filter: Some("sql".into()), json: true }));
        assert_eq!(said(&["  "]), Ok(Asked::default()));
        assert!(said(&["my", "server"]).is_err() && said(&["--all"]).is_err());
    }
}
