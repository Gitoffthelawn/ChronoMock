//! Code-hygiene guards that scale with the codebase.
//!
//! Nobody reads 18 000 lines of Rust and 11 000 of C# line by line. A rule written only in prose
//! erodes silently, and a guard promised in a document but absent from the code is worse than none
//! (untouchable rule 12). These are the rules this project could not otherwise keep.
//!
//! 🔴 **The file list is an ALLOW-list of trees, and that is the whole safety argument.** `tools/`,
//! `docs/`, `CLAUDE.md` and `CHANGELOG-DEV.md` exist on the maintainer's machine and in NO checkout -
//! they are outside git by design. A scan that walked the repository root would find a name used
//! here and dead in CI: green locally, red on the pull request, over a difference invisible in the
//! diff. Naming the trees that are actually committed makes that impossible rather than merely
//! guarded against. Measured 2026-09-06: restricting the scan to tracked trees changes nothing
//! today (the same single finding either way), so it costs nothing now and stops costing something
//! later.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

// ---------------------------------------------------------------------------------------------
// Shared: what "the repository" means to these guards
// ---------------------------------------------------------------------------------------------

/// Committed trees. Not `git ls-files`: shelling out to git would make the tests depend on a git
/// checkout, and a written list is also documentation of what the scan believes the repository is.
/// `names.rs` scans the same trees, held to this list by a test there.
const TRACKED_TREES: &[&str] = &[
    "crates",
    "gui",
    "site",
    "packaging",
    "assets",
    ".github",
    "tests",
    "npm",
    "python",
    ".cargo",
];

/// The directories at the root that are in no checkout: the maintainer's material and tools outside
/// git (`.gitignore`), build output, and the state of git and of editors.
const OUTSIDE_GIT: &[&str] =
    &[".git", ".claude", ".vs", ".vscode", ".idea", "docs", "tools", "target", "dist", "build", "node_modules"];

/// Every directory at the root is a tree the scans read or one no checkout has. A committed tree
/// missing from `TRACKED_TREES` is read by no scan here, and nothing else would say so: `npm/` arrived
/// with the npm package and `.cargo/` had been committed for months, both outside every scan, until
/// this test (2026-12-02).
#[test]
fn every_root_directory_is_scanned_or_outside_git() {
    let mut unknown = Vec::new();
    let mut seen = 0;
    for entry in std::fs::read_dir(repo_root()).expect("the repository root") {
        let path = entry.expect("directory entry").path();
        if !path.is_dir() {
            continue;
        }
        seen += 1;
        let name = path.file_name().unwrap_or_default().to_string_lossy().to_string();
        if !TRACKED_TREES.contains(&name.as_str()) && !OUTSIDE_GIT.contains(&name.as_str()) {
            unknown.push(name);
        }
    }
    assert!(seen >= TRACKED_TREES.len(), "only {seen} directories at the root");
    assert!(
        unknown.is_empty(),
        "{unknown:?} at the root is in neither list - add it to TRACKED_TREES if git tracks it, or to OUTSIDE_GIT \
         if no checkout has it"
    );
}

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

/// Build output, editor state and a Python virtual environment, which are in no checkout either.
const SKIP_DIRS: &[&str] = &["target", "obj", "bin", "node_modules", "__pycache__", ".venv", ".vs", ".git"];

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
}

/// Every committed file under the allow-listed trees whose name ends in one of `extensions`.
fn tracked_files(extensions: &[&str]) -> Vec<PathBuf> {
    let root = repo_root();
    let mut out = Vec::new();
    for tree in TRACKED_TREES.iter().copied() {
        // A listed tree that is not there is a list a move left behind, read as clean if skipped.
        assert!(root.join(tree).is_dir(), "{tree} is a tracked tree and is not in the repository");
        let mut stack = vec![root.join(tree)];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries {
                let path = entry.expect("directory entry").path();
                if path.is_dir() {
                    let name = path.file_name().unwrap_or_default().to_string_lossy().to_string();
                    if !SKIP_DIRS.contains(&name.as_str()) {
                        stack.push(path);
                    }
                } else if has_extension(&path, extensions) {
                    out.push(path);
                }
            }
        }
    }
    for name in ROOT_FILES.iter().copied() {
        let path = root.join(name);
        if path.is_file() && has_extension(&path, extensions) {
            out.push(path);
        }
    }
    out.sort();
    out
}

fn has_extension(path: &Path, extensions: &[&str]) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    extensions.contains(&ext)
}

/// Path relative to the repository root, with forward slashes, for messages that read the same on
/// every machine.
fn rel(path: &Path) -> String {
    let root = repo_root().canonicalize().expect("repo root exists");
    let full = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    full.strip_prefix(&root)
        .unwrap_or(&full)
        .to_string_lossy()
        .replace('\\', "/")
}

/// A source line with its line comment removed, so a rule can be WRITTEN ABOUT in the very file it
/// governs. Deliberately naive about strings: a forbidden API named inside a string literal is
/// still worth a red test.
fn code_only(line: &str) -> &str {
    let trimmed = line.trim_start();
    if trimmed.starts_with("//") || trimmed.starts_with('#') && trimmed.starts_with("#!") {
        return "";
    }
    match line.find("//") {
        Some(cut) => &line[..cut],
        None => line,
    }
}

// ---------------------------------------------------------------------------------------------
// H1. The system clock is never set
// ---------------------------------------------------------------------------------------------

/// The mutation registry, `tests/mutation/entries.json`. Every entry quotes the code it breaks, so a
/// name in it is a quotation and never a use - read as a consumer, it would keep alive any definition
/// an entry happens to quote, and the dead-code scan would go blind exactly where a guard was proven.
fn is_mutation_registry(path: &Path) -> bool {
    rel(path) == "tests/mutation/entries.json"
}

/// This test file, which several scans must skip: it names what it forbids.
fn is_this_file(path: &Path) -> bool {
    path.file_name().and_then(|n| n.to_str()) == Some("hygiene.rs")
}

/// Win32 and shell entry points that change the machine's own clock or time zone.
///
/// `Win32_System_Time` is already enabled in the `windows` crate features (the zone TYPES come from
/// there), so `SetSystemTime` is one line away from compiling at any moment.
const CLOCK_SETTERS: &[&str] = &[
    "SetSystemTime",
    "SetLocalTime",
    "SetSystemTimeAdjustment",
    "SetTimeZoneInformation",
    "SetDynamicTimeZoneInformation",
    "NtSetSystemTime",
    "w32tm",
];

/// Untouchable rule 1: the system clock is never changed, in any mode. That is not one rule among
/// several - it is the entire promise of the product (chrono-mock.md section 10), and until this
/// test existed nothing checked it.
#[test]
fn nothing_in_the_repository_sets_the_system_clock() {
    let mut offenders = Vec::new();
    let files = tracked_files(&["rs", "cs", "ps1", "yml", "xaml"]);
    for path in &files {
        // 🔴 Except this file, and it is not an optimisation. `CLOCK_SETTERS` lives here, so every
        // name the guard watches is also written here - and the guard would report ITSELF as the
        // violation while saying nothing about the seven names it is meant to watch. It disarms
        // itself in the act of listing what it forbids.
        if is_this_file(path) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(path) else {
            continue;
        };
        for (number, line) in text.lines().enumerate() {
            let code = code_only(line);
            for api in CLOCK_SETTERS.iter().copied() {
                if code.contains(api) {
                    offenders.push(format!("{}:{} calls {api}", rel(path), number + 1));
                }
            }
        }
    }

    // The canary every scan here carries: one that reads nothing finds no violation and looks
    // exactly like one that works.
    assert!(
        files.len() >= 40,
        "the clock-setter scan read only {} files - it is looking in the wrong place",
        files.len()
    );
    assert!(
        offenders.is_empty(),
        "untouchable rule 1 violated - Chrono Mock never changes the system clock: {offenders:?}"
    );
}

// ---------------------------------------------------------------------------------------------
// H4. The injected detours neither allocate nor panic
// ---------------------------------------------------------------------------------------------

/// Things a detour must not do. Allocation and formatting are the performance half; panicking is
/// the correctness half, and the more serious one: a Rust panic unwinding across the `extern
/// "system"` boundary into the target's own code is undefined behaviour, which is why the root
/// `Cargo.toml` also turns overflow checks OFF for `chrono-hook` and `chrono-ctl` in release.
const DETOUR_FORBIDDEN: &[&str] = &[
    "format!",
    "String::",
    "Vec::",
    "vec!",
    "to_string()",
    "to_owned()",
    "Box::",
    "println!",
    "eprintln!",
    "panic!",
    ".unwrap()",
    ".expect(",
];

/// Every detour in the hook, by the naming convention the file already follows.
fn hook_detours(text: &str) -> BTreeMap<String, (usize, usize)> {
    let mut out = BTreeMap::new();
    let lines: Vec<&str> = text.lines().collect();
    for (i, line) in lines.iter().enumerate() {
        let Some(rest) = line.strip_prefix("unsafe extern \"system\" fn h_") else {
            continue;
        };
        let name = format!(
            "h_{}",
            rest.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .next()
                .unwrap_or("")
        );
        let mut depth = 0i32;
        let mut seen = false;
        let mut end = i;
        for (j, l) in lines.iter().enumerate().skip(i) {
            depth += l.matches('{').count() as i32 - l.matches('}').count() as i32;
            if l.contains('{') {
                seen = true;
            }
            if seen && depth == 0 {
                end = j;
                break;
            }
        }
        out.insert(name, (i, end));
    }
    out
}

/// The hot path of the product: 36 detours running inside someone else's process.
///
/// Scoped to the detours rather than the file, because the INSTALLATION path (`DllMain`, hook
/// registration) legitimately formats diagnostic strings - measured, all twelve `format!` calls in
/// the hook live there. The rule is about what runs on every clock read.
#[test]
fn hook_detours_do_not_allocate_or_panic() {
    let path = repo_root().join("crates/hook/src/lib.rs");
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    let detours = hook_detours(&text);
    let lines: Vec<&str> = text.lines().collect();

    let mut offenders = Vec::new();
    for (name, (start, end)) in &detours {
        for (offset, line) in lines[*start..=*end].iter().enumerate() {
            let code = code_only(line);
            for bad in DETOUR_FORBIDDEN.iter().copied() {
                if code.contains(bad) {
                    offenders.push(format!("{name} (line {}) uses {bad}", start + offset + 1));
                }
            }
        }
    }

    // The canary, and it is doing more than usual here: it also catches a RENAMED convention. If
    // the detours stop being called `h_*`, the scan finds nothing and would pass silently.
    assert!(
        detours.len() >= 30,
        "found only {} detours in the hook - the naming convention changed and this guard went \
         blind; fix the scan, not this number",
        detours.len()
    );
    assert!(
        offenders.is_empty(),
        "a detour allocates or can panic, and a panic across the FFI boundary into the target is \
         undefined behaviour: {offenders:?}"
    );
}

/// The functions of the hook that may allocate or format, each with why (R5-A11). The scan above stops
/// at the detour bodies, so a helper a detour calls kept its allocation out of sight - `h_cpw` reaches
/// `begin_remote_load` and its `vec!` through `inherit_into_child`. Everything else the hook defines
/// outside its tests is held to the detour's rule. The list only shrinks: an entry that no longer
/// allocates is red as well.
const HOOK_MAY_ALLOCATE: &[(&str, &str)] = &[
    ("DllMain", "the loader's call that runs the install, before a detour is live"),
    ("install", "installs every detour at DllMain, before one of them is live"),
    ("make_hook", "creates one detour during the install"),
    ("make_kernelbase_copy_hook", "creates the detour on kernelbase's copy during the install"),
    ("kernelbase_side", "follows a kernel32 entry into kernelbase during the install"),
    ("enable_or_take_back", "switches the detours on during the install"),
    ("pin_self", "pins the hook's own module during the install"),
    ("late_scan", "the watcher thread's look for modules that arrived late, outside every detour"),
    ("late_one", "creates one late detour on the watcher thread"),
    ("enable_one_late", "switches one late detour on, on the watcher thread"),
    (
        "begin_remote_load",
        "loads the hook into a child the target starts - once per process start, never on a clock read",
    ),
    ("inherit_into_debugged_child", "the same, for a child started under a debugger"),
    ("debugged_child_proc", "the thread that waits on a child started under a debugger"),
];

/// The functions on the list above that a detour may reach through its helpers, each with why. Every
/// other one is out of every detour's reach through any chain of calls, not only a direct one: a
/// direct-call check missed `h_* -> detached -> ensure_watcher -> start_watcher -> log` while `log`
/// built a `CString` (review round of #131). The list only shrinks, and an entry no detour reaches any
/// more is red.
const DETOUR_MAY_REACH: &[(&str, &str)] = &[
    (
        "begin_remote_load",
        "a detour of process creation gives the child the hook - a process start, not a clock read",
    ),
    ("inherit_into_debugged_child", "the same, for a child started under a debugger"),
];

/// Every function the hook defines in `text`, by its name and its first line, with the last line of its
/// body. Keyed by both, so two functions of one name (`drop` in two impls) are two entries - keyed by the
/// name alone, the second hid the first. A declaration without a body (a trait's method) is left out.
fn hook_functions(text: &str) -> BTreeMap<(String, usize), usize> {
    let mut out = BTreeMap::new();
    let lines: Vec<&str> = text.lines().collect();
    for (i, line) in lines.iter().enumerate() {
        let mut rest = code_only(line).trim_start();
        for prefix in ["pub(crate) ", "pub ", "const ", "unsafe ", "extern \"system\" "] {
            rest = rest.strip_prefix(prefix).unwrap_or(rest);
        }
        let Some(after) = rest.strip_prefix("fn ") else {
            continue;
        };
        let name: String = after.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
        let (mut depth, mut seen) = (0i32, false);
        for (j, l) in lines.iter().enumerate().skip(i) {
            let code = code_only(l);
            depth += code.matches('{').count() as i32 - code.matches('}').count() as i32;
            seen |= code.contains('{');
            if !seen && code.trim_end().ends_with(';') {
                break;
            }
            if seen && depth == 0 {
                out.insert((name.clone(), i), j);
                break;
            }
        }
    }
    out
}

/// Whether `code` calls `name` - the name followed by `(`, not as the tail of a longer name or a method.
fn calls(code: &str, name: &str) -> bool {
    let call = format!("{name}(");
    code.match_indices(&call).any(|(at, _)| {
        code[..at].chars().next_back().is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_' || c == '.'))
    })
}

/// Every function of the hook a detour (`h_*`) reaches through any chain of calls, by name. Calls are
/// read by name, so two functions of one name share what they call - which can only add a path, never
/// hide one. A function handed to the system as a thread's start is not a call, and its thread is not
/// a detour's.
fn reached_from_detours(functions: &BTreeMap<(String, usize), usize>, lines: &[&str]) -> BTreeSet<String> {
    let names: BTreeSet<&str> = functions.keys().map(|(name, _)| name.as_str()).collect();
    let mut callees: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for ((name, start), end) in functions {
        let found = callees.entry(name.as_str()).or_default();
        for line in &lines[*start..=*end] {
            let code = code_only(line);
            for callee in names.iter().filter(|callee| **callee != name.as_str()) {
                if calls(code, callee) {
                    found.insert(callee);
                }
            }
        }
    }
    let mut reached = BTreeSet::new();
    let mut todo: Vec<&str> = names.iter().copied().filter(|name| name.starts_with("h_")).collect();
    while let Some(caller) = todo.pop() {
        for callee in callees.get(caller).into_iter().flatten() {
            if reached.insert(callee.to_string()) {
                todo.push(callee);
            }
        }
    }
    reached
}

#[test]
fn the_hook_allocates_only_where_it_says_why() {
    let path = repo_root().join("crates/hook/src/lib.rs");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    let production = text.find("#[cfg(test)]\nmod tests").map_or(text.as_str(), |cut| &text[..cut]);
    let functions = hook_functions(production);
    let lines: Vec<&str> = production.lines().collect();
    // The canary: a definition rule that found nothing would pass a hook that allocates everywhere.
    assert!(functions.len() >= 100, "found only {} functions in the hook - the scan went blind", functions.len());

    let allocating: BTreeSet<&str> = functions
        .iter()
        .filter(|((_, start), end)| {
            lines[*start..=**end].iter().any(|l| DETOUR_FORBIDDEN.iter().any(|bad| code_only(l).contains(bad)))
        })
        .map(|((name, _), _)| name.as_str())
        .collect();
    let listed: BTreeSet<&str> = HOOK_MAY_ALLOCATE.iter().map(|(name, _)| *name).collect();
    let unlisted: Vec<_> = allocating.difference(&listed).collect();
    assert!(
        unlisted.is_empty(),
        "a function of the hook allocates or can panic without saying why - make it not, or list it in \
         HOOK_MAY_ALLOCATE with the reason it never runs on a clock read: {unlisted:?}"
    );
    let stale: Vec<_> = listed.difference(&allocating).collect();
    assert!(stale.is_empty(), "listed in HOOK_MAY_ALLOCATE and no longer allocating - take it off: {stale:?}");

    // What a detour reaches, through any chain of helpers. The canary: the watcher's start is on nearly
    // every detour's path (`detached`), and a call scan that does not find it has gone blind.
    let reached = reached_from_detours(&functions, &lines);
    assert!(reached.contains("start_watcher"), "no detour reaches start_watcher - the call scan went blind");
    let may_reach: BTreeSet<&str> = DETOUR_MAY_REACH.iter().map(|(name, _)| *name).collect();
    let on_a_detour: Vec<_> = listed.iter().filter(|name| reached.contains(**name) && !may_reach.contains(**name)).collect();
    assert!(
        on_a_detour.is_empty(),
        "a detour reaches a function that allocates - make it not allocate, or keep it off the detour's \
         path: {on_a_detour:?}"
    );
    let stale_reach: Vec<_> = may_reach.iter().filter(|name| !reached.contains(**name) || !listed.contains(**name)).collect();
    assert!(stale_reach.is_empty(), "DETOUR_MAY_REACH names what no detour reaches or what no longer allocates: {stale_reach:?}");
}

/// Two functions of one name are two entries, so the first one's body is read as well as the second's.
#[test]
fn two_functions_of_one_name_are_both_read() {
    let hook = "impl Drop for A {\n    fn drop(&mut self) {\n        let v = vec![1];\n    }\n}\nimpl Drop for B {\n    fn drop(&mut self) {\n        close();\n    }\n}\n";
    let functions = hook_functions(hook);
    let drops: Vec<_> = functions.keys().filter(|(name, _)| name == "drop").collect();
    assert_eq!(drops.len(), 2, "{functions:?}");
}

/// The reach follows a chain, not only a direct call, and a method or a longer name is no call.
#[test]
fn the_reach_of_a_detour_follows_every_chain_of_calls() {
    let hook = "fn h_read() {\n    detached();\n    x.alone();\n    alones();\n}\nfn detached() {\n    start();\n}\n\
                fn start() {\n    note(\"x\");\n}\nfn note(m: &str) {\n    keep(m);\n}\nfn keep(m: &str) {\n    m.len();\n}\n\
                fn alone() {\n    keep(\"y\");\n}\n";
    let functions = hook_functions(hook);
    let lines: Vec<&str> = hook.lines().collect();
    let reached = reached_from_detours(&functions, &lines);
    assert_eq!(reached, ["detached", "keep", "note", "start"].iter().map(|s| s.to_string()).collect());
}

// ---------------------------------------------------------------------------------------------
// H5. The logical core never swallows an error
// ---------------------------------------------------------------------------------------------

/// `chrono-core`, the date library beneath it and the library's C interface are the layers that do no
/// I/O and touch no Windows API: their result is a returned value, never a side effect (docs/07
/// section 3). A discarded error
/// there is always a hidden defect, so the rule can be absolute - unlike in the mechanism and the
/// CLI, where 74 `let _ =` are legitimate Win32 returns (measured 2026-09-06) and a blanket ban would
/// need an exception list longer than itself.
#[test]
fn the_logical_core_never_discards_an_error() {
    let mut offenders = Vec::new();
    // Each root with the fewest files it has today, so a move that empties one is seen rather than
    // passed over as clean.
    for (root, least) in [("crates/core/src", 1), ("crates/dates/src", 11), ("crates/dates-ffi/src", 1)] {
        let (files, found) = discarded_errors(&rust_sources_under(root));
        offenders.extend(found);
        assert!(files >= least, "the scan of {root} read only {files} production files");
    }

    assert!(
        offenders.is_empty(),
        "the logical core discarded an error - it does no I/O, so this is always a hidden bug, \
         never a Win32 return worth ignoring: {offenders:?}"
    );
}

/// Every Rust source under `root` (a directory from the repository root), as `(path, text)`.
fn rust_sources_under(root: &str) -> Vec<(String, String)> {
    let mut sources = Vec::new();
    let mut stack = vec![repo_root().join(root)];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("cannot read {root}: {e}")) {
            let path = entry.expect("directory entry").path();
            if path.is_dir() {
                stack.push(path);
            } else if has_extension(&path, &["rs"]) {
                let text = std::fs::read_to_string(&path).expect("a Rust source is readable");
                sources.push((rel(&path), text));
            }
        }
    }
    sources
}

/// The code that ships, out of one crate's sources (`(path, text)`): a file compiled for the tests
/// only (`#[cfg(test)] mod search;`) is left out whole, and in every other source each `#[cfg(test)]`
/// item is blanked ([`without_test_items`]) and everything else is kept, wherever it stands in the
/// file, with its line numbers.
fn production_sources(sources: &[(String, String)]) -> Vec<(String, String)> {
    let test_only: Vec<String> = sources.iter().flat_map(|(r, text)| test_only_files(r, text)).collect();
    sources
        .iter()
        .filter(|(r, _)| !test_only.contains(r))
        .map(|(path, text)| (path.clone(), without_test_items(path, text)))
        .collect()
}

/// The discarded errors in the production code of one crate's sources (`(path, text)`), and how many
/// production files were read. Tests may discard freely - they are asserting, not handling - so only
/// [`production_sources`] is read.
fn discarded_errors(sources: &[(String, String)]) -> (usize, Vec<String>) {
    let production = production_sources(sources);
    let mut found = Vec::new();
    for (path, text) in &production {
        for (number, line) in text.lines().enumerate() {
            let code = code_only(line);
            for bad in ["let _ = ", ".ok();", "if let Err(_)"] {
                if code.contains(bad) {
                    found.push(format!("{path}:{} has `{bad}`", number + 1));
                }
            }
        }
    }
    (production.len(), found)
}

/// The canary of the scan above: a discard after a test file declared at the top of `lib.rs` is
/// found, one in that test file and one in the test module are not.
#[test]
fn the_discard_scan_reads_past_a_test_file_declared_at_the_top() {
    let lib = "#[cfg(test)]\nmod search;\n\npub fn f(x: Option<i32>) {\n    let _ = x;\n}\n\n#[cfg(test)]\nmod tests {\n    fn t() { let _ = 1; }\n}\n";
    let search = "pub(crate) fn g() {\n    let _ = 2;\n}\n";
    let sources = [
        ("crates/x/src/lib.rs".to_string(), lib.to_string()),
        ("crates/x/src/search.rs".to_string(), search.to_string()),
    ];
    let (files, found) = discarded_errors(&sources);
    assert_eq!(files, 1, "the test file counts as production");
    assert_eq!(found, ["crates/x/src/lib.rs:5 has `let _ = `"], "the discard in production was missed");
}

/// The canary of the item skip: a test-only helper's discard is not reported, a brace in its string
/// does not stretch it, and a production discard after the helper and one after the test module both
/// are.
#[test]
fn the_discard_scan_skips_test_items_and_reads_the_code_after_them() {
    let lib = "#[cfg(test)]\nmod search;\n\n#[cfg(test)]\nfn helper() -> [u8; 2] {\n    let _ = \"{\";\n    [0, 1]\n}\n\n\
               pub fn f(x: Option<i32>) {\n    let _ = x;\n}\n\n#[cfg(test)]\nmod tests {\n    fn t() { let _ = 1; }\n}\n\n\
               pub fn after(x: Option<i32>) {\n    let _ = x;\n}\n";
    let (files, found) = discarded_errors(&[("crates/x/src/lib.rs".to_string(), lib.to_string())]);
    assert_eq!(files, 1);
    assert_eq!(
        found,
        ["crates/x/src/lib.rs:11 has `let _ = `", "crates/x/src/lib.rs:20 has `let _ = `"],
        "a test item was read as production, or the code after one was not read"
    );
}

/// A test item whose brackets never close stops the scan, rather than taking the rest of the file for
/// test code.
#[test]
#[should_panic(expected = "never closes")]
fn a_test_item_that_never_closes_stops_the_discard_scan() {
    without_test_items("crates/x/src/lib.rs", "#[cfg(test)]\nmod tests {\n    fn t() {}\n");
}

/// `text` with every `#[cfg(test)]` item blanked line for line, so what is left is the code that ships
/// and a line number still points into the file.
///
/// An item ends at a `;` outside any bracket (`mod search;`) or where the brace of its body closes.
/// Attributes and brackets are read off the code alone ([`rust_code_mask`]), so a bracket in a string
/// or a comment is not counted. An item that never closes panics instead of hiding the rest of the
/// file. The line an item ends on is blanked whole.
fn without_test_items(path: &str, text: &str) -> String {
    let mask = rust_code_mask(text);
    let code: Vec<&str> = mask.lines().collect();
    let mut out: Vec<&str> = text.lines().collect();
    let mut i = 0;
    while i < code.len() {
        let Some(mut piece) = code[i].trim_start().strip_prefix("#[cfg(test)]") else {
            i += 1;
            continue;
        };
        let start = i;
        let mut depth = 0usize;
        while !test_item_ends(piece, &mut depth) {
            i += 1;
            piece = code.get(i).unwrap_or_else(|| panic!("{path}: a #[cfg(test)] item never closes"));
        }
        out[start..=i].fill("");
        i += 1;
    }
    out.join("\n")
}

/// A Rust source with every comment and literal turned into spaces and its newlines kept, read by the
/// same lexer as the name scan ([`skipped_at`]), so what is left is code, line for line.
fn rust_code_mask(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = chars.clone();
    let mut i = 0;
    while i < chars.len() {
        let skipped = if chars[i].is_alphanumeric() || chars[i] == '_' {
            let end = run_end(&chars, i);
            let word: String = chars[i..end].iter().collect();
            let Some(after) = rust_prefixed_literal(&chars, end, &word) else {
                i = end;
                continue;
            };
            after
        } else if let Some(end) = skipped_at(&chars, i, false) {
            end
        } else {
            i += 1;
            continue;
        };
        for c in &mut out[i..skipped.min(chars.len())] {
            if *c != '\n' {
                *c = ' ';
            }
        }
        i = skipped;
    }
    out.into_iter().collect()
}

/// Whether a test item ends within `code`, given the bracket depth it entered at, which is carried on.
fn test_item_ends(code: &str, depth: &mut usize) -> bool {
    for c in code.chars() {
        match c {
            '{' | '[' | '(' => *depth += 1,
            '}' | ']' | ')' => {
                *depth = depth.saturating_sub(1);
                if c == '}' && *depth == 0 {
                    return true;
                }
            }
            ';' if *depth == 0 => return true,
            _ => {}
        }
    }
    false
}

// ---------------------------------------------------------------------------------------------
// H6. The dependency direction, for the whole graph
// ---------------------------------------------------------------------------------------------

/// The layering docs/07 section 2 calls an invariant: dependencies point INWARD, and nothing in a
/// lower layer knows a higher one. `architecture.rs` guards one crate of that sentence -
/// `chrono-core` - and this guards the rest.
///
/// Written as the allowed set rather than a forbidden one: a new crate with no entry here fails
/// until somebody decides where it belongs, which is the point.
const ALLOWED_DEPENDENCIES: &[(&str, &[&str])] = &[
    // The date library is the bottom layer and goes out on its own to other systems, so it depends
    // on no chrono crate (rule 16 holds for it too), and on serde alone to read the calendar and
    // preset files it is handed as text.
    ("dates", &["serde", "serde_json"]),
    // The date library's C interface, which the JavaScript and Python packages load. The library and
    // the standard library alone, so what goes out to people carries no licence the library does not.
    ("dates-ffi", &["chronomock"]),
    ("core", &["chronomock"]),
    ("ctl", &[]),
    ("proto", &["serde", "serde_json"]),
    ("mech", &["chronomock", "chrono-core", "chrono-ctl", "windows"]),
    ("hook", &["chrono-ctl", "minhook", "windows"]),
    (
        "cli",
        &[
            "chronomock",
            "chrono-core",
            "chrono-mech",
            "chrono-proto",
            "serde",
            "serde_json",
            "windows",
            // Build-only: embeds the Windows version resource into the exe. Not linked into the
            // shipped binary, so it carries no third-party notice - its manifest says so.
            "winresource",
        ],
    ),
    // The site generator takes CHANNEL_COUNT from chrono-ctl at compile time rather than repeating
    // the number in prose; its own manifest carries the reasoning.
    ("site", &["chrono-ctl", "serde", "serde_json"]),
];

#[test]
fn every_crate_depends_only_on_the_layers_below_it() {
    let mut offenders = Vec::new();
    for (crate_name, allowed) in ALLOWED_DEPENDENCIES.iter().copied() {
        let path = repo_root()
            .join("crates")
            .join(crate_name)
            .join("Cargo.toml");
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
        let doc: toml::Table = toml::from_str(&text).expect("crate manifest is valid TOML");
        for table in ["dependencies", "build-dependencies"] {
            let Some(deps) = doc.get(table).and_then(|v| v.as_table()) else {
                continue;
            };
            for name in deps.keys() {
                if !allowed.contains(&name.as_str()) {
                    offenders.push(format!(
                        "chrono-{crate_name} depends on '{name}' in [{table}]"
                    ));
                }
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "the dependency direction of docs/07 section 2 is broken, or a dependency was added \
         without deciding which layer it belongs to: {offenders:?}"
    );
}

/// The guard for the guard above: the allowed set must cover every crate the workspace builds.
/// Without this, a new crate could be added and simply not be listed - and an unlisted crate is an
/// unguarded one, which is the failure this whole file exists to prevent.
#[test]
fn the_allowed_dependency_table_covers_every_crate() {
    let text = std::fs::read_to_string(repo_root().join("Cargo.toml"))
        .expect("workspace manifest is readable");
    let doc: toml::Table = toml::from_str(&text).expect("workspace manifest is valid TOML");
    let members: Vec<String> = doc
        .get("workspace")
        .and_then(|w| w.get("members"))
        .and_then(|m| m.as_array())
        .expect("the workspace lists its members")
        .iter()
        .filter_map(|v| v.as_str().map(|s| s.trim_start_matches("crates/").to_string()))
        .collect();

    let listed: Vec<&str> = ALLOWED_DEPENDENCIES.iter().map(|(n, _)| *n).collect();
    let missing: Vec<&String> = members
        .iter()
        .filter(|m| !listed.contains(&m.as_str()))
        .collect();
    assert!(
        missing.is_empty(),
        "these workspace crates have no entry in ALLOWED_DEPENDENCIES, so nothing guards their \
         dependency direction: {missing:?}"
    );
}

// ---------------------------------------------------------------------------------------------
// H2. Code nothing calls any more (Rust)
// ---------------------------------------------------------------------------------------------
//
// Measured 2026-09-06, and it is why this exists at all: `clippy -D warnings` catches an unused
// PRIVATE item and says nothing about a `pub` one - in a library crate AND in a binary crate. The
// probe that proved it injected both at once, so the silence about `pub` could not be mistaken for
// clippy failing to run. 472 of the workspace's definitions are private and already guarded; these
// 278 were not guarded by anything.

/// One definition the scan knows about.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Definition {
    name: String,
    file: String,
    line: usize,
}

/// Where a mention came from. `Tests` is deliberately not a consumer: a definition whose only
/// callers are its own tests is dead code with a test suite attached - it passes, it reads as
/// maintained, and nothing in the program would notice if it vanished.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Site {
    /// Inside the definition at this index in the definition list.
    Inside(usize),
    Tests,
    External,
}

/// The pure half of the dead-code scan: life SPREADS FROM ROOTS, to a fixed point.
///
/// 🔴 The direction matters and is the one place this improves on the file it was modelled on.
/// Accumulating deadness from the leaves - start with everything alive, cross out what has no
/// living mention - handles a CHAIN (a dead caller stops keeping its callee alive) but not a
/// CYCLE: two functions that only name each other each see one live mention and both survive
/// forever. Starting from the roots instead, a cycle nothing outside it reaches is correctly
/// reported. Proven by `two_definitions_that_only_call_each_other_are_both_reported`, which was
/// red until this was turned round.
fn unreferenced(definitions: &[Definition], mentions: &BTreeMap<String, Vec<Site>>) -> Vec<usize> {
    let mut alive: Vec<bool> = definitions
        .iter()
        .map(|d| {
            mentions
                .get(&d.name)
                .is_some_and(|sites| sites.contains(&Site::External))
        })
        .collect();
    loop {
        let mut grew = false;
        for (index, definition) in definitions.iter().enumerate() {
            if alive[index] {
                continue;
            }
            let reached = mentions.get(&definition.name).is_some_and(|sites| {
                sites.iter().any(|site| match site {
                    Site::External => true,
                    // A test is not a consumer, and a definition naming itself is recursion.
                    Site::Tests => false,
                    Site::Inside(other) => *other != index && alive[*other],
                })
            });
            if reached {
                alive[index] = true;
                grew = true;
            }
        }
        if !grew {
            return alive
                .iter()
                .enumerate()
                .filter_map(|(i, a)| (!a).then_some(i))
                .collect();
        }
    }
}

/// 🔴 Unreferenced ON PURPOSE, each with the reason it stays. A RATCHET: it may shrink and may not
/// grow without somebody deciding that it should. A list that absorbs whatever the scan finds is
/// not a guard, it is a place to put things.
const KNOWN_UNUSED: &[(&str, &str)] = &[];

/// What follows `#[cfg(test)]`, with its visibility taken off.
///
/// 🔴 Without this, `pub(crate) mod tests` - which a module writes when a sibling's tests share its
/// fakes - was not seen as a test module at all, and the whole of it counted as production. Its
/// mentions kept alive whatever they named. Found 2026-10-17 in `cdp/ws.rs`, when a helper that
/// only its tests call survived the scan and an identical one in another file did not.
fn after_test_attribute(text: &str) -> &str {
    let rest = text.trim_start();
    ["pub(crate) ", "pub(super) ", "pub "]
        .iter()
        .find_map(|visibility| rest.strip_prefix(visibility))
        .unwrap_or(rest)
}

fn production_rust(text: &str) -> &str {
    let mut from = 0;
    while let Some(hit) = text[from..].find("#[cfg(test)]") {
        let at = from + hit;
        if after_test_attribute(&text[at + "#[cfg(test)]".len()..]).starts_with("mod tests") {
            return &text[..at];
        }
        from = at + "#[cfg(test)]".len();
    }
    text
}

/// The files a source compiles for tests only - each `#[cfg(test)] mod name;` - as paths from the
/// repository root, both places the language allows (`name.rs` and `name/mod.rs`).
///
/// 🔴 Such a file lives in `src/` and is a test tree all the same: a helper there that only the
/// tests call is doing its job, not dead, and a call it makes is a test mention, not life. Before
/// this, the scan read these files as production, and which helper it accused came down to whether
/// its name happened to be an ordinary word somewhere else (`near`, `year` survived, `edge_i64` did
/// not). A source file that is neither `lib.rs`, `main.rs` nor `mod.rs` keeps its children in a
/// directory of its own name, so `run.rs` declaring `mod plan;` means `run/plan.rs`.
///
/// The declaration is read off the code alone ([`rust_code_mask`]): one in a comment would otherwise
/// take a file that ships out of every scan of shipped code, and a comment between the attribute and
/// `mod` would hide a test file.
fn test_only_files(rel_path: &str, text: &str) -> Vec<String> {
    let (dir, file) = rel_path.rsplit_once('/').unwrap_or(("", rel_path));
    let children = match file {
        "lib.rs" | "main.rs" | "mod.rs" => dir.to_string(),
        other => format!("{dir}/{}", other.trim_end_matches(".rs")),
    };
    let code = rust_code_mask(text);
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(hit) = code[from..].find("#[cfg(test)]") {
        from += hit + "#[cfg(test)]".len();
        let Some(rest) = after_test_attribute(&code[from..]).strip_prefix("mod ") else {
            continue;
        };
        let name: String = rest.chars().take_while(|c| is_identifier_char(*c)).collect();
        if !name.is_empty() && rest[name.len()..].trim_start().starts_with(';') {
            out.push(format!("{children}/{name}.rs"));
            out.push(format!("{children}/{name}/mod.rs"));
        }
    }
    out
}

/// Top-level `pub` definitions of a Rust source, with the line each one starts on.
///
/// Trait implementations are skipped whole: the language calls `fmt`, `from` and `drop` for you, so
/// nothing in the codebase names them. The cost is named rather than discovered later - a method in
/// such a block that really did die is invisible here. Fewer false accusations, more misses, which
/// is the right way round for a guard people have to believe.
fn pub_definitions(rel_path: &str, text: &str) -> Vec<Definition> {
    let mut out = Vec::new();
    let mut in_trait_impl = false;
    let mut depth = 0i32;
    for (index, line) in text.lines().enumerate() {
        if !in_trait_impl && line.starts_with("impl ") && line.contains(" for ") {
            in_trait_impl = true;
            depth = 0;
        }
        if in_trait_impl {
            depth += line.matches('{').count() as i32 - line.matches('}').count() as i32;
            if depth <= 0 && line.contains('}') {
                in_trait_impl = false;
            }
            continue;
        }
        let Some(rest) = line.strip_prefix("pub ").or_else(|| {
            line.strip_prefix("pub(crate) ")
                .or_else(|| line.strip_prefix("pub(super) "))
        }) else {
            continue;
        };
        // An export the operating system calls by address: nothing in this repository names it.
        if index > 0 && text.lines().nth(index - 1).is_some_and(|l| l.contains("no_mangle")) {
            continue;
        }
        // 🔴 `const` is a MODIFIER only in `const fn`. Treating it as one unconditionally made the
        // scan skip every `pub const NAME` in the workspace - including `CTL_SECTION_NAME`, the one
        // finding the prototype had already produced. A scan that silently drops a whole kind of
        // definition is the failure this file's canaries exist to catch, and this one slipped past
        // them because the count stayed plausible.
        let mut words: Vec<&str> = rest.split_whitespace().collect();
        while let Some(first) = words.first().copied() {
            let is_modifier = matches!(first, "unsafe" | "async" | "default" | "extern")
                || first.starts_with('"')
                || (first == "const" && words.get(1) == Some(&"fn"));
            if is_modifier {
                words.remove(0);
            } else {
                break;
            }
        }
        let Some(kind) = words.first().copied() else { continue };
        let mut words = words.into_iter().skip(1);
        if !["fn", "struct", "enum", "trait", "union", "type", "const", "static"].contains(&kind) {
            continue;
        }
        let Some(raw) = words.next() else { continue };
        let name: String = raw
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        if name.is_empty() || name.starts_with('_') || name == "main" {
            continue;
        }
        out.push(Definition {
            name,
            file: rel_path.to_string(),
            line: index + 1,
        });
    }
    out
}

fn is_identifier_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// Every identifier on a line, as whole words.
///
/// 🔴 EVERY word counts, including one inside a comment or a string, and that is a deliberate trade
/// rather than laziness: prose that still names a symbol is a sign somebody thinks it is alive, and
/// a guard that accuses living code is a guard people learn to ignore. The price is the other
/// direction - a definition whose name is an ordinary English word survives on prose alone - so this
/// catches an abandoned helper with a distinctive name and is not a substitute for reading.
fn identifiers(line: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in line.char_indices() {
        match (is_identifier_char(c), start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                out.push(&line[s..i]);
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        out.push(&line[s..]);
    }
    out
}

/// A file every mention in which is a test's: a test directory, a C# test project, and a file in
/// `src/` compiled for tests only (`test_only_files`).
fn is_test_tree(rel_path: &str, test_only: &std::collections::BTreeSet<String>) -> bool {
    rel_path.contains("/tests/") || rel_path.contains(".Tests/") || test_only.contains(rel_path)
}

/// Every Rust source as `(path, text, is production)`, and the files compiled for tests only - which
/// live in `src/` and are marked as not production here.
fn rust_sources() -> (Vec<(String, String, bool)>, std::collections::BTreeSet<String>) {
    let mut sources = Vec::new();
    for path in tracked_files(&["rs"]) {
        let r = rel(&path);
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let is_production_source = r.starts_with("crates/") && r.contains("/src/");
        sources.push((r, text, is_production_source));
    }
    let test_only: std::collections::BTreeSet<String> = sources
        .iter()
        .filter(|(_, _, is_production_source)| *is_production_source)
        .flat_map(|(r, text, _)| test_only_files(r, text))
        .collect();
    for (r, _, is_production_source) in &mut sources {
        if test_only.contains(r.as_str()) {
            *is_production_source = false;
        }
    }
    (sources, test_only)
}

/// Collect the whole workspace: definitions, and where every name is mentioned from.
fn collect_rust() -> (Vec<Definition>, BTreeMap<String, Vec<Site>>, usize, usize) {
    let root = repo_root();
    let (mut sources, test_only) = rust_sources();
    let test_only_read = sources.iter().filter(|(r, _, _)| test_only.contains(r)).count();
    let mut definitions = Vec::new();
    for (r, text, is_production_source) in &sources {
        if *is_production_source {
            definitions.extend(pub_definitions(r, production_rust(text)));
        }
    }
    // Non-Rust consumers: the GUI mirrors two Rust constants by name, the workflows name binaries,
    // the packaging script names files.
    for path in tracked_files(&["cs", "ps1", "yml", "xaml", "toml", "json"]) {
        if is_this_file(&path) || is_mutation_registry(&path) {
            continue;
        }
        if let Ok(text) = std::fs::read_to_string(&path) {
            sources.push((rel(&path), text, false));
        }
    }
    let _ = &root;

    // Which item encloses a line: the last TOP-LEVEL thing that starts at or before it.
    //
    // 🔴 The boundaries come from every top-level item, not only the tracked `pub` ones, and that is
    // a correctness fix rather than a refinement. With only `pub` boundaries, a mention inside a
    // plain `impl` block was attributed to whatever `pub fn` happened to precede it - so
    // `project_fake_ft`, called from a method eleven lines below its own definition, looked like it
    // was calling ITSELF and was reported dead. A boundary that maps to no tracked definition means
    // a production consumer this scan does not model, which counts as life: the safe direction.
    let mut boundaries: BTreeMap<&str, Vec<(usize, Option<usize>)>> = BTreeMap::new();
    for (r, text, is_production_source) in &sources {
        if !is_production_source {
            continue;
        }
        let entry = boundaries.entry(r.as_str()).or_default();
        for (index, line) in text.lines().enumerate() {
            if line.starts_with(|c: char| c.is_ascii_lowercase()) {
                entry.push((index + 1, None));
            }
        }
    }
    for (index, definition) in definitions.iter().enumerate() {
        boundaries
            .entry(definition.file.as_str())
            .or_default()
            .push((definition.line, Some(index)));
    }
    for spans in boundaries.values_mut() {
        // A tracked definition and a bare boundary can land on the same line - the definition wins.
        spans.sort_unstable_by_key(|(line, def)| (*line, def.is_none()));
        spans.dedup_by_key(|(line, _)| *line);
    }

    let names: std::collections::BTreeSet<&str> =
        definitions.iter().map(|d| d.name.as_str()).collect();
    let mut mentions: BTreeMap<String, Vec<Site>> = BTreeMap::new();
    let mut files_read = 0;
    for (r, text, is_production_source) in &sources {
        files_read += 1;
        let test_region = if *is_production_source {
            production_rust(text).len()
        } else {
            usize::MAX
        };
        // A test tree is read but its mentions are marked, never counted as life.
        let whole_file_is_tests = is_test_tree(r, &test_only);
        let mut offset = 0usize;
        for (index, line) in text.lines().enumerate() {
            let in_tests = whole_file_is_tests || offset > test_region;
            offset += line.len() + 1;
            for word in identifiers(line) {
                if !names.contains(word) {
                    continue;
                }
                let site = if in_tests {
                    Site::Tests
                } else if *is_production_source {
                    match boundaries.get(r.as_str()) {
                        Some(spans) => spans
                            .iter()
                            .rev()
                            .find(|(start, _)| *start <= index + 1)
                            .and_then(|(_, i)| *i)
                            .map_or(Site::External, Site::Inside),
                        None => Site::External,
                    }
                } else {
                    Site::External
                };
                mentions.entry(word.to_string()).or_default().push(site);
            }
        }
    }
    (definitions, mentions, files_read, test_only_read)
}

/// Nothing in the workspace is left over from a change that moved on without it.
///
/// A helper written in one session and superseded in the next keeps compiling, keeps passing, keeps
/// being read as something that matters, and the only thing that notices is a scan.
#[test]
fn no_public_definition_in_the_workspace_is_unreferenced() {
    let (definitions, mentions, files, test_only) = collect_rust();
    let dead = unreferenced(&definitions, &mentions);

    // The canary: a scan that read nothing finds no dead code and looks exactly like one that works.
    assert!(
        files >= 60 && definitions.len() >= 150,
        "the dead-code scan read {files} files and found {} definitions - it is reading the wrong \
         place, which is worse than not reading at all",
        definitions.len()
    );
    // Five files in `src/` are compiled for tests only today (three `search.rs`, `testutil.rs`,
    // `shim_exec.rs`), declared from two `lib.rs`, a `main.rs` and a `mod.rs`. Pinned to that count, so
    // a reader that breaks for ONE of those layouts is red too - with a floor of one it would still
    // find the others, and the file it lost would be judged as production again.
    assert!(
        test_only >= 5,
        "the dead-code scan found {test_only} files compiled for tests only, where there were five on \
         2026-10-19 - either it no longer reads `#[cfg(test)] mod name;` in some layout, or one was \
         removed and this number has to come down with it"
    );

    let known: Vec<&str> = KNOWN_UNUSED.iter().map(|(n, _)| *n).collect();
    let unexpected: Vec<String> = dead
        .iter()
        .map(|i| &definitions[*i])
        .filter(|d| !known.contains(&d.name.as_str()))
        .map(|d| format!("{} ({}:{})", d.name, d.file, d.line))
        .collect();
    assert!(
        unexpected.is_empty(),
        "these public definitions are named from nowhere that is alive - delete one, or add it to \
         KNOWN_UNUSED with the reason it stays: {unexpected:?}"
    );
}

/// A name that got a caller back must LEAVE the list, or the list rots.
///
/// Without this, an exception written once outlives its reason and the next session reads it as a
/// rule. The cheap direction is free, the other one is a decision.
#[test]
fn the_known_unused_list_only_ever_shrinks() {
    let (definitions, mentions, _files, _test_only) = collect_rust();
    let dead: Vec<&str> = unreferenced(&definitions, &mentions)
        .iter()
        .map(|i| definitions[*i].name.as_str())
        .collect();
    let revived: Vec<&str> = KNOWN_UNUSED
        .iter()
        .map(|(n, _)| *n)
        .filter(|n| !dead.contains(n))
        .collect();
    assert!(
        revived.is_empty(),
        "these names are used again, so they must come out of KNOWN_UNUSED: {revived:?}"
    );
}

// --- the guard for the guard ------------------------------------------------------------------
//
// The scan's own correctness, on synthetic input rather than on a real symbol. The file it was
// modelled on uses a live symbol as the probe, which works only for as long as that symbol exists.

fn fixture(name: &str, line: usize) -> Definition {
    Definition {
        name: name.to_string(),
        file: "fixture.rs".to_string(),
        line,
    }
}

#[test]
fn a_definition_only_its_tests_name_is_reported_unused() {
    let defs = vec![fixture("only_tested", 1)];
    let mentions = BTreeMap::from([("only_tested".to_string(), vec![Site::Tests, Site::Tests])]);
    assert_eq!(
        unreferenced(&defs, &mentions),
        vec![0],
        "a test mention is being counted as a consumer again"
    );
}

#[test]
fn a_definition_named_from_a_living_site_is_left_alone() {
    let defs = vec![fixture("used", 1), fixture("caller", 10)];
    let mentions = BTreeMap::from([
        ("used".to_string(), vec![Site::Inside(1)]),
        ("caller".to_string(), vec![Site::External]),
    ]);
    assert!(unreferenced(&defs, &mentions).is_empty());
}

#[test]
fn two_definitions_that_only_call_each_other_are_both_reported() {
    let defs = vec![fixture("a", 1), fixture("b", 10)];
    let mentions = BTreeMap::from([
        ("a".to_string(), vec![Site::Inside(1)]),
        ("b".to_string(), vec![Site::Inside(0)]),
    ]);
    assert_eq!(
        unreferenced(&defs, &mentions),
        vec![0, 1],
        "a dead caller is keeping its callee alive - the scan is not reaching a fixed point"
    );
}

#[test]
fn a_definition_that_only_names_itself_is_reported() {
    let defs = vec![fixture("recursive", 1)];
    let mentions = BTreeMap::from([("recursive".to_string(), vec![Site::Inside(0)])]);
    assert_eq!(
        unreferenced(&defs, &mentions),
        vec![0],
        "recursion is being counted as life"
    );
}

#[test]
fn a_test_module_is_cut_off_whatever_its_visibility() {
    for opening in ["mod tests {", "pub(crate) mod tests {", "pub(super) mod tests {", "pub mod tests {"] {
        let text = format!("pub fn kept() {{}}\n#[cfg(test)]\n{opening}\n    use super::*;\n}}\n");
        assert_eq!(
            production_rust(&text),
            "pub fn kept() {}\n",
            "`{opening}` is read as production, so its mentions count as life"
        );
    }
    let gated = "pub fn kept() {}\n#[cfg(test)]\nfn only_for_tests() {}\n";
    assert_eq!(production_rust(gated), gated, "a gated item is not the test module");
}

#[test]
fn a_file_compiled_only_for_tests_is_found_from_its_declaration() {
    let root = "#[cfg(test)]\nmod search;\nmod live;\n#[cfg(test)]\npub(crate) mod helpers;\n";
    assert_eq!(
        test_only_files("crates/x/src/lib.rs", root),
        [
            "crates/x/src/search.rs",
            "crates/x/src/search/mod.rs",
            "crates/x/src/helpers.rs",
            "crates/x/src/helpers/mod.rs"
        ]
    );
    assert_eq!(
        test_only_files("crates/x/src/cdp/mod.rs", "#[cfg(test)]\nmod shim;\n")[0],
        "crates/x/src/cdp/shim.rs"
    );
    assert_eq!(
        test_only_files("crates/x/src/run.rs", "#[cfg(test)]\nmod plan;\n")[0],
        "crates/x/src/run/plan.rs",
        "a child of `run.rs` lives in `run/`"
    );
    assert!(
        test_only_files("crates/x/src/lib.rs", "#[cfg(test)]\nmod tests {\n}\n").is_empty(),
        "an inline test module is not a file"
    );
    assert!(
        test_only_files("crates/x/src/lib.rs", "// #[cfg(test)]\nmod live;\n/* #[cfg(test)] mod kept; */\nmod kept;\n").is_empty(),
        "a declaration in a comment took a file that ships for a test file"
    );
    assert_eq!(
        test_only_files("crates/x/src/lib.rs", "#[cfg(test)] // the search helpers\nmod search;\n"),
        ["crates/x/src/search.rs", "crates/x/src/search/mod.rs"],
        "a comment after the attribute hid a test file"
    );

    let found: std::collections::BTreeSet<String> =
        test_only_files("crates/x/src/lib.rs", root).into_iter().collect();
    assert!(
        is_test_tree("crates/x/src/search.rs", &found),
        "a call from a file compiled for tests only is counted as life"
    );
    assert!(!is_test_tree("crates/x/src/live.rs", &found));
    assert!(is_test_tree("crates/x/tests/guard.rs", &found));
}

// ---------------------------------------------------------------------------------------------
// H3. Code nothing calls any more (C#)
// ---------------------------------------------------------------------------------------------
//
// Measured 2026-09-06: a `private static int UnusedProbe() => 42;` added to `ProtocolJson.cs`
// compiles with "Ostrzezenia: 0" despite `EnforceCodeStyleInBuild` and `TreatWarningsAsErrors`.
// IDE0051 does not reach warning severity here, so on the C# side NOTHING catches dead code - not
// private members, not public ones.
//
// 🔴 This lives in the Rust suite on purpose. The fixed point, the ratchet, the canary and the
// rule that a test is not a consumer are one algorithm, and writing it twice would give two
// implementations to keep in step - the very thing the rest of this file exists to prevent. The
// price is that a C#-only change gets its red from `cargo test`, which `tools/gates.ps1` runs
// anyway.

/// Members the framework calls, so nothing in the codebase names them. The same trade as skipping
/// Rust trait implementations, written as exact names rather than a pattern so a future method
/// cannot quietly join the list by being called something similar.
const CS_FRAMEWORK_MEMBERS: &[&str] = &[
    "Convert",
    "ConvertBack",
    "Dispose",
    "DisposeAsync",
    "ToString",
    "Equals",
    "GetHashCode",
    "InitializeComponent",
    "Main",
    "OnStartup",
    "OnExit",
    "OnClosed",
];

/// C# definitions of one file: types and members, at any nesting.
fn cs_definitions(rel_path: &str, text: &str) -> Vec<Definition> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    for (index, raw) in lines.iter().enumerate() {
        let line = raw.trim();
        if line.starts_with("//") || line.starts_with('*') {
            continue;
        }
        let Some(rest) = line
            .strip_prefix("public ")
            .or_else(|| line.strip_prefix("internal "))
            .or_else(|| line.strip_prefix("protected "))
            .or_else(|| line.strip_prefix("private "))
        else {
            continue;
        };
        // A property or field the deserialiser fills is consumed by a caller nobody writes.
        let attributed = index > 0 && lines[index - 1].contains("[Json");
        if attributed || raw.contains("[Json") {
            continue;
        }
        let mut words = rest.split_whitespace().peekable();
        // An override answers a base class, and a partial half is not a definition of its own.
        let mut is_override = false;
        while let Some(word) = words.peek() {
            if ["static", "sealed", "abstract", "readonly", "virtual", "async", "new", "required",
                "partial", "const", "extern", "unsafe", "override", "event"]
                .contains(word)
            {
                if *word == "override" {
                    is_override = true;
                }
                words.next();
            } else {
                break;
            }
        }
        if is_override {
            continue;
        }
        let Some(first) = words.next() else { continue };
        // A constructor has no return type, so the name IS the first word and it carries the open
        // parenthesis. It is not a definition of its own either: `new Thing(...)` names the TYPE,
        // which is tracked, so counting the constructor separately reported its first PARAMETER as
        // dead code - `roleKey`, `fullPath` and `chronoPath` all arrived that way.
        if first.contains('(') {
            continue;
        }
        let name = if ["class", "record", "struct", "enum", "interface"].contains(&first) {
            let candidate = words.next().unwrap_or("");
            // `record struct X` and `record class X` put the shape between the two.
            if ["struct", "class"].contains(&candidate) {
                words.next().unwrap_or("")
            } else {
                candidate
            }
        } else {
            // `Type Name(...)`, `Type Name { get; }`, `Type Name =>`, `Type Name;`
            words.next().unwrap_or("")
        };
        let name: String = name
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        if name.is_empty() || CS_FRAMEWORK_MEMBERS.contains(&name.as_str()) {
            continue;
        }
        out.push(Definition {
            name,
            file: rel_path.to_string(),
            line: index + 1,
        });
    }
    out
}

/// 🔴 The C# ratchet. Same rules as the Rust one: a reason, not a shrug, and it may only shrink.
///
/// "Nobody has decided yet" is a reason as long as it SAYS so - the point of this list is that an
/// unused name carries one, and that the next session reads the reason rather than the silence.
const CS_KNOWN_UNUSED: &[(&str, &str)] = &[
    (
        "AvailableCultures",
        "Discovers which translation files ship, for a language picker that does not exist.          `App.xaml.cs` applies `DefaultCulture` at startup and nothing ever changes it, so the          shipped `Strings.pl.json` is unreachable from the interface. That gap is the decision,          not this method - it goes when the picker is built or when the owner rules PL out.",
    ),
    (
        "AvailableCulturesIn",
        "The folder-explicit half of `AvailableCultures`, split out so the odd-name cases can be          tested directly. It lives and dies with its pair.",
    ),
    (
        "QueryCommand",
        "Protocol surface that is deliberately unsent. The core knows `query`          (`chrono_proto::Command::Query`) and this is the client half of it, but the core already          beats `state` about once a real second, so no client has needed to ask. Deleting it          would make the C# client a subset of the contract rather than a mirror of it.",
    ),
    (
        "Launch",
        "`CoreClient.Launch` spawns the core and sends `start` in one step, for callers that do          not gate on `ready`. Its own XML comment says the conformance tests use it, and they are          its only callers - the GUI goes through `Connect` and waits. It exists FOR the tests,          which is a reason, and deleting it deletes what those five conformance tests drive.",
    ),
];

fn collect_cs() -> (Vec<Definition>, BTreeMap<String, Vec<Site>>, usize) {
    let mut definitions = Vec::new();
    let mut sources = Vec::new();
    for path in tracked_files(&["cs", "xaml", "csproj", "slnx"]) {
        let r = rel(&path);
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let is_test = r.contains(".Tests/") || r.contains("TestTarget");
        if !is_test && r.ends_with(".cs") {
            definitions.extend(cs_definitions(&r, &text));
        }
        sources.push((r, text, is_test));
    }

    let mut boundaries: BTreeMap<&str, Vec<(usize, usize)>> = BTreeMap::new();
    for (index, definition) in definitions.iter().enumerate() {
        boundaries
            .entry(definition.file.as_str())
            .or_default()
            .push((definition.line, index));
    }
    for spans in boundaries.values_mut() {
        spans.sort_unstable();
    }

    let names: std::collections::BTreeSet<&str> =
        definitions.iter().map(|d| d.name.as_str()).collect();
    let mut mentions: BTreeMap<String, Vec<Site>> = BTreeMap::new();
    let mut files_read = 0;
    for (r, text, is_test) in &sources {
        files_read += 1;
        let owns_definitions = boundaries.contains_key(r.as_str());
        for (index, line) in text.lines().enumerate() {
            for word in identifiers(line) {
                if !names.contains(word) {
                    continue;
                }
                let site = if *is_test {
                    Site::Tests
                } else if owns_definitions {
                    boundaries[r.as_str()]
                        .iter()
                        .rev()
                        .find(|(start, _)| *start <= index + 1)
                        .map_or(Site::External, |(_, i)| Site::Inside(*i))
                } else {
                    Site::External
                };
                mentions.entry(word.to_string()).or_default().push(site);
            }
        }
    }
    reach_attached_properties(&definitions, &sources, &mut mentions);
    (definitions, mentions, files_read)
}

/// 🔴 A WPF ATTACHED PROPERTY IS REACHED BY CONVENTION, and this scan reads names. Markup that writes
/// `app:PartState.HasError="True"` never spells `GetHasError`, `SetHasError` or `HasErrorProperty` - the
/// XAML parser finds them by the shape of their names - so every attached property looked dead here. The
/// first answer was to list its accessors as known unused, one property at a time, and the list grew by
/// two with each new property while its own rule says it may only shrink. This reads the convention
/// instead: an accessor lives when non-test XAML uses the property it serves.
///
/// The prefix colon is deliberate. XAML can reach the property only through a namespace prefix
/// (`app:PartState.HasError`), and a comment that says "see PartState.HasError" is not a use.
fn reach_attached_properties(
    definitions: &[Definition],
    sources: &[(String, String, bool)],
    mentions: &mut BTreeMap<String, Vec<Site>>,
) {
    for definition in definitions {
        let Some(usage) = attached_property_usage(definition) else {
            continue;
        };
        let used = sources
            .iter()
            .any(|(path, text, is_test)| !*is_test && path.ends_with(".xaml") && names_whole(text, &usage));
        if used {
            mentions.entry(definition.name.clone()).or_default().push(Site::External);
        }
    }
}

/// How XAML spells a use of the attached property an accessor serves: `GetHasError`, `SetHasError` and
/// `HasErrorProperty` in `PartState.cs` all answer to `:PartState.HasError`. None for a name of no such shape.
fn attached_property_usage(definition: &Definition) -> Option<String> {
    let name = definition.name.as_str();
    let property = name
        .strip_suffix("Property")
        .or_else(|| name.strip_prefix("Get"))
        .or_else(|| name.strip_prefix("Set"))
        .filter(|property| !property.is_empty())?;
    let class = std::path::Path::new(&definition.file).file_stem()?.to_str()?;
    Some(format!(":{class}.{property}"))
}

/// Whether `needle` occurs in `text` as a whole name - `:PartState.HasError`, not `:PartState.HasErrorText`.
fn names_whole(text: &str, needle: &str) -> bool {
    text.match_indices(needle)
        .any(|(at, _)| text[at + needle.len()..].chars().next().is_none_or(|c| !is_identifier_char(c)))
}

#[test]
fn no_definition_in_the_gui_is_unreferenced() {
    let (definitions, mentions, files) = collect_cs();
    let dead = unreferenced(&definitions, &mentions);

    assert!(
        files >= 30 && definitions.len() >= 200,
        "the C# scan read {files} files and found {} definitions - it is reading the wrong place",
        definitions.len()
    );

    let known: Vec<&str> = CS_KNOWN_UNUSED.iter().map(|(n, _)| *n).collect();
    let unexpected: Vec<String> = dead
        .iter()
        .map(|i| &definitions[*i])
        .filter(|d| !known.contains(&d.name.as_str()))
        .map(|d| format!("{} ({}:{})", d.name, d.file, d.line))
        .collect();
    assert!(
        unexpected.is_empty(),
        "these definitions are named from nowhere that is alive - delete one, or add it to \
         CS_KNOWN_UNUSED with the reason it stays: {unexpected:?}"
    );
}

#[test]
fn the_cs_known_unused_list_only_ever_shrinks() {
    let (definitions, mentions, _files) = collect_cs();
    let dead: Vec<&str> = unreferenced(&definitions, &mentions)
        .iter()
        .map(|i| definitions[*i].name.as_str())
        .collect();
    let revived: Vec<&str> = CS_KNOWN_UNUSED
        .iter()
        .map(|(n, _)| *n)
        .filter(|n| !dead.contains(n))
        .collect();
    assert!(
        revived.is_empty(),
        "these names are used again, so they must come out of CS_KNOWN_UNUSED: {revived:?}"
    );
}

// ---------------------------------------------------------------------------------------------
// H7 and H8. What the repository is written in, and how
// ---------------------------------------------------------------------------------------------

/// The kinds of file whose comments start with `#`. The language scan read them for years with
/// `comment_part`, which knows `//` and `<!--` and nothing else, so a Polish `# comment` in a build
/// script or a workflow passed it untouched (found 2026-09-23, reversal probe in `CHANGELOG-DEV.md`).
const HASH_COMMENTED: &[&str] = &["ps1", "yml", "toml", "py"];

/// The kinds of file that write comments as `//` and as `/* */` blocks, whose documentation lines start
/// with `*` - the JavaScript and TypeScript of the npm package. `comment_part` alone reads only `//`,
/// so a documentation comment of a type there would be read by no scan.
const SLASH_STAR_COMMENTED: &[&str] = &["js", "mjs", "ts"];

/// The comment part of a line of a [`SLASH_STAR_COMMENTED`] file: a line that opens or continues a
/// block comment is all comment, and anything else is its `//` comment ([`js_comment_part`]). A line of
/// code that starts with `*` - a product carried over from the line before - would read as comment too,
/// which the packages' code does not do.
fn slash_star_comment(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    if trimmed.starts_with("/*") || trimmed.starts_with('*') {
        Some(line)
    } else {
        js_comment_part(line)
    }
}

/// The `//` comment of a line of JavaScript or TypeScript, when it has one outside a string. One quote
/// is open at a time - `'`, `"` or a backtick - and a backslash escapes the character after it, so the
/// `//` of `'https://...'` is inside a string. [`comment_part`] counts only `"`, which JavaScript seldom
/// uses, and read that `//` as a comment the first time it saw one (2026-12-02). A regular expression
/// reads as code, which holds until one carries a quote - the rest of its line then reads as a string,
/// and a comment after it goes unread.
fn js_comment_part(line: &str) -> Option<&str> {
    let mut quote = None;
    let mut chars = line.char_indices();
    while let Some((at, c)) = chars.next() {
        match quote {
            Some(_) if c == '\\' => {
                chars.next();
            }
            Some(open) if c == open => quote = None,
            Some(_) => {}
            None if matches!(c, '\'' | '"' | '`') => quote = Some(c),
            None if c == '/' && line[at + 1..].starts_with('/') => return Some(&line[at..]),
            None => {}
        }
    }
    None
}

/// The comment part of every line of `text`, read the way the kind of file at `path` writes comments.
fn comments_of<'a>(path: &Path, text: &'a str) -> Vec<Option<&'a str>> {
    if has_extension(path, HASH_COMMENTED) {
        hash_comments(text, has_extension(path, &["ps1"]))
    } else if has_extension(path, SLASH_STAR_COMMENTED) {
        text.lines().map(slash_star_comment).collect()
    } else {
        text.lines().map(comment_part).collect()
    }
}

/// The comment part of every line of a `#`-commented file, in order: from a `#` that stands outside
/// any string and after whitespace or at the start of the line, and every line of a PowerShell block
/// comment (`<#` to `#>`). The whitespace rule is YAML's own (a `#` inside a plain scalar, as in a
/// URL, is not a comment), and it costs nothing in PowerShell or TOML, where a comment written
/// anywhere else is rare enough not to matter.
///
/// 🔴 A string is ONE active quote, and a string that spans lines is state carried to the next line.
/// The first version counted each kind of quote on its own line, so the apostrophe in `"don't"` hid
/// the comment after it, and the lines of a PowerShell here-string or a TOML `"""` string read as
/// code (found in review, 2026-09-23). The escapes are each language's own: a backtick in PowerShell,
/// where a backslash is an ordinary character in every path, and a backslash in YAML and TOML. A
/// quote opens a string only where one can start - after whitespace or punctuation - because in a
/// YAML plain scalar ("Don't do it") an apostrophe is a letter.
fn hash_comments(text: &str, powershell: bool) -> Vec<Option<&str>> {
    let mut state = HashState::default();
    text.lines()
        .map(|line| {
            if state.block {
                state.block = !line.contains("#>");
                return Some(line);
            }
            let from = match state.closing {
                None => 0,
                Some(close) => {
                    let found = if powershell {
                        let indent = line.len() - line.trim_start().len();
                        line.trim_start().starts_with(close).then_some(indent)
                    } else {
                        line.find(close)
                    };
                    let at = found?;
                    state.closing = None;
                    at + close.len()
                }
            };
            hash_comment_from(line, from, powershell, &mut state)
        })
        .collect()
}

/// What a `#`-commented file is inside of, carried from one line to the next.
#[derive(Default)]
struct HashState {
    /// A PowerShell block comment is open.
    block: bool,
    /// A string that spans lines is open, and this closes it: `"@`, `'@`, `"""` or `'''`.
    closing: Option<&'static str>,
}

/// The comment on one line from byte `from` on, opening a block comment or a string that spans lines
/// when the line leaves one open.
fn hash_comment_from<'a>(line: &'a str, from: usize, powershell: bool, state: &mut HashState) -> Option<&'a str> {
    let escape = if powershell { '`' } else { '\\' };
    let mut quote: Option<char> = None;
    let mut previous = ' ';
    let mut i = from;
    while let Some(c) = line[i..].chars().next() {
        let rest = &line[i..];
        let mut step = c.len_utf8();
        match quote {
            Some('"') if c == escape => step += rest[1..].chars().next().map_or(0, char::len_utf8),
            // A doubled quote is the quote itself in PowerShell and in YAML, not the end of the string.
            Some(q) if c == q && rest[1..].starts_with(q) => step += 1,
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if powershell && rest.starts_with("<#") => {
                state.block = !rest.contains("#>");
                return Some(rest);
            }
            None if c == '#' && previous.is_whitespace() => return Some(rest),
            None if powershell && matches!(rest.trim_end(), "@\"" | "@'") => {
                state.closing = Some(if rest.starts_with("@\"") { "\"@" } else { "'@" });
                return None;
            }
            None if !powershell && (rest.starts_with("\"\"\"") || rest.starts_with("'''")) => {
                let delimiter = if rest.starts_with("\"\"\"") { "\"\"\"" } else { "'''" };
                match rest[3..].find(delimiter) {
                    Some(at) => step = 3 + at + 3,
                    None => {
                        state.closing = Some(delimiter);
                        return None;
                    }
                }
            }
            None if (c == '"' || c == '\'') && (previous.is_whitespace() || "=([{,:;|&!".contains(previous)) => {
                quote = Some(c);
            }
            None => {}
        }
        previous = c;
        i += step;
    }
    None
}

/// The comment scan on the shapes that fooled the first version, and on the ones it must leave alone.
#[test]
fn hash_comments_are_read_where_each_language_puts_them() {
    let comments = |text: &str, powershell: bool| -> Vec<Option<String>> {
        hash_comments(text, powershell).into_iter().map(|c| c.map(str::to_string)).collect()
    };
    let one = |text: &str, powershell: bool| comments(text, powershell).remove(0);
    assert_eq!(one("run: echo \"don't stop\" # after", false).as_deref(), Some("# after"));
    assert_eq!(one("name: Don't do it # after", false).as_deref(), Some("# after"));
    assert_eq!(one("$a = \"It's\" # after", true).as_deref(), Some("# after"));
    assert_eq!(one("$p = \"C:\\tools\\\" # after", true).as_deref(), Some("# after"));
    assert_eq!(one("$q = 'can''t' # after", true).as_deref(), Some("# after"));
    assert_eq!(one("$q = 'it''s # inside' # after", true).as_deref(), Some("# after"));
    assert_eq!(one("x = \"a \\\" # not\" # after", false).as_deref(), Some("# after"));
    assert_eq!(one("url: https://example.com/#anchor", false), None);
    assert_eq!(one("$s = \"a # not\"", true), None);

    let here = comments("$s = @\"\n# inside the string\n\"@ # after", true);
    assert_eq!(here, [None, None, Some("# after".to_string())]);
    let toml = comments("s = \"\"\"\n# inside the string\n\"\"\" # after\nt = \"\"\"one line\"\"\" # too", false);
    assert_eq!(toml, [None, None, Some("# after".to_string()), Some("# too".to_string())]);
    let block = comments("<#\ninside\n#>\n$x = 1", true);
    assert_eq!(block, [Some("<#".to_string()), Some("inside".to_string()), Some("#>".to_string()), None]);
}

/// Polish diacritics. Untouchable rule 9 makes the criterion the PLACE, not the reader: everything
/// in the repository is English, everything outside it is Polish.
const POLISH_LETTERS: &[char] = &[
    'ą', 'ć', 'ę', 'ł', 'ń', 'ó', 'ś', 'ź', 'ż', 'Ą', 'Ć', 'Ę', 'Ł', 'Ń', 'Ó', 'Ś', 'Ź', 'Ż',
];

fn is_comment(line: &str) -> bool {
    let trimmed = line.trim_start();
    trimmed.starts_with("//") || trimmed.starts_with("<!--") || trimmed.starts_with("///")
}

/// The comment part of a line, whether it starts the line or trails code.
///
/// 🔴 `is_comment` above answers "does this line BEGIN with a comment", and the language scan used it
/// as if it answered "does this line contain one". A trailing `// ...` after code was therefore
/// outside the guard entirely - it could say anything in any language and this file would pass.
///
/// 🔴 The first version of this split on the first `//` and claimed in a comment that a `//` inside a
/// string literal was a safe false positive, "because the URLs in this codebase hold no Polish
/// letters". Running it said otherwise at once: a CDP probe builds a URL with `"ó".repeat(60)` as a
/// deliberate over-long path, and `site/i18n/pl.json` uses `"//"` as a KEY for its note fields, whose
/// values are Polish because that file is the Polish half of the site. Three false alarms in the
/// first run, from an assumption written down as a fact.
///
/// So a `//` with an odd number of quotes before it is inside a string and is not a comment. Naive
/// against an escaped quote, and that stays naive on purpose: the alternative is a string parser per
/// language in a guard whose job is to read prose.
fn comment_part(line: &str) -> Option<&str> {
    if is_comment(line) {
        return Some(line);
    }
    let bytes = line.as_bytes();
    let mut quotes = 0usize;
    let mut i = 0;
    while i + 1 < bytes.len() {
        match bytes[i] {
            b'"' => quotes += 1,
            b'/' if bytes[i + 1] == b'/' && quotes.is_multiple_of(2) => return Some(&line[i..]),
            _ => {}
        }
        i += 1;
    }
    None
}

/// Whether `haystack` holds `word` as a WHOLE word. Substring matching would redden on English that
/// merely contains the letters ("sonda" inside a longer identifier), and a guard with false alarms is
/// a guard that gets suppressed.
fn contains_word(haystack: &str, word: &str) -> bool {
    haystack.split(|c: char| !c.is_alphanumeric()).any(|w| w == word)
}

/// Polish words that survive without their diacritics, for a scan that would otherwise miss them.
///
/// 🔴 The letter scan below catches `zażółć` and nothing about `plasterek`. Both are Polish in a
/// repository whose language is English (rules 9 and 14), and the second kind is what actually
/// accumulated: three uses of `plasterek` and one `jawne` dropped into an English sentence, all four
/// invisible to a guard that was green the whole time. A guard that is green and does not look is the
/// shape rule 12 calls worse than none.
///
/// The list only grows, like `FILE_SUFFIXES` above it. Every entry has to be a word that cannot be
/// English - `to`, `me` and `pole` are Polish too, and are not here, because a list that reddens on
/// English prose gets suppressed rather than fixed.
///
/// The words of this project's own Polish (the first twelve) are here because no translation uses
/// them - they are the words of the work, not of the interface. The next two are names a review found
/// in test code, which the translation vocabulary of H7b does not hold, the next five are the
/// commonest Polish words of all, under that vocabulary's length floor, and the last two stood in a
/// doc comment of `cdp/mod.rs` as "rdzeni<->interfejs" for as long as this scan existed - found by
/// running the translation vocabulary over the comments once (2026-09-23).
const POLISH_WORDS_WITHOUT_DIACRITICS: &[&str] = &[
    "plasterek", "jawne", "sonda", "straznik", "bramka", "wlasciciel", "zmierzone", "cisza",
    "wiec", "dlatego", "poniewaz", "kolejnosc", "sekcji", "urwany", "nie", "czy", "dla", "jak",
    "tak", "rdzeni", "interfejs",
];

/// Untouchable rules 9 and 14: comments in the repository are English, without exception.
///
/// VALUES are a different question and are deliberately not checked. `Strings.pl.json` is Polish
/// from end to end and must be, and `calendars/pl.json` carries `Święto Trzech Króli` because the
/// locale of DATA is not the language of the INTERFACE (rule 15). Only the comments are English.
///
/// Measured when this was written: 37 Polish comment lines in `Strings.pl.json`, all of them
/// translations of comments that already existed in English in the file beside it. They were
/// aligned by key and the values were left untouched - proven by comparing the parsed objects
/// before and after, 285 keys, deep-equal.
#[test]
fn every_comment_in_the_repository_is_english() {
    let files = tracked_files(&["rs", "cs", "xaml", "wxs", "json", "ps1", "yml", "toml", "md", "js", "mjs", "ts", "py"]);
    let mut offenders = Vec::new();
    for path in &files {
        if is_this_file(path) {
            continue; // POLISH_LETTERS lives here
        }
        let Ok(text) = std::fs::read_to_string(path) else {
            continue;
        };
        for (number, comment) in comments_of(path, &text).into_iter().enumerate() {
            let Some(comment) = comment else { continue };
            let by_letter = comment.chars().any(|c| POLISH_LETTERS.contains(&c));
            // Words too, because a Polish word with no diacritics in it looks exactly like English to
            // the letter scan - and that is the kind this repository actually accumulated.
            let lowered = comment.to_ascii_lowercase();
            let by_word = POLISH_WORDS_WITHOUT_DIACRITICS
                .iter()
                .any(|w| contains_word(&lowered, w));
            if by_letter || by_word {
                offenders.push(format!("{}:{}", rel(path), number + 1));
            }
        }
    }
    assert!(files.len() >= 60, "the language scan read only {} files", files.len());
    assert!(
        offenders.is_empty(),
        "a comment in the repository is not English (untouchable rules 9 and 14 - the criterion is \
         the PLACE, not the reader): {offenders:?}"
    );
}

/// The mutation registry is prose as well as data, and public: its runs are read in the logs of a
/// public CI. So what it SAYS is English - every entry's name and every reason an entry gives for
/// not being judged on a runner. The texts an entry writes into a file are left alone, because some
/// carry Polish on purpose: they are the probes of the guard above, and the file keeps them as
/// escapes. JSON has no comments, which is why the comment scan cannot be the one to ask.
#[test]
fn every_mutation_entry_is_described_in_english() {
    let text = std::fs::read_to_string(repo_root().join("tests/mutation/entries.json"))
        .expect("the mutation registry is committed");
    let entries: Vec<serde_json::Value> =
        serde_json::from_str(&text).expect("the mutation registry is a JSON list");
    let mut offenders = Vec::new();
    for entry in &entries {
        for field in ["name", "notHere"] {
            let said = entry[field].as_str().unwrap_or_default();
            let lowered = said.to_lowercase();
            let by_letter = said.chars().any(|c| POLISH_LETTERS.contains(&c));
            let by_word = POLISH_WORDS_WITHOUT_DIACRITICS
                .iter()
                .any(|w| contains_word(&lowered, w));
            if by_letter || by_word {
                offenders.push(format!("{field} '{said}'"));
            }
        }
    }
    assert!(entries.len() >= 100, "the registry scan read only {} entries", entries.len());
    assert!(
        offenders.is_empty(),
        "an entry of tests/mutation/entries.json is not described in English: {offenders:?}"
    );
}

// ---------------------------------------------------------------------------------------------
// H7b. Names in code are English too
// ---------------------------------------------------------------------------------------------

/// Words the Polish translations use that are English words as well, so a name made of them is not
/// Polish. Each one met a real English name in the code when this guard was written, and the list
/// grows the same way: when a translation brings in a word an English name already uses. An entry is
/// a word that is PLAINLY English, never a way to let a Polish name through.
const ALSO_ENGLISH: &[&str] = &["problem", "stale"];

/// The shortest word the translation vocabulary keeps. Shorter Polish words are English ones too
/// often ("ten", "pod", "sam"), and the few short ones that matter are in the hand list.
const TRANSLATED_WORD_MIN: usize = 4;

/// A Polish word in the ASCII form a name would carry it in.
fn fold_polish(word: &str) -> String {
    word.chars()
        .map(|c| match c {
            'ą' => 'a',
            'ć' => 'c',
            'ę' => 'e',
            'ł' => 'l',
            'ń' => 'n',
            'ó' => 'o',
            'ś' => 's',
            'ź' | 'ż' => 'z',
            other => other,
        })
        .collect()
}

/// The lowercase words of one language's interface text: the GUI strings and the product site, both
/// committed, both translated by hand.
fn interface_words(language: &str) -> BTreeSet<String> {
    let root = repo_root();
    let mut text = String::new();
    // JSON with `//` comment lines - which are English in both files, so they go.
    let strings = std::fs::read_to_string(root.join(format!("gui/ChronoMock.App/Localization/Strings.{language}.json")))
        .expect("GUI strings");
    let data: Vec<&str> = strings.lines().filter(|l| !l.trim_start().starts_with("//")).collect();
    let strings: serde_json::Value = serde_json::from_str(&data.join("\n")).expect("GUI strings are JSON");
    let site = std::fs::read_to_string(root.join(format!("site/i18n/{language}.json"))).expect("site strings");
    let site: serde_json::Value = serde_json::from_str(&site).expect("site strings are JSON");
    for value in [strings, site].iter().filter_map(serde_json::Value::as_object).flat_map(|o| o.values()) {
        text.push_str(value.as_str().unwrap_or_default());
        text.push(' ');
    }
    for page in std::fs::read_dir(root.join("site/pages")).expect("site pages").flatten() {
        if let Ok(html) = std::fs::read_to_string(page.path().join(format!("{language}.html"))) {
            let mut in_tag = false;
            text.extend(html.chars().map(|c| {
                in_tag = (in_tag || c == '<') && c != '>';
                if in_tag || c == '>' { ' ' } else { c }
            }));
        }
    }
    text.split(|c: char| !c.is_alphabetic())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// The Polish words a name might carry, in the ASCII form it would carry them in: the hand list, and
/// every word of the Polish interface that the English one does not use.
///
/// 🔴 Built from the repository's own translations rather than written out, because the leak this
/// guard exists for is ORDINARY Polish - `nazwa_sekcji`, `inny`, `obok`, four names in test code in
/// one pull request, every gate green - and a hand list only ever holds the words somebody already
/// thought of. The translations hold thousands, grow with the interface, and are Polish by
/// definition. Subtracting the English interface takes out the words both share (product names,
/// "moment", "format"), which is also why a name from the English interface can never trip this.
///
/// For NAMES only. Run once over the comments it found 39 words, and all but one were not Polish
/// prose: paths into `docs/zasady/`, the English "alarm", the language's own name in the site's
/// code. The one that was - "rdzeni<->interfejs" - went into the hand list, which the comments keep.
fn polish_vocabulary() -> BTreeSet<String> {
    let english = interface_words("en");
    let mut words: BTreeSet<String> = POLISH_WORDS_WITHOUT_DIACRITICS.iter().map(|w| (*w).to_string()).collect();
    for word in interface_words("pl") {
        let folded = fold_polish(&word);
        if folded.chars().count() >= TRANSLATED_WORD_MIN
            && !english.contains(&word)
            && !english.contains(&folded)
            && !ALSO_ENGLISH.contains(&folded.as_str())
        {
            words.insert(folded);
        }
    }
    words
}

/// Split a name into its words, lowercase: at underscores and digits, and where the case turns
/// (`nazwaSekcji`, `HTTPServer` into `http` and `server`).
fn name_words(name: &str) -> Vec<String> {
    let chars: Vec<char> = name.chars().collect();
    let mut words = Vec::new();
    let mut current = String::new();
    for (k, &c) in chars.iter().enumerate() {
        let prev = k.checked_sub(1).map(|p| chars[p]);
        let next = chars.get(k + 1).copied();
        let turns = c.is_uppercase()
            && prev.is_some_and(|p| p.is_lowercase() || (p.is_uppercase() && next.is_some_and(char::is_lowercase)));
        if !c.is_alphabetic() || turns {
            if !current.is_empty() {
                words.push(std::mem::take(&mut current));
            }
            if !c.is_alphabetic() {
                continue;
            }
        }
        current.extend(c.to_lowercase());
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
}

/// Why a name is Polish, or `None` when it is not.
fn polish_in_name(name: &str, vocabulary: &BTreeSet<String>) -> Option<String> {
    if name.chars().any(|c| POLISH_LETTERS.contains(&c)) {
        return Some("a Polish letter".to_string());
    }
    name_words(name).into_iter().find(|w| vocabulary.contains(w)).map(|w| format!("the Polish word \"{w}\""))
}

/// The names in a Rust or C# source, each with its line, and nothing from its comments, strings or
/// character literals.
///
/// 🔴 A small lexer rather than line matching, because what has to be skipped spans lines: a raw
/// string of test data, a verbatim string, a block comment, and an interpolated C# string whose holes
/// hold quotes of their own - `$"{string.Join(", ", x)}"` ends at the wrong quote for any scan that
/// only counts them, and from there it reads every string as code and every name as a string. Names
/// inside an interpolation hole are skipped with the hole, which is the one blind spot, and a small
/// one: a hole holds an expression, not a declaration.
fn source_names(text: &str, csharp: bool) -> Vec<(usize, String)> {
    let chars: Vec<char> = text.chars().collect();
    let mut lines = Vec::with_capacity(chars.len());
    let mut line = 1;
    for &c in &chars {
        lines.push(line);
        if c == '\n' {
            line += 1;
        }
    }
    let mut names = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if let Some(end) = skipped_at(&chars, i, csharp) {
            i = end;
            continue;
        }
        let c = chars[i];
        if c.is_ascii_digit() {
            i = run_end(&chars, i);
            continue;
        }
        if c.is_alphabetic() || c == '_' {
            let end = run_end(&chars, i);
            let name: String = chars[i..end].iter().collect();
            match (!csharp).then(|| rust_prefixed_literal(&chars, end, &name)).flatten() {
                Some(after) => i = after,
                None => {
                    names.push((lines[i], name));
                    i = end;
                }
            }
            continue;
        }
        i += 1;
    }
    names
}

/// The end of the letters, digits and underscores starting at `from`.
fn run_end(chars: &[char], from: usize) -> usize {
    chars[from..].iter().position(|c| !(c.is_alphanumeric() || *c == '_')).map_or(chars.len(), |p| from + p)
}

/// Where a comment or a literal that starts at `i` ends, or `None` when nothing to skip starts there.
fn skipped_at(chars: &[char], i: usize, csharp: bool) -> Option<usize> {
    let at = |k: usize| chars.get(k).copied().unwrap_or('\0');
    match (at(i), at(i + 1)) {
        ('/', '/') => Some(chars[i..].iter().position(|&c| c == '\n').map_or(chars.len(), |p| i + p)),
        ('/', '*') => Some(block_comment_end(chars, i, !csharp)),
        ('"', _) if csharp => Some(cs_string_end(chars, i, false, false)),
        ('"', _) => Some(escaped_end(chars, i + 1, '"')),
        ('\'', _) => Some(char_or_lifetime_end(chars, i)),
        ('@' | '$', _) if csharp => cs_prefixed_string_end(chars, i),
        _ => None,
    }
}

/// The end of a block comment, nested when the language nests them (Rust does, C# does not).
fn block_comment_end(chars: &[char], from: usize, nested: bool) -> usize {
    let mut depth = 0usize;
    let mut j = from;
    while j + 1 < chars.len() {
        match (chars[j], chars[j + 1]) {
            ('/', '*') if nested || depth == 0 => {
                depth += 1;
                j += 2;
            }
            ('*', '/') => {
                depth -= 1;
                j += 2;
                if depth == 0 {
                    return j;
                }
            }
            _ => j += 1,
        }
    }
    chars.len()
}

/// The end of a literal closed by `quote`, where a backslash escapes the next character.
fn escaped_end(chars: &[char], from: usize, quote: char) -> usize {
    let mut j = from;
    while j < chars.len() {
        match chars[j] {
            '\\' => j += 2,
            c if c == quote => return j + 1,
            _ => j += 1,
        }
    }
    chars.len()
}

/// A character literal - `'x'`, `'\n'`, `'\''` - or, in Rust, the quote of a lifetime or a label,
/// which is only the quote itself: the name after it is read as a name.
fn char_or_lifetime_end(chars: &[char], i: usize) -> usize {
    match (chars.get(i + 1), chars.get(i + 2)) {
        (Some('\\'), _) => escaped_end(chars, i + 1, '\''),
        (Some(_), Some('\'')) => i + 3,
        _ => i + 1,
    }
}

/// A Rust literal behind a prefix that the lexer first read as a name: `r"..."`, `r#"..."#`, `br"..."`,
/// `cr"..."`, `b"..."`, `c"..."` and `b'x'`. `None` when the name is just a name (a raw identifier
/// such as `r#type` included).
fn rust_prefixed_literal(chars: &[char], after: usize, prefix: &str) -> Option<usize> {
    let next = chars.get(after).copied();
    match prefix {
        "r" | "br" | "cr" => {
            let hashes = chars[after..].iter().take_while(|&&c| c == '#').count();
            if chars.get(after + hashes) != Some(&'"') {
                return None;
            }
            let mut j = after + hashes + 1;
            while j < chars.len() {
                if chars[j] == '"' && chars[j + 1..].iter().take(hashes).filter(|&&c| c == '#').count() == hashes {
                    return Some(j + 1 + hashes);
                }
                j += 1;
            }
            Some(chars.len())
        }
        "b" | "c" if next == Some('"') => Some(escaped_end(chars, after + 1, '"')),
        "b" if next == Some('\'') => Some(char_or_lifetime_end(chars, after)),
        _ => None,
    }
}

/// A C# string behind its `@` or `$` prefixes, or `None` when the prefix is something else (`@class`,
/// a verbatim identifier).
fn cs_prefixed_string_end(chars: &[char], i: usize) -> Option<usize> {
    let prefix = chars[i..].iter().take_while(|&&c| c == '@' || c == '$').count();
    if chars.get(i + prefix) != Some(&'"') {
        return None;
    }
    let letters = &chars[i..i + prefix];
    Some(cs_string_end(chars, i + prefix, letters.contains(&'@'), letters.contains(&'$')))
}

/// The end of a C# string whose opening quote is at `i`: a raw one (three quotes or more) closes on
/// the same run of quotes, a verbatim one doubles its quotes instead of escaping them, and an
/// interpolated one has holes, each skipped whole with whatever quotes it holds.
fn cs_string_end(chars: &[char], i: usize, verbatim: bool, interpolated: bool) -> usize {
    let quotes = chars[i..].iter().take_while(|&&c| c == '"').count();
    if quotes >= 3 {
        let mut j = i + quotes;
        while j < chars.len() {
            if chars[j..].iter().take_while(|&&c| c == '"').count() >= quotes {
                return j + quotes;
            }
            j += 1;
        }
        return chars.len();
    }
    let mut j = i + 1;
    while j < chars.len() {
        match (chars[j], chars.get(j + 1).copied()) {
            ('"', Some('"')) if verbatim => j += 2,
            ('"', _) => return j + 1,
            ('\\', _) if !verbatim => j += 2,
            ('{', Some('{')) | ('}', Some('}')) if interpolated => j += 2,
            ('{', _) if interpolated => j = cs_hole_end(chars, j + 1),
            _ => j += 1,
        }
    }
    chars.len()
}

/// The end of an interpolation hole that opened just before `from`: braces counted, and strings and
/// characters inside it skipped whole, so their quotes and braces do not count.
fn cs_hole_end(chars: &[char], from: usize) -> usize {
    let mut depth = 1usize;
    let mut j = from;
    while j < chars.len() {
        if let Some(end) = skipped_at(chars, j, true) {
            j = end;
            continue;
        }
        match chars[j] {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return j + 1;
                }
            }
            _ => {}
        }
        j += 1;
    }
    chars.len()
}

/// The names a XAML file gives its elements and resources, each with its line. A value in braces is
/// a markup extension (`{x:Type Button}`), not a name.
fn xaml_names(text: &str) -> Vec<(usize, String)> {
    let mut names = Vec::new();
    for (number, line) in text.lines().enumerate() {
        // The plain `Name` does the same job as `x:Name` on a framework element. The leading space keeps
        // `TargetName`, `SourceName` and `DisplayName` out.
        for attribute in ["x:Name=\"", "x:Key=\"", " Name=\""] {
            for (at, _) in line.match_indices(attribute) {
                let value = &line[at + attribute.len()..];
                let value = &value[..value.find('"').unwrap_or(value.len())];
                if !value.starts_with('{') {
                    names.push((number + 1, value.to_string()));
                }
            }
        }
    }
    names
}

/// Untouchable rule 14: all code is English, names included.
///
/// 🔴 The comment scan above is deliberately blind to code, because values may be Polish (rule 15),
/// and nothing looked at NAMES at all: `nazwa_sekcji`, `inny`, `obok` and `urwany` went into test code
/// in one pull request (2026-09-23) with every gate green, and a review found them. This reads every
/// name the Rust and C# sources declare or use, and every `x:Name` and `x:Key` of the XAML, against
/// the Polish letters and the vocabulary above. Reversal probes in `CHANGELOG-DEV.md`.
///
/// Not read, said rather than left to be discovered: the names in the PowerShell scripts (a handful of
/// build and release scripts, whose comments the language scan does read) and the names inside a C#
/// interpolation hole (see `source_names`).
#[test]
fn every_name_in_the_code_is_english() {
    let vocabulary = polish_vocabulary();
    // Two canaries: a vocabulary that read nothing would pass every name, and one that read the wrong
    // file would pass the ones that matter. The count is a literal and the words are the leaks above.
    assert!(vocabulary.len() >= 1500, "the Polish vocabulary has only {} words", vocabulary.len());
    for leak in ["nazwa", "sekcji", "inny", "obok", "urwany"] {
        assert!(vocabulary.contains(leak), "the Polish vocabulary does not hold \"{leak}\"");
    }

    let mut offenders = BTreeSet::new();
    let mut names = 0usize;
    for path in tracked_files(&["rs", "cs", "xaml"]) {
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        let found = if has_extension(&path, &["xaml"]) {
            xaml_names(&text)
        } else {
            source_names(&text, has_extension(&path, &["cs"]))
        };
        names += found.len();
        for (line, name) in found {
            if let Some(why) = polish_in_name(&name, &vocabulary) {
                offenders.insert(format!("{}:{line}: {name} ({why})", rel(&path)));
            }
        }
    }
    assert!(names >= 100_000, "the name scan read only {names} names - it is reading the wrong files");
    println!("name scan: {names} names against {} Polish words", vocabulary.len());
    assert!(
        offenders.is_empty(),
        "a name in the code is Polish (untouchable rule 14). Rename it in English - or, if the word is \
         plainly English as well, add it to ALSO_ENGLISH: {offenders:?}"
    );
}

/// The lexer on the shapes that break a line scan, in both languages: what comes back is the names and
/// only the names, with the lines they are on.
#[test]
fn the_name_scan_reads_code_and_skips_comments_and_literals() {
    let rust = "fn nazwa() {\n    let s = \"obok\"; // inny\n    let r = r#\"multi\nline \"quoted\" obok\"#;\n    \
                /* outer /* nested */ inny */ let c = '\\''; let q = b'x';\n    fn f<'a>(x: &'a str) {}\n}";
    let names: Vec<String> = source_names(rust, false).into_iter().map(|(_, n)| n).collect();
    assert_eq!(names, ["fn", "nazwa", "let", "s", "let", "r", "let", "c", "let", "q", "fn", "f", "a", "x", "a", "str"]);
    let lines: Vec<usize> = source_names(rust, false).into_iter().map(|(l, _)| l).collect();
    assert_eq!(lines[5], 3, "the name in front of the raw string, on its own line");
    assert_eq!(lines[6], 5, "the name after a string that spans a line is counted on its own line");

    let csharp = "var a = $\"{string.Join(\", \", obok)} inny\"; var b = @\"say \"\"urwany\"\"\";\n\
                  var c = \"\"\"\nraw \"sekcji\"\n\"\"\"; var d = '\"'; var @class = 1;";
    let names: Vec<String> = source_names(csharp, true).into_iter().map(|(_, n)| n).collect();
    assert_eq!(names, ["var", "a", "var", "b", "var", "c", "var", "d", "var", "class"]);
}

/// The name test itself, on the real vocabulary and in both directions: a Polish word or letter
/// anywhere in a name, and English names, including the words the vocabulary lets go as English.
#[test]
fn a_polish_word_is_found_wherever_it_sits_in_a_name() {
    let vocabulary = polish_vocabulary();
    for name in ["nazwa_sekcji", "NazwaSekcji", "nazwaSekcji", "SEKCJI_COUNT", "rowObok", "zażółć"] {
        assert!(polish_in_name(name, &vocabulary).is_some(), "{name}");
    }
    for name in ["section_name", "HTTPServer", "obokeh", "unazwa", "stale_problem"] {
        assert!(polish_in_name(name, &vocabulary).is_none(), "{name}");
    }
    assert_eq!(name_words("HTTPServerName2x"), ["http", "server", "name", "x"]);
}

// ---------------------------------------------------------------------------------------------
// H7c. Nothing in a file that nobody can see
// ---------------------------------------------------------------------------------------------

/// A character that takes no visible place where it stands, or changes how the text around it is shown:
/// the private-use area (icon-font glyphs), the zero-width space, joiners and the two direction marks
/// (U+200B to U+200F), the word joiner and the invisible operators (U+2060 to U+2064), a byte order
/// mark, a soft hyphen (U+00AD), the Mongolian vowel separator (U+180E), the Arabic letter mark
/// (U+061C), and the bidirectional embeddings, overrides and isolates (U+202A to U+202E, U+2066 to
/// U+2069) - the reordering that shows code other than what compiles (CVE-2021-42574). rustc refuses
/// those in Rust, and nothing refuses them in C#, XAML, YAML, PowerShell or JSON.
///
/// Written as numbers, because the ranges spelled as escapes are exactly what turned into the
/// characters themselves once.
fn is_invisible(c: char) -> bool {
    let code = u32::from(c);
    (0xE000..=0xF8FF).contains(&code)
        || (0x200B..=0x200F).contains(&code)
        || (0x2060..=0x2064).contains(&code)
        || (0x202A..=0x202E).contains(&code)
        || (0x2066..=0x2069).contains(&code)
        || matches!(code, 0xFEFF | 0x00AD | 0x180E | 0x061C)
}

/// No committed text file carries a character that cannot be seen.
///
/// 🔴 It happened and every gate was green: a C# comparison meant to hold the escapes for the first
/// and last private-use code points reached the file as the two characters themselves (the tool
/// writing it decoded the escapes), so the line showed as `c is < '' or > ''` - it compiled, it
/// worked, and nobody reading it could tell what it compared (2026-09-23). A byte order mark is caught too, which `dotnet format` rejects with a
/// charset error that does not say BOM. Reversal probe in `CHANGELOG-DEV.md`.
#[test]
fn no_file_carries_a_character_nobody_can_see() {
    let files =
        tracked_files(&["rs", "cs", "xaml", "wxs", "ps1", "json", "md", "yml", "toml", "html", "css", "js", "mjs", "ts", "py"]);
    let mut offenders = Vec::new();
    for path in &files {
        let Ok(text) = std::fs::read_to_string(path) else { continue };
        for (number, line) in text.lines().enumerate() {
            if let Some(c) = line.chars().find(|&c| is_invisible(c)) {
                offenders.push(format!("{}:{} U+{:04X}", rel(path), number + 1, u32::from(c)));
            }
        }
    }
    assert!(files.len() >= 60, "the invisible-character scan read only {} files", files.len());
    assert!(
        offenders.is_empty(),
        "these lines carry a character that shows as nothing - write it as an escape or a number: {offenders:?}"
    );
}

/// Untouchable rule 13: a flat hyphen, and no semicolons in prose.
///
/// The weakest guard here and it says so: the rule is kept without effort today and breaking it is
/// cosmetic rather than functional. It is in because a ratchet costs a few lines - if anything on
/// this list ever has to go, this goes first.
///
/// Scoped to comments and Markdown prose. A semicolon is syntax in every language in this tree, and
/// an en dash inside a string may be someone's data.
#[test]
fn prose_uses_a_flat_hyphen_and_no_semicolons() {
    let files = tracked_files(&["rs", "cs", "xaml", "wxs", "ps1", "md", "yml", "toml", "js", "mjs", "ts", "py"]);
    let mut offenders = Vec::new();
    let mut semicolons_in_prose = 0usize;
    for path in &files {
        if is_this_file(path) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(path) else {
            continue;
        };
        let faults = if has_extension(path, HASH_COMMENTED) || has_extension(path, SLASH_STAR_COMMENTED) {
            comment_faults(path, &text)
        } else {
            prose_faults(&text, has_extension(path, &["md"]))
        };
        for (number, what) in faults {
            semicolons_in_prose += usize::from(what == SEMICOLON_IN_PROSE);
            offenders.push(format!("{}:{number} {what}", rel(path)));
        }
    }
    assert!(files.len() >= 60, "the punctuation scan read only {} files", files.len());

    // 🔴 One assertion now, because both halves of rule 13 finally hold. The semicolon half used to
    // be a RATCHET pinned at 282, and the honest reason was that the plan for this guard called H8
    // green after measuring only dashes in code and semicolons in the two root Markdown files. It
    // had never looked inside COMMENTS, where 282 lines were carrying one - real prose, not XML
    // entities, spread across carefully written doc comments. Rewriting them was a large edit to
    // prose nobody had asked to change, so the count was allowed to fall and not rise while the
    // owner decided.
    //
    // Decided and done on 2026-09-07: all 282 were rewritten, every one of them by replacing the
    // semicolon with the flat hyphen this project uses everywhere else for the same job. With
    // nothing left to hold, a ratchet is worse than an assertion - it would quietly permit the
    // first new one. The offender list is shared with the dash half so a failure names the line
    // rather than only the count.
    assert!(
        offenders.is_empty(),
        "untouchable rule 13 - a flat hyphen, never an em or en dash, and no semicolons in prose: \
         {offenders:?}"
    );
    println!("punctuation scan: {} files, {semicolons_in_prose} semicolons in prose", files.len());
}

const SEMICOLON_IN_PROSE: &str = "has a semicolon in prose";

/// The lines of one file that break rule 13, numbered from 1, each with what it has. Prose is Markdown
/// outside its code (fenced and indented), and in any other file the comments, without a code example
/// in a Rust doc comment. Such an example ends with its doc block, closed or not: a fence left open on
/// one item used to hide the comments of every item after it.
fn prose_faults(text: &str, markdown: bool) -> Vec<(usize, &'static str)> {
    let mut faults = Vec::new();
    let mut in_fence = false;
    for (number, line) in text.lines().enumerate() {
        if markdown && line.trim_start().starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        // A code example in a Rust doc comment is code, not prose - rule 13 leaves code blocks out.
        let doc = line.trim_start().strip_prefix("///").or_else(|| line.trim_start().strip_prefix("//!"));
        // The doc block ends at the first line that is not one, and an example left open ends with it.
        if !markdown && doc.is_none() {
            in_fence = false;
        }
        if !markdown && let Some(doc) = doc {
            if doc.trim_start().starts_with("```") {
                in_fence = !in_fence;
                continue;
            }
            if in_fence {
                continue;
            }
        }
        let prose = if markdown {
            !in_fence && !line.starts_with("    ")
        } else {
            is_comment(line)
        };
        if prose {
            faults.extend(line_faults(line).into_iter().map(|what| (number + 1, what)));
        }
    }
    faults
}

/// The comments of a [`HASH_COMMENTED`] or [`SLASH_STAR_COMMENTED`] file that break rule 13, numbered
/// from 1 - the comment part of each line, as [`comments_of`] reads it, so the code before a comment
/// is not read as prose.
fn comment_faults(path: &Path, text: &str) -> Vec<(usize, &'static str)> {
    comments_of(path, text)
        .into_iter()
        .enumerate()
        .filter_map(|(number, comment)| comment.map(|c| (number + 1, c)))
        .flat_map(|(number, comment)| line_faults(comment).into_iter().map(move |what| (number, what)))
        .collect()
}

/// What in one line of prose breaks rule 13.
fn line_faults(line: &str) -> Vec<&'static str> {
    let mut faults = Vec::new();
    for (bad, what) in [('\u{2014}', "has an em dash"), ('\u{2013}', "has an en dash")] {
        if line.contains(bad) {
            faults.push(what);
        }
    }
    // A semicolon inside inline code, a URL or an XML entity is not prose.
    let mut outside_code = String::new();
    let mut inside = false;
    for c in line.chars() {
        if c == '`' {
            inside = !inside;
        } else if !inside {
            outside_code.push(c);
        }
    }
    let entities = outside_code.matches('&').count();
    let semicolons = outside_code.matches(';').count();
    if semicolons > entities && !outside_code.contains("http") {
        faults.push(SEMICOLON_IN_PROSE);
    }
    faults
}

/// The canary of the comment readers the language and punctuation scans use on the packages and on
/// `#`-commented files: a `//` in a string of any quote is not a comment and a trailing one is, every line
/// of a documentation block is, and a `#` comment after code is read without the code. A Python
/// docstring is a string and stays unread, which this pins rather than hides.
#[test]
fn the_comments_of_scripts_and_packages_are_read_where_they_are() {
    assert_eq!(js_comment_part("const a = 'https://x';"), None);
    assert_eq!(js_comment_part(r#"const a = "it's"; // note"#), Some("// note"));
    assert_eq!(js_comment_part(r"const a = 'a\'b'; // c"), Some("// c"));
    assert_eq!(js_comment_part("const a = `${b}//c`;"), None);
    let block = "/**\n * One; two.\n */\nconst x = 1; // three; four\n";
    assert_eq!(comment_faults(Path::new("index.d.ts"), block), [(2, SEMICOLON_IN_PROSE), (4, SEMICOLON_IN_PROSE)]);
    let python = "x = 'a#b'  # one; two\n\"\"\"Doc; string.\"\"\"\n";
    assert_eq!(comment_faults(Path::new("x.py"), python), [(1, SEMICOLON_IN_PROSE)]);
    assert_eq!(comment_faults(Path::new("x.ps1"), "Write-Host 'a;b' # one; two\n"), [(1, SEMICOLON_IN_PROSE)]);
    assert_eq!(comments_of(Path::new("x.mjs"), "// zażółć\n")[0], Some("// zażółć"));
}

/// The canary of rule 13's scan: a fence left open in one doc block does not hide the next block, a
/// closed fence keeps its code out, and Markdown fences hold across lines.
#[test]
fn a_code_fence_left_open_in_a_doc_comment_ends_with_its_block() {
    let open = "/// ```\n/// let a = 1;\nfn first() {}\n/// Bad; prose.\nfn second() {}\n";
    assert_eq!(prose_faults(open, false), [(4, SEMICOLON_IN_PROSE)], "the second item's comment went unread");
    let closed = "/// ```\n/// let a = 1;\n/// ```\n/// Prose.\nfn f() {}\n";
    assert_eq!(prose_faults(closed, false), [], "code in a doc example was read as prose");
    let markdown = "```\na; b\n\nc; d\n```\nprose; here\n";
    assert_eq!(prose_faults(markdown, true), [(6, SEMICOLON_IN_PROSE)], "a Markdown fence was misread");
}

// ---------------------------------------------------------------------------------------------
// H9. Every channel from an optional module survives a late load
// ---------------------------------------------------------------------------------------------

/// The channels that live in user32, winmm or ws2_32, by the `CH_*` constant `CHANNELS` names them
/// with. Read out of the table's source rather than linked in, because `chrono-ctl` is deliberately
/// not a dependency of the CLI's tests.
fn optional_module_channels(ctl_src: &str) -> Vec<String> {
    ctl_src
        .lines()
        .filter(|l| l.contains("ChannelDef {"))
        .filter(|l| {
            l.contains("ChannelModule::User32")
                || l.contains("ChannelModule::Winmm")
                || l.contains("ChannelModule::Ws2_32")
        })
        .filter_map(|l| {
            let after = l.split("bit: ").nth(1)?;
            Some(after.split(',').next()?.trim().to_string())
        })
        .collect()
}

/// The body of one free function in the hook, by brace depth - the same shape scan `hook_detours`
/// uses, so a rename shows up as an empty body rather than as a silent pass.
fn hook_fn_body(text: &str, signature: &str) -> Option<String> {
    let start = text.lines().position(|l| l.starts_with(signature))?;
    let lines: Vec<&str> = text.lines().collect();
    let mut depth = 0i32;
    let mut seen = false;
    for (i, l) in lines.iter().enumerate().skip(start) {
        depth += l.matches('{').count() as i32 - l.matches('}').count() as i32;
        if l.contains('{') {
            seen = true;
        }
        if seen && depth == 0 {
            return Some(lines[start..=i].join("\n"));
        }
    }
    None
}

/// A channel whose module can arrive after `DllMain` must be installable AFTER `DllMain`.
///
/// Measured 2026-09-07, which is why this guard exists at all: a video player and a flash runtime
/// both ran with winmm mapped while `timeGetTime` and `timeSetEvent` were never hooked, and the
/// report did not carry the channel at all - not covered, not uncovered, absent. `make_hook` resolves
/// these three modules once, at `DllMain`, and for a runtime that loads later that is too early.
/// `late_scan` is the second chance, and this checks that every channel which needs one gets one: since
/// R5-A11 the scan installs from one table, `late_site`, so that is where each channel has to be named.
///
/// The failure it is built to catch is a channel ADDED to `CHANNELS` in an optional module and not
/// added to the late table - which would be silent twice over, because such a channel is dropped from
/// the report rather than listed as a gap (untouchable rule 4).
#[test]
fn every_optional_module_channel_can_be_installed_late() {
    let root = repo_root();
    let ctl_src = std::fs::read_to_string(root.join("crates/ctl/src/lib.rs")).expect("ctl source");
    let hook_src = std::fs::read_to_string(root.join("crates/hook/src/lib.rs")).expect("hook source");

    let channels = optional_module_channels(&ctl_src);

    // Canary, with a LITERAL rather than a count derived from the same list it checks: six channels
    // live in optional modules today (timeGetTime, timeSetEvent, SetTimer, both message waits, the
    // socket wait). Fewer means the scan stopped matching the table's shape and went blind. The
    // connection observer left the list for ntdll on 2026-09-23, when the socket wait already made
    // the count seven.
    assert!(
        channels.len() >= 6,
        "found only {} channels in optional modules - the CHANNELS table changed shape and this \
         guard went blind, fix the scan rather than this number: {channels:?}",
        channels.len()
    );

    let body = hook_fn_body(&hook_src, "fn late_site(")
        .expect("late_site not found in the hook - late module installation is gone, or renamed");

    let missing: Vec<String> = channels
        .iter()
        .map(|ch| ch.replacen("CH_", "IDX_", 1))
        .filter(|idx| !body.contains(idx.as_str()))
        .collect();

    assert!(
        missing.is_empty(),
        "these channels live in a module the target may load AFTER DllMain, but the late table never \
         names them - they would be missing from the report entirely, not reported as a gap: \
         {missing:?}"
    );
    println!("late-load guard: {} optional-module channels, all reachable", channels.len());
}

// ---------------------------------------------------------------------------------------------
// H10. Nothing the tool writes can crash it
// ---------------------------------------------------------------------------------------------

/// The macros that panic when their write fails - and a pipe whose reader has gone fails every write.
const PANICKING_WRITERS: &[&str] = &["println!", "print!", "eprintln!", "eprint!", "dbg!"];

/// What the shipped code writes with instead (`crates/cli/src/output.rs`), counted by the same scan.
const SAFE_WRITERS: &[&str] = &["diag!(", "outln!(", "out!("];

/// Crates the rule does not reach, each with the reason. A crate that is gone fails the test, so a
/// stale exemption cannot outlive what it excused.
const WRITERS_OUT_OF_SCOPE: &[(&str, &str)] = &[(
    "site",
    "the generator of the product website: the maintainer and CI run it to build pages, and it ships \
     in no package",
)];

/// Every use of `names` in one line of code, where nothing before a hit could make it part of a
/// longer name (`eprintln!` holds `println!`).
fn macro_uses<'a>(code: &str, names: &[&'a str]) -> Vec<&'a str> {
    let mut found = Vec::new();
    for name in names.iter().copied() {
        let mut from = 0;
        while let Some(hit) = code[from..].find(name) {
            let at = from + hit;
            let before = code[..at].chars().next_back();
            if !before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') {
                found.push(name);
            }
            from = at + name.len();
        }
    }
    found
}

/// R4-S11: `chrono version` with nobody reading its output ended in a panic and exit code 101, and so
/// did `chrono run` when its reader left - measured, all four closed-output cases in
/// `tests/closed_output.rs` were 101 before `output.rs` existed. The core wrote its diagnostics through the same macros, so a panel
/// that died took the core down half-way through closing its session. That file proves the
/// replacement holds, and this keeps the panicking macros from coming back into any shipped crate.
#[test]
fn nothing_the_tool_writes_can_crash_it() {
    let crates = repo_root().join("crates");
    for (name, _reason) in WRITERS_OUT_OF_SCOPE.iter().copied() {
        assert!(crates.join(name).is_dir(), "crates/{name} is exempt from H10 but no longer exists");
    }
    let mut files = 0;
    let mut safe = 0;
    let mut offenders = Vec::new();
    for entry in std::fs::read_dir(&crates).expect("a crates directory") {
        let krate = entry.expect("directory entry").path();
        let name = krate.file_name().unwrap_or_default().to_string_lossy().to_string();
        if WRITERS_OUT_OF_SCOPE.iter().any(|(exempt, _)| *exempt == name) {
            continue;
        }
        let mut stack = vec![krate.join("src")];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue; // a crate without a src directory has no shipped code to scan
            };
            for entry in entries {
                let path = entry.expect("directory entry").path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                if !has_extension(&path, &["rs"]) {
                    continue;
                }
                files += 1;
                let text = std::fs::read_to_string(&path).expect("source is readable");
                for (number, line) in production_rust(&text).lines().enumerate() {
                    let code = code_only(line);
                    safe += macro_uses(code, SAFE_WRITERS).len();
                    for bad in macro_uses(code, PANICKING_WRITERS) {
                        offenders.push(format!("{}:{} uses {bad}", rel(&path), number + 1));
                    }
                }
            }
        }
    }

    // Canaries, with literals rather than counts derived from what they check: the shipped crates
    // hold well over thirty source files, and the CLI called the safe macros 134 times when this
    // guard was written. Fewer means the scan stopped reading where the writing happens.
    assert!(files >= 30, "H10 read only {files} source files - fix the scan rather than this number");
    assert!(
        safe >= 100,
        "H10 saw only {safe} uses of {SAFE_WRITERS:?} - the scan went blind or the writers were renamed, \
         fix the scan rather than this number"
    );
    assert!(
        offenders.is_empty(),
        "these macros panic when the output they write to is closed (`| head`, a panel that died), \
         which ends the tool with exit code 101 or the core half-way through a session. Use `diag!`, \
         `outln!` or `out!` from crates/cli/src/output.rs, or, in a module that names nothing in the \
         crate, a `writeln!` whose result is discarded: {offenders:?}"
    );
    println!("output guard: {files} source files, {safe} safe writes, no panicking writer");
}

// ---------------------------------------------------------------------------------------------
// H11. No public function trusts a value its caller wrote
// ---------------------------------------------------------------------------------------------

/// The crates other code calls: the program's layers, the date library, which anyone can, and its C
/// interface, which the JavaScript and Python packages call. The C interface takes the caller's bytes
/// behind pointers, which no scan of fields can answer for - its own tests and the boundary tests beside
/// them do (crates/dates-ffi) - and it is read here so that an open type it ever takes is seen.
const LIBRARY_CRATES: &[&str] = &["dates", "dates-ffi", "core", "ctl", "mech", "proto", "hook"];

/// Where the date library's public functions are called on values built the way a caller builds them.
const LIBRARY_PROPERTY_TEST: &str = "crates/dates/tests/public_api.rs";

/// Each type a public function of a program crate takes whose fields its caller writes, with why every
/// value of those fields is answered rather than trusted. The date library has no such list: its own
/// property test draws every such type, and a type it does not draw is red. A program crate is called
/// by this program alone, so its list is a reviewed sentence rather than a drawn one. A type that is no
/// longer taken, or no longer open, is red here too, so the list says what is true today.
const OPEN_TYPES_TAKEN: &[(&str, &str, &str)] = &[
    (
        "core",
        "ChannelCoverage",
        "a channel's name, a count and a flag the audit reports: `verdict_from_coverage` asks only whether \
         each list is empty, so no field is ranged, indexed or held to agree with another",
    ),
    ("core", "Coverage", "the lists of channels `verdict_from_coverage` asks only to be empty or not"),
    (
        "core",
        "Moment",
        "`session_instant` and `moment_to_filetime_utc` read `local` through the civil-date parser and the \
         bias through the zone band, so a text that is no date and a bias past the band are refused",
    ),
    (
        "ctl",
        "DurAnchor",
        "a snapshot of the control block the core writes: the axes project it through the saturating \
         `dur_*_at` functions with the rate held to at least 1, because a detour must never panic",
    ),
    ("ctl", "QpcAnchor", "the QPC twin of `DurAnchor`, projected the same saturating way"),
    ("ctl", "ProcessAfter", "a flag and an exit code `outcome` and `park_outcome` match on, never range or index"),
    ("ctl", "Outcome", "the verdict on an injection: matched on its variant, and an exit code only carried"),
    ("ctl", "Park", "what a start came to: `unloaded` matches on its variant"),
    (
        "ctl",
        "ChannelDef",
        "a row of the channel table this crate writes as data: `export` compares its bit and hands back its name",
    ),
    (
        "ctl",
        "Ctl",
        "the control block another process writes, where every value is possible by nature: its layout carries \
         a version (`CTL_LAYOUT_VERSION`), the readers clamp a count to the length of its array and read a ring \
         index past the ring as empty",
    ),
    ("ctl", "Cov", "one process's slot in the control block, read the way `Ctl` is"),
    ("ctl", "PendingLoad", "an entry of the control block's table of loads, read the way `Ctl` is"),
    ("ctl", "FullAnchor", "the eight values `write_anchor_full` stores into the control block, read back the way `Ctl` is"),
    (
        "mech",
        "EnvChange",
        "names and values copied into the UTF-16 block `environment_block` hands the system, never indexed or \
         parsed",
    ),
    (
        "mech",
        "Target",
        "`launch_line` refuses a path or an argument holding a NUL before any is used \
         (`refuse_zero_character`), and the rest is quoted and copied into the command line",
    ),
    (
        "mech",
        "Listener",
        "a row of the system's socket table: `loopback_host` and `blocks_ipv4_loopback_bind` only compare its \
         flags and its address",
    ),
    (
        "mech",
        "PlainChild",
        "its one open field is the process id, which the methods only report: they act through the handles the \
         type keeps private",
    ),
    ("mech", "Session", "its one open field is the process id, reported the way `PlainChild` reports it"),
    (
        "mech",
        "SessionState",
        "two clocks and the counts the core formats: `clock_at_range_end` compares one field with a constant, \
         `duration_at_range_end` reads a flag",
    ),
    (
        "proto",
        "Event",
        "an event the core writes as one NDJSON line: `to_ndjson` writes every field as it is, and a failure \
         falls back to a fixed error line rather than a panic",
    ),
    ("proto", "Clock", "carried in an `Event` and written the way it is"),
    ("proto", "CoveredChannel", "carried in an `Event` and written the way it is"),
    ("proto", "FollowedProcess", "carried in an `Event` and written the way it is"),
    ("proto", "ReachedEngine", "carried in an `Event` and written the way it is"),
    ("proto", "UncoveredChild", "carried in an `Event` and written the way it is"),
    (
        "mech",
        "UncoveredChild",
        "a process id and what the system said about it: the family queries ask the system about the id, \
         which answers an unknown one with an error, and the texts are only matched and printed",
    ),
];

/// The public face of one crate, read off its shipped code: test items and files compiled for tests
/// left out, comments and literals blanked.
#[derive(Debug, Default)]
struct PublicFace {
    /// Each public function: the type of the inherent `impl` it stands in, if any, its name, and where
    /// it is.
    functions: Vec<(Option<String>, String, String)>,
    /// The parameter lists of those functions, without a receiver.
    parameters: Vec<String>,
    /// Types a public method reads through `self`.
    with_methods: BTreeSet<String>,
    /// Each public struct with a field a caller can write, and each public enum with a variant that
    /// carries data: the text of what it holds, and where it is.
    open: BTreeMap<String, (String, String)>,
}

/// The text between the bracket that opens at `at` and the one that closes it.
fn bracketed(code: &str, at: usize, open: char, close: char) -> &str {
    let mut depth = 0usize;
    for (i, c) in code[at..].char_indices() {
        if c == open {
            depth += 1;
        } else if c == close {
            depth -= 1;
            if depth == 0 {
                return &code[at + 1..at + i];
            }
        }
    }
    &code[at + 1..]
}

/// The identifier `text` starts with.
fn leading_identifier(text: &str) -> String {
    text.chars().take_while(|c| is_identifier_char(*c)).collect()
}

/// The inherent `impl` blocks of a file - not a trait's - as the range of their body and the type.
fn inherent_impls(code: &str) -> Vec<(usize, usize, String)> {
    let mut blocks = Vec::new();
    let mut offset = 0;
    for line in code.split('\n') {
        let at = offset;
        offset += line.len() + 1;
        let trimmed = line.trim_start();
        if !trimmed.strip_prefix("impl").is_some_and(|rest| rest.starts_with(['<', ' '])) {
            continue;
        }
        let start = at + (line.len() - trimmed.len());
        let Some(brace) = code[start..].find('{').map(|i| start + i) else {
            continue;
        };
        let head = &code[start + "impl".len()..brace];
        if head.contains(" for ") {
            continue;
        }
        let mut rest = head.trim_start();
        if rest.starts_with('<') {
            let generics = bracketed(rest, 0, '<', '>').len();
            rest = rest[generics + 2..].trim_start();
        }
        let path: String = rest.chars().take_while(|c| is_identifier_char(*c) || *c == ':').collect();
        let name = path.rsplit("::").next().unwrap_or_default().to_string();
        let end = brace + 1 + bracketed(code, brace, '{', '}').len();
        blocks.push((brace, end, name));
    }
    blocks
}

/// `rest` after the qualifiers a public function may carry before `fn`, the ABI of an `extern` among them
/// (`extern "C"`). A crate's masked code holds the ABI as blanks, and a canary writes it out.
fn without_fn_qualifiers(mut rest: &str) -> &str {
    loop {
        let before = rest;
        for qualifier in ["const ", "unsafe ", "async ", "extern "] {
            if let Some(after) = rest.strip_prefix(qualifier) {
                rest = after.trim_start();
                if qualifier == "extern "
                    && let Some((_, after_abi)) = rest.strip_prefix('"').and_then(|abi| abi.split_once('"'))
                {
                    rest = after_abi.trim_start();
                }
            }
        }
        if rest == before {
            return rest;
        }
    }
}

/// The public face of the files of one crate, each as its path and its code.
fn public_face(files: &[(String, String)]) -> PublicFace {
    let mut face = PublicFace::default();
    for (path, code) in files {
        let impls = inherent_impls(code);
        let mut offset = 0;
        for (number, line) in code.split('\n').enumerate() {
            let at = offset;
            offset += line.len() + 1;
            let trimmed = line.trim_start();
            let start = at + (line.len() - trimmed.len());
            let Some(rest) = trimmed.strip_prefix("pub ") else {
                continue;
            };
            let place = format!("{path}:{}", number + 1);
            let rest = without_fn_qualifiers(rest.trim_start());
            if let Some(after) = rest.strip_prefix("fn ") {
                let name = leading_identifier(after.trim_start());
                let parameters = code[start..].find('(').map(|i| bracketed(code, start + i, '(', ')')).unwrap_or_default();
                let owner = impls.iter().find(|(from, to, _)| *from < start && start < *to).map(|(_, _, ty)| ty.clone());
                let receiver = parameters.trim_start().trim_start_matches('&');
                // A borrow may name its lifetime: `&'a self`.
                let receiver = if receiver.starts_with('\'') { receiver.split_once(' ').map_or("", |(_, r)| r) } else { receiver };
                let receiver = receiver.trim_start_matches("mut ").trim_start();
                let parameters = if receiver.starts_with("self") {
                    if let Some(ty) = &owner {
                        face.with_methods.insert(ty.clone());
                    }
                    receiver.trim_start_matches("self").trim_start_matches(',').to_string()
                } else {
                    parameters.to_string()
                };
                face.parameters.push(parameters);
                face.functions.push((owner, name, place));
            } else if let Some(after) = rest.strip_prefix("struct ") {
                let name = leading_identifier(after.trim_start());
                let Some(open) = code[start..].find(['{', '(', ';']).map(|i| start + i) else {
                    continue;
                };
                let held = match &code[open..open + 1] {
                    "{" => bracketed(code, open, '{', '}'),
                    "(" => bracketed(code, open, '(', ')'),
                    _ => continue,
                };
                let writable = held.split([',', '\n']).any(|field| {
                    let field = field.trim_start();
                    field.starts_with("pub ") || field.starts_with("pub\t")
                });
                if writable {
                    face.open.insert(name, (held.to_string(), place));
                }
            } else if let Some(after) = rest.strip_prefix("enum ") {
                let name = leading_identifier(after.trim_start());
                let Some(open) = code[start..].find('{').map(|i| start + i) else {
                    continue;
                };
                let held: String = bracketed(code, open, '{', '}')
                    .lines()
                    .filter(|line| !line.trim_start().starts_with("#["))
                    .collect::<Vec<_>>()
                    .join("\n");
                if held.contains(['(', '{']) {
                    face.open.insert(name, (held, place));
                }
            }
        }
    }
    face
}

/// The open types a public function of the crate takes - by a parameter, through `self`, or inside
/// another type it takes.
fn taken_open_types(face: &PublicFace) -> BTreeSet<String> {
    let mut taken: BTreeSet<String> = face
        .open
        .keys()
        .filter(|ty| face.with_methods.contains(*ty) || face.parameters.iter().any(|p| contains_word(p, ty)))
        .cloned()
        .collect();
    loop {
        let more: Vec<String> = face
            .open
            .keys()
            .filter(|ty| !taken.contains(*ty) && taken.iter().any(|holder| contains_word(&face.open[holder].0, ty)))
            .cloned()
            .collect();
        if more.is_empty() {
            return taken;
        }
        taken.extend(more);
    }
}

/// What the date library's property test leaves out: a public function it does not call - a method
/// counts only when called with its type named (`Type::name(`), see [`calls_method`] - and a type a
/// public function takes, with fields a caller writes, that it does not build with values of its own.
fn library_gaps(face: &PublicFace, test_code: &str) -> Vec<String> {
    let mut gaps = Vec::new();
    for (owner, name, place) in &face.functions {
        let called = match owner {
            None => calls(test_code, name),
            Some(ty) => calls_method(test_code, ty, name),
        };
        if !called {
            let what = owner.as_ref().map_or_else(|| name.clone(), |ty| format!("{ty}::{name}"));
            gaps.push(format!("{place}: `{what}` is called nowhere in {LIBRARY_PROPERTY_TEST}"));
        }
    }
    for ty in taken_open_types(face) {
        if !builds(test_code, &ty) {
            gaps.push(format!(
                "{}: `{ty}` is taken by a public function and its caller writes its fields, and \
                 {LIBRARY_PROPERTY_TEST} does not build it",
                face.open[&ty].1
            ));
        }
    }
    gaps
}

/// Whether `code` calls the method `name` of `ty` written as `Type::name(` - the one way a call names the
/// type it is on. A call through a value (`x.name(`) does not count: `key`, `message`, `label` and `id`
/// are each a method of several types in the library, so `x.key()` beside the type's name somewhere in
/// the file proved nothing about which one was called (the first version of H11 took it).
fn calls_method(code: &str, ty: &str, name: &str) -> bool {
    let call = format!("{ty}::{name}(");
    code.match_indices(&call).any(|(at, _)| !code[..at].chars().next_back().is_some_and(is_identifier_char))
}

/// Whether `code` builds a value of `ty` from what it holds - a struct written out (`Type {`), a tuple
/// (`Type(`) or a variant (`Type::Variant`) - rather than only naming the type, which a function that
/// reads one built by the library also does. A pattern names a variant and builds nothing, and neither
/// does a return type (`-> Type {`) or a method called with its type named (`Type::name(`), so the
/// patterns go first ([`without_patterns`]) and a variant has to start with a capital.
fn builds(code: &str, ty: &str) -> bool {
    let code = without_patterns(code);
    code.match_indices(ty).any(|(at, _)| {
        let before = &code[..at];
        let after = &code[at + ty.len()..];
        let variant = after.strip_prefix("::").and_then(|rest| rest.chars().next()).is_some_and(|c| c.is_ascii_uppercase());
        !before.chars().next_back().is_some_and(is_identifier_char)
            && !before.trim_end().ends_with("->")
            && (after.starts_with(" {") || after.starts_with('(') || variant)
    })
}

/// `code` with each pattern blanked to spaces, as far as text shows one: an arm of a `match` up to its
/// `=>`, what a `let` binds up to its `=` (or the `;` of a bare declaration), and what `matches!` tests.
/// Lines stay where they were. Read for formatted code: an arm starts after a `,`, a `{` or a block that
/// closed on an earlier line. A weight in `prop_oneof!` (`4 => strategy`) reads as an arm, which blanks
/// only the weight.
fn without_patterns(code: &str) -> String {
    let mut chars: Vec<char> = code.chars().collect();
    let mut blank = Vec::new();
    for at in 0..chars.len().saturating_sub(1) {
        if chars[at] == '=' && chars[at + 1] == '>' {
            blank.push((arm_start(&chars, at), at));
        }
        let word_starts = at == 0 || !is_identifier_char(chars[at - 1]);
        if word_starts && chars[at..].starts_with(&['l', 'e', 't', ' ']) {
            blank.push((at + 4, let_pattern_end(&chars, at + 4)));
        }
        if word_starts && chars[at..].starts_with(&['m', 'a', 't', 'c', 'h', 'e', 's', '!', '(']) {
            blank.push(matches_pattern(&chars, at + 9));
        }
    }
    for (from, to) in blank {
        chars[from..to].iter_mut().filter(|c| **c != '\n').for_each(|c| *c = ' ');
    }
    chars.into_iter().collect()
}

/// Where the arm whose `=>` stands at `arrow` begins: walking back over its pattern, past brackets it
/// opened and closed itself, to the `,` or `{` before it, or to a line that ended the arm before.
fn arm_start(chars: &[char], arrow: usize) -> usize {
    let mut depth = 0usize;
    let mut at = arrow;
    while at > 0 {
        match chars[at - 1] {
            ')' | ']' | '}' => depth += 1,
            '(' | '[' | '{' if depth == 0 => break,
            '(' | '[' | '{' => depth -= 1,
            ',' if depth == 0 => break,
            '\n' if depth == 0 => {
                let before = chars[..at - 1].iter().rev().find(|c| !c.is_whitespace());
                if before.is_none_or(|c| matches!(c, ',' | '{' | '}' | ';')) {
                    break;
                }
            }
            _ => {}
        }
        at -= 1;
    }
    at
}

/// Where the pattern of a `let` that starts at `from` ends: its `=` (not `==`, `=>`, `<=`, `>=`, `!=`
/// or the `..=` of a range), or the `;` of a declaration without a value, outside any bracket.
fn let_pattern_end(chars: &[char], from: usize) -> usize {
    let mut depth = 0usize;
    for at in from..chars.len() {
        let (before, after) = (chars[at - 1], chars.get(at + 1).copied().unwrap_or(' '));
        match chars[at] {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            ';' if depth == 0 => return at,
            '=' if depth == 0 && !matches!(before, '=' | '<' | '>' | '!' | '.') && !matches!(after, '=' | '>') => return at,
            _ => {}
        }
    }
    chars.len()
}

/// The pattern of a `matches!` whose arguments start at `from`: after its first comma, to its `)`.
fn matches_pattern(chars: &[char], from: usize) -> (usize, usize) {
    let mut depth = 0usize;
    let mut comma = None;
    for (at, c) in chars.iter().enumerate().skip(from) {
        match *c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' if depth == 0 => return (comma.unwrap_or(at), at),
            ')' | ']' | '}' => depth -= 1,
            ',' if depth == 0 && comma.is_none() => comma = Some(at + 1),
            _ => {}
        }
    }
    (chars.len(), chars.len())
}

/// What a program crate takes without a word on why every value is answered, and what the list says
/// that is no longer so.
fn program_gaps(krate: &str, face: &PublicFace, listed: &[(&str, &str, &str)]) -> Vec<String> {
    let taken = taken_open_types(face);
    let mut gaps = Vec::new();
    for ty in &taken {
        if !listed.iter().any(|(c, t, _)| *c == krate && t == ty) {
            gaps.push(format!(
                "{}: `{ty}` is taken by a public function of crates/{krate} and its caller writes its fields",
                face.open[ty].1
            ));
        }
    }
    for (_, ty, _) in listed.iter().filter(|(c, _, _)| *c == krate) {
        if !taken.contains(*ty) {
            gaps.push(format!("OPEN_TYPES_TAKEN lists `{ty}` in crates/{krate}, which no public function there takes open"));
        }
    }
    gaps
}

/// The shipped code of a crate: each file under `src` that is not compiled for tests alone, without its
/// test items, its comments and literals blanked.
fn crate_code(krate: &str) -> Vec<(String, String)> {
    let mut files = Vec::new();
    let mut stack = vec![repo_root().join("crates").join(krate).join("src")];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())) {
            let path = entry.expect("directory entry").path();
            if path.is_dir() {
                stack.push(path);
            } else if has_extension(&path, &["rs"]) {
                let text = std::fs::read_to_string(&path).expect("source is readable");
                files.push((rel(&path), text));
            }
        }
    }
    let test_only: BTreeSet<String> = files.iter().flat_map(|(path, text)| test_only_files(path, text)).collect();
    files
        .into_iter()
        .filter(|(path, _)| !test_only.contains(path))
        .map(|(path, text)| {
            let code = rust_code_mask(&without_test_items(&path, &text));
            (path, code)
        })
        .collect()
}

/// A public function panicking on a value its caller wrote is how the date library shipped toward
/// publication: fourteen functions panicked on a date nobody had checked, a hand-built calendar
/// overflowed the business-day walk, and a rewritten answer indexed past its steps (measured
/// 2026-11-30). The cure is a type that holds an invariant keeping its fields private behind a checked
/// constructor, and this holds it in place.
///
/// For the date library, which anyone calls, the proof is drawn: every public function is called in
/// its property test, and every type a public function takes whose fields a caller writes is drawn
/// there with any value. For the program's own crates, which only this program calls, each such type
/// carries the reason every value is answered.
#[test]
fn no_public_function_trusts_a_value_its_caller_wrote() {
    let test_path = repo_root().join(LIBRARY_PROPERTY_TEST);
    let test_code = rust_code_mask(&std::fs::read_to_string(&test_path).unwrap_or_else(|e| panic!("{LIBRARY_PROPERTY_TEST}: {e}")));
    let mut gaps = Vec::new();
    let mut functions = 0;
    let mut taken = 0;
    let mut exports = 0;
    for krate in LIBRARY_CRATES.iter().copied() {
        let face = public_face(&crate_code(krate));
        if krate == "dates" {
            functions = face.functions.len();
            taken = taken_open_types(&face).len();
            gaps.extend(library_gaps(&face, &test_code));
        } else {
            exports += if krate == "dates-ffi" { face.functions.len() } else { 0 };
            gaps.extend(program_gaps(krate, &face, OPEN_TYPES_TAKEN));
        }
    }
    // The C interface's four functions are `extern "C"`: a scan that cannot read past the ABI reads none.
    assert!(exports >= 4, "H11 found only {exports} public functions in the date library's C interface - fix the scan rather than this number");
    // Canaries with literals: the library had 101 public functions and 18 open types its functions take
    // when this was written. Far fewer means the scan stopped reading where they are.
    assert!(functions >= 60, "H11 found only {functions} public functions in the date library - fix the scan rather than this number");
    assert!(taken >= 10, "H11 found only {taken} open types the date library takes - fix the scan rather than this number");
    assert!(
        gaps.is_empty(),
        "a public function could be handed a value its caller wrote, and nothing shows it answers every one. \
         Make the fields private behind a checked constructor, or - for the date library - call the function and \
         draw the type in {LIBRARY_PROPERTY_TEST}, or - for a program crate - list the type in OPEN_TYPES_TAKEN \
         with why every value is answered:\n  {}",
        gaps.join("\n  ")
    );
    println!("H11: {functions} public functions of the date library called, {taken} open types it takes drawn");
}

/// The canary of H11: a function the test does not call, a method called only through a value while
/// another type's method of the same name is called with its type, an open type taken through a
/// parameter, through `self` and through another type, one only handed out, one whose fields are
/// private, one the test only matches or returns, and a stale entry - each read as it is.
#[test]
fn the_public_face_scan_finds_what_a_caller_could_write() {
    let lib = "pub struct Open { pub n: u32 }\n\
               pub struct Out { pub n: u32 }\n\
               pub struct Inner(pub i64);\n\
               pub struct Holder { pub inner: Inner }\n\
               pub enum Payload { A(u32), B }\n\
               pub enum Plain {\n    #[serde(rename = \"a\")]\n    A,\n    B,\n}\n\
               pub struct Sealed { n: u32 }\n\
               impl Sealed {\n    pub fn n(&self) -> u32 { self.n }\n    pub fn size(&self) -> u32 { 0 }\n}\n\
               impl Payload {\n    pub fn size(&self) -> u32 { 0 }\n}\n\
               impl std::fmt::Display for Open {\n    fn fmt(&self) {}\n}\n\
               pub fn take(o: &Open, h: Holder) -> Out { todo() }\n\
               pub(crate) fn hidden(o: Out) {}\n\
               pub const fn free() {}\n";
    let face = public_face(&[("crates/x/src/lib.rs".to_string(), lib.to_string())]);
    let names: Vec<String> =
        face.functions.iter().map(|(owner, name, _)| owner.as_ref().map_or(name.clone(), |ty| format!("{ty}::{name}"))).collect();
    assert_eq!(names, ["Sealed::n", "Sealed::size", "Payload::size", "take", "free"], "the public functions were misread");
    // A C export, with its ABI written out as here and blanked as in a crate's masked code.
    let export = "#[unsafe(no_mangle)]\npub unsafe extern \"C\" fn exported(p: *const u8) {}\n";
    for code in [export.to_string(), rust_code_mask(export)] {
        let face = public_face(&[("crates/x/src/lib.rs".to_string(), code.clone())]);
        let found: Vec<&str> = face.functions.iter().map(|(_, name, _)| name.as_str()).collect();
        assert_eq!(found, ["exported"], "a C export was missed in {code:?}");
    }
    assert_eq!(
        taken_open_types(&face).into_iter().collect::<Vec<_>>(),
        ["Holder", "Inner", "Open", "Payload"],
        "an open type taken through a parameter, `self` or another type was missed, or one handed out was taken"
    );
    // `Inner` is named and returned, not built, which is what a test that only reads one looks like.
    // `Payload` is only matched, and its `size` only called through a value, beside `Sealed::size`.
    let test = "fn t() {\n    take(Open { n: 1 }, Holder { inner: i });\n    free();\n    let _: Inner;\n    \
                Sealed::size(&s);\n    let n = p.size() + s.n();\n    match p {\n        Payload::A(_) => 0,\n        \
                Payload::B => 1,\n    };\n    if let Payload::A(n) = p {}\n    let _ = matches!(p, Payload::B);\n}\n\
                fn i() -> Inner { todo() }\n";
    let gaps = library_gaps(&face, test);
    for expected in ["`Sealed::n` is called nowhere", "`Payload::size` is called nowhere", "`Inner` is taken", "`Payload` is taken"] {
        assert!(gaps.iter().any(|gap| gap.contains(expected)), "missed {expected:?} in {gaps:?}");
    }
    assert_eq!(gaps.len(), 4, "more was reported than is there: {gaps:?}");
    let built = format!("{test}fn u() {{ let p = Payload::A(1); Payload::size(&p); Sealed::n(&s); }}");
    let gaps = library_gaps(&face, &built);
    assert!(gaps.len() == 1 && gaps[0].contains("`Inner` is taken"), "a value built or a method called with its type was missed: {gaps:?}");
    let listed = [("x", "Open", "r"), ("x", "Holder", "r"), ("x", "Inner", "r"), ("x", "Payload", "r"), ("x", "Out", "r")];
    assert_eq!(
        program_gaps("x", &face, &listed),
        ["OPEN_TYPES_TAKEN lists `Out` in crates/x, which no public function there takes open"],
        "a stale entry was not reported"
    );
    assert_eq!(program_gaps("x", &face, &listed[..3]).len(), 1, "an unlisted type was not reported");
}

/// The canary of what H11 counts as building a value: a variant, a struct and a tuple built anywhere an
/// expression goes - after a `=>` too - and none of them where a pattern, a return type or a method
/// call only names them.
#[test]
fn a_pattern_names_a_type_and_builds_nothing() {
    for built in [
        "let p = Payload::A(1);",
        "match k {\n    0 => Payload::B,\n    _ => q,\n}",
        "prop_oneof![\n    4 => any().prop_map(Payload::A),\n]",
        "v.push(Payload { n: 1 })",
        "if let Some(x) = f(Payload(2)) {}",
    ] {
        assert!(builds(built, "Payload"), "a value built was missed: {built}");
    }
    for matched in [
        "match p {\n    Payload::A(_) => 0,\n    Payload::B if ok(Payload::size(&p)) => 1,\n}",
        "match p {\n    Payload::A { n, .. } => {\n        n\n    }\n    Payload::B => 1,\n}",
        "match p {\n    Payload::A(n)\n    | Payload::C(n) => n,\n}",
        "if let Payload::A(n) = p {}",
        "let Payload { n, .. } = p else { return };",
        "while let Some(Payload::A(n)) = it.next() {}",
        "let _ = matches!(p, Payload::B | Payload::A(_));",
        "fn f() -> Payload {\n    todo()\n}",
        "let n = Payload::size(&p);",
        "let _: Payload;",
    ] {
        assert!(!builds(matched, "Payload"), "a pattern counted as building a value: {matched}");
    }
}

// --- H12: the date library carries its licence in every file, and the program in none ---------------

/// The notice MPL-2.0 asks a source file to carry (its Exhibit A), as every source of the date library
/// and of its packages opens - in `#` comments in Python ([`mpl_notice_of`]).
const MPL_NOTICE: &str = "// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the\n\
                          // MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.\n";

/// The directories of the date library, of its C interface and of its npm and PyPI packages. Their
/// files are MPL-2.0 (crates/dates/Cargo.toml, crates/dates-ffi/Cargo.toml, npm/chronomock/package.json,
/// python/chronomock/pyproject.toml), every other one's are the program's GPL-3.0-only.
const MPL_TREES: &[&str] = &["crates/dates/", "crates/dates-ffi/", "npm/chronomock/", "python/chronomock/"];

/// The kinds of source the licence scan reads: the Rust of the crates and the JavaScript, TypeScript
/// and Python of the packages and of the C interface's tests.
const LICENSED_SOURCES: &[&str] = &["rs", "js", "mjs", "ts", "py"];

fn in_mpl_tree(rel_path: &str) -> bool {
    MPL_TREES.iter().any(|dir| rel_path.starts_with(dir))
}

/// The notice as a file at `rel_path` writes it: in `#` comments for Python, `//` for the rest.
fn mpl_notice_of(rel_path: &str) -> String {
    if rel_path.ends_with(".py") { MPL_NOTICE.replace("// ", "# ") } else { MPL_NOTICE.to_string() }
}

/// What is wrong with the licence notice of one source: missing from a file of the date library, or
/// carried by a file of the program, which would tell its reader a licence the file does not have.
fn licence_fault(rel_path: &str, text: &str) -> Option<String> {
    let text = text.replace("\r\n", "\n");
    match (in_mpl_tree(rel_path), text.starts_with(&mpl_notice_of(rel_path)), text.contains("Mozilla Public License")) {
        (true, false, _) => Some(format!("{rel_path}: the date library is MPL-2.0, and this file does not open with its notice")),
        (false, _, true) => Some(format!("{rel_path}: the program is GPL-3.0-only, and this file carries the MPL-2.0 notice")),
        _ => None,
    }
}

/// MPL-2.0 is a licence per file: a file without the notice is a file whose licence a reader has to
/// guess, and the crate goes out to crates.io on its own, where the program's LICENSE is not beside it.
#[test]
fn every_file_of_the_date_library_carries_its_licence_and_no_other_does() {
    // The canary: a file of the library without the notice, and a file of the program with it.
    assert!(licence_fault("crates/dates/src/x.rs", "//! A module.\n").is_some(), "a missing notice passed");
    assert!(licence_fault("crates/dates-ffi/src/x.rs", "//! A module.\n").is_some(), "a missing notice passed in the C interface");
    assert!(licence_fault("crates/core/src/x.rs", &format!("{MPL_NOTICE}\nfn f() {{}}\n")).is_some(), "a stray notice passed");
    assert!(licence_fault("crates/dates/src/x.rs", &format!("{MPL_NOTICE}\n//! A module.\n")).is_none(), "the notice was refused");
    assert!(licence_fault("npm/chronomock/lib/x.js", "'use strict';\n").is_some(), "a missing notice passed in the npm package");
    let python = mpl_notice_of("crates/dates-ffi/tests/x.py");
    assert!(python.starts_with("# This Source") && python.contains("\n# MPL was not"), "{python}");
    assert!(licence_fault("crates/dates-ffi/tests/x.py", &format!("{python}\nimport ctypes\n")).is_none(), "a Python notice was refused");
    assert!(licence_fault("crates/dates-ffi/tests/x.py", &format!("{MPL_NOTICE}\nimport ctypes\n")).is_some(), "a notice Python cannot read passed");
    assert!(licence_fault(".github/scripts/x.py", &format!("{python}\nimport json\n")).is_some(), "a stray notice passed in a script");

    let mut library_files = 0;
    let mut faults = Vec::new();
    for path in tracked_files(LICENSED_SOURCES) {
        // This file spells the notice out to look for it.
        if is_this_file(&path) {
            continue;
        }
        let r = rel(&path);
        library_files += usize::from(in_mpl_tree(&r));
        let text = std::fs::read_to_string(&path).expect("a source");
        faults.extend(licence_fault(&r, &text));
    }
    // On 2026-12-02: eighteen Rust sources of the library and its C interface, that interface's two tests
    // in Python and JavaScript, and thirteen committed files of the npm package. A scan that found none
    // of them would pass on nothing.
    assert!(library_files >= 33, "the licence scan found {library_files} files of the date library and its packages");
    assert!(faults.is_empty(), "{faults:#?}");
    // The licence itself ships beside the sources, because crates.io packs the crate's directory alone.
    let licence = std::fs::read_to_string(repo_root().join("crates/dates/LICENSE")).expect("crates/dates/LICENSE");
    assert!(licence.starts_with("Mozilla Public License Version 2.0"), "crates/dates/LICENSE is not the MPL-2.0 text");
}

// --- H13: the date library asks the machine nothing --------------------------------------------------

/// The modules of the standard library through which code asks the machine it runs on: its files, its
/// environment, its processes, its network and its threads.
const MACHINE_MODULES: &[&str] = &["fs", "env", "process", "net", "thread"];

/// The standard library's two clocks.
const MACHINE_CLOCKS: &[&str] = &["SystemTime", "Instant"];

/// What [`machine_names`] says of `std` written anywhere but at the head of a `std::` path.
const STD_ITSELF: &str = "names `std` itself, not a path from it";

/// Where a Rust source with its comments and literals blanked ([`rust_code_mask`]) names the machine, as
/// (line, what): a path from `std` that reaches a module of [`MACHINE_MODULES`], straight on
/// (`std::fs::read`, `use std::fs as files`) or anywhere in a group, across lines too
/// (`use std::{env, fs}`), a clock of [`MACHINE_CLOCKS`] as a whole word, and `std` itself under
/// another name (`use std as platform`, `use std::{self as platform}`), after which `platform::env`
/// reaches a module with no path from `std` left to read.
///
/// Reading the paths from `std` reads every way in, because no module of the standard library is in
/// scope until a path from `std` names it, and `std` anywhere else is reported itself. A path counts
/// from the line it starts on.
fn machine_names(code: &str) -> Vec<(usize, String)> {
    let line_of = |at: usize| code[..at].matches('\n').count() + 1;
    let mut found = Vec::new();
    for (at, word) in code.match_indices("std") {
        let rest = &code[at + word.len()..];
        if code[..at].ends_with(is_identifier_char) || rest.starts_with(is_identifier_char) {
            continue;
        }
        let Some(path) = rest.strip_prefix("::") else {
            found.push((line_of(at), STD_ITSELF.to_string()));
            continue;
        };
        let (reach, takes_itself) = match path.strip_prefix('{') {
            Some(group) => std_group(group),
            None => (&path[..path.find(|c: char| !is_identifier_char(c)).unwrap_or(path.len())], false),
        };
        if takes_itself {
            found.push((line_of(at), STD_ITSELF.to_string()));
        }
        found.extend(
            reach
                .split(|c: char| !is_identifier_char(c))
                .filter(|word| MACHINE_MODULES.contains(word))
                .map(|module| (line_of(at), format!("names `{module}`"))),
        );
    }
    for (number, line) in code.lines().enumerate() {
        found.extend(
            MACHINE_CLOCKS
                .iter()
                .filter(|clock| contains_word(line, clock))
                .map(|clock| (number + 1, format!("names `{clock}`"))),
        );
    }
    found.sort_unstable();
    found
}

/// The text of a `std::{...}` group (`group` starts after its `{`) up to the brace that closes it, and
/// whether its top level names `self`, which is `std` itself (`use std::{self as platform}`). A `self`
/// in a nested group (`std::{io::{self, Read}}`) is that module, not `std`.
fn std_group(group: &str) -> (&str, bool) {
    let mut depth = 0usize;
    let mut top = String::new();
    let end = group.char_indices().find_map(|(i, c)| {
        match c {
            '{' => depth += 1,
            '}' if depth == 0 => return Some(i),
            '}' => depth -= 1,
            _ if depth == 0 => top.push(c),
            _ => {}
        }
        None
    });
    let takes_itself = top.split(|c: char| !is_identifier_char(c)).any(|word| word == "self");
    (&group[..end.unwrap_or(group.len())], takes_itself)
}

/// The places the shipped code of one crate's sources (`(path, text)`) names the machine, and how many
/// production files were read. Tests may: they read the shipped catalogue from disk.
fn machine_questions(sources: &[(String, String)]) -> (usize, Vec<String>) {
    let production = production_sources(sources);
    let found = production
        .iter()
        .flat_map(|(path, text)| {
            machine_names(&rust_code_mask(text))
                .into_iter()
                .map(move |(line, what)| format!("{path}:{line} {what}"))
        })
        .collect();
    (production.len(), found)
}

/// Whether a crate root forbids unsafe code by the attribute in its code. A line in a comment or in a
/// string forbids nothing, so the attribute is read off the code alone ([`rust_code_mask`]).
fn forbids_unsafe_code(lib: &str) -> bool {
    rust_code_mask(lib).lines().any(|line| line.trim() == "#![forbid(unsafe_code)]")
}

/// The date library gives every machine the same answer, because the caller hands it the present
/// moment and the zone, and a calendar or a preset comes as the text of its file or compiled in. It is
/// also built for WebAssembly (the library job in ci.yml), where a call to a clock, a file, the
/// environment, a process, the network or a thread compiles and fails only when it is made, so no build
/// can catch one. So its shipped code names none of them, nor `std` under another name, and
/// `#![forbid(unsafe_code)]` closes the way past the standard library.
///
/// The C interface (crates/dates-ffi) goes out in the same packages and names none of them either. It
/// cannot forbid unsafe code, because it reads the bytes behind its caller's pointers, so each of its
/// unsafe blocks says why it holds (`clippy::undocumented_unsafe_blocks` in its lib.rs).
#[test]
fn the_date_library_asks_the_machine_nothing() {
    // Fourteen production files of the library on 2026-12-01, of sixteen sources, and the one of its C
    // interface: a scan that read none would pass.
    for (root, least) in [("crates/dates/src", 14), ("crates/dates-ffi/src", 1)] {
        let (files, found) = machine_questions(&rust_sources_under(root));
        assert!(files >= least, "the machine scan read only {files} production files of {root}");
        assert!(found.is_empty(), "the date library names the machine it runs on: {found:#?}");
    }
    let lib = std::fs::read_to_string(repo_root().join("crates/dates/src/lib.rs")).expect("the library's lib.rs");
    assert!(
        forbids_unsafe_code(&lib),
        "crates/dates/src/lib.rs no longer forbids unsafe code, so a call past the standard library would \
         reach the system without naming any module this scan reads"
    );
}

/// The canary of the scan above: each way of reaching a module, a clock or `std` itself is found on the
/// line it starts on, and a name in a comment, in a string, inside a longer word, behind a path that is
/// not `std`, in a nested `self`, in a test module or in a file compiled for the tests only is not.
#[test]
fn the_machine_scan_finds_every_way_of_naming_the_machine() {
    let lib = "#[cfg(test)]\nmod testutil;\n\
               use std::{env, fs};\n\
               use std::{\n    collections::BTreeMap,\n    process as proc,\n};\n\
               pub fn a() -> u64 {\n    std::time::SystemTime::now().elapsed().map_or(0, |d| d.as_secs())\n}\n\
               pub fn b() {\n    let _t = std::time::Instant::now();\n    std::thread::yield_now();\n}\n\
               // std::fs::read in a comment\n\
               pub fn c() -> &'static str {\n    \"std::env::var\"\n}\n\
               pub fn step_instant(refs: u8, thread_count: u8) -> u8 {\n    mystd::fs::size(refs + thread_count)\n}\n\
               use std as platform;\n\
               use std::{self as host};\n\
               use std::{io::{self, Read}, fmt};\n\
               pub fn stdout_lines(no_std: u8) -> u8 { no_std }\n\
               #[cfg(test)]\nmod tests {\n    fn t() { std::fs::read(\"y\").unwrap(); }\n}\n";
    let testutil = "pub(crate) fn read() -> String {\n    std::fs::read_to_string(\"z\").unwrap()\n}\n";
    let sources = [
        ("crates/x/src/lib.rs".to_string(), lib.to_string()),
        ("crates/x/src/testutil.rs".to_string(), testutil.to_string()),
    ];
    let (files, found) = machine_questions(&sources);
    assert_eq!(files, 1, "the file compiled for the tests only was read as shipped code");
    assert_eq!(
        found,
        [
            "crates/x/src/lib.rs:3 names `env`",
            "crates/x/src/lib.rs:3 names `fs`",
            "crates/x/src/lib.rs:4 names `process`",
            "crates/x/src/lib.rs:9 names `SystemTime`",
            "crates/x/src/lib.rs:12 names `Instant`",
            "crates/x/src/lib.rs:13 names `thread`",
            "crates/x/src/lib.rs:22 names `std` itself, not a path from it",
            "crates/x/src/lib.rs:23 names `std` itself, not a path from it",
        ],
        "a way of naming the machine was missed, or a name the code does not reach was taken for one"
    );
}

/// The canary of the attribute check: the attribute counts in the code, and the same line in a comment
/// or in a string does not.
#[test]
fn only_the_attribute_in_the_code_forbids_unsafe_code() {
    assert!(forbids_unsafe_code("//! The crate.\n#![doc = \"text\"]\n#![forbid(unsafe_code)]\n"));
    for text in [
        "// #![forbid(unsafe_code)]\n",
        "/*\n#![forbid(unsafe_code)]\n*/\n",
        "const NOTE: &str = \"\n#![forbid(unsafe_code)]\n\";\n",
    ] {
        assert!(!forbids_unsafe_code(text), "an attribute outside the code was taken for one: {text:?}");
    }
}
