//! `chrono running`: the programs running on this computer, and which of them a session can join (ADR-40).

use std::path::Path;

use chrono_mech::{AttachRefusal, RunningProgram};

use crate::cdp::{escape_target_text, sanitise_target_text};
use crate::cli::Bitness;
use crate::describe::describe_error;
use crate::name_search::NameSearch;
use crate::output::{diag, out, outln, Stream};
use crate::zone::session_zone_default;

/// The schema of the list as JSON (rule 17: its keys are public names).
const SCHEMA: &str = "chronomock.running/1";

/// `chrono running [part of a name] [--json]`. Exit 0 when the programs could be read, whatever the list holds,
/// 1 for a bad argument and 3 when Windows did not give them.
pub(crate) fn running_run(args: &[String]) -> i32 {
    let search = match NameSearch::parse(args) {
        Ok(search) => search,
        Err(why) => {
            diag!("chrono running: {why}");
            crate::cli::print_running_usage(Stream::Err);
            return 1;
        }
    };
    let programs = match chrono_mech::running_programs() {
        Ok(programs) => programs,
        Err(why) => {
            diag!("chrono running: the running programs could not be read: {why}");
            return 3;
        }
    };
    let (listed, left_out) = listed(&programs, &search);
    if search.json {
        outln!("{}", as_json(&listed));
    } else {
        out!("{}", as_text(&listed, left_out, search.part()));
    }
    0
}

/// The programs to list, and how many of Windows were left out. The ones with a window come first, because that
/// is what a person sees of a program, and the names in order after that.
fn listed<'a>(programs: &'a [RunningProgram], search: &NameSearch) -> (Vec<&'a RunningProgram>, usize) {
    let everything = search.part().is_some();
    let (mut listed, left_out): (Vec<_>, Vec<_>) = programs
        .iter()
        .filter(|program| search.finds([program.name.as_str(), program.window.as_deref().unwrap_or_default()]))
        .partition(|program| everything || !is_of_windows(program));
    listed.sort_by_key(|program| (program.window.is_none(), program.name.to_lowercase(), program.pid));
    (listed, left_out.len())
}

/// What nobody comes for: what Windows runs for itself, and Chrono Mock.
fn is_of_windows(program: &RunningProgram) -> bool {
    program.of_windows
        || matches!(program.refusal, Some(AttachRefusal::Ours | AttachRefusal::PartOfWindows))
        // The core of Windows, which shows no file to anybody.
        || (program.file.is_none() && program.refusal == Some(AttachRefusal::Protected))
}

/// When a program was started, on the clock of this computer.
fn started(program: &RunningProgram) -> Option<String> {
    let created = i64::try_from(program.created?).ok()?;
    Some(chronomock::filetime_utc_to_wall(created, session_zone_default(None)))
}

/// Why a session cannot join a program, as the key a client gets.
fn refusal_key(program: &RunningProgram) -> Option<&'static str> {
    let is_chromium = || program.file.as_deref().and_then(Path::to_str).is_some_and(crate::cdp::is_chromium_target);
    match program.refusal {
        Some(why) => Some(crate::attached::refusal(why).0),
        None => is_chromium().then_some(crate::attached::KEY_CHROMIUM),
    }
}

fn as_text(listed: &[&RunningProgram], left_out: usize, part: Option<&str>) -> String {
    let mut text = String::from("Chrono Mock - running programs\n");
    for program in listed {
        // A program says in its title whatever it likes, and this goes to a terminal.
        let name = sanitise_target_text(&program.name);
        let shown = program.window.as_deref().map(sanitise_target_text);
        text.push_str(&format!("\n  {}\n      process {}", shown.as_ref().unwrap_or(&name), program.pid));
        if shown.is_some() {
            text.push_str(&format!(", {name}"));
        }
        if let Some(at) = started(program) {
            text.push_str(&format!(", started {at}"));
        }
        text.push('\n');
        if let Some(file) = &program.file {
            text.push_str(&format!("      {}\n", escape_target_text(&file.display().to_string())));
        }
        if let Some(key) = refusal_key(program) {
            text.push_str(&format!("      cannot join a session: {}\n", describe_error(key)));
        }
    }
    text.push('\n');
    match (listed.is_empty(), part) {
        (true, Some(part)) => text.push_str(&format!("No running program has '{part}' in its name or in the title of its window.\n")),
        (true, None) => text.push_str("No program is running here but those of Windows.\n"),
        (false, _) => text.push_str("The process number is the one --attach takes. Of a program that runs in several processes, the first one is listed.\n"),
    }
    if left_out > 0 {
        text.push_str(&format!("{left_out} programs of Windows are not listed. Add part of a name to look for one.\n"));
    }
    text
}

#[derive(serde::Serialize)]
struct ListJson<'a> {
    schema: &'static str,
    programs: Vec<ProgramJson<'a>>,
}

#[derive(serde::Serialize)]
struct ProgramJson<'a> {
    pid: u32,
    /// When it was created, as a FILETIME in digits. Text, because a reader whose numbers are doubles would
    /// round it, and a rounded one names no process.
    created: Option<String>,
    /// The same on the clock of this computer, for a person to read.
    started: Option<String>,
    name: &'a str,
    /// The title of its window, or null when it shows none.
    window: Option<&'a str>,
    path: Option<String>,
    /// `x64` or `x86`, or null when Windows does not say or neither core is for it.
    bitness: Option<&'static str>,
    /// The key of why a session cannot join it, or null when nothing speaks against it yet.
    refusal_key: Option<&'static str>,
}

fn as_json(listed: &[&RunningProgram]) -> String {
    let programs = listed
        .iter()
        .map(|program| ProgramJson {
            pid: program.pid,
            created: program.created.map(|created| created.to_string()),
            started: started(program),
            name: &program.name,
            window: program.window.as_deref(),
            path: program.file.as_ref().map(|file| file.display().to_string()),
            bitness: program.machine.and_then(Bitness::of_machine).map(Bitness::label),
            refusal_key: refusal_key(program),
        })
        .collect();
    serde_json::to_string(&ListJson { schema: SCHEMA, programs }).unwrap_or_else(|_| format!("{{\"schema\":\"{SCHEMA}\"}}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::name_search::tests::asked;
    use crate::pe::MACHINE_I386;

    fn program(pid: u32, name: &str, window: Option<&str>) -> RunningProgram {
        RunningProgram {
            pid,
            created: Some(133_801_632_000_000_001),
            name: name.into(),
            file: Some(format!("C:/apps/{name}").into()),
            window: window.map(str::to_string),
            machine: Some(MACHINE_I386),
            of_windows: false,
            refusal: None,
        }
    }

    fn some() -> Vec<RunningProgram> {
        vec![
            program(8, "server.exe", None),
            RunningProgram { of_windows: true, ..program(4, "svchost.exe", None) },
            RunningProgram { refusal: Some(AttachRefusal::Packaged), ..program(12, "store.exe", Some("From the Store")) },
            program(16, "editor.exe", Some("Untitled")),
            RunningProgram { refusal: Some(AttachRefusal::Ours), ..program(20, "chrono.exe", None) },
        ]
    }

    /// What a person sees on the screen comes first. A program that cannot join stays on the list with its reason,
    /// so nobody is left wondering where it is, and one of Windows shows only when it is asked for.
    #[test]
    fn programs_with_a_window_come_first_and_those_of_windows_only_when_asked_for() {
        let programs = some();
        let (all, left_out) = listed(&programs, &asked(&[]));
        assert_eq!(all.iter().map(|program| program.pid).collect::<Vec<_>>(), [16, 12, 8]);
        assert_eq!(left_out, 2);
        let text = as_text(&all, left_out, None);
        assert!(text.contains("  Untitled\n      process 16, editor.exe, started 20"), "{text}");
        assert!(text.contains("cannot join a session: ") && text.contains("2 programs of Windows"), "{text}");
        for (word, found) in [("SVCHOST", 4), ("the store", 12)] {
            assert_eq!(listed(&programs, &asked(&[word])).0.iter().map(|program| program.pid).collect::<Vec<_>>(), [found]);
        }
        assert!(as_text(&[], 0, Some("nothing")).contains("No running program has 'nothing'"));
    }

    /// A program puts what it likes in the title of its window, a new line and an escape sequence too. The list
    /// is read on a terminal, so there it shows them as signs.
    #[test]
    fn a_title_cannot_add_a_line_to_the_list_or_command_the_terminal() {
        // The name of a file can hold what turns the text after it around.
        let turned = format!("C:/{}a{}b.exe", "long/".repeat(60), '\u{202e}');
        let programs = vec![RunningProgram { file: Some(turned.into()), ..program(8, "odd.exe", Some("All fine\n  Other\x1b[2J")) }];
        let text = as_text(&listed(&programs, &asked(&[])).0, 0, None);
        assert!(text.contains("All fine\\n  Other\\u{001b}[2J"), "{text}");
        assert!(text.contains("long/a\\u{202e}b.exe\n"), "a path is shown whole: {text}");
        assert!(!text.contains('\x1b') && !text.contains('\u{202e}'), "{text}");
    }

    /// The time a program was created goes out in digits, to the last one: it is what tells the program from
    /// another one that got its number.
    #[test]
    fn the_json_names_a_program_for_good_and_gives_every_field() {
        let programs = some();
        let doc: serde_json::Value = serde_json::from_str(&as_json(&listed(&programs, &asked(&[])).0)).expect("a document");
        assert_eq!(doc["schema"], SCHEMA);
        assert_eq!(doc["programs"][0]["created"], "133801632000000001");
        assert_eq!(doc["programs"][0]["bitness"], "x86");
        assert_eq!(doc["programs"][1]["refusal_key"], "attach.packaged");
        for field in ["pid", "started", "name", "window", "path", "refusal_key"] {
            assert!(doc["programs"][2].get(field).is_some(), "{field} is there even when it says nothing");
        }
    }
}
