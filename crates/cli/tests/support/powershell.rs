//! Reading and running the packaging scripts.
//!
//! Included by each test file that needs it, so a helper no test calls shows up as dead code there.

use std::path::PathBuf;

/// A PowerShell script without its comments, so a word in the explanation of a line never counts as the
/// line. Drops `#` lines and `<# ... #>` blocks, which is every comment form the packaging scripts use.
pub(crate) fn active_powershell(text: &str) -> String {
    let mut out = Vec::new();
    let mut in_block = false;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if in_block {
            in_block = !trimmed.contains("#>");
            continue;
        }
        if trimmed.starts_with("<#") {
            in_block = !trimmed.contains("#>");
            continue;
        }
        if !trimmed.starts_with('#') {
            out.push(line);
        }
    }
    out.join("\n")
}

/// The value a PowerShell script assigns to a variable in one quoted literal, e.g. `$Name = 'value'`.
pub(crate) fn powershell_literal(script: &str, variable: &str) -> String {
    let prefix = format!("${variable} = '");
    let line = active_powershell(script)
        .lines()
        .map(str::trim_start)
        .find(|l| l.starts_with(&prefix))
        .map(str::to_string)
        .unwrap_or_else(|| panic!("the script assigns no literal to ${variable}"));
    line[prefix.len()..].split('\'').next().expect("a closing quote").to_string()
}

/// pwsh, found on this process's PATH, so it can then be run with a PATH of its own.
pub(crate) fn pwsh() -> PathBuf {
    let path = std::env::var_os("PATH").expect("a PATH");
    std::env::split_paths(&path)
        .map(|dir| dir.join("pwsh.exe"))
        .find(|candidate| candidate.is_file())
        .expect("PowerShell 7 (pwsh) must be on PATH - the packaging scripts run on it (untouchable rule 19)")
}
