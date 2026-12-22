//! Where the repository is, for the tests that read it.
//!
//! Included by each test file that needs it, so a helper no test calls shows up as dead code there.

use std::path::PathBuf;

pub(crate) fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}
