//! Whether PowerShell would run scripts at all: its execution policy, read where PowerShell reads it
//! (ADR-32). Read only, nothing here writes.
//!
//! A script the policy blocks never starts. PowerShell says so on standard error and exits 1, which a
//! session would report as an application that ran on the session clock and ended with code 1 (measured
//! 2026-12-22). So the session asks first.
//!
//! The order is Microsoft's (`about_Execution_Policies`): the computer's Group Policy, the user's Group
//! Policy, the process - a variable a PowerShell started with `-ExecutionPolicy` hands to what it starts -
//! then the user's own setting and the computer's. The first that is set decides. Windows PowerShell keeps
//! the last two in the registry, and PowerShell 7 in two JSON files, which the caller reads. The two
//! versions are set separately.
//!
//! PowerShell 7 also takes Group Policy from those files, where an administrator writes it on a system that
//! has no registry, and in each scope it asks the registry first (measured 2026-12-23 on 7.7: a file that
//! switches scripts off stops one started with `-ExecutionPolicy Bypass`).
//!
//! A value this does not know is `Unknown`, and nothing is refused over it: PowerShell answers for itself.

use std::path::{Path, PathBuf};

use windows::core::PCWSTR;
use windows::Win32::Foundation::NO_ERROR;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Registry::{
    RegGetValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, REG_DWORD, REG_VALUE_TYPE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
};
use windows::Win32::UI::Shell::{FOLDERID_Documents, SHGetKnownFolderPath, KF_FLAG_DEFAULT};

use crate::launch::to_wide;
use crate::powershell::PowerShell;

/// Group Policy for Windows PowerShell, and for PowerShell 7, whose own key can point back at the first.
/// The names are the ones in the policy templates both ship with.
const GROUP_WINDOWS: &str = r"Software\Policies\Microsoft\Windows\PowerShell";
const GROUP_SEVEN: &str = r"Software\Policies\Microsoft\PowerShellCore";
const USE_WINDOWS_SETTING: &str = "UseWindowsPowerShellPolicySetting";
const ENABLE_SCRIPTS: &str = "EnableScripts";

/// The value both keys of Group Policy and the settings of Windows PowerShell name the policy in.
const POLICY_VALUE: &str = "ExecutionPolicy";

/// Where Windows PowerShell keeps what `Set-ExecutionPolicy` was told, under either hive. A 32-bit
/// process sees the 32-bit PowerShell's own copy here, which is the one it would start.
const WINDOWS_SETTINGS: &str = r"SOFTWARE\Microsoft\PowerShell\1\ShellIds\Microsoft.PowerShell";

/// The variable a PowerShell hands its `-ExecutionPolicy` down in.
const PROCESS_VARIABLE: &str = "PSExecutionPolicyPreference";

/// The file PowerShell 7 keeps its settings in, the user's and the computer's under one name.
const SEVEN_SETTINGS: &str = "powershell.config.json";

/// What says a Windows is not a server, where the default differs.
const PRODUCT_KEY: &str = r"SYSTEM\CurrentControlSet\Control\ProductOptions";
const PRODUCT_VALUE: &str = "ProductType";
const PRODUCT_CLIENT: &str = "WinNT";

/// What a policy means for a script file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExecutionPolicy {
    /// No script runs.
    Restricted,
    /// Only a signed script runs.
    AllSigned,
    /// A script marked as downloaded has to be signed.
    RemoteSigned,
    /// Every script runs, a downloaded one after a question at most.
    Open,
    /// Not a policy this knows, or none could be read.
    Unknown,
}

impl ExecutionPolicy {
    /// The policy as PowerShell names it.
    pub fn name(self) -> &'static str {
        match self {
            ExecutionPolicy::Restricted => "Restricted",
            ExecutionPolicy::AllSigned => "AllSigned",
            ExecutionPolicy::RemoteSigned => "RemoteSigned",
            ExecutionPolicy::Open => "Unrestricted",
            ExecutionPolicy::Unknown => "unknown",
        }
    }

    /// The policy a setting names, or `None` when it names none, which leaves the choice to the next scope.
    pub fn named(name: &str) -> Option<ExecutionPolicy> {
        Some(match name.trim().to_ascii_lowercase().as_str() {
            "" | "undefined" => return None,
            "restricted" | "default" => ExecutionPolicy::Restricted,
            "allsigned" => ExecutionPolicy::AllSigned,
            "remotesigned" => ExecutionPolicy::RemoteSigned,
            "unrestricted" | "bypass" => ExecutionPolicy::Open,
            _ => ExecutionPolicy::Unknown,
        })
    }

    /// The policy Group Policy sets with its switch and the name beside it: scripts switched off, or switched
    /// on under the policy named.
    pub fn switched(on: bool, name: Option<&str>) -> Option<ExecutionPolicy> {
        if on { name.and_then(ExecutionPolicy::named) } else { Some(ExecutionPolicy::Restricted) }
    }
}

/// What one of the two settings files of PowerShell 7 says about scripts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SevenSettings {
    /// The setting `Set-ExecutionPolicy` writes.
    pub own: Option<ExecutionPolicy>,
    /// What an administrator wrote there, which counts as Group Policy.
    pub group: Option<ExecutionPolicy>,
}

/// The policy that decides, and whether Group Policy set it - which nothing on a command line changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PolicyInForce {
    pub policy: ExecutionPolicy,
    pub by_group_policy: bool,
}

/// The policy a script started through `which` meets. `seven_settings` are the user's file of PowerShell 7
/// and the computer's, and say nothing for Windows PowerShell.
pub fn policy_in_force(which: PowerShell, seven_settings: [SevenSettings; 2]) -> PolicyInForce {
    decide(which, std::env::var(PROCESS_VARIABLE).ok(), seven_settings, &read_registry)
}

/// The settings files of the PowerShell 7 at `program`: the user's, when Windows names their documents
/// folder, and the computer's beside the program.
pub fn seven_settings_files(program: &Path) -> (Option<PathBuf>, PathBuf) {
    (documents_folder().map(|dir| dir.join("PowerShell").join(SEVEN_SETTINGS)), program.with_file_name(SEVEN_SETTINGS))
}

/// The user's documents folder, wherever it has been moved to - a synchronised folder often holds it.
fn documents_folder() -> Option<PathBuf> {
    // SAFETY: the call allocates the path it answers with, and it is copied before it is freed, once.
    unsafe {
        let path = SHGetKnownFolderPath(&FOLDERID_Documents, KF_FLAG_DEFAULT, None).ok()?;
        let text = path.to_string().ok();
        CoTaskMemFree(Some(path.as_ptr().cast()));
        text.map(PathBuf::from)
    }
}

/// One registry value, of the two kinds the policy is kept in.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Reading {
    Text(String),
    Number(u32),
}

/// The boundary the tests stand in for.
type Read<'a> = &'a dyn Fn(HKEY, &str, &str) -> Option<Reading>;

fn text(reading: Option<Reading>) -> Option<String> {
    match reading {
        Some(Reading::Text(text)) => Some(text),
        _ => None,
    }
}

fn decide(which: PowerShell, process: Option<String>, seven_settings: [SevenSettings; 2], read: Read) -> PolicyInForce {
    let [user, computer] = seven_settings;
    let group = group_policy(which, (HKEY_LOCAL_MACHINE, computer.group), read)
        .or_else(|| group_policy(which, (HKEY_CURRENT_USER, user.group), read));
    if let Some(policy) = group {
        return PolicyInForce { policy, by_group_policy: true };
    }
    let own = |hive| text(read(hive, WINDOWS_SETTINGS, POLICY_VALUE)).and_then(|name| ExecutionPolicy::named(&name));
    let settings = match which {
        PowerShell::Windows => [own(HKEY_CURRENT_USER), own(HKEY_LOCAL_MACHINE)],
        PowerShell::Seven => [user.own, computer.own],
    };
    let policy = process
        .and_then(|name| ExecutionPolicy::named(&name))
        .into_iter()
        .chain(settings.into_iter().flatten())
        .next()
        .unwrap_or_else(|| unset(which, read));
    PolicyInForce { policy, by_group_policy: false }
}

/// What Group Policy says in one scope, or `None` when it says nothing. The scope is a hive of the registry
/// and what the settings file of PowerShell 7 for it says, which counts once the hive names neither the switch
/// nor a policy. PowerShell 7 reads the Windows PowerShell key in place of its own when told to.
fn group_policy(which: PowerShell, (hive, in_file): (HKEY, Option<ExecutionPolicy>), read: Read) -> Option<ExecutionPolicy> {
    let follows_windows = || read(hive, GROUP_SEVEN, USE_WINDOWS_SETTING) == Some(Reading::Number(1));
    let key = if which == PowerShell::Windows || follows_windows() { GROUP_WINDOWS } else { GROUP_SEVEN };
    let name = text(read(hive, key, POLICY_VALUE));
    match read(hive, key, ENABLE_SCRIPTS) {
        Some(Reading::Number(on @ 0..=1)) => ExecutionPolicy::switched(on == 1, name.as_deref()),
        _ if name.is_some() || which == PowerShell::Windows => None,
        _ => in_file,
    }
}

/// What holds when nothing is set. PowerShell 7 runs no scripts then (measured 2026-12-23 on 7.7, with its own
/// settings file taken away), and neither does Windows PowerShell on a Windows that is not a server. A server
/// comes with a setting of its own, so for one with none this does not claim to know.
fn unset(which: PowerShell, read: Read) -> ExecutionPolicy {
    let client = || text(read(HKEY_LOCAL_MACHINE, PRODUCT_KEY, PRODUCT_VALUE)).as_deref() == Some(PRODUCT_CLIENT);
    if which == PowerShell::Seven || client() { ExecutionPolicy::Restricted } else { ExecutionPolicy::Unknown }
}

/// A string or a number out of the registry. `None` for a value that is not there, is of another kind, or
/// is longer than any policy's name.
fn read_registry(hive: HKEY, key: &str, value: &str) -> Option<Reading> {
    let (key, value) = (to_wide(key), to_wide(value));
    let mut buffer = [0u16; 128];
    let mut size = std::mem::size_of_val(&buffer) as u32;
    let mut kind = REG_VALUE_TYPE::default();
    // SAFETY: both names are NUL-terminated and outlive the call, the buffer is ours and its size in
    // bytes goes with it, and the call writes no more than that. It ends a string with a zero itself.
    let status = unsafe {
        RegGetValueW(
            hive,
            PCWSTR(key.as_ptr()),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_SZ | RRF_RT_REG_DWORD,
            Some(&mut kind),
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if status != NO_ERROR {
        return None;
    }
    if kind == REG_DWORD {
        return Some(Reading::Number(u32::from(buffer[0]) | u32::from(buffer[1]) << 16));
    }
    let units = &buffer[..(size as usize / 2).min(buffer.len())];
    let end = units.iter().position(|&unit| unit == 0).unwrap_or(units.len());
    Some(Reading::Text(String::from_utf16_lossy(&units[..end])))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LM: HKEY = HKEY_LOCAL_MACHINE;
    const CU: HKEY = HKEY_CURRENT_USER;

    /// A registry holding these values and nothing else.
    fn registry(values: &[(HKEY, &str, &str, Reading)]) -> impl Fn(HKEY, &str, &str) -> Option<Reading> + use<> {
        let values: Vec<_> = values.iter().map(|(h, k, v, r)| (h.0 as isize, k.to_string(), v.to_string(), r.clone())).collect();
        move |hive, key, value| {
            values.iter().find(|(h, k, v, _)| *h == hive.0 as isize && k == key && v == value).map(|(.., r)| r.clone())
        }
    }

    fn said(name: &str) -> Reading {
        Reading::Text(name.to_string())
    }

    fn windows(process: Option<&str>, values: &[(HKEY, &str, &str, Reading)]) -> PolicyInForce {
        decide(PowerShell::Windows, process.map(str::to_string), [SevenSettings::default(); 2], &registry(values))
    }

    fn seven(settings: [SevenSettings; 2], values: &[(HKEY, &str, &str, Reading)]) -> PolicyInForce {
        decide(PowerShell::Seven, None, settings, &registry(values))
    }

    /// A settings file that names a policy of its own and nothing else.
    fn own(policy: ExecutionPolicy) -> SevenSettings {
        SevenSettings { own: Some(policy), group: None }
    }

    /// Each scope decides over every one after it, and one that says `Undefined` or nothing is passed over.
    /// The rows take the scopes away from the top, so each names the next.
    #[test]
    fn the_first_scope_that_is_set_decides() {
        use ExecutionPolicy as P;
        let client = (LM, PRODUCT_KEY, PRODUCT_VALUE, said(PRODUCT_CLIENT));
        let all = [
            (LM, GROUP_WINDOWS, ENABLE_SCRIPTS, Reading::Number(1)),
            (LM, GROUP_WINDOWS, POLICY_VALUE, said("AllSigned")),
            (CU, GROUP_WINDOWS, ENABLE_SCRIPTS, Reading::Number(0)),
            (CU, WINDOWS_SETTINGS, POLICY_VALUE, said("RemoteSigned")),
            (LM, WINDOWS_SETTINGS, POLICY_VALUE, said("Restricted")),
            client.clone(),
        ];
        let is = |policy, by_group_policy| PolicyInForce { policy, by_group_policy };
        assert_eq!(windows(Some("Bypass"), &all), is(P::AllSigned, true), "the computer's Group Policy");
        assert_eq!(windows(Some("Bypass"), &all[2..]), is(P::Restricted, true), "the user's Group Policy, scripts off");
        assert_eq!(windows(Some("Bypass"), &all[3..]), is(P::Open, false), "what the process was handed");
        assert_eq!(windows(Some("Undefined"), &all[3..]), is(P::RemoteSigned, false), "the user's setting");
        assert_eq!(windows(None, &all[4..]), is(P::Restricted, false), "the computer's setting");
        assert_eq!(windows(None, &all[5..]), is(P::Restricted, false), "nothing set on a Windows that is not a server");
        assert_eq!(windows(None, &[]), is(P::Unknown, false), "nothing set, and not known what this Windows is");
    }

    /// PowerShell 7 has settings of its own and never looks at the ones of Windows PowerShell, except
    /// where its Group Policy says it should.
    #[test]
    fn powershell_7_is_set_separately() {
        use ExecutionPolicy as P;
        let (none, shipped) = (SevenSettings::default(), own(P::RemoteSigned));
        let windows_open = (CU, WINDOWS_SETTINGS, POLICY_VALUE, said("Unrestricted"));
        let is = |policy, by_group_policy| PolicyInForce { policy, by_group_policy };
        assert_eq!(seven([none, shipped], std::slice::from_ref(&windows_open)), is(P::RemoteSigned, false));
        assert_eq!(seven([own(P::Open), shipped], std::slice::from_ref(&windows_open)), is(P::Open, false));
        assert_eq!(seven([none, none], &[windows_open]), is(P::Restricted, false), "nothing set");

        let off = (LM, GROUP_WINDOWS, ENABLE_SCRIPTS, Reading::Number(0));
        let follow = (LM, GROUP_SEVEN, USE_WINDOWS_SETTING, Reading::Number(1));
        assert_eq!(seven([none, shipped], std::slice::from_ref(&off)), is(P::RemoteSigned, false));
        assert_eq!(seven([none, shipped], &[off, follow]), is(P::Restricted, true));
    }

    /// Group Policy in the settings files of PowerShell 7: it counts over every setting, the computer's file
    /// over the user's, and in each scope only when the registry of that scope says nothing.
    #[test]
    fn group_policy_is_read_from_the_settings_files_too() {
        use ExecutionPolicy as P;
        let group = |policy| SevenSettings { own: Some(P::Open), group: Some(policy) };
        let is = |policy, by_group_policy| PolicyInForce { policy, by_group_policy };
        assert_eq!(seven([group(P::AllSigned), group(P::Restricted)], &[]), is(P::Restricted, true), "the computer's file");
        assert_eq!(seven([group(P::AllSigned), own(P::Open)], &[]), is(P::AllSigned, true), "the user's file");

        let on = [(LM, GROUP_SEVEN, ENABLE_SCRIPTS, Reading::Number(1)), (LM, GROUP_SEVEN, POLICY_VALUE, said("RemoteSigned"))];
        assert_eq!(seven([own(P::Open), group(P::Restricted)], &on), is(P::RemoteSigned, true), "the registry of the same scope");
        assert_eq!(seven([own(P::Open), group(P::Restricted)], &on[1..]), is(P::Open, false), "a policy with no switch says nothing and still stands for the scope");
        let user = [(CU, GROUP_SEVEN, ENABLE_SCRIPTS, Reading::Number(1)), (CU, GROUP_SEVEN, POLICY_VALUE, said("Unrestricted"))];
        assert_eq!(seven([own(P::Open), group(P::Restricted)], &user), is(P::Restricted, true), "the computer's file over the user's registry");

        let windows = decide(PowerShell::Windows, Some("Bypass".into()), [group(P::Restricted); 2], &registry(&[]));
        assert_eq!(windows, is(P::Open, false), "Windows PowerShell never reads them");
    }

    #[test]
    fn a_policy_is_known_by_its_name_in_any_case() {
        use ExecutionPolicy as P;
        for (name, policy) in [
            ("Restricted", P::Restricted),
            ("Default", P::Restricted),
            ("ALLSIGNED", P::AllSigned),
            ("remotesigned", P::RemoteSigned),
            ("Unrestricted", P::Open),
            (" Bypass ", P::Open),
            ("SomethingNew", P::Unknown),
        ] {
            assert_eq!(ExecutionPolicy::named(name), Some(policy), "{name}");
        }
        for none in ["", " ", "Undefined"] {
            assert_eq!(ExecutionPolicy::named(none), None, "{none:?}");
        }
        assert_eq!(ExecutionPolicy::switched(false, Some("Unrestricted")), Some(P::Restricted));
        assert_eq!(ExecutionPolicy::switched(true, Some("AllSigned")), Some(P::AllSigned));
        assert_eq!(ExecutionPolicy::switched(true, None), None);
    }

    /// The computer's settings stand beside the program, and the user's in a folder Windows names in full.
    #[test]
    fn the_settings_files_of_powershell_7_are_named() {
        let (user, computer) = seven_settings_files(Path::new(r"C:\Program Files\PowerShell\7\pwsh.exe"));
        assert_eq!(computer, Path::new(r"C:\Program Files\PowerShell\7\powershell.config.json"));
        let user = user.expect("a documents folder");
        assert!(user.is_absolute() && user.ends_with(r"PowerShell\powershell.config.json"), "{}", user.display());
    }

    /// The real registry, on values every Windows has: a string, a number, and one that is not there.
    #[test]
    fn the_registry_is_read() {
        let version = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
        assert!(matches!(read_registry(LM, version, "CurrentBuild"), Some(Reading::Text(build)) if build.parse::<u32>().is_ok()));
        assert_eq!(read_registry(LM, version, "CurrentMajorVersionNumber"), Some(Reading::Number(10)));
        assert_eq!(read_registry(LM, version, "chrono-mock-no-such-value"), None);
    }
}
