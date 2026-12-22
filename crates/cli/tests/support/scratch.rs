//! A folder of its own for one run of one test.
//!
//! Included by each test file that needs it, so a helper no test calls shows up as dead code there.

use std::path::PathBuf;

/// An empty folder `chrono-<name>-<pid>` in the temporary folder. The test removes it when it is done, so
/// one left behind is what a failed test was looking at.
pub(crate) fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("chrono-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    dir
}
