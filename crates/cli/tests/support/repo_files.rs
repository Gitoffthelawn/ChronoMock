//! One walk over the repository's folders, for the guards that read its files.
//!
//! Included by each test file that needs it, so a helper no test calls shows up as dead code there.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// Build output, editor state, and what Python and npm leave behind, which are in no checkout.
const SKIP_DIRS: &[&str] =
    &["target", "obj", "bin", "node_modules", "__pycache__", ".pytest_cache", ".venv", ".vs", ".git"];

/// Every file under `dir` whose name ends in one of `extensions`, in order. A folder that cannot be read is
/// a failure, not an empty one: a guard that read less than it was pointed at would still be green.
pub(crate) fn files_under(dir: &Path, extensions: &[&str]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display())) {
            let path = entry.expect("directory entry").path();
            if path.is_dir() {
                stack.extend((!is_skipped(&path)).then_some(path));
            } else if has_extension(&path, extensions) {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

/// `src/bin` is not build output: cargo builds a program from each file in it.
fn is_skipped(dir: &Path) -> bool {
    let named = dir.file_name().and_then(OsStr::to_str).is_some_and(|name| SKIP_DIRS.contains(&name));
    named && !dir.ends_with("src/bin")
}

pub(crate) fn has_extension(path: &Path, extensions: &[&str]) -> bool {
    path.extension().and_then(OsStr::to_str).is_some_and(|e| extensions.contains(&e))
}
