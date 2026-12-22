//! A PowerShell script as the target (ADR-32): which PowerShell runs it, and whether Windows would let it
//! run at all.
//!
//! Both are asked before anything starts, by the core and by the dry run, through the same functions. A
//! script the execution policy blocks never runs, and PowerShell then exits 1 like a script that failed,
//! so a session that started it anyway would report a target that worked (untouchable rule 4). Only a
//! block that is certain is refused here. Everything else starts, and PowerShell speaks for itself.

use std::io::Read;
use std::path::{Path, PathBuf};

use chrono_mech::{is_batch_script, is_powershell_script, policy_in_force, ExecutionPolicy, PolicyInForce, PowerShell, ScriptStart};
use chrono_proto::{PowerShellChoice, TargetConsole, TargetSpec};

/// The execution policy blocks the script, and `--allow-script` starts it all the same.
pub(crate) const KEY_BLOCKED: &str = "target.script_blocked";

/// Group Policy blocks the script, which no option of a session changes.
pub(crate) const KEY_BLOCKED_BY_GROUP_POLICY: &str = "target.script_blocked_by_group_policy";

/// The script needs PowerShell 7, or the tester asked for it, and this computer has none.
pub(crate) const KEY_NO_POWERSHELL_7: &str = "target.powershell_missing";

/// `Start-Sleep` keeps its real length at every speed. It waits for an event, and those waits are left
/// alone because a timeout on a device or a network is one too (ADR-7). `Thread.Sleep` follows the speed:
/// at x10, 5 s took 0.5 s with it and 5.0 s with `Start-Sleep`, in both versions (measured 2026-12-22).
pub(crate) const KEY_START_SLEEP_REAL: &str = "runtime.powershell_start_sleep_real";

/// The most of a script that is read, far past any script a person writes. What a longer one says at its
/// end is then not known, so nothing is refused over its signature.
const MAX_SCRIPT_BYTES: u64 = 8 * 1024 * 1024;

/// The most read of the small files beside a script: the mark of a download, the settings of PowerShell 7.
const MAX_SMALL_FILE_BYTES: u64 = 64 * 1024;

/// How PowerShell 7 names the policy in its settings file.
const SEVEN_POLICY_SETTING: &str = "Microsoft.PowerShell:ExecutionPolicy";

/// What the settings file PowerShell 7 ships with says. An installation whose own file cannot be found
/// here is a package from the Store, reached through an alias, and nobody can change the file in it.
const SEVEN_SHIPPED_POLICY: &str = "RemoteSigned";

/// The first line of the block a signature is kept in.
const SIGNATURE_BLOCK: &str = "# SIG # Begin signature block";

/// The first zone whose files count as downloaded: 3 is the internet, 4 is restricted sites.
const FIRST_REMOTE_ZONE: u32 = 3;

/// Why the script runs in the PowerShell it runs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChosenBy {
    /// Nothing says otherwise, and Windows PowerShell is what Explorer runs a script in.
    Default,
    /// The script's own `#requires`.
    Script,
    /// The tester.
    Tester,
}

/// The PowerShell a script runs in: which, why, and its program when it was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Host {
    pub(crate) powershell: PowerShell,
    pub(crate) chosen_by: ChosenBy,
    pub(crate) program: Option<PathBuf>,
}

impl Host {
    /// The name a person knows it by.
    pub(crate) fn name(&self) -> &'static str {
        match self.powershell {
            PowerShell::Windows => "Windows PowerShell 5.1",
            PowerShell::Seven => "PowerShell 7",
        }
    }

    /// The word the wire and `--powershell` name it by.
    pub(crate) fn version(&self) -> &'static str {
        match self.powershell {
            PowerShell::Windows => "5",
            PowerShell::Seven => "7",
        }
    }
}

/// Why a script is not started: the protocol key, and the sentence for a person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Refusal {
    pub(crate) key: &'static str,
    pub(crate) said: String,
}

/// The PowerShell the target runs in, or `None` when the target is not a PowerShell script.
pub(crate) fn host(target: &TargetSpec) -> Option<Host> {
    let path = Path::new(&target.path);
    if !is_powershell_script(path) {
        return None;
    }
    let (powershell, chosen_by) = match target.powershell {
        PowerShellChoice::Five => (PowerShell::Windows, ChosenBy::Tester),
        PowerShellChoice::Seven => (PowerShell::Seven, ChosenBy::Tester),
        PowerShellChoice::Auto if Script::read(path).is_some_and(|script| crate::requires::asks_for_seven(&script.text)) => {
            (PowerShell::Seven, ChosenBy::Script)
        }
        PowerShellChoice::Auto => (PowerShell::Windows, ChosenBy::Default),
    };
    Some(Host { powershell, chosen_by, program: chrono_mech::powershell_program(powershell) })
}

/// How the launch starts the target when it is a script. The window is left open only when the target has
/// one of its own: in the caller's console the interpreter would go on reading what the caller types.
pub(crate) fn script_start(target: &TargetSpec) -> ScriptStart {
    ScriptStart {
        powershell: host(target).map(|host| host.powershell).unwrap_or_default(),
        bypass_policy: target.allow_script,
        keep_window: target.keep_window && target.console == TargetConsole::New,
    }
}

/// The file whose header says which bitness the target starts at: the program of PowerShell 7 for a
/// script it runs, which is installed at one bitness, else the target itself.
pub(crate) fn image_of(target: &TargetSpec) -> PathBuf {
    host(target)
        .filter(|host| host.powershell == PowerShell::Seven)
        .and_then(|host| host.program)
        .unwrap_or_else(|| PathBuf::from(&target.path))
}

/// What a session that speeds elapsed time up says beforehand about a PowerShell script.
pub(crate) fn warning(target: &Path, scale_duration: bool) -> Option<&'static str> {
    (scale_duration && is_powershell_script(target)).then_some(KEY_START_SLEEP_REAL)
}

/// Why this target would not run as a script, or `None` when it is not one or nothing certain stops it.
///
/// A script that is not there is refused for both kinds. Its interpreter would start, say that it cannot
/// find the file, and exit as if a script had failed, and the session reported a target that worked
/// (measured for a batch script 2026-12-22).
pub(crate) fn refusal(target: &TargetSpec) -> Option<Refusal> {
    let path = Path::new(&target.path);
    let unread = || Refusal {
        key: "target.launch_failed",
        said: format!("the script '{}' cannot be read, or there is no such file", target.path),
    };
    let Some(host) = host(target) else {
        return (is_batch_script(path) && !path.is_file()).then(unread);
    };
    let Some(program) = &host.program else {
        return Some(no_powershell_7(host.chosen_by));
    };
    let Some(script) = Script::read(path) else {
        return Some(unread());
    };
    let in_force = policy_in_force(host.powershell, seven_settings(&host, program));
    blocked(in_force, &script, target.allow_script, host.name())
}

fn no_powershell_7(chosen_by: ChosenBy) -> Refusal {
    let why = if chosen_by == ChosenBy::Script { "the script asks for PowerShell 7 in its #requires line" } else { "PowerShell 7 was asked for" };
    let way_out = if chosen_by == ChosenBy::Script { ", or pass --powershell 5 to try Windows PowerShell 5.1 all the same" } else { "" };
    Refusal {
        key: KEY_NO_POWERSHELL_7,
        said: format!("{why}, and pwsh.exe was found neither in its installation folder nor on PATH - install PowerShell 7{way_out}"),
    }
}

/// The refusal for a script under the policy in force, if the policy certainly blocks it.
fn blocked(in_force: PolicyInForce, script: &Script, allowed: bool, host: &str) -> Option<Refusal> {
    let what = match in_force.policy {
        ExecutionPolicy::Restricted => "which runs no scripts",
        ExecutionPolicy::AllSigned if script.unsigned() => "which runs only signed scripts, and this one is not signed",
        ExecutionPolicy::RemoteSigned if script.unsigned() && script.downloaded => {
            "which runs a script downloaded from the internet only when it is signed, and this one is marked as downloaded and is not signed"
        }
        _ => return None,
    };
    let policy = in_force.policy.name();
    if in_force.by_group_policy {
        let said = format!("Group Policy sets the execution policy of {host} to {policy}, {what}. Nothing here can change that - ask whoever manages this computer");
        return Some(Refusal { key: KEY_BLOCKED_BY_GROUP_POLICY, said });
    }
    (!allowed).then(|| Refusal {
        key: KEY_BLOCKED,
        said: format!("the execution policy of {host} is {policy}, {what}. Pass --allow-script to start it in this session all the same - that changes no setting of this computer"),
    })
}

/// The policy as the two settings files of PowerShell 7 give it, the user's first. Nothing for Windows
/// PowerShell, which keeps its own in the registry.
fn seven_settings(host: &Host, program: &Path) -> [Option<String>; 2] {
    if host.powershell == PowerShell::Windows {
        return [None, None];
    }
    let (user, computer) = chrono_mech::seven_settings_files(program);
    let shipped = || SEVEN_SHIPPED_POLICY.to_string();
    [
        user.and_then(|file| read_up_to(&file, MAX_SMALL_FILE_BYTES)).and_then(|bytes| policy_setting(&bytes)),
        read_up_to(&computer, MAX_SMALL_FILE_BYTES).map_or_else(|| Some(shipped()), |bytes| policy_setting(&bytes)),
    ]
}

/// The policy one settings file names. A file that is not JSON, or names none, sets none.
fn policy_setting(bytes: &[u8]) -> Option<String> {
    let text = decoded(bytes);
    let settings: serde_json::Value = serde_json::from_str(&text).ok()?;
    settings.get(SEVEN_POLICY_SETTING)?.as_str().map(str::to_string)
}

/// What a script file says about itself.
struct Script {
    text: String,
    /// Whether all of it was read.
    whole: bool,
    /// Whether Windows marked it as downloaded from the internet.
    downloaded: bool,
}

impl Script {
    fn read(path: &Path) -> Option<Script> {
        let bytes = read_up_to(path, MAX_SCRIPT_BYTES + 1)?;
        Some(Script {
            whole: bytes.len() as u64 <= MAX_SCRIPT_BYTES,
            text: decoded(&bytes),
            downloaded: is_downloaded(path),
        })
    }

    /// Whether the script certainly carries no signature. One that carries a signature may still be
    /// refused, over who signed it or a change made since, and that is PowerShell's to say.
    fn unsigned(&self) -> bool {
        self.whole && !self.text.lines().any(|line| line.trim_end().eq_ignore_ascii_case(SIGNATURE_BLOCK))
    }
}

/// Whether the file carries the mark browsers and mail programs leave on what they save, in the zone of
/// the internet or past it. The mark is a stream of the file, read under the file's name with its own
/// behind a colon, and is gone once the file is unblocked in its properties.
fn is_downloaded(path: &Path) -> bool {
    let mut stream = path.as_os_str().to_os_string();
    stream.push(":Zone.Identifier");
    read_up_to(Path::new(&stream), MAX_SMALL_FILE_BYTES).is_some_and(|bytes| zone_of(&decoded(&bytes)) >= Some(FIRST_REMOTE_ZONE))
}

/// The number behind `ZoneId=` in the mark.
fn zone_of(mark: &str) -> Option<u32> {
    mark.lines().find_map(|line| {
        let (name, value) = line.split_once('=')?;
        name.trim().eq_ignore_ascii_case("ZoneId").then(|| value.trim().parse().ok()).flatten()
    })
}

/// At most `limit` bytes of a file, or `None` when it cannot be read.
fn read_up_to(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    std::fs::File::open(path).ok()?.take(limit).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

/// Text in the encodings PowerShell reads a file in: UTF-16 by its mark, else UTF-8 with or without one.
/// Another code page keeps its ASCII, and nothing looked for here is anything else.
fn decoded(bytes: &[u8]) -> String {
    let units = |of: fn([u8; 2]) -> u16| bytes[2..].as_chunks::<2>().0.iter().map(|pair| of(*pair)).collect::<Vec<u16>>();
    match bytes {
        [0xFF, 0xFE, ..] => String::from_utf16_lossy(&units(u16::from_le_bytes)),
        [0xFE, 0xFF, ..] => String::from_utf16_lossy(&units(u16::from_be_bytes)),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::unique_temp_dir;

    fn target(path: &str) -> TargetSpec {
        serde_json::from_value(serde_json::json!({ "path": path })).expect("a target with every default")
    }

    fn script(text: &str, downloaded: bool) -> Script {
        Script { text: text.to_string(), whole: true, downloaded }
    }

    /// The choice, and who made it. The tester's wins over the script's own line, both ways.
    #[test]
    fn the_powershell_is_the_testers_choice_then_the_scripts_then_the_one_windows_has() {
        let dir = unique_temp_dir("chrono-ps-host");
        std::fs::create_dir_all(&dir).expect("a folder");
        let (plain, seven) = (dir.join("plain.ps1"), dir.join("seven.ps1"));
        std::fs::write(&plain, "Get-Date").expect("a script");
        std::fs::write(&seven, "#requires -Version 7\nGet-Date").expect("a script");
        let chosen = |path: &Path, choice| {
            let spec = TargetSpec { powershell: choice, ..target(path.to_str().expect("text")) };
            host(&spec).map(|host| (host.powershell, host.chosen_by))
        };
        use PowerShellChoice as C;
        assert_eq!(chosen(&plain, C::Auto), Some((PowerShell::Windows, ChosenBy::Default)));
        assert_eq!(chosen(&seven, C::Auto), Some((PowerShell::Seven, ChosenBy::Script)));
        assert_eq!(chosen(&seven, C::Five), Some((PowerShell::Windows, ChosenBy::Tester)));
        assert_eq!(chosen(&plain, C::Seven), Some((PowerShell::Seven, ChosenBy::Tester)));
        assert_eq!(chosen(Path::new("app.exe"), C::Seven), None, "a program is not a script");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Every policy against every kind of script. Blocked only where PowerShell certainly blocks it.
    #[test]
    fn only_a_block_that_is_certain_is_refused() {
        use ExecutionPolicy as P;
        let signed = "Get-Date\r\n# SIG # Begin signature block\r\n# MIIx\r\n# SIG # End signature block";
        let blocks = |policy, script: &Script| {
            blocked(PolicyInForce { policy, by_group_policy: false }, script, false, "PowerShell").is_some()
        };
        for (policy, plain, downloaded, plain_signed, downloaded_signed) in [
            (P::Restricted, true, true, true, true),
            (P::AllSigned, true, true, false, false),
            (P::RemoteSigned, false, true, false, false),
            (P::Open, false, false, false, false),
            (P::Unknown, false, false, false, false),
        ] {
            assert_eq!(blocks(policy, &script("Get-Date", false)), plain, "{policy:?} plain");
            assert_eq!(blocks(policy, &script("Get-Date", true)), downloaded, "{policy:?} downloaded");
            assert_eq!(blocks(policy, &script(signed, false)), plain_signed, "{policy:?} signed");
            assert_eq!(blocks(policy, &script(signed, true)), downloaded_signed, "{policy:?} downloaded and signed");
        }
        // The end of a script too long to read whole is not known, and its signature would be there.
        let cut = Script { whole: false, ..script("Get-Date", true) };
        assert!(!blocks(P::RemoteSigned, &cut) && !blocks(P::AllSigned, &cut));
    }

    /// The option lifts a block the computer's own setting makes, and never claims to lift one that Group
    /// Policy makes. Each refusal says what can be done about it.
    #[test]
    fn the_option_lifts_a_setting_and_not_a_group_policy() {
        let refused = |by_group_policy, allowed| {
            let in_force = PolicyInForce { policy: ExecutionPolicy::Restricted, by_group_policy };
            blocked(in_force, &script("Get-Date", false), allowed, "Windows PowerShell 5.1")
        };
        let own = refused(false, false).expect("blocked");
        assert_eq!(own.key, KEY_BLOCKED);
        assert!(own.said.contains("--allow-script") && own.said.contains("Restricted"), "{}", own.said);
        assert_eq!(refused(false, true), None);
        for allowed in [false, true] {
            let group = refused(true, allowed).expect("blocked");
            assert_eq!(group.key, KEY_BLOCKED_BY_GROUP_POLICY);
            assert!(!group.said.contains("--allow-script"), "{}", group.said);
        }
    }

    /// The mark of a download is read off a real file, and a file without one, or marked as local, is not.
    #[test]
    fn a_downloaded_script_is_known_by_its_mark() {
        let dir = unique_temp_dir("chrono-ps-mark");
        std::fs::create_dir_all(&dir).expect("a folder");
        let path = dir.join("it.ps1");
        std::fs::write(&path, "Get-Date").expect("a script");
        assert!(!is_downloaded(&path), "a script written here");
        let mark = dir.join("it.ps1:Zone.Identifier");
        for (zone, downloaded) in [("3", true), ("4", true), ("2", false), ("0", false), ("x", false)] {
            std::fs::write(&mark, format!("[ZoneTransfer]\r\nZoneId={zone}\r\nHostUrl=about:internet\r\n")).expect("a mark");
            assert_eq!(is_downloaded(&path), downloaded, "zone {zone}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_script_is_read_in_the_encodings_powershell_writes() {
        let text = "#requires -Version 7";
        let wide = |of: fn(u16) -> [u8; 2]| text.encode_utf16().flat_map(of).collect::<Vec<u8>>();
        let with = |mark: &[u8], rest: Vec<u8>| [mark, &rest].concat();
        for (name, bytes) in [
            ("utf-8", text.as_bytes().to_vec()),
            ("utf-8 with a mark", with(&[0xEF, 0xBB, 0xBF], text.as_bytes().to_vec())),
            ("utf-16", with(&[0xFF, 0xFE], wide(u16::to_le_bytes))),
            ("utf-16, big end first", with(&[0xFE, 0xFF], wide(u16::to_be_bytes))),
            ("another code page", with(text.as_bytes(), vec![b' ', 0xB9])),
        ] {
            assert!(crate::requires::asks_for_seven(&decoded(&bytes)), "{name}");
        }
        assert_eq!(decoded(&[0xFF, 0xFE]), "");
    }

    #[test]
    fn the_settings_of_powershell_7_name_its_policy() {
        let named = policy_setting(br#"{ "Microsoft.PowerShell:ExecutionPolicy": "Unrestricted", "Other": 1 }"#);
        assert_eq!(named.as_deref(), Some("Unrestricted"));
        for none in [&b"{}"[..], b"not json", br#"{ "Microsoft.PowerShell:ExecutionPolicy": 7 }"#] {
            assert_eq!(policy_setting(none), None, "{}", String::from_utf8_lossy(none));
        }
    }

    /// A script that is not there is refused before PowerShell is started for it, which would exit as if
    /// a script had run and failed.
    #[test]
    fn a_script_that_is_not_there_is_not_started() {
        for script in ["it.ps1", "it.bat", "it.CMD"] {
            let missing = refusal(&target(&format!(r"C:\chrono-mock-no-such-folder\{script}"))).expect("refused");
            assert_eq!(missing.key, "target.launch_failed", "{script}");
        }
        assert_eq!(refusal(&target(r"C:\chrono-mock-no-such-folder\it.exe")), None, "a program is not asked about here");
    }

    #[test]
    fn a_faster_session_says_what_start_sleep_does() {
        assert_eq!(warning(Path::new("it.ps1"), true), Some(KEY_START_SLEEP_REAL));
        assert_eq!(warning(Path::new("it.ps1"), false), None, "nothing is speeded up, so nothing is left behind");
        assert_eq!(warning(Path::new("it.bat"), true), None);
    }

    /// The window is left open only when it is the script's own.
    #[test]
    fn the_window_is_kept_only_when_the_script_has_one() {
        let with = |console| script_start(&TargetSpec { keep_window: true, console, ..target("it.bat") }).keep_window;
        assert!(with(TargetConsole::New));
        assert!(!with(TargetConsole::Shared));
    }

    mod properties {
        use super::super::*;
        use proptest::prelude::*;
        use proptest::sample::select;

        proptest! {
            /// A script reads the same in every encoding PowerShell writes one in.
            #[test]
            fn a_text_reads_back_from_every_encoding_powershell_writes(text in "[^\u{feff}]{0,24}") {
                let units = |of: fn(u16) -> [u8; 2]| text.encode_utf16().flat_map(of).collect::<Vec<u8>>();
                let written = [
                    text.clone().into_bytes(),
                    [vec![0xEF, 0xBB, 0xBF], text.clone().into_bytes()].concat(),
                    [vec![0xFF, 0xFE], units(u16::to_le_bytes)].concat(),
                    [vec![0xFE, 0xFF], units(u16::to_be_bytes)].concat(),
                ];
                for bytes in written {
                    prop_assert_eq!(decoded(&bytes), text.clone(), "{:?}", bytes);
                }
            }

            /// Any bytes in a script, in its mark of a download or in the settings of PowerShell 7 are read
            /// to an answer. They come from a disk, and a damaged one must not stop the session's start.
            #[test]
            fn any_bytes_are_read_to_an_answer(
                mark in select(vec![vec![], vec![0xFF, 0xFE], vec![0xFE, 0xFF], vec![0xEF, 0xBB, 0xBF]]),
                bytes in proptest::collection::vec(any::<u8>(), 0..64),
            ) {
                let bytes = [mark, bytes].concat();
                let text = decoded(&bytes);
                let _ = (crate::requires::asks_for_seven(&text), zone_of(&text));
                prop_assert_eq!(policy_setting(&bytes), None, "random bytes named a policy: {:?}", bytes);
            }

            /// The zone in the mark of a download is the first number behind `ZoneId`, whatever else the
            /// program that saved the file wrote around it.
            #[test]
            fn the_zone_of_a_download_is_read_past_whatever_stands_around_it(
                before in proptest::collection::vec("[ -Y\\[\\]a-z]{0,12}", 0..3),
                name in select(vec!["ZoneId", "zoneid", " ZONEID "]),
                zone in any::<u32>(),
                after in "[^\r\n]{0,12}",
            ) {
                prop_assume!(before.iter().all(|line| !line.to_ascii_lowercase().contains("zoneid")));
                let mark = format!("{}\r\n{name}= {zone} \r\nHostUrl={after}\r\nZoneId=0\r\n", before.join("\r\n"));
                prop_assert_eq!(zone_of(&mark), Some(zone), "{}", mark);
            }
        }
    }
}
