//! The command a line of a workflow or a script runs, for the guards that ask in which order things are run.
//!
//! Included by each test file that needs it, so a helper no test calls shows up as dead code there.

/// The line without what YAML puts before a command. A step writes `- run: cargo ...`, a block and a PowerShell
/// script write the command bare. Only those prefixes are taken off, which keeps a comment, starting with `#`, out of
/// reach of a match on how the command begins.
pub(crate) fn run_line(line: &str) -> &str {
    line.trim_start().trim_start_matches("- ").trim_start().trim_start_matches("run: ").trim_start()
}
