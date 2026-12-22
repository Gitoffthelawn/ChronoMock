//! What a test needs before it starts the core: the library the core injects, and no other session.
//!
//! `cargo test` never produces the library. A test build compiles `chrono-hook` as a test harness, so the
//! cdylib is not put into `target/debug`, and a session refuses before it starts anything. On a machine
//! where somebody has run `cargo build` the file is there from that, which is how the first test of this
//! kind passed by hand and failed on every clean runner. So the library is asked for before the session:
//! without it the failure would arrive as the product's own message about an incomplete installation - the
//! right words for a user holding half a package, and the wrong ones for whoever is running the tests.
//!
//! Included by each test file that starts the core, so each test binary carries its own lock. That is
//! enough, because cargo runs the test binaries one after another.

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

static REAL_SESSION: Mutex<()> = Mutex::new(());

/// The library this build injects, where the binary under test looks for it: beside itself. `is_file`
/// rather than `exists`, to ask exactly what `core::hook_dll_in` asks.
pub(crate) fn injected_library() -> PathBuf {
    let library = PathBuf::from(env!("CARGO_BIN_EXE_chrono"))
        .parent()
        .expect("the binary under test lives in a directory")
        .join("chrono_hook.dll");
    assert!(
        library.is_file(),
        "this test starts the core and needs {}, which `cargo test` does not build. Run `cargo build \
         --workspace` first - CI and tools/gates.ps1 both do that.",
        library.display()
    );
    library
}

/// Held by every test that starts the core, for as long as its session runs. The core allows one session
/// at a time and the tests of one file run on parallel threads, so without it the second of two sessions
/// is refused with "another session's core is running". A test that failed while holding it says nothing
/// about the next session, so a poisoned lock is taken all the same.
pub(crate) fn one_real_session_at_a_time() -> MutexGuard<'static, ()> {
    injected_library();
    REAL_SESSION.lock().unwrap_or_else(PoisonError::into_inner)
}
