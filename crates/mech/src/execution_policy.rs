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

    fn named(name: &str) -> ExecutionPolicy {
        match name.trim().to_ascii_lowercase().as_str() {
            "restricted" | "default" => ExecutionPolicy::Restricted,
            "allsigned" => ExecutionPolicy::AllSigned,
            "remotesigned" => ExecutionPolicy::RemoteSigned,
            "unrestricted" | "bypass" => ExecutionPolicy::Open,
            _ => ExecutionPolicy::Unknown,
        }
    }
}

/// The policy that decides, and whether Group Policy set it - which nothing on a command line changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PolicyInForce {
    pub policy: ExecutionPolicy,
    pub by_group_policy: bool,
}

/// The policy a script started through `which` meets. `seven_settings` are the user's setting and the
/// computer's as the two files of PowerShell 7 give them, and mean nothing for Windows PowerShell.
pub fn policy_in_force(which: PowerShell, seven_settings: [Option<String>; 2]) -> PolicyInForce {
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

fn decide(which: PowerShell, process: Option<String>, seven_settings: [Option<String>; 2], read: Read) -> PolicyInForce {
    if let Some(policy) = [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER].into_iter().find_map(|hive| group_policy(which, hive, read)) {
        return PolicyInForce { policy, by_group_policy: true };
    }
    let settings = match which {
        PowerShell::Windows => [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE].map(|hive| text(read(hive, WINDOWS_SETTINGS, POLICY_VALUE))),
        PowerShell::Seven => seven_settings,
    };
    let policy = std::iter::once(process)
        .chain(settings)
        .flatten()
        .find(|name| !matches!(name.trim().to_ascii_lowercase().as_str(), "" | "undefined"))
        .map_or_else(|| unset(which, read), |name| ExecutionPolicy::named(&name));
    PolicyInForce { policy, by_group_policy: false }
}

/// What Group Policy says in one hive, or `None` when it says nothing: scripts switched off, or switched
/// on under the policy named beside. PowerShell 7 reads the Windows PowerShell key in its place when told to.
fn group_policy(which: PowerShell, hive: HKEY, read: Read) -> Option<ExecutionPolicy> {
    let follows_windows = || read(hive, GROUP_SEVEN, USE_WINDOWS_SETTING) == Some(Reading::Number(1));
    let key = if which == PowerShell::Windows || follows_windows() { GROUP_WINDOWS } else { GROUP_SEVEN };
    match read(hive, key, ENABLE_SCRIPTS)? {
        Reading::Number(0) => Some(ExecutionPolicy::Restricted),
        Reading::Number(1) => text(read(hive, key, POLICY_VALUE)).map(|name| ExecutionPolicy::named(&name)),
        _ => None,
    }
}

/// What holds when nothing is set. Windows PowerShell on a Windows that is not a server runs no scripts
/// then. Elsewhere this does not claim to know: a server and PowerShell 7 come with a setting of their
/// own, so one with none has been changed by hand.
fn unset(which: PowerShell, read: Read) -> ExecutionPolicy {
    let client = || text(read(HKEY_LOCAL_MACHINE, PRODUCT_KEY, PRODUCT_VALUE)).as_deref() == Some(PRODUCT_CLIENT);
    if which == PowerShell::Windows && client() { ExecutionPolicy::Restricted } else { ExecutionPolicy::Unknown }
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
        decide(PowerShell::Windows, process.map(str::to_string), [None, None], &registry(values))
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
        let blocked = (CU, WINDOWS_SETTINGS, POLICY_VALUE, said("Restricted"));
        let seven = |settings: [Option<&str>; 2], values: &[(HKEY, &str, &str, Reading)]| {
            decide(PowerShell::Seven, None, settings.map(|s| s.map(str::to_string)), &registry(values))
        };
        let is = |policy, by_group_policy| PolicyInForce { policy, by_group_policy };
        assert_eq!(seven([None, Some("RemoteSigned")], std::slice::from_ref(&blocked)), is(P::RemoteSigned, false));
        assert_eq!(seven([Some("Unrestricted"), Some("RemoteSigned")], std::slice::from_ref(&blocked)), is(P::Open, false));
        assert_eq!(seven([None, None], &[blocked]), is(P::Unknown, false));

        let off = (LM, GROUP_WINDOWS, ENABLE_SCRIPTS, Reading::Number(0));
        let follow = (LM, GROUP_SEVEN, USE_WINDOWS_SETTING, Reading::Number(1));
        assert_eq!(seven([None, Some("RemoteSigned")], std::slice::from_ref(&off)), is(P::RemoteSigned, false));
        assert_eq!(seven([None, Some("RemoteSigned")], &[off, follow]), is(P::Restricted, true));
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
            assert_eq!(ExecutionPolicy::named(name), policy, "{name}");
        }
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
