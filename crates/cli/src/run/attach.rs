//! `--attach`: which running program is meant, by its process number or by the name of its file.

use chrono_proto::{PowerShellChoice, RunningTarget};

use super::args::{EngineFlags, RunArgs};
use crate::zone::session_zone_default;

/// How many programs of one name a refusal lists. More than that is a list nobody reads on a terminal.
const LISTED: usize = 20;

/// Find the program `--attach` names and put it among the arguments as the target: its file, which the run
/// is described by, and the process with the time it was created, so the session is put on this very one. The
/// exit code and the words come back when there is no such program, or more than one.
pub(super) fn find_target(ra: &mut RunArgs) -> Result<(), (i32, String)> {
    let Some(said) = ra.attach.as_deref() else {
        return Ok(());
    };
    let pid = match process_number(said) {
        Some(pid) => pid,
        None => the_one(said, &chrono_mech::programs_named(said).map_err(|why| (3, why))?)?,
    };
    let name = chrono_mech::program_name(pid).map_err(|why| (3, why))?;
    let name = name.ok_or_else(|| (2, format!("no program is running under process number {pid}")))?;
    ra.target = path_of(pid).unwrap_or(name);
    ra.running = Some(RunningTarget { pid, created: chrono_mech::process_created_at(pid) });
    Ok(())
}

/// The process number in what was typed, when it is one. A file name can be made of digits alone, and is
/// then written with its `.exe`.
fn process_number(said: &str) -> Option<u32> {
    chronomock::is_ascii_digits(said).then(|| said.parse().ok()).flatten()
}

/// The one program of the name `said`, or what to say when that is not one.
fn the_one(said: &str, pids: &[u32]) -> Result<u32, (i32, String)> {
    match pids {
        [] => Err((2, format!("no program named '{said}' is running"))),
        &[pid] => Ok(pid),
        several => {
            let mut lines = vec![format!("{} running programs are named '{said}' - pass the process number of the one you mean:", several.len())];
            lines.extend(several.iter().take(LISTED).map(|&pid| described(pid)));
            if several.len() > LISTED {
                lines.push(format!("  and {} more", several.len() - LISTED));
            }
            Err((1, lines.join("\n")))
        }
    }
}

/// One running program as the list of several shows it: its number, when it started, and its file.
fn described(pid: u32) -> String {
    let started = chrono_mech::process_created_at(pid)
        .and_then(|created| i64::try_from(created).ok())
        .map(|created| chronomock::filetime_utc_to_wall(created, session_zone_default(None)));
    let started = started.map_or_else(|| "started at a time Windows does not say".to_string(), |at| format!("started {at}"));
    format!("  {pid}  {started}  {}", path_of(pid).unwrap_or_default())
}

fn path_of(pid: u32) -> Option<String> {
    chrono_mech::process_image_path(pid).map(|path| path.display().to_string())
}

/// What `--attach` cannot stand with: a program to start, and everything that says how one is started. Each
/// would do nothing, and a flag that does nothing without a word is a mistake left standing (rule 6).
pub(super) fn check_flags(
    target: Option<&str>,
    has_args: bool,
    has_cwd: bool,
    engine: EngineFlags,
    powershell: PowerShellChoice,
    allow_script: bool,
) -> Result<(), String> {
    if let Some(target) = target {
        return Err(format!("--attach takes a program that is running already, so there is none to start - leave out '{target}'"));
    }
    let given = [
        (has_args, "--args"),
        (has_cwd, "--cwd"),
        (engine.elevated_embedded, "--elevated-embedded"),
        (!engine.gecko_sandbox, "--no-gecko-sandbox"),
        (powershell != PowerShellChoice::Auto, "--powershell"),
        (allow_script, "--allow-script"),
    ];
    match given.iter().find(|(on, _)| *on) {
        Some((_, flag)) => Err(format!("{flag} says how a program is started, and --attach takes one that is running already")),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run::args::parse_run_args;
    use proptest::prelude::*;

    fn parsed(words: &[&str]) -> Result<RunArgs, String> {
        parse_run_args(&words.iter().map(|word| word.to_string()).collect::<Vec<_>>())
    }

    /// The flag takes the place of the program to start, and is refused beside one and beside every flag
    /// about starting one. The moment and the speed go with it as with any run.
    #[test]
    fn attach_stands_in_the_place_of_a_program_to_start() {
        let ra = parsed(&["--attach", "4321", "--at", "2030-01-01T00:00:00", "--mode", "x60"]).expect("a run on a running program");
        assert_eq!(ra.attach.as_deref(), Some("4321"));
        assert!(ra.target.is_empty() && ra.running.is_none(), "which one is meant is looked up later");
        let refused: [&[&str]; 7] = [
            &["app.exe", "--attach", "4321"],
            &["--attach", "4321", "--args", "--x"],
            &["--attach", "4321", "--cwd", "C:/work"],
            &["--attach", "4321", "--elevated-embedded"],
            &["--attach", "4321", "--no-gecko-sandbox"],
            &["--attach", "4321", "--powershell", "7"],
            &["--attach", "4321", "--allow-script"],
        ];
        for words in refused {
            let why = parsed(words).err().unwrap_or_else(|| panic!("{words:?} was taken"));
            assert!(why.contains("--attach"), "{words:?}: {why}");
        }
        assert!(parsed(&["--attach"]).is_err(), "the flag needs its value");
        assert!(parsed(&["--attach", "1", "--attach", "2"]).is_err(), "one session, one program");
        assert!(parsed(&["app.exe"]).expect("a plain run").attach.is_none());
    }

    #[test]
    fn a_number_is_a_process_and_anything_else_a_name() {
        assert_eq!(process_number("4321"), Some(4321));
        for name in ["", "server", "4321.exe", "+4321", "-1", " 4321", "\u{0664}\u{0663}", "99999999999"] {
            assert_eq!(process_number(name), None, "{name:?}");
        }
    }

    #[test]
    fn no_program_and_several_of_one_name_are_said_apart() {
        assert_eq!(the_one("server", &[7]), Ok(7));
        let (code, none) = the_one("server", &[]).unwrap_err();
        assert_eq!((code, none.as_str()), (2, "no program named 'server' is running"));
        let many: Vec<u32> = (0..LISTED as u32 + 3).map(|n| u32::MAX - n).collect();
        let (code, several) = the_one("server", &many).unwrap_err();
        assert_eq!(code, 1);
        assert_eq!(several.lines().count(), LISTED + 2, "{several}");
        assert!(several.ends_with("and 3 more"), "{several}");
    }

    /// This very process, by its number: its file and its creation time, which name it for good.
    #[test]
    fn a_running_program_is_found_with_its_file_and_the_time_it_was_created() {
        let me = std::process::id();
        let mut ra = parsed(&["--attach", &me.to_string()]).expect("a run");
        find_target(&mut ra).expect("this process is running");
        assert_eq!(ra.running, Some(RunningTarget { pid: me, created: chrono_mech::process_created_at(me) }));
        assert!(ra.running.is_some_and(|running| running.created.is_some()));
        let own = std::env::current_exe().expect("this test's own file");
        assert_eq!(std::path::Path::new(&ra.target).file_name(), own.file_name());
    }

    proptest! {
        /// Whatever is typed is a program found, or a refusal with words and a code of its own - never a panic,
        /// and never a program for a name nothing runs under.
        #[test]
        fn whatever_is_typed_is_found_or_refused_in_words(said in "[^\u{0}]{0,40}") {
            let mut ra = parsed(&["--attach", "1"]).expect("a run");
            ra.attach = Some(said.clone());
            match find_target(&mut ra) {
                Ok(()) => prop_assert!(ra.running.is_some() && !ra.target.is_empty()),
                Err((code, why)) => prop_assert!([1, 2, 3].contains(&code) && !why.is_empty()),
            }
        }
    }
}
