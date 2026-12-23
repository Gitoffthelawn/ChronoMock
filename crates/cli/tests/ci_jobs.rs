//! What the jobs of the CI workflow add up to.
//!
//! The gates are three jobs that run side by side, and the rule for the branch asks for one check over them. That leaves
//! two ways to a green pull request nobody tested, and GitHub reports neither: a job the check does not wait for, and a
//! test program that is in none of the jobs. A third is the date library, which a pull request runs on Linux and macOS
//! only when it touches it: a list of folders with one missing is as green as a full one.
//!
//! Each reader here is asked about the real file and about copies of it with one thing broken, so a guard that stopped
//! seeing a fault goes red itself.

#[path = "support/repo_root.rs"]
mod repo_root;
#[path = "support/run_line.rs"]
mod run_line;
#[path = "support/workflow_jobs.rs"]
mod workflow_jobs;

use std::collections::BTreeSet;

use repo_root::repo_root;
use run_line::run_line;
use workflow_jobs::workflow_jobs;

/// The jobs the verdict says nothing about, for the reasons at the top of ci.yml.
const BESIDE_THE_GATES: [&str; 2] = ["installer", "library"];

/// The check the rule for the branch asks for by name. Another name leaves every pull request waiting for a check that
/// never comes.
const REQUIRED: &str = "    name: Gates";

fn workflow(name: &str) -> String {
    let path = repo_root().join(".github").join("workflows").join(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{} must be readable: {e}", path.display()));
    text.replace("\r\n", "\n")
}

/// The file with one thing in it changed. The change has to be there to make, or the copy would be the file itself and
/// the canary would ask nothing.
fn broken(text: &str, from: &str, to: &str) -> String {
    let copy = text.replacen(from, to, 1);
    assert_ne!(copy, text, "{from:?} is no longer in the workflow, so this canary breaks nothing");
    copy
}

#[test]
fn the_one_required_check_answers_for_every_job_of_the_gates() {
    let ci = workflow("ci.yml");
    assert_eq!(verdict_fault(&ci), None);

    for (from, to) in [
        ("needs: [rust, sessions, csharp]", "needs: [rust, csharp]"),
        ("    if: always()", "    if: success()"),
        (r#".result == "success""#, r#".result != "failure""#),
        ("    name: Gates", "    name: The gates"),
        ("  sessions:\n", "  sessions:\n    if: github.event_name == 'push'\n"),
        ("  csharp:\n", "  csharp:\n    continue-on-error: true\n"),
        ("  installer:\n", "  another:\n    runs-on: windows-latest\n  installer:\n"),
    ] {
        assert_ne!(verdict_fault(&broken(&ci, from, to)), None, "{from:?} written as {to:?} was not seen");
    }
}

/// Why the check named Gates could be green over gates that did not pass, if it could.
fn verdict_fault(ci: &str) -> Option<String> {
    let jobs = workflow_jobs(ci);
    let named: Vec<&(String, String)> = jobs.iter().filter(|(_, body)| body.lines().any(|l| l == REQUIRED)).collect();
    let [(verdict, body)] = named[..] else {
        return Some(format!("{} jobs are called Gates", named.len()));
    };
    if !body.lines().any(|l| l == "    if: always()") {
        return Some("a red job would skip the check, and GitHub reports a skipped check as a passed one".into());
    }
    if !body.contains(r#"jq -e 'length > 0 and all(.[]; .result == "success")' <<< "$NEEDS""#) {
        return Some("the check no longer asks each job for the word success, or its answer is not the step's".into());
    }

    let needs: BTreeSet<&str> = body
        .lines()
        .find_map(|l| l.strip_prefix("    needs: [")?.strip_suffix(']'))
        .map(|names| names.split(',').map(str::trim).collect())
        .unwrap_or_default();
    let gates: BTreeSet<&str> =
        jobs.iter().map(|(name, _)| name.as_str()).filter(|name| name != verdict && !BESIDE_THE_GATES.contains(name)).collect();
    if needs != gates {
        return Some(format!("the check waits for {needs:?}, and the gates are {gates:?}"));
    }

    jobs.iter()
        .filter(|(name, _)| gates.contains(name.as_str()))
        .find(|(_, body)| body.lines().any(|l| l.starts_with("    if:")) || body.contains("continue-on-error"))
        .map(|(name, _)| format!("the job {name} may be skipped, or fail without being red"))
}

#[test]
fn the_jobs_together_run_every_test_program_once() {
    let ci = workflow("ci.yml");
    let files = test_files();
    assert!(files.len() > 40, "{} test files were found beside this one", files.len());
    assert_eq!(split_fault(&ci, &files), None);

    for (from, to) in [
        ("--test '[i-z]*'", "--test '[j-z]*'"),
        ("--test '[i-z]*'", "--test '[h-z]*'"),
        ("--test '[i-z]*'", "--test '[i-z]*' -- --skip slow"),
        ("--test '[i-z]*'", "--test 'session*'"),
        ("--bins --test", "--test"),
        ("cargo test --workspace --exclude chrono-cli", "cargo test --workspace"),
        ("cargo test --workspace --exclude chrono-cli", "echo skipped"),
    ] {
        assert_ne!(split_fault(&broken(&ci, from, to), &files), None, "{from:?} written as {to:?} was not seen");
    }
}

/// The names of the program's test files, this one among them.
fn test_files() -> Vec<String> {
    let folder = repo_root().join("crates").join("cli").join("tests");
    let mut names: Vec<String> = std::fs::read_dir(&folder)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", folder.display()))
        .map(|entry| entry.expect("directory entry").path())
        .filter(|path| path.extension().is_some_and(|e| e == "rs"))
        .map(|path| path.file_stem().expect("a file name").to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// The test program that the `cargo test` commands of the workflow leave out or run twice, or the command this reader
/// does not know. Knowing each word is the point: a filter after `--` runs less than the command seems to.
fn split_fault(ci: &str, files: &[String]) -> Option<String> {
    let bodies: String = workflow_jobs(ci).into_iter().map(|(_, body)| body).collect();
    let commands: Vec<&str> = bodies.lines().map(run_line).filter(|l| l.starts_with("cargo test")).collect();

    let (rest, program): (Vec<&str>, Vec<&str>) =
        commands.iter().partition(|c| **c == "cargo test --workspace --exclude chrono-cli");
    if rest.len() != 1 {
        return Some(format!("{} commands run the tests of the other crates: {commands:?}", rest.len()));
    }

    let mut unit_tests = 0;
    let mut ranges = Vec::new();
    for command in program {
        let unknown = Some(format!("{command:?} is not a command this guard knows"));
        let Some(arguments) = command.strip_prefix("cargo test -p chrono-cli ") else {
            return unknown;
        };
        let mut words = arguments.split_whitespace();
        while let Some(word) = words.next() {
            let range = (word == "--test").then(|| words.next().and_then(first_letters)).flatten();
            match range {
                Some(range) => ranges.push(range),
                None if word == "--bins" => unit_tests += 1,
                None => return unknown,
            }
        }
    }
    if unit_tests != 1 {
        return Some(format!("the program's own unit tests are run {unit_tests} times"));
    }
    files.iter().find_map(|name| {
        let first = *name.as_bytes().first()?;
        let times = ranges.iter().filter(|(from, to)| (*from..=*to).contains(&first)).count();
        (times != 1).then(|| format!("the test file {name} is run {times} times"))
    })
}

/// The first and the last letter of `'[a-h]*'`, the one kind of pattern the workflow uses.
fn first_letters(pattern: &str) -> Option<(u8, u8)> {
    match pattern.as_bytes() {
        [b'\'', b'[', from, b'-', to, b']', b'*', b'\''] => Some((*from, *to)),
        _ => None,
    }
}

#[test]
fn the_date_library_is_asked_on_the_systems_the_gates_are_not() {
    let (ci, library) = (workflow("ci.yml"), workflow("library.yml"));
    assert_eq!(library_fault(&ci, &library), None);

    // A release publishes the library, and asks for a green run of ci.yml on its commit. One of a pull request says
    // nothing about the library on those systems.
    let release = workflow("release.yml");
    let asks = |l: &str| l.contains("workflows/ci.yml/runs?") && l.contains(r#"select(.event != "pull_request")"#);
    assert!(release.lines().any(asks), "a release would take the run of a pull request for an answer about the date library");

    for (from, to) in [
        ("uses: ./.github/workflows/library.yml", "uses: ./.github/workflows/other.yml"),
        ("if: github.event_name != 'pull_request'\n", "if: github.event_name == 'workflow_dispatch'\n"),
    ] {
        assert_ne!(library_fault(&broken(&ci, from, to), &library), None, "{from:?} written as {to:?} was not seen");
    }
    for (from, to) in [
        ("      - crates/dates/**\n", ""),
        ("      - npm/**\n", ""),
        ("  workflow_call:\n", ""),
        ("macos-latest, ", ""),
    ] {
        assert_ne!(library_fault(&ci, &broken(&library, from, to)), None, "{from:?} written as {to:?} was not seen");
    }
}

/// What leaves the date library untested on Linux and macOS, if anything does: on `main`, where ci.yml has to call for
/// it every time, or on a pull request that changes it, where the list of folders has to name what it is made of.
fn library_fault(ci: &str, library: &str) -> Option<String> {
    let jobs = workflow_jobs(ci);
    let Some((_, call)) = jobs.iter().find(|(name, _)| name == "library") else {
        return Some("ci.yml has no job called library".into());
    };
    for line in ["    uses: ./.github/workflows/library.yml", "    if: github.event_name != 'pull_request'"] {
        if !call.lines().any(|l| l == line) {
            return Some(format!("the call in ci.yml has no line {line:?}, so `main` may never be asked"));
        }
    }
    let asked = [
        "  workflow_call:",
        "      - crates/dates/**",
        "      - crates/dates-ffi/**",
        "      - python/**",
        "      - npm/**",
        "      - Cargo.lock",
        "        os: [ubuntu-latest, ubuntu-24.04-arm, macos-latest, macos-15-intel]",
    ];
    asked.into_iter().find(|line| !library.lines().any(|l| l == *line)).map(|line| format!("library.yml has no line {line:?}"))
}
