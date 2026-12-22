//! What "the repository" means to the guards that read all of it.
//!
//! Included by each test file that needs it, so a helper no test calls shows up as dead code there.

use std::path::PathBuf;

use crate::repo_files::{files_under, has_extension};
use crate::repo_root::repo_root;

/// Committed trees. Not `git ls-files`: shelling out to git would make the tests depend on a git
/// checkout, and a written list is also documentation of what the scan believes the repository is.
/// A test in `hygiene.rs` holds it to every directory at the root.
pub(crate) const TRACKED_TREES: &[&str] =
    &["crates", "gui", "site", "packaging", "assets", ".github", "tests", "npm", "python", ".cargo"];

/// Committed files in the root.
const ROOT_FILES: &[&str] = &[
    "README.md",
    "CHANGELOG.md",
    "CONTRIBUTING.md",
    "SECURITY.md",
    "CODE_OF_CONDUCT.md",
    "THIRD-PARTY-NOTICES.md",
    "Cargo.toml",
    "clippy.toml",
    "deny.toml",
    "global.json",
];

/// Every committed file under the allow-listed trees and in the root whose name ends in one of
/// `extensions`. A listed tree or file that is not there is a list a move left behind, so it fails.
pub(crate) fn tracked_files(extensions: &[&str]) -> Vec<PathBuf> {
    let root = repo_root();
    let mut out: Vec<PathBuf> = TRACKED_TREES.iter().flat_map(|tree| files_under(&root.join(tree), extensions)).collect();
    for path in ROOT_FILES.iter().map(|name| root.join(name)) {
        assert!(path.is_file(), "{} is listed as committed and is not there", path.display());
        out.extend(has_extension(&path, extensions).then_some(path));
    }
    out.sort();
    out
}
