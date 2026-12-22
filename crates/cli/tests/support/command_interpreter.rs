//! The command interpreter as a target.
//!
//! Included by each test file that needs it, so a helper no test calls shows up as dead code there.

/// `cmd.exe` by full path. A bare name is not enough: the tool takes a target as a path and does not
/// search for it.
pub(crate) fn command_interpreter() -> String {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
    format!(r"{root}\System32\cmd.exe")
}
