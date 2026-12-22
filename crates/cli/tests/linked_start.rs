//! chrono started through a symbolic link finds what lies beside the program, not beside the link.
//!
//! A link to the program can stand in another folder: WinGet makes one for a portable package unless the
//! manifest asks for the folder on PATH instead, and anybody can make one with `mklink`. chrono used to
//! look beside the path it was started by, the link, so the hook, the calendars and the presets were all
//! missing there (measured 2026-11-02). Here a copy of the package is laid out in a scratch folder (this
//! build's `chrono.exe` and `chrono_hook.dll`, the calendars and presets the package ships) with a link to the
//! program in another folder. Through the link, `chrono calendars` has to name the package's calendars,
//! and a real session on this test binary has to start: a run that cannot find the hook stops with
//! `core.hook_dll_missing` before the target is started at all. The last test keeps every lookup of the
//! program's own path going through the one function that follows a link.

#[path = "support/real_session.rs"]
mod real_session;
#[path = "support/repo_files.rs"]
mod repo_files;
#[path = "support/repo_root.rs"]
mod repo_root;
#[path = "support/scratch.rs"]
mod scratch;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use real_session::{injected_library, one_real_session_at_a_time};
use repo_files::files_under;
use repo_root::repo_root;
use scratch::scratch;

/// Where the probe writes that it ran. Unset, the probe returns at once.
const PROBE_FILE: &str = "CHRONO_LINKED_START_PROBE_OUT";

/// The probe's own name, which is how this binary is asked to run it and nothing else.
const PROBE: &str = "probe_runs_under_the_linked_session";

/// How long the probe lives, in real milliseconds. Past the guard window (300 ms, ADR-4), so a target this
/// short is not taken for one that handed its work to another process.
const PROBE_LIVES_MS: u64 = 1_000;

/// A scratch copy of the package, a link to its program in another folder, and a third folder to start
/// from, so neither the package nor the repository is the current directory. Removed when dropped.
struct Layout {
    root: PathBuf,
    package: PathBuf,
    link: PathBuf,
    elsewhere: PathBuf,
}

impl Drop for Layout {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn layout(name: &str) -> Layout {
    let root = scratch(&format!("linked-start-{name}"));
    let package = root.join("package");
    let links = root.join("links");
    let elsewhere = root.join("elsewhere");
    for dir in [&package, &links, &elsewhere] {
        std::fs::create_dir_all(dir).expect("a scratch folder");
    }
    std::fs::copy(env!("CARGO_BIN_EXE_chrono"), package.join("chrono.exe")).expect("this build's chrono.exe");
    std::fs::copy(injected_library(), package.join("chrono_hook.dll")).expect("this build's hook");
    let catalogue = repo_root().join("crates").join("dates").join("catalogue");
    for kind in ["calendars", "presets"] {
        copy_catalogue(&catalogue.join(kind), &package.join(kind));
    }
    // Made before the link, so a machine that cannot make one is not left with the folder either.
    let place = Layout { root, link: links.join("chrono.exe"), package, elsewhere };
    if let Err(e) = std::os::windows::fs::symlink_file(place.package.join("chrono.exe"), &place.link) {
        panic!(
            "a symbolic link could not be made ({e}). Windows lets an account make one with Developer Mode on or \
             with administrator rights, and this one has neither, so the case is not measured here. CI runs it"
        );
    }
    place
}

fn copy_catalogue(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("a catalogue folder");
    for entry in std::fs::read_dir(from).expect("the repository's catalogue").flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "json") {
            std::fs::copy(&path, to.join(entry.file_name())).expect("a catalogue file");
        }
    }
}

fn said(out: &Output) -> String {
    format!(
        "exit {:?}, stdout: {} stderr: {}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

#[test]
fn chrono_started_through_a_link_reads_the_calendars_beside_the_program() {
    let place = layout("calendars");
    let out = Command::new(&place.link)
        .arg("calendars")
        .current_dir(&place.elsewhere)
        .output()
        .expect("chrono through the link must run");
    let context = said(&out);
    assert_eq!(out.status.code(), Some(0), "{context}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let folder = stdout
        .lines()
        .find_map(|line| line.trim().strip_prefix("folder:"))
        .map(str::trim)
        .unwrap_or_else(|| panic!("the listing names no folder. {context}"));
    // Both sides canonical: a scratch folder can come back through a short 8.3 name on one side only.
    let want = std::fs::canonicalize(place.package.join("calendars")).expect("the package's calendars");
    let got = std::fs::canonicalize(folder).unwrap_or_else(|e| panic!("the folder it named is not there ({e}). {context}"));
    assert_eq!(got, want, "chrono through the link read another calendars folder. {context}");
}

#[test]
fn a_session_started_through_a_link_finds_the_hook_beside_the_program() {
    let _session = one_real_session_at_a_time();
    let place = layout("session");
    let file = place.root.join("probe.txt");
    let me = std::env::current_exe().expect("the test binary knows its own path");
    let out = Command::new(&place.link)
        .args([
            "run",
            &me.display().to_string(),
            "--at",
            "2061-03-01T09:00:00",
            "--zone",
            "+00:00",
            "--args",
            &format!("--ignored --exact {PROBE} --test-threads 1"),
        ])
        .env(PROBE_FILE, &file)
        .current_dir(&place.elsewhere)
        .output()
        .expect("chrono through the link must run");
    let context = said(&out);
    assert!(
        !context.contains("hook_dll_missing") && !context.contains("chrono_hook.dll not found"),
        "the core looked for the hook beside the link. {context}"
    );
    assert!(file.is_file(), "the target never ran under the session. {context}");
}

/// The target of the session above: it lives past the guard window and writes down that it ran.
#[test]
#[ignore = "the target of the session test above, not a test on its own"]
fn probe_runs_under_the_linked_session() {
    let Some(file) = std::env::var_os(PROBE_FILE) else {
        return;
    };
    std::thread::sleep(std::time::Duration::from_millis(PROBE_LIVES_MS));
    std::fs::write(file, "ran").expect("the probe's file");
}

/// Every lookup of the program's own path goes through `own_path::own_exe`, which follows a link. A new
/// `std::env::current_exe()` anywhere else in the program's code would bring the bug back for whatever it
/// looks up, so it is refused here with the file and the line. Test code may ask for the test binary's own
/// path, which is no link: an item marked `#[cfg(test)]` and the file of a module declared that way are
/// skipped, and the program's code after such an item is read like the rest.
#[test]
fn the_program_asks_for_its_own_path_only_through_the_function_that_follows_a_link() {
    let src = repo_root().join("crates").join("cli").join("src");
    let files = files_under(&src, &["rs"]);
    let mut test_modules = Vec::new();
    let mut programs = Vec::new();
    for path in &files {
        let text = std::fs::read_to_string(path).expect("a source file");
        let (kept, modules) = program_lines(path, &text);
        test_modules.extend(modules.into_iter().map(|name| module_home(path).join(name)));
        programs.push((path, kept));
    }
    let mut asked = Vec::new();
    let mut follower_asks = false;
    let mut read = 0;
    for (path, kept) in &programs {
        if test_modules.iter().any(|module| **path == module.with_extension("rs") || path.starts_with(module)) {
            continue;
        }
        read += 1;
        for (number, line) in kept {
            if line.trim_start().starts_with("//") || !line.contains("current_exe(") {
                continue;
            }
            if path.file_name().is_some_and(|name| name == "own_path.rs") {
                follower_asks = true;
            } else {
                asked.push(format!("{}:{number}", path.display()));
            }
        }
    }
    assert!(read >= 20, "the scan read {read} source files under {} - not the program", src.display());
    assert!(!test_modules.is_empty(), "no module declared #[cfg(test)] was found, so the scan no longer knows the layout it skips");
    assert!(follower_asks, "own_path.rs no longer asks for the path itself, so this scan would pass over nothing");
    assert!(asked.is_empty(), "the program's own path asked for without following a link (use own_path::own_exe): {asked:?}");
}

/// The lines of `text` that are the program's, numbered from 1, and the names of the modules it declares
/// `#[cfg(test)]` without a body (their files hold test code only). An item marked `#[cfg(test)]` is left
/// out: one line when it ends with `;`, a block opened on its line up to the line that closes it at the
/// attribute's own indentation, the way every block in this crate is laid out. Any other shape, or a block
/// that never closes, stops the test with its place, so a layout this cannot read hides nothing.
fn program_lines(path: &Path, text: &str) -> (Vec<(usize, String)>, Vec<String>) {
    let lines: Vec<&str> = text.lines().collect();
    let mut kept = Vec::new();
    let mut modules = Vec::new();
    let mut at = 0;
    while at < lines.len() {
        let line = lines[at];
        let trimmed = line.trim_start();
        let Some(rest) = trimmed.strip_prefix("#[cfg(test)]") else {
            kept.push((at + 1, line.to_string()));
            at += 1;
            continue;
        };
        let indent = &line[..line.len() - trimmed.len()];
        let mut item = at;
        if rest.trim().is_empty() {
            item += 1;
            while lines.get(item).is_some_and(|l| l.trim_start().starts_with("#[") || l.trim_start().starts_with("//")) {
                item += 1;
            }
        }
        let header = lines.get(item).map_or("", |l| l.trim());
        let header = header.strip_prefix("#[cfg(test)]").map_or(header, str::trim);
        if header.ends_with(';') {
            let declared = header.trim_start_matches("pub(crate) ").trim_start_matches("pub ");
            if let Some(name) = declared.strip_prefix("mod ").and_then(|tail| tail.strip_suffix(';')) {
                modules.push(name.trim().to_string());
            }
            at = item + 1;
            continue;
        }
        let place = format!("{}:{}", path.display(), at + 1);
        assert!(
            header.ends_with('{'),
            "{place}: the #[cfg(test)] item opens neither a block nor ends with `;`, so this scan cannot tell where the program goes on"
        );
        let close = [format!("{indent}}}"), format!("{indent}}};")];
        let end = (item + 1..lines.len()).find(|&n| close.iter().any(|c| lines[n].trim_end() == c.as_str()));
        let end = end.unwrap_or_else(|| {
            panic!("{place}: the #[cfg(test)] item never closes at its own indentation, so this scan cannot tell where the program goes on")
        });
        at = end + 1;
    }
    (kept, modules)
}

/// The folder that holds the files of the modules `path` declares: its own folder for `main.rs`, `lib.rs`
/// and `mod.rs`, a folder named after it for any other file.
fn module_home(path: &Path) -> PathBuf {
    let folder = path.parent().expect("a source file lives in a folder");
    let owns_its_folder = path.file_name().is_some_and(|name| name == "main.rs" || name == "lib.rs" || name == "mod.rs");
    if owns_its_folder { folder.to_path_buf() } else { folder.join(path.file_stem().expect("a source file has a name")) }
}
