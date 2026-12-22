//! How a guard names a file of the repository.
//!
//! Included by each test file that needs it, so a helper no test calls shows up as dead code there.

use std::path::Path;

use crate::repo_root::repo_root;

/// Path relative to the repository root, with forward slashes, for messages that read the same on
/// every machine.
pub(crate) fn rel(path: &Path) -> String {
    let root = repo_root().canonicalize().expect("repo root exists");
    let full = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    full.strip_prefix(&root)
        .unwrap_or(&full)
        .to_string_lossy()
        .replace('\\', "/")
}
