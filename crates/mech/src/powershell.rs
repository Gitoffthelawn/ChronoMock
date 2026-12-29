//! Starting a PowerShell script as a target (ADR-32).
//!
//! Windows has no way to start a `.ps1` itself: `CreateProcessW` refuses it as something that is not a
//! program, and Explorer starts `powershell.exe -File "<script>"`. So does this, with the interpreter
//! named by its full path. What follows `-File` reaches the script as literal strings, and PowerShell
//! reads its line by the rule of the C runtime, so the arguments are quoted the way they are for any
//! program (measured with a space, an empty argument, `50%` and `a&b`, both versions, 2026-12-22).
//!
//! Two PowerShells live side by side. Windows PowerShell 5.1 is part of Windows and is the one Explorer
//! starts, so it is the default. PowerShell 7 is installed separately, in its own folder or as a package
//! from the Store, which leaves only an alias in a folder on `PATH`.
//!
//! The profile is not skipped (`-NoProfile`), for the reason a batch script keeps its AutoRun commands
//! (ADR-15): the script runs in the setting it has when started any other way.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use crate::batch::user_path;
use crate::folders::system_folder;
use crate::environment::EnvChange;
use crate::quoting::{quote_arg, quote_path};

/// The variable both versions find their modules through.
const MODULE_PATH: &str = "PSModulePath";

/// The program file of PowerShell 7 and later.
const SEVEN_EXE: &str = "pwsh.exe";

/// Which PowerShell runs a script.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PowerShell {
    /// Windows PowerShell 5.1, a part of Windows.
    #[default]
    Windows,
    /// PowerShell 7, installed separately.
    Seven,
}

/// How a script is started, for a target that is one. A target that is a program ignores it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScriptStart {
    /// The PowerShell that runs a `.ps1`.
    pub powershell: PowerShell,
    /// Start a `.ps1` past the execution policy, for this one process. A policy set by Group Policy
    /// still wins over it.
    pub bypass_policy: bool,
    /// Leave the interpreter's window open once the script has ended, for a `.ps1` and a batch script
    /// alike. Only makes sense with a console of the target's own.
    pub keep_window: bool,
}

/// Whether this is a PowerShell script: a `.ps1`, in any case.
pub fn is_powershell_script(path: &Path) -> bool {
    path.extension().and_then(OsStr::to_str).is_some_and(|e| e.eq_ignore_ascii_case("ps1"))
}

/// The program of the PowerShell asked for, or `None` when this computer has none that was found.
///
/// Windows PowerShell is named in the system folder, whose bitness is this process's own, and is not
/// looked for: it comes with Windows, and a launch that fails says so. PowerShell 7 is looked for in the
/// folder its installer uses and then along `PATH`, absolute folders only, so a `pwsh.exe` planted in
/// the working folder is never the one that runs.
pub fn powershell_program(which: PowerShell) -> Option<PathBuf> {
    match which {
        PowerShell::Windows => system_folder().ok().map(|dir| Path::new(&dir).join(r"WindowsPowerShell\v1.0\powershell.exe")),
        PowerShell::Seven => seven_in(seven_folders(|name| std::env::var_os(name))),
    }
}

/// The folders PowerShell 7 is looked for in, in order. `ProgramW6432` is the 64-bit `Program Files`
/// also for a 32-bit process, where `ProgramFiles` names the other one.
fn seven_folders(variable: impl Fn(&str) -> Option<std::ffi::OsString>) -> Vec<PathBuf> {
    let installed = ["ProgramW6432", "ProgramFiles"]
        .into_iter()
        .filter_map(&variable)
        .map(|root| Path::new(&root).join(r"PowerShell\7"));
    let on_path = variable("PATH").map(|path| std::env::split_paths(&path).collect::<Vec<_>>()).unwrap_or_default();
    installed.chain(on_path).filter(|dir| dir.is_absolute()).collect()
}

/// The first `pwsh.exe` in `folders`. Asked for without following links: the alias a Store package leaves
/// is a link of a kind that cannot be followed as a file, and it starts all the same (measured).
fn seven_in(folders: Vec<PathBuf>) -> Option<PathBuf> {
    folders
        .into_iter()
        .map(|dir| dir.join(SEVEN_EXE))
        .find(|exe| std::fs::symlink_metadata(exe).is_ok_and(|found| !found.is_dir()))
}

/// The application and the command line that start `script` through PowerShell.
pub(crate) fn powershell_line(script: &str, args: &[String], start: ScriptStart) -> Result<(String, String), String> {
    let program = powershell_program(start.powershell)
        .ok_or_else(|| "PowerShell 7 (pwsh.exe) was not found on this computer".to_string())?;
    let script = user_path(script)?;
    let name = program.file_name().unwrap_or_default().to_string_lossy().into_owned();
    Ok((program.to_string_lossy().into_owned(), script_line(&name, &script, args, start)))
}

/// The line itself. `-File` comes last, because everything after it belongs to the script. `-NoLogo`
/// keeps the banner out of a window that is left open, and changes nothing otherwise.
fn script_line(program: &str, script: &str, args: &[String], start: ScriptStart) -> String {
    let mut line = format!("{program} -NoLogo");
    if start.keep_window {
        line.push_str(" -NoExit");
    }
    if start.bypass_policy {
        line.push_str(" -ExecutionPolicy Bypass");
    }
    line.push_str(" -File ");
    line.push_str(&quote_path(script));
    for arg in args {
        line.push(' ');
        line.push_str(&quote_arg(arg));
    }
    line
}

/// What a script's own PowerShell needs changed in the environment it inherits: Windows PowerShell must
/// not get the module folders of PowerShell 7.
///
/// Started from a PowerShell 7 terminal, this process inherits a module path that names them first, and
/// Windows PowerShell then finds modules it cannot load in place of its own: `Get-FileHash` and
/// `Get-ExecutionPolicy` were "not recognized" (measured 2026-12-22). PowerShell 7 takes those folders
/// out when it starts Windows PowerShell itself, and here it does not start it. Every other folder stays,
/// the tester's own among them.
pub(crate) fn module_path_change(start: ScriptStart) -> Option<EnvChange> {
    if start.powershell != PowerShell::Windows {
        return None;
    }
    let own = std::env::var(MODULE_PATH).ok()?;
    let kept = without_seven(&own, |dir| std::fs::symlink_metadata(dir.join(SEVEN_EXE)).is_ok())?;
    Some(if kept.is_empty() {
        // Windows PowerShell builds its own from nothing, the way it does for a new terminal.
        EnvChange::Remove(MODULE_PATH.to_string())
    } else {
        EnvChange::Set(MODULE_PATH.to_string(), kept)
    })
}

/// `module_path` without the folders of PowerShell 7, or `None` when it holds none. They are the two
/// named `PowerShell\Modules`, the user's and the computer's, and the `Modules` folder beside the program
/// itself, which `holds_program` knows by the program.
fn without_seven(module_path: &str, holds_program: impl Fn(&Path) -> bool) -> Option<String> {
    let of_seven = |entry: &str| {
        let folder = Path::new(entry.trim_end_matches(['\\', '/']));
        let Some(parent) = folder.parent() else { return false };
        let named = |path: &Path, name: &str| path.file_name().is_some_and(|n| n.eq_ignore_ascii_case(name));
        named(folder, "Modules") && (named(parent, "PowerShell") || holds_program(parent))
    };
    let entries: Vec<&str> = module_path.split(';').filter(|entry| !entry.trim().is_empty()).collect();
    let kept: Vec<&str> = entries.iter().copied().filter(|entry| !of_seven(entry)).collect();
    (kept.len() < entries.len()).then(|| kept.join(";"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start(powershell: PowerShell, bypass_policy: bool, keep_window: bool) -> ScriptStart {
        ScriptStart { powershell, bypass_policy, keep_window }
    }

    #[test]
    fn a_powershell_script_is_known_by_its_extension_in_any_case() {
        for yes in ["run.ps1", "RUN.PS1", r"C:\a b\x.Ps1", "x.bat.ps1"] {
            assert!(is_powershell_script(Path::new(yes)), "{yes}");
        }
        for no in ["app.exe", "ps1", "run.ps1.exe", "run.psm1", "run.ps1x", "run.bat"] {
            assert!(!is_powershell_script(Path::new(no)), "{no}");
        }
    }

    /// The whole line, with each option alone and both together. `-File` is last whatever is asked for:
    /// an option after it would be handed to the script.
    #[test]
    fn the_script_and_its_arguments_come_after_every_option() {
        let args: Vec<String> = ["one a", "a&b", "", "50%"].map(String::from).to_vec();
        let line = |s| script_line("powershell.exe", r"C:\R&D [1]\it.ps1", &args, s);
        let tail = r#" -File "C:\R&D [1]\it.ps1" "one a" a&b "" 50%"#;
        for (bypass, keep, options) in [
            (false, false, ""),
            (true, false, " -ExecutionPolicy Bypass"),
            (false, true, " -NoExit"),
            (true, true, " -NoExit -ExecutionPolicy Bypass"),
        ] {
            assert_eq!(line(start(PowerShell::Windows, bypass, keep)), format!("powershell.exe -NoLogo{options}{tail}"));
        }
    }

    /// The script is named by an absolute path, whatever it was given as: a relative one would be looked
    /// for in the target's working folder, and neither PowerShell takes a verbatim one (measured).
    #[test]
    fn the_script_is_named_absolutely_and_without_a_verbatim_prefix() {
        let line = |script: &str| powershell_line(script, &[], ScriptStart::default()).expect("a line").1;
        assert!(line(r"\\?\C:\x\it.ps1").ends_with(r#"-File "C:\x\it.ps1""#), "{}", line(r"\\?\C:\x\it.ps1"));
        let here = std::env::current_dir().expect("a folder").join("it.ps1");
        assert!(line("it.ps1").ends_with(&format!("-File \"{}\"", here.display())), "{}", line("it.ps1"));
    }

    /// Windows PowerShell is named in the system folder and is really there, so a lookup that named
    /// another place would show here.
    #[test]
    fn windows_powershell_is_the_one_in_the_system_folder() {
        let program = powershell_program(PowerShell::Windows).expect("part of Windows");
        assert!(program.is_file(), "{}", program.display());
        assert!(program.is_absolute());
    }

    #[test]
    fn powershell_7_is_looked_for_where_it_is_installed_and_then_along_the_path() {
        let folders = seven_folders(|name| {
            Some(match name {
                "ProgramW6432" => r"C:\Program Files".into(),
                "ProgramFiles" => r"C:\Program Files (x86)".into(),
                _ => r".;C:\first;tools;C:\second".into(),
            })
        });
        let expected = [r"C:\Program Files\PowerShell\7", r"C:\Program Files (x86)\PowerShell\7", r"C:\first", r"C:\second"];
        assert_eq!(folders, expected.map(PathBuf::from), "a relative folder is where a planted program would be found");
        assert!(seven_folders(|_| None).is_empty());
    }

    /// The first folder that holds the program is taken, and a folder of that name is not a program.
    #[test]
    fn powershell_7_is_the_first_program_found() {
        let dir = std::env::temp_dir().join(format!("chrono-pwsh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (empty, folder, first, second) = (dir.join("empty"), dir.join("folder"), dir.join("first"), dir.join("second"));
        std::fs::create_dir_all(&empty).expect("a folder");
        std::fs::create_dir_all(folder.join(SEVEN_EXE)).expect("a folder named like the program");
        for with in [&first, &second] {
            std::fs::create_dir_all(with).expect("a folder");
            std::fs::write(with.join(SEVEN_EXE), "").expect("a program");
        }
        let found = seven_in(vec![empty.clone(), folder.clone(), first.clone(), second]);
        assert_eq!(found, Some(first.join(SEVEN_EXE)));
        assert_eq!(seven_in(vec![empty, folder]), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The path this process had under a PowerShell 7 terminal, and what Windows PowerShell was measured
    /// to work with.
    #[test]
    fn windows_powershell_does_not_inherit_the_modules_of_powershell_7() {
        let package = r"c:\program files\windowsapps\microsoft.powershell_7.7.1.0_x64__8wekyb3d8bbwe";
        let own = [
            r"D:\home\Documents\PowerShell\Modules",
            r"C:\Program Files\PowerShell\Modules",
            &format!(r"{package}\Modules"),
            r"C:\Program Files\WindowsPowerShell\Modules",
            r"D:\team\Modules",
            r"C:\WINDOWS\system32\WindowsPowerShell\v1.0\Modules",
        ]
        .join(";");
        let kept = without_seven(&own, |dir| dir == Path::new(package));
        assert_eq!(
            kept.as_deref(),
            Some(r"C:\Program Files\WindowsPowerShell\Modules;D:\team\Modules;C:\WINDOWS\system32\WindowsPowerShell\v1.0\Modules")
        );
        // Nothing of PowerShell 7 in it: the variable is handed on untouched.
        assert_eq!(without_seven(kept.as_deref().unwrap_or_default(), |_| false), None);
        // Nothing but PowerShell 7 in it.
        assert_eq!(without_seven(r"C:\Program Files\PowerShell\Modules\", |_| false).as_deref(), Some(""));
    }

    #[test]
    fn powershell_7_keeps_the_module_path_it_is_given() {
        assert_eq!(module_path_change(start(PowerShell::Seven, false, false)), None);
    }

    mod properties {
        use super::super::*;
        use crate::search::{argument, arguments_of};
        use proptest::prelude::*;
        use proptest::sample::select;

        fn start() -> impl Strategy<Value = ScriptStart> {
            (select(vec![PowerShell::Windows, PowerShell::Seven]), any::<[bool; 2]>())
                .prop_map(|(powershell, [bypass_policy, keep_window])| ScriptStart { powershell, bypass_policy, keep_window })
        }

        /// One folder of a module path, and whether it belongs to PowerShell 7. `Seven` below is the
        /// folder that holds its program.
        fn folder() -> impl Strategy<Value = (&'static str, bool)> {
            select(vec![
                (r"D:\home\Documents\PowerShell\Modules", true),
                (r"C:\Program Files\POWERSHELL\modules\", true),
                (r"D:\Seven\Modules", true),
                (r"D:\home\Documents\WindowsPowerShell\Modules", false),
                (r"C:\WINDOWS\system32\WindowsPowerShell\v1.0\Modules\", false),
                (r"D:\PowerShell\Modules\own", false),
                (r"D:\own modules", false),
                (r"D:\PowerShell", false),
                ("Modules", false),
            ])
        }

        proptest! {
            /// A script is given the arguments that were typed for it, and PowerShell the options of the
            /// session and no other: an argument that looks like an option stays the script's.
            #[test]
            fn a_script_is_given_its_arguments_as_they_were_typed(
                start in start(),
                name in "[A-Za-z0-9 &%()\\[\\]'$-]{0,12}",
                args in proptest::collection::vec(argument(), 0..5),
            ) {
                let script = format!(r"C:\zq\{name}.ps1");
                let line = script_line("powershell.exe", &script, &args, start);
                let mut given = vec!["powershell.exe", "-NoLogo"];
                if start.keep_window {
                    given.push("-NoExit");
                }
                if start.bypass_policy {
                    given.extend(["-ExecutionPolicy", "Bypass"]);
                }
                given.extend(["-File", &script]);
                given.extend(args.iter().map(String::as_str));
                prop_assert_eq!(arguments_of(&line), given, "{}", line);
            }

            /// Only the folders of PowerShell 7 leave the module path. Every other one stays, in its place
            /// and as it was written.
            #[test]
            fn a_module_path_loses_the_folders_of_powershell_7_and_nothing_else(
                folders in proptest::collection::vec(folder(), 0..6),
            ) {
                let path = folders.iter().map(|(folder, _)| *folder).collect::<Vec<_>>().join(";");
                let own: Vec<&str> = folders.iter().filter(|(_, seven)| !seven).map(|(folder, _)| *folder).collect();
                let kept = without_seven(&path, |dir| dir == Path::new(r"D:\Seven"));
                let owed = (own.len() < folders.len()).then(|| own.join(";"));
                prop_assert_eq!(kept, owed, "{}", path);
            }
        }
    }
}
