//! `chrono run` runs a target on the core of the bitness the target starts at (docs/08 section 9), end
//! to end.
//!
//! Both built cores are copied into a temporary folder in the command-line package's layout - the 64-bit
//! one at the root, the 32-bit one in `x86\` - and the 64-bit one is asked to run the system's 32-bit
//! command interpreter, told to exit at once. The core states its own bitness in `ready`, so that is what
//! is checked, with the plan of a dry run and the build line of the evidence file beside it. The control is
//! the same folder without `x86\`: the 64-bit core runs the session and refuses the target, as a core of
//! the wrong bitness does, which is also what shows the test can fail.
//!
//! The 32-bit core is the debug build that `cargo build --target i686-pc-windows-msvc -p chrono-cli -p
//! chrono-hook` makes, which no `cargo test` does, so CI builds it before the tests. The file is for a
//! 64-bit test build only, the one CI runs: a 32-bit one would need the 64-bit core the other way round.
#![cfg(target_pointer_width = "64")]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// The core allows one session at a time, and the tests of one file run on parallel threads.
static REAL_SESSION: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The folder of the 32-bit debug build beside the 64-bit one this test was built with, found from the
/// binary under test so that a moved target folder moves it too.
fn x86_build() -> PathBuf {
    let profile = Path::new(env!("CARGO_BIN_EXE_chrono")).parent().expect("the binary has a folder");
    let mut target = profile.parent().expect("the profile has a target folder");
    if target.file_name().is_some_and(|name| name == "x86_64-pc-windows-msvc") {
        target = target.parent().expect("the triple has a target folder");
    }
    target.join("i686-pc-windows-msvc").join(profile.file_name().expect("the profile is named"))
}

/// A copy of the core and its hook library from `from` into `to`, which a release puts side by side.
fn copy_core(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("a folder for the core");
    for file in ["chrono.exe", "chrono_hook.dll"] {
        let source = from.join(file);
        assert!(
            source.is_file(),
            "{} is missing - build both debug cores before the tests: `cargo build --workspace` and \
             `cargo build --target i686-pc-windows-msvc -p chrono-cli -p chrono-hook`",
            source.display()
        );
        std::fs::copy(&source, to.join(file)).expect("the core copied");
    }
}

/// The system's 32-bit command interpreter, which every 64-bit Windows keeps in `SysWOW64`.
fn interpreter_32() -> String {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
    format!(r"{root}\SysWOW64\cmd.exe")
}

/// What one session said: the bitness in `ready`, the error keys, and the tool's exit code.
struct Said {
    bitness: Option<String>,
    errors: Vec<String>,
    code: Option<i32>,
}

fn said(out: &Output) -> Said {
    let mut said = Said { bitness: None, errors: Vec::new(), code: out.status.code() };
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let Ok(event) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        match event["type"].as_str() {
            Some("ready") => said.bitness = event["bitness"].as_str().map(str::to_string),
            Some("error") => said.errors.extend(event["key"].as_str().map(str::to_string)),
            _ => {}
        }
    }
    said
}

/// A session of the tool in `dir` on the 32-bit interpreter, with its evidence written to `evidence`.
fn session(dir: &Path, evidence: &Path) -> Output {
    Command::new(dir.join("chrono.exe"))
        .args(["run", &interpreter_32(), "--args", "/c exit 0", "--at", "2030-01-01T00:00:00", "--json", "--timeout", "60", "--report"])
        .arg(evidence)
        .output()
        .expect("the tool runs")
}

/// The plan of the same session, as JSON.
fn plan(dir: &Path) -> serde_json::Value {
    let out = Command::new(dir.join("chrono.exe"))
        .args(["run", &interpreter_32(), "--dry-run", "--json"])
        .output()
        .expect("the tool runs");
    serde_json::from_slice(&out.stdout).expect("the plan is JSON")
}

#[test]
fn a_32_bit_target_runs_on_the_32_bit_core_beside_the_64_bit_one() {
    let _one = REAL_SESSION.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = std::env::temp_dir().join(format!("chrono-core-choice-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let built = Path::new(env!("CARGO_BIN_EXE_chrono")).parent().expect("the binary has a folder").to_path_buf();
    copy_core(&built, &dir);
    copy_core(&x86_build(), &dir.join("x86"));
    let evidence = dir.join("evidence.txt");
    let version = env!("CARGO_PKG_VERSION");

    let planned = plan(&dir);
    assert_eq!((planned["core_bitness"].as_str(), planned["target_bitness"].as_str()), (Some("x86"), Some("x86")), "{planned}");
    let ran = said(&session(&dir, &evidence));
    assert_eq!(ran.bitness.as_deref(), Some("x86"), "the 32-bit core runs the session");
    assert!(ran.errors.is_empty(), "the 32-bit session runs without an error: {:?}", ran.errors);
    let written = std::fs::read_to_string(&evidence).expect("the evidence file");
    assert!(written.contains(&format!("{version}, 32-bit core\n")), "{written}");

    // The control: without the 32-bit core beside it, the 64-bit one runs the session and refuses.
    std::fs::remove_dir_all(dir.join("x86")).expect("the 32-bit core taken away");
    let planned = plan(&dir);
    assert_eq!((planned["core_bitness"].as_str(), planned["target_bitness"].as_str()), (Some("x64"), Some("x86")), "{planned}");
    let refused = said(&session(&dir, &evidence));
    assert_eq!(refused.bitness.as_deref(), Some("x64"));
    assert!(refused.errors.iter().any(|key| key == "target.bitness_mismatch"), "{:?}", refused.errors);
    assert_eq!(refused.code, Some(1), "a target of the other bitness is a usage error");
    let written = std::fs::read_to_string(&evidence).expect("the evidence file");
    assert!(written.contains(&format!("{version}, 64-bit core\n")), "{written}");

    let _ = std::fs::remove_dir_all(&dir);
}
