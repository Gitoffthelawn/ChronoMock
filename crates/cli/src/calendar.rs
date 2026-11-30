//! Finding a calendar file and reading it off disk, for the date library to read.
//!
//! The file's schema and its checks are the library's (`chronomock::calendar_file`), and so is the
//! check that keeps an id from being a path. What stays here is the program's: where it looks for a
//! catalogue (beside itself, then the working directory), the size and the byte order mark of a file
//! read from disk, and the words after a catalogue command.

use chronomock::calendar_file::{calendar_from_text, calendar_title, CalendarTitle};
use chronomock::catalogue_file::{check_declared_id, is_valid_catalogue_id};

/// Locate `<kind>/<id>.json` - the shared lookup behind calendars and presets.
///
/// Next to the executable first, then the working directory. The second is what makes a dev
/// checkout work: `chrono.exe` is built into `target/<triple>/release/`, which has no `calendars/`
/// beside it, so a development build finds the catalogue through the folder it runs in - the
/// repository's `crates/dates/catalogue`, where the tests and the window's dev build start it. It
/// cannot simply be dropped.
///
/// What it must NOT do is rescue an INSTALLED layout. If the folder beside the executable exists but
/// does not hold the file, the answer is "missing", not "here is one from wherever you happened to
/// be standing" - otherwise `chrono calc --calendar us-banking`, run from a directory someone else
/// can write to, silently answers business-day questions from THEIR holidays, in a report a tester
/// then quotes as evidence (untouchable rule 4). Directories are taken as given so all three cases
/// are testable without touching the process's real working directory.
pub(crate) fn find_catalogue_in(exe_dir: Option<&std::path::Path>, cwd: &std::path::Path, kind: &str, id: &str) -> Option<std::path::PathBuf> {
    let name = format!("{id}.json");
    if let Some(installed) = exe_dir.and_then(|dir| installed_catalogue_dir(dir, kind)) {
        // An installed catalogue answers for itself, including "not here".
        let candidate = installed.join(&name);
        return candidate.is_file().then_some(candidate);
    }
    let local = cwd.join(kind).join(&name);
    local.is_file().then_some(local)
}

/// The `<kind>` folder that belongs to the executable in `exe_dir`, when there is one: the folder
/// beside it, or for a core inside the window's package (`core\x64\chrono.exe`, `core\x86\chrono.exe`)
/// the one at the root of that package, where the package keeps its one copy of the data.
///
/// The second is what made the rule above hold for the window's package (R5-B6). Its cores have no
/// catalogue beside them, so they fell through to the working directory - harmless from the window,
/// which starts them in the package root, and exactly the rescue the rule forbids for anyone running
/// `core\x64\chrono.exe calc --calendar us-banking` from a folder someone else can write to. Copying
/// the data beside each core instead would make three copies, and a calendar added by hand (the README
/// invites it) would have to be added to all of them. The layout is matched by its exact names, two
/// levels and no further, so no other folder above an executable is ever read.
fn installed_catalogue_dir(exe_dir: &std::path::Path, kind: &str) -> Option<std::path::PathBuf> {
    let beside = exe_dir.join(kind);
    if beside.is_dir() {
        return Some(beside);
    }
    let named = |dir: &std::path::Path, names: &[&str]| {
        dir.file_name().and_then(|n| n.to_str()).is_some_and(|n| names.iter().any(|want| n.eq_ignore_ascii_case(want)))
    };
    let core = exe_dir.parent().filter(|core| named(exe_dir, &["x64", "x86"]) && named(core, &["core"]))?;
    let root = core.parent()?.join(kind);
    root.is_dir().then_some(root)
}

/// The `<kind>` directory a lookup by id would read from, by the same rule as [`find_catalogue_in`]:
/// the one that belongs to the executable when it exists, which then answers for itself, else the
/// working directory's. `None` when neither exists. The preset catalogue lists this directory, so a
/// file it lists is one `--preset` finds.
pub(crate) fn find_catalogue_dir_in(exe_dir: Option<&std::path::Path>, cwd: &std::path::Path, kind: &str) -> Option<std::path::PathBuf> {
    if let Some(installed) = exe_dir.and_then(|dir| installed_catalogue_dir(dir, kind)) {
        return Some(installed);
    }
    let local = cwd.join(kind);
    local.is_dir().then_some(local)
}

/// [`find_catalogue_dir_in`] against this process's real executable and working directory.
pub(crate) fn find_catalogue_dir(kind: &str) -> Option<std::path::PathBuf> {
    let exe = crate::own_path::own_exe().ok();
    let exe_dir = exe.as_ref().and_then(|e| e.parent());
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    find_catalogue_dir_in(exe_dir, &cwd, kind)
}

/// [`find_catalogue_in`] against this process's real executable and working directory.
pub(crate) fn find_catalogue_file(kind: &str, id: &str) -> Option<std::path::PathBuf> {
    let exe = crate::own_path::own_exe().ok();
    let exe_dir = exe.as_ref().and_then(|e| e.parent());
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    find_catalogue_in(exe_dir, &cwd, kind, id)
}

/// Where the lookup actually looked, for the "not found" message. The two layouts differ, and naming
/// `./<kind>` for an installed one that never consulted it would send the reader to fix the wrong
/// folder - in the single message they have to act on (rule 6).
pub(crate) fn catalogue_search_places(kind: &str) -> String {
    let exe = crate::own_path::own_exe().ok();
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    catalogue_search_places_in(exe.as_ref().and_then(|e| e.parent()), &cwd, kind)
}

/// [`catalogue_search_places`] for given folders. The folders are named as the paths they are, and the
/// one that answered lists the ids it holds (R5-D5, item 1): the message said `looked in <exe>/calendars`,
/// with the placeholder printed as it stands, and gave no hint of which ids would have worked.
pub(crate) fn catalogue_search_places_in(exe_dir: Option<&std::path::Path>, cwd: &std::path::Path, kind: &str) -> String {
    let Some(dir) = find_catalogue_dir_in(exe_dir, cwd, kind) else {
        let beside = exe_dir.map(|d| format!("{} and ", d.join(kind).display())).unwrap_or_default();
        return format!("looked for {beside}{} - neither folder exists", cwd.join(kind).display());
    };
    match catalogue_ids(&dir).as_slice() {
        [] => format!("looked in {}, which holds no {kind}", dir.display()),
        ids => format!("looked in {}, which holds {}", dir.display(), ids.join(", ")),
    }
}

/// The ids a catalogue folder offers - the names of its `.json` files that are valid ids - sorted, and
/// at most [`LISTED_IDS`] of them with the count of the rest. Read only for a refusal, never on the way
/// to a result.
///
/// The smallest ids are kept while the folder is read and the rest only counted, so a folder of any
/// size is walked once and never held whole.
pub(crate) fn catalogue_ids(dir: &std::path::Path) -> Vec<String> {
    let mut kept = std::collections::BTreeSet::new();
    let mut rest = 0usize;
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        let is_json = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("json"));
        match path.file_stem().and_then(|s| s.to_str()) {
            Some(id) if is_json && is_valid_catalogue_id(id) => kept.insert(id.to_string()),
            _ => continue,
        };
        if kept.len() > LISTED_IDS {
            kept.pop_last();
            rest += 1;
        }
    }
    let mut ids: Vec<String> = kept.into_iter().collect();
    if rest > 0 {
        ids.push(format!("and {rest} more"));
    }
    ids
}

/// How many ids a "not found" message lists before it counts the rest.
const LISTED_IDS: usize = 30;

pub(crate) fn find_calendar_file(id: &str) -> Result<std::path::PathBuf, String> {
    if !is_valid_catalogue_id(id) {
        return Err(format!("invalid calendar id '{id}' (use letters, digits, '-' or '_')"));
    }
    find_catalogue_file("calendars", id)
        .ok_or_else(|| format!("calendar '{id}' not found ({})", catalogue_search_places("calendars")))
}

/// Load and validate a calendar by id, mapping the JSON schema to the core engine's types.
pub(crate) fn load_calendar(id: &str) -> Result<chronomock::calendar::Calendar, String> {
    let path = find_calendar_file(id)?;
    load_calendar_at(&path, id)
}

/// Load and validate the calendar file at `path`, found as `id`. Apart from the lookup, so a caller
/// can tell a calendar that is not there from one that is there and cannot be used (R5-D5, item 2).
pub(crate) fn load_calendar_at(path: &std::path::Path, id: &str) -> Result<chronomock::calendar::Calendar, String> {
    read_calendar_at(path, id).map(|(calendar, _)| calendar)
}

/// The title of the calendar file at `path`, found as `id`, or the refusal `--calendar` gives for the
/// same file. Through the reader [`load_calendar_at`] uses, one read of the file, so a calendar has a
/// title here exactly when `calc --calendar <id>` can count in it.
pub(crate) fn calendar_title_at(path: &std::path::Path, id: &str) -> Result<CalendarTitle, String> {
    let (_, text) = read_calendar_at(path, id)?;
    calendar_title(&text).map_err(|e| format!("{e} (in {})", path.display()))
}

/// Read, validate and match the id of the calendar file at `path`, keeping the text it was read from.
fn read_calendar_at(path: &std::path::Path, id: &str) -> Result<(chronomock::calendar::Calendar, String), String> {
    let text = read_catalogue_file(path)?;
    let calendar = calendar_from_text(&text).map_err(|e| format!("{e} (in {})", path.display()))?;
    check_declared_id("calendar", path.display(), &calendar.id, id)?;
    Ok((calendar, text))
}

/// What a catalogue command (`chrono presets`, `chrono calendars`) was asked for: a folder to read in
/// place of the one its lookup reads, and whether to answer in JSON.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct CatalogueArgs {
    pub(crate) dir: Option<std::path::PathBuf>,
    pub(crate) json: bool,
}

/// The words after a catalogue command, each flag at most once. `command` names it in a refusal.
pub(crate) fn parse_catalogue_args(command: &str, args: &[String]) -> Result<CatalogueArgs, String> {
    let mut parsed = CatalogueArgs { dir: None, json: false };
    let mut words = args.iter();
    while let Some(word) = words.next() {
        match word.as_str() {
            "--json" if !parsed.json => parsed.json = true,
            "--dir" if parsed.dir.is_none() => {
                let value = words.next().filter(|v| !v.starts_with("--")).ok_or("--dir needs a folder")?;
                parsed.dir = Some(std::path::PathBuf::from(value));
            }
            "--json" | "--dir" => return Err(format!("{word} given twice")),
            other => return Err(format!("unknown argument '{other}' for {command}")),
        }
    }
    Ok(parsed)
}

/// The largest catalogue file (calendar or preset) this build will read.
///
/// Two hundred times the largest shipped one, and a bound rather than a judgement about what a file
/// should contain: `read_to_string` on a file with no ceiling is the one unbounded input left in this
/// tool, and calendars are the one catalogue outsiders are invited to write. A generated file, or a
/// path that turns out to point at something that is not a catalogue at all, should be refused by
/// name rather than pulled into memory whole.
pub(crate) const MAX_CATALOGUE_BYTES: u64 = 4 * 1024 * 1024;

/// Read a catalogue file, refusing one too large to be a catalogue.
///
/// The size is checked before the read, not after, which is the whole point - a file that cannot be a
/// catalogue never has to fit in memory to be rejected. Both go through one open handle, and the read
/// itself stops one byte past the limit. Asking the path for its size and then reading the path again
/// left a window in which the file could be swapped or grow, and the read had no ceiling of its own
/// (R5-B9, item 6).
pub(crate) fn read_catalogue_file(path: &std::path::Path) -> Result<String, String> {
    let cannot_read = |e: std::io::Error| format!("cannot read {}: {e}", path.display());
    let file = std::fs::File::open(path).map_err(cannot_read)?;
    let size = file.metadata().map_err(cannot_read)?.len();
    read_catalogue_text(file, size, path)
}

/// [`read_catalogue_file`] from the open file on, given the size the file said it had. Apart so that a
/// file which grows past that size while it is read can be stood in for in a test.
fn read_catalogue_text(file: impl std::io::Read, size: u64, path: &std::path::Path) -> Result<String, String> {
    use std::io::Read;
    let cannot_read = |e: std::io::Error| format!("cannot read {}: {e}", path.display());
    if size > MAX_CATALOGUE_BYTES {
        return Err(format!(
            "{} is {size} bytes, past the {MAX_CATALOGUE_BYTES}-byte limit for a catalogue file",
            path.display()
        ));
    }
    let mut bytes = Vec::with_capacity(size as usize);
    file.take(MAX_CATALOGUE_BYTES + 1).read_to_end(&mut bytes).map_err(cannot_read)?;
    if bytes.len() as u64 > MAX_CATALOGUE_BYTES {
        return Err(format!(
            "{} grew past the {MAX_CATALOGUE_BYTES}-byte limit for a catalogue file while it was read",
            path.display()
        ));
    }
    // A UTF-8 byte order mark is skipped (R4-N37). Windows PowerShell 5.1 writes one for
    // `-Encoding UTF8`, and JSON parsers may ignore it (RFC 8259 section 8.1). serde does not, and read
    // it as a stray character before the first brace: "expected value at line 1 column 1", of a file
    // that looks perfect in any editor. The window's reader already skipped it, so the same preset
    // worked there and was refused here.
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        bytes.drain(..3);
    }

    String::from_utf8(bytes).map_err(|e| format!("cannot read {}: it is not UTF-8 text ({e})", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::read_data;

    /// A catalogue file is outside input, and `read_to_string` on it was the last unbounded read in
    /// this tool. The size is checked BEFORE the read, so a file that cannot be a catalogue never has
    /// to fit in memory to be rejected.
    #[test]
    fn a_catalogue_file_past_the_size_limit_is_refused_without_being_read() {
        let dir = std::env::temp_dir().join(format!("chrono-cat-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("huge.json");
        // One byte past the ceiling, written as zeros - never parsed, so the content is immaterial.
        std::fs::write(&path, vec![b'0'; MAX_CATALOGUE_BYTES as usize + 1]).expect("write");

        let err = read_catalogue_file(&path).expect_err("past the size limit");
        assert!(err.contains("past the"), "got: {err}");

        std::fs::write(&path, b"{}").expect("write");
        assert_eq!(read_catalogue_file(&path).expect("within the limit"), "{}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file that said it was small and then went on past the limit while it was read is refused
    /// all the same (R5-B9, item 6): the read stops one byte past the limit, whatever the file said.
    #[test]
    fn a_catalogue_file_that_grows_past_the_limit_while_read_is_refused() {
        use std::io::Read;
        let growing = std::io::repeat(b' ').take(MAX_CATALOGUE_BYTES + 10);
        let err = read_catalogue_text(growing, 2, std::path::Path::new("grows.json")).expect_err("past the limit");
        assert!(err.contains("grew past"), "{err}");
        let small = std::io::repeat(b' ').take(2);
        assert_eq!(read_catalogue_text(small, 2, std::path::Path::new("small.json")).unwrap(), "  ");
    }

    /// The guard behind both halves of finding (g): every DTO of a file people write by hand says what it
    /// expects in the file's words. Without `expecting`, a DTO added later would put its Rust name back in
    /// front of the author on the first wrong type, and no test of today's positions would notice.
    #[test]
    fn every_dto_of_a_hand_written_file_names_what_it_expects() {
        for (file, source, at_least) in [("calendar_file.rs", include_str!("../../dates/src/calendar_file.rs"), 5), ("preset.rs", include_str!("preset.rs"), 9)] {
            let lines: Vec<&str> = source.lines().collect();
            let mut derives = 0;
            for (at, line) in lines.iter().enumerate() {
                if !(line.trim_start().starts_with("#[derive(") && line.contains("Deserialize")) {
                    continue;
                }
                derives += 1;
                let attributes: Vec<&str> = lines[at..]
                    .iter()
                    .take_while(|l| !l.contains("struct ") && !l.contains("enum "))
                    .copied()
                    .collect();
                assert!(
                    attributes.iter().any(|l| l.contains("expecting = ")),
                    "{file}:{}: a DTO without `expecting` - serde would name its Rust type to the author",
                    at + 1
                );
            }
            assert!(derives >= at_least, "{file}: found {derives} DTOs, expected at least {at_least} - is the scan reading the file?");
        }
    }

    /// R4-N37. A catalogue file saved with a UTF-8 byte order mark - Windows PowerShell 5.1 does that
    /// for `-Encoding UTF8` - was refused with "expected value at line 1 column 1", while the window
    /// read the same file. A file that is not UTF-8 at all is still refused, and says so.
    #[test]
    fn a_byte_order_mark_is_skipped_and_other_bytes_are_still_refused() {
        let dir = crate::testutil::unique_temp_dir("chrono-bom");
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("pl.json");
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(read_data("calendars/pl.json").as_bytes());
        std::fs::write(&path, &bytes).expect("write");
        let text = read_catalogue_file(&path).expect("a file with a byte order mark reads");
        assert!(text.starts_with('{'), "the mark is gone: {:?}", text.chars().next());
        calendar_from_text(&text).expect("and the calendar in it loads");

        std::fs::write(&path, [0xFF, 0xFE, b'{', 0, b'}', 0]).expect("write");
        let err = read_catalogue_file(&path).expect_err("UTF-16 is not UTF-8");
        assert!(err.contains("not UTF-8"), "got: {err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Every calendar in `calendars/` loads the way `--calendar` loads it: read strictly and found by
    /// its own id. CONTRIBUTING.md tells an author that the suite parses and validates a new calendar,
    /// and until this test only the three files named in the golden test below were read - a fourth
    /// was checked by nothing (rule 12).
    #[test]
    fn every_shipped_calendar_loads_under_its_own_name() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../dates/catalogue/calendars");
        let mut seen = 0;
        for entry in std::fs::read_dir(&dir).expect("the calendars folder") {
            let path = entry.expect("an entry").path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let stem = path.file_stem().and_then(|s| s.to_str()).expect("a file name").to_string();
            let text = read_catalogue_file(&path).unwrap_or_else(|e| panic!("{stem}: {e}"));
            let calendar = calendar_from_text(&text).unwrap_or_else(|e| panic!("{stem}: {e}"));
            check_declared_id("calendar", path.display(), &calendar.id, &stem).unwrap_or_else(|e| panic!("{e}"));
            seen += 1;
        }
        assert!(seen >= 3, "the three shipped calendars at least, found {seen}");
    }

    /// An installed layout answers for its own catalogue, "not here" included. Without that, running
    /// `chrono calc --calendar us-banking` from a directory someone else can write to answered
    /// business-day questions out of THEIR file whenever the shipped one was missing - different
    /// holidays, different answers, no warning, in output a tester quotes as evidence.
    ///
    /// The working-directory fallback itself has to stay: `chrono.exe` is built into
    /// `target/<triple>/release/`, which has no `calendars/` beside it, so a dev checkout resolves
    /// that way.
    #[test]
    fn an_installed_catalogue_is_not_rescued_from_the_working_directory() {
        let root = std::env::temp_dir().join(format!("chrono-catalogue-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let exe_dir = root.join("app");
        let cwd = root.join("elsewhere");
        std::fs::create_dir_all(exe_dir.join("calendars")).unwrap();
        std::fs::create_dir_all(cwd.join("calendars")).unwrap();
        std::fs::write(cwd.join("calendars").join("us-banking.json"), "{}").unwrap();

        // Installed layout, file absent from it: the one in the working directory is NOT used.
        assert_eq!(find_catalogue_in(Some(&exe_dir), &cwd, "calendars", "us-banking"), None);

        // Installed layout that does have it: that copy wins.
        let shipped = exe_dir.join("calendars").join("us-banking.json");
        std::fs::write(&shipped, "{}").unwrap();
        assert_eq!(find_catalogue_in(Some(&exe_dir), &cwd, "calendars", "us-banking"), Some(shipped));

        // No catalogue beside the executable at all - a dev checkout. The fallback still works, and
        // this is the case the harness runs in.
        let bare = root.join("bare");
        std::fs::create_dir_all(&bare).unwrap();
        assert_eq!(
            find_catalogue_in(Some(&bare), &cwd, "calendars", "us-banking"),
            Some(cwd.join("calendars").join("us-banking.json"))
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    /// A core inside the window's package (`core\x64`, `core\x86`) reads the catalogue at the package
    /// root and is not rescued from the working directory either (R5-B6). Matched by the exact names, so
    /// a folder that only looks like the layout is not read.
    #[test]
    fn a_core_in_the_window_package_reads_the_package_catalogue_and_nothing_else() {
        let root = crate::testutil::unique_temp_dir("chrono-catalogue-package");
        let package = root.join("ChronoMock");
        let cwd = root.join("downloads");
        std::fs::create_dir_all(package.join("calendars")).unwrap();
        std::fs::create_dir_all(cwd.join("calendars")).unwrap();
        std::fs::write(cwd.join("calendars").join("us-banking.json"), "{}").unwrap();
        std::fs::write(cwd.join("calendars").join("planted.json"), "{}").unwrap();
        let shipped = package.join("calendars").join("us-banking.json");
        std::fs::write(&shipped, "{}").unwrap();

        for arch in ["x64", "x86", "X64"] {
            let core = package.join("core").join(arch);
            std::fs::create_dir_all(&core).unwrap();
            assert_eq!(find_catalogue_in(Some(&core), &cwd, "calendars", "us-banking"), Some(shipped.clone()), "{arch}");
            assert_eq!(find_catalogue_in(Some(&core), &cwd, "calendars", "planted"), None, "{arch}: not rescued");
            assert_eq!(find_catalogue_dir_in(Some(&core), &cwd, "calendars"), Some(package.join("calendars")));
        }
        // Not the layout: an `x64` under some other folder, and a folder deeper down.
        let other = package.join("tools").join("x64");
        std::fs::create_dir_all(&other).unwrap();
        assert_eq!(find_catalogue_dir_in(Some(&other), &cwd, "calendars"), Some(cwd.join("calendars")));
        let deeper = package.join("core").join("x64").join("bin");
        std::fs::create_dir_all(&deeper).unwrap();
        assert_eq!(find_catalogue_dir_in(Some(&deeper), &cwd, "calendars"), Some(cwd.join("calendars")));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// "Not found" names the folders as the paths they are and lists the ids the folder that answered
    /// holds (R5-D5, item 1) - it printed `<exe>/calendars` as written and no id at all.
    #[test]
    fn not_found_names_the_real_folders_and_the_ids_on_offer() {
        let root = crate::testutil::unique_temp_dir("chrono-catalogue-places");
        let exe_dir = root.join("app");
        let cwd = root.join("work");
        std::fs::create_dir_all(exe_dir.join("calendars")).unwrap();
        std::fs::create_dir_all(&cwd).unwrap();
        for name in ["pl.json", "us-banking.json", "notes.txt", "bad name.json"] {
            std::fs::write(exe_dir.join("calendars").join(name), "{}").unwrap();
        }
        let said = catalogue_search_places_in(Some(&exe_dir), &cwd, "calendars");
        assert!(!said.contains("<exe>"), "{said}");
        assert!(said.contains(&exe_dir.join("calendars").display().to_string()), "{said}");
        assert!(said.ends_with("which holds pl, us-banking"), "only valid ids of .json files, sorted: {said}");

        let bare = root.join("bare");
        std::fs::create_dir_all(&bare).unwrap();
        let said = catalogue_search_places_in(Some(&bare), &cwd, "calendars");
        assert!(said.contains("neither folder exists") && said.contains(&cwd.join("calendars").display().to_string()), "{said}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A folder holding more ids than a message lists gives the smallest of them, sorted, and the
    /// count of the rest.
    #[test]
    fn a_long_catalogue_lists_its_smallest_ids_and_counts_the_rest() {
        let dir = crate::testutil::unique_temp_dir("chrono-catalogue-many");
        std::fs::create_dir_all(&dir).unwrap();
        for n in (0..=LISTED_IDS).rev() {
            std::fs::write(dir.join(format!("c{n:02}.json")), "{}").unwrap();
        }
        let ids = catalogue_ids(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        let expected: Vec<String> = (0..LISTED_IDS).map(|n| format!("c{n:02}")).chain(["and 1 more".to_string()]).collect();
        assert_eq!(ids, expected);
    }

    /// The folder the preset catalogue lists is the folder a lookup by id reads, by the same rule - so
    /// `chrono presets` never lists a file that `--preset` would not find, and never leaves out one it
    /// would.
    #[test]
    fn the_catalogue_folder_is_the_one_a_lookup_by_id_reads() {
        let root = std::env::temp_dir().join(format!("chrono-catalogue-dir-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let exe_dir = root.join("app");
        let cwd = root.join("elsewhere");
        let bare = root.join("bare");
        std::fs::create_dir_all(&bare).unwrap();
        std::fs::create_dir_all(cwd.join("presets")).unwrap();
        std::fs::write(cwd.join("presets").join("month-end.json"), "{}").unwrap();

        // No folder beside the executable: the working directory's, the one a lookup falls back to.
        assert_eq!(find_catalogue_dir_in(Some(&bare), &cwd, "presets"), Some(cwd.join("presets")));
        assert_eq!(
            find_catalogue_in(Some(&bare), &cwd, "presets", "month-end"),
            Some(cwd.join("presets").join("month-end.json"))
        );

        // An installed folder, even an empty one, answers for itself - the lookup does not fall back.
        std::fs::create_dir_all(exe_dir.join("presets")).unwrap();
        assert_eq!(find_catalogue_dir_in(Some(&exe_dir), &cwd, "presets"), Some(exe_dir.join("presets")));
        assert_eq!(find_catalogue_in(Some(&exe_dir), &cwd, "presets", "month-end"), None);

        // Neither: no folder at all, not an empty catalogue.
        assert_eq!(find_catalogue_dir_in(Some(&bare), &bare, "presets"), None);

        let _ = std::fs::remove_dir_all(&root);
    }

    mod properties {
        use super::*;
        use chronomock::catalogue_file::refuse_hidden_characters;
        use proptest::prelude::*;
        use std::io::Read;

        /// The largest catalogue file, written out rather than read from `MAX_CATALOGUE_BYTES`, so a
        /// limit moved by mistake is a red case instead of an answer that moves with it.
        const LIMIT: u64 = 4 * 1024 * 1024;

        /// Bytes that are not UTF-8 wherever they stand: two bytes no UTF-8 text holds, an overlong
        /// encoding, a surrogate, a code point past U+10FFFF and a continuation byte with no lead.
        const BROKEN: [&[u8]; 6] = [&[0xFF], &[0xFE], &[0xC0, 0x80], &[0xED, 0xA0, 0x80], &[0xF4, 0x90, 0x80, 0x80], &[0x80]];

        /// A piece of a catalogue file: text, which is what it says, or bytes that are not text.
        #[derive(Debug, Clone)]
        enum Piece {
            Text(String),
            Broken(&'static [u8]),
        }

        /// How a file begins: as its pieces do, with the UTF-8 byte order mark once or twice, or with
        /// the UTF-16 one that a Windows editor writes for "Unicode".
        #[derive(Debug, Clone, Copy)]
        enum Start {
            Plain,
            Marks(usize),
            Wide,
        }

        /// The spaces after the pieces: a few, or as many as bring the file to the limit plus `k`.
        #[derive(Debug, Clone, Copy)]
        enum Filler {
            Few(u64),
            ToLimit(i64),
        }

        /// The size the file says it has: its own length and the bytes either side, or any number.
        #[derive(Debug, Clone, Copy)]
        enum Said {
            Truth(i64),
            Exactly(u64),
        }

        /// How the reading goes: smoothly, interrupted before every piece (which a reader retries),
        /// or failing at a byte - the first, the last, or any.
        #[derive(Debug, Clone, Copy)]
        enum Fault {
            Never,
            Interrupted,
            FailsAt(u64),
        }

        /// A catalogue file as bytes, described rather than held: the filler can be four megabytes,
        /// and a failing case prints this, not them.
        #[derive(Debug, Clone)]
        struct File {
            start: Start,
            pieces: Vec<Piece>,
            filler: Filler,
            /// The lead byte of a three-byte character and one of its continuations, as the very last
            /// thing in the file. Only last: a continuation drawn after it would complete it.
            cut_lead: bool,
            said: Said,
            /// The most a single read hands over.
            chunk: usize,
            fault: Fault,
        }

        impl File {
            fn head(&self) -> Vec<u8> {
                let mut bytes = match self.start {
                    Start::Plain => Vec::new(),
                    Start::Marks(n) => [0xEF, 0xBB, 0xBF].repeat(n),
                    Start::Wide => vec![0xFF, 0xFE],
                };
                for piece in &self.pieces {
                    match piece {
                        Piece::Text(text) => bytes.extend_from_slice(text.as_bytes()),
                        Piece::Broken(broken) => bytes.extend_from_slice(broken),
                    }
                }
                bytes
            }

            fn tail(&self) -> &'static [u8] {
                if self.cut_lead { &[0xE2, 0x82] } else { &[] }
            }

            fn filler(&self) -> u64 {
                let around = (self.head().len() + self.tail().len()) as u64;
                match self.filler {
                    Filler::Few(n) => n,
                    Filler::ToLimit(k) => LIMIT.saturating_add_signed(k).saturating_sub(around),
                }
            }

            fn length(&self) -> u64 {
                (self.head().len() + self.tail().len()) as u64 + self.filler()
            }

            fn said(&self) -> u64 {
                match self.said {
                    Said::Truth(by) => self.length().saturating_add_signed(by),
                    Said::Exactly(n) => n,
                }
            }

            /// The byte the read fails at, when it fails at one.
            fn fails_at(&self) -> Option<u64> {
                match (self.fault, self.length()) {
                    (Fault::FailsAt(_), 0) | (Fault::Never | Fault::Interrupted, _) => None,
                    (Fault::FailsAt(u64::MAX), length) => Some(length - 1),
                    (Fault::FailsAt(n), length) => Some(n % length),
                }
            }

            /// Whether every byte belongs to a character, as the model was drawn - not as a decoder
            /// would say.
            fn is_text(&self) -> bool {
                !matches!(self.start, Start::Wide) && !self.cut_lead && self.pieces.iter().all(|p| matches!(p, Piece::Text(_)))
            }

            /// What the file says, less one leading byte order mark: a mark is not part of the text,
            /// and a second one is (RFC 8259 section 8.1 allows a reader to skip one).
            fn text(&self) -> String {
                let mut text = match self.start {
                    Start::Marks(n) => char::from_u32(0xFEFF).expect("a scalar value").to_string().repeat(n),
                    Start::Plain | Start::Wide => String::new(),
                };
                for piece in &self.pieces {
                    if let Piece::Text(piece) = piece {
                        text.push_str(piece);
                    }
                }
                text.push_str(&" ".repeat(usize::try_from(self.filler()).expect("a filler fits in memory")));
                match text.strip_prefix(char::from_u32(0xFEFF).expect("a scalar value")) {
                    Some(rest) => rest.to_string(),
                    None => text,
                }
            }

            fn reader(&self) -> Awkward<impl Read> {
                let bytes = std::io::Cursor::new(self.head())
                    .chain(std::io::repeat(b' ').take(self.filler()))
                    .chain(self.tail());
                // A megabyte read a byte at a time would take minutes in a debug build, and says no
                // more than a small file read that way.
                let chunk = if self.length() > 1 << 16 { self.chunk.max(1 << 16) } else { self.chunk };
                Awkward {
                    bytes,
                    chunk,
                    interrupts: matches!(self.fault, Fault::Interrupted),
                    interrupted: false,
                    fails_at: self.fails_at(),
                    given: 0,
                }
            }
        }

        /// A reader that hands over at most `chunk` bytes a call, is interrupted before every piece
        /// when asked to, and fails at a byte when asked to.
        struct Awkward<R> {
            bytes: R,
            chunk: usize,
            interrupts: bool,
            interrupted: bool,
            fails_at: Option<u64>,
            given: u64,
        }

        impl<R: Read> Read for Awkward<R> {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                if self.interrupts && !self.interrupted {
                    self.interrupted = true;
                    return Err(std::io::ErrorKind::Interrupted.into());
                }
                self.interrupted = false;
                let mut room = buffer.len().min(self.chunk);
                if let Some(at) = self.fails_at {
                    if self.given >= at {
                        return Err(std::io::Error::other("the disk went away"));
                    }
                    room = room.min(usize::try_from(at - self.given).unwrap_or(usize::MAX));
                }
                let read = self.bytes.read(&mut buffer[..room])?;
                self.given += read as u64;
                Ok(read)
            }
        }

        fn piece() -> impl Strategy<Value = Piece> {
            // A character of two, three and four bytes, the byte order mark inside the text, and a
            // combining mark - all text, written as numbers so this source holds only ASCII.
            let character = prop::sample::select(vec![0x015B_u32, 0x20AC, 0x1F600, 0xFEFF, 0x0301])
                .prop_map(|code| Piece::Text(char::from_u32(code).expect("a scalar value").to_string()));
            prop_oneof![
                4 => prop::sample::select(vec!["{", "}", "\"id\": \"pl\"", " ", "\n"]).prop_map(|t| Piece::Text(t.to_string())),
                3 => character,
                2 => prop::sample::select(BROKEN.to_vec()).prop_map(Piece::Broken),
            ]
        }

        fn file() -> impl Strategy<Value = File> {
            let start = prop_oneof![4 => Just(Start::Plain), 2 => (1usize..=2).prop_map(Start::Marks), 1 => Just(Start::Wide)];
            let filler = prop_oneof![3 => (0u64..=64).prop_map(Filler::Few), 1 => (-2i64..=2).prop_map(Filler::ToLimit)];
            let said = prop_oneof![
                4 => (-3i64..=3).prop_map(Said::Truth),
                1 => prop::sample::select(vec![0, LIMIT - 1, LIMIT, LIMIT + 1, u64::MAX]).prop_map(Said::Exactly),
            ];
            let fault = prop_oneof![
                4 => Just(Fault::Never),
                1 => Just(Fault::Interrupted),
                1 => prop_oneof![Just(0u64), Just(u64::MAX), any::<u64>()].prop_map(Fault::FailsAt),
            ];
            let chunk = prop::sample::select(vec![1usize, 3, 4096, usize::MAX]);
            (start, prop::collection::vec(piece(), 0..8), filler, prop::bool::weighted(0.1), said, chunk, fault).prop_map(
                |(start, pieces, filler, cut_lead, said, chunk, fault)| File { start, pieces, filler, cut_lead, said, chunk, fault },
            )
        }

        proptest! {
            /// R4-N37 and R5-B9 item 6. A catalogue file is read whole as text exactly when it said a
            /// size within the limit, holds no more than the limit, could be read to its end and is
            /// UTF-8 - and then as what it says, less one leading byte order mark. Every other file is
            /// refused, by the first of those it fails, and the refusal says which.
            #[test]
            fn a_catalogue_file_is_its_text_or_a_refusal_that_says_why(file in file()) {
                let path = std::path::Path::new("drawn.json");
                let read = read_catalogue_text(file.reader(), file.said(), path);
                let reached = file.length().min(LIMIT + 1);
                let refusal = |read: &Result<String, String>| read.as_ref().err().cloned().unwrap_or_default();
                if file.said() > LIMIT {
                    let owed = format!("drawn.json is {} bytes, past the {LIMIT}-byte limit", file.said());
                    prop_assert!(refusal(&read).contains(&owed), "{:?}: {:?}", file.said(), read.map(|t| t.len()));
                } else if file.fails_at().is_some_and(|at| at < reached) {
                    prop_assert!(refusal(&read).starts_with("cannot read drawn.json: the disk went away"), "{:?}", read.map(|t| t.len()));
                } else if file.length() > LIMIT {
                    prop_assert!(refusal(&read).contains("grew past the"), "{:?}", read.map(|t| t.len()));
                } else if !file.is_text() {
                    prop_assert!(refusal(&read).contains("it is not UTF-8 text"), "{:?}", read.map(|t| t.len()));
                } else {
                    let text = read.map_err(|e| TestCaseError::fail(format!("refused a text file: {e}")))?;
                    let owed = file.text();
                    prop_assert!(text == owed, "read {} bytes, owed {}: {:?} against {:?}", text.len(), owed.len(),
                        text.chars().take(16).collect::<String>(), owed.chars().take(16).collect::<String>());
                }
            }
        }

        /// Characters that do not show as themselves, by name and written as numbers: both ends of
        /// the control ranges and the ones a terminal acts on, the format characters of the measured
        /// attacks, the two separators and format characters past the first plane.
        const HIDDEN: [u32; 30] = [
            0x00, 0x09, 0x0A, 0x0D, 0x1B, 0x1F, 0x7F, 0x80, 0x9B, 0x9F, 0xAD, 0x061C, 0x200B, 0x200E, 0x200F,
            0x202A, 0x202E, 0x2060, 0x2064, 0x2066, 0x206F, 0x2028, 0x2029, 0xFEFF, 0xFFF9, 0xFFFB, 0x1D173,
            0xE0001, 0xE0020, 0xE007F,
        ];

        /// Characters that show: ASCII with the two JSON has to escape, letters of the catalogues'
        /// languages, a combining mark, an emoji, and the neighbours of the hidden ranges.
        const SHOWN: [u32; 18] = [
            0x41, 0x7A, 0x20, 0x22, 0x5C, 0x7E, 0x0105, 0x015B, 0x0436, 0x6708, 0x0301, 0x1F600, 0xAC, 0xAE, 0x200A,
            0x2010, 0x2070, 0xFEFE,
        ];

        /// Keys a catalogue file is read by, so a drawn tree also reaches the fields a typed read
        /// quotes.
        const FIELDS: [&str; 12] =
            ["schema", "id", "name", "en", "local", "weekend", "holidays", "rule", "applies_to", "moment", "base", "steps"];

        fn is_hidden(c: char) -> bool {
            HIDDEN.contains(&(c as u32))
        }

        fn drawn_text(hidden_weight: u32) -> impl Strategy<Value = String> {
            let character = prop_oneof![
                8 => prop::sample::select(SHOWN.to_vec()),
                hidden_weight => prop::sample::select(HIDDEN.to_vec()),
            ];
            prop::collection::vec(character, 0..6)
                .prop_map(|codes| codes.into_iter().map(|code| char::from_u32(code).expect("a scalar value")).collect())
        }

        /// A JSON document as a catalogue file may hold one.
        #[derive(Debug, Clone)]
        enum Tree {
            Text(String),
            Number(i64),
            Flag(bool),
            Nothing,
            List(Vec<Tree>),
            Object(std::collections::BTreeMap<String, Tree>),
        }

        fn tree() -> impl Strategy<Value = Tree> {
            let leaf = prop_oneof![
                4 => drawn_text(1).prop_map(Tree::Text),
                1 => any::<i64>().prop_map(Tree::Number),
                1 => any::<bool>().prop_map(Tree::Flag),
                1 => Just(Tree::Nothing),
            ];
            let key = prop_oneof![2 => prop::sample::select(FIELDS.to_vec()).prop_map(str::to_string), 1 => drawn_text(1)];
            leaf.prop_recursive(4, 32, 4, move |inner| {
                prop_oneof![
                    prop::collection::vec(inner.clone(), 0..4).prop_map(Tree::List),
                    prop::collection::btree_map(key.clone(), inner, 0..4).prop_map(Tree::Object),
                ]
            })
        }

        /// A text as JSON writes it: the quote, the backslash and every control character escaped,
        /// and with `ascii` every other character outside ASCII too, past the first plane as two
        /// UTF-16 halves - the way a shared file may carry it.
        fn write_text(text: &str, ascii: bool, out: &mut String) {
            out.push('"');
            for c in text.chars() {
                match c {
                    '"' => out.push_str("\\\""),
                    '\\' => out.push_str("\\\\"),
                    c if (c as u32) < 0x20 || (ascii && !c.is_ascii()) => {
                        let mut halves = [0u16; 2];
                        for half in c.encode_utf16(&mut halves) {
                            out.push_str(&format!("\\u{half:04x}"));
                        }
                    }
                    c => out.push(c),
                }
            }
            out.push('"');
        }

        fn write_tree(tree: &Tree, ascii: bool, out: &mut String) {
            match tree {
                Tree::Text(text) => write_text(text, ascii, out),
                Tree::Number(n) => out.push_str(&n.to_string()),
                Tree::Flag(flag) => out.push_str(&flag.to_string()),
                Tree::Nothing => out.push_str("null"),
                Tree::List(items) => {
                    out.push('[');
                    for (i, item) in items.iter().enumerate() {
                        if i > 0 {
                            out.push(',');
                        }
                        write_tree(item, ascii, out);
                    }
                    out.push(']');
                }
                Tree::Object(map) => {
                    out.push('{');
                    for (i, (key, item)) in map.iter().enumerate() {
                        if i > 0 {
                            out.push(',');
                        }
                        write_text(key, ascii, out);
                        out.push(':');
                        write_tree(item, ascii, out);
                    }
                    out.push('}');
                }
            }
        }

        /// Where a hidden character stands, as a refusal names it: the place, the code point and the
        /// position in characters from 1 - for every text and key of `tree` that holds one.
        fn hidden_places(tree: &Tree, path: &str, found: &mut Vec<String>) {
            let place = if path.is_empty() { "at the top level".to_string() } else { format!("in `{path}`") };
            let first_hidden = |text: &str| text.chars().enumerate().find(|&(_, c)| is_hidden(c)).map(|(at, c)| (at + 1, c as u32));
            match tree {
                Tree::Text(text) => {
                    if let Some((at, code)) = first_hidden(text) {
                        found.push(format!("the text {place} holds U+{code:04X} at character {at} "));
                    }
                }
                Tree::List(items) => {
                    for (i, item) in items.iter().enumerate() {
                        hidden_places(item, &format!("{path}[{i}]"), found);
                    }
                }
                Tree::Object(map) => {
                    for (key, item) in map {
                        if let Some((at, code)) = first_hidden(key) {
                            found.push(format!("a key {place} holds U+{code:04X} at character {at} "));
                        }
                        let child = if path.is_empty() { key.clone() } else { format!("{path}.{key}") };
                        hidden_places(item, &child, found);
                    }
                }
                Tree::Number(_) | Tree::Flag(_) | Tree::Nothing => {}
            }
        }

        proptest! {
            /// R5-B1. A catalogue file holding a character that does not show as itself, in any text or
            /// key at any depth, written as itself or as an escape, is refused by its place, its code
            /// point and its position - and a file without one is not. The place named is one where
            /// such a character stands, whichever the walk meets first.
            ///
            /// And no refusal of a calendar or a preset carries such a character as itself: a file cut
            /// short is not JSON, and one with a key given twice hides its first value from the walk, so
            /// what the typed read quotes from them is written as codes.
            #[test]
            fn a_hidden_character_anywhere_is_refused_by_its_place_and_never_repeated(
                tree in tree(),
                ascii in any::<bool>(),
                cut in any::<prop::sample::Index>(),
                hidden in drawn_text(3),
            ) {
                let mut text = String::new();
                write_tree(&tree, ascii, &mut text);
                let mut places = Vec::new();
                hidden_places(&tree, "", &mut places);
                match refuse_hidden_characters("drawn", &text) {
                    Ok(()) => prop_assert!(places.is_empty(), "{:?} passed, holding {:?}", text, places),
                    Err(refusal) => prop_assert!(
                        places.iter().any(|place| refusal.contains(place.as_str())),
                        "{:?}: {} - the places that hold one: {:?}", text, refusal, places
                    ),
                }

                let ends: Vec<usize> = text.char_indices().map(|(at, _)| at).chain([text.len()]).collect();
                let short = text[..ends[cut.index(ends.len())]].to_string();
                // The first `name` is a text where both readers want an object, so the typed read
                // quotes it - and only the second is in the document the walk sees.
                let mut twice = String::from(r#"{"schema":"chronomock.calendar/1","name":"#);
                write_text(&hidden, ascii, &mut twice);
                twice.push_str(r#","name":"#);
                twice.push_str(&text);
                twice.push('}');
                for file in [&short, &twice] {
                    let refusals = [calendar_from_text(file).err(), crate::preset::parse_preset(file).err().map(|e| e.message().to_string())];
                    for refusal in refusals.into_iter().flatten() {
                        prop_assert!(!refusal.chars().any(is_hidden), "{:?} is refused with a hidden character: {:?}", file, refusal);
                    }
                }
            }
        }

        /// What a field of a catalogue file holds, as docs/04 writes the two schemas - restated here as
        /// the contract, not read from the DTOs it checks.
        #[derive(Debug, Clone, Copy, PartialEq)]
        enum Holds {
            /// The file itself: an object, and a list there is refused like any other kind.
            File,
            Text,
            /// A whole number in this range.
            Number(i128, i128),
            Flag,
            List,
            Object,
            /// A preset's base: a keyword or an object.
            TextOrObject,
            /// A preset step: an object with one key.
            Step,
            /// A default, a text in a language other than English, a field a preset does not read.
            Anything,
        }

        const I64: Holds = Holds::Number(i64::MIN as i128, i64::MAX as i128);
        const I32: Holds = Holds::Number(i32::MIN as i128, i32::MAX as i128);
        const U32: Holds = Holds::Number(0, u32::MAX as i128);

        /// The calendar schema (docs/04 section 5), field by field, with `[]` for any item of a list.
        /// `None` for a path the schema does not have - a calendar refuses every unknown field.
        fn calendar_field(path: &[&str]) -> Option<(Holds, bool)> {
            use Holds::{File, List, Object, Text};
            Some(match path {
                [] => (File, false),
                ["schema" | "id" | "country" | "observed" | "law_as_of" | "source"] => (Text, false),
                ["stability" | "subregion"] => (Text, true),
                ["name"] => (Object, true),
                ["name", "en" | "local"] | ["holidays", "[]", "name", "en" | "local"] => (Text, false),
                ["weekend"] | ["holidays"] => (List, false),
                ["weekend", "[]"] => (Text, false),
                ["valid_from"] => (I64, false),
                ["holidays", "[]"] | ["holidays", "[]", "name" | "rule"] => (Object, false),
                ["holidays", "[]", "id" | "source"] | ["holidays", "[]", "rule", "type" | "weekday"] => (Text, false),
                ["holidays", "[]", "rule", "month" | "day"] => (U32, false),
                ["holidays", "[]", "rule", "order" | "offset"] => (I32, false),
                ["holidays", "[]", "valid_from" | "valid_to"] => (I64, true),
                _ => return None,
            })
        }

        /// The preset schema (docs/04 section 4.2). A preset reads past the fields it does not know,
        /// so everything outside the table holds anything.
        fn preset_field(path: &[&str]) -> (Holds, bool) {
            use Holds::{Anything, File, Flag, List, Object, Step, Text, TextOrObject};
            match path {
                [] => (File, false),
                ["schema" | "id" | "applies_to"] => (Text, false),
                ["name" | "explains"] | ["moment"] | ["parameters", "[]"] => (Object, false),
                ["name" | "explains", "en"] | ["parameters", "[]", "label", "en"] => (Text, false),
                ["parameters"] | ["moment", "steps"] => (List, false),
                ["parameters", "[]", "id" | "type"] => (Text, false),
                ["parameters", "[]", "label"] | ["time_mode"] => (Object, true),
                ["parameters", "[]", "default_hint"] | ["market"] => (Text, true),
                ["moment", "base"] => (TextOrObject, false),
                ["moment", "base", "absolute" | "absolute_utc" | "parameter"] => (Text, true),
                ["moment", "steps", "[]"] => (Step, false),
                ["moment", "steps", "[]", "shift"] => (Object, false),
                ["moment", "steps", "[]", "shift", "sign" | "unit" | "parameter"] => (Text, true),
                ["moment", "steps", "[]", "shift", "amount"] | ["time_mode", "multiplier"] => (I64, true),
                ["moment", "steps", "[]", "set_time" | "snap" | "nearest" | "zone"] => (Text, false),
                ["time_mode", "scale_duration_clock"] => (Flag, false),
                _ => (Anything, false),
            }
        }

        /// Whether a reader of this field has to refuse `value`. A null where the field may be left out
        /// is the field left out. A list where a nested object belongs is read by position (the note on
        /// `ObjectOnly`), so nothing is claimed for it, while the file itself as a list is refused.
        fn must_refuse(holds: Holds, optional: bool, value: &serde_json::Value) -> bool {
            use serde_json::Value;
            if holds == Holds::Anything || (optional && value.is_null()) {
                return false;
            }
            match (holds, value) {
                (Holds::Object | Holds::TextOrObject | Holds::Step, Value::Array(_)) => false,
                (Holds::File | Holds::Object | Holds::TextOrObject | Holds::Step, Value::Object(_))
                | (Holds::Text | Holds::TextOrObject, Value::String(_))
                | (Holds::Flag, Value::Bool(_))
                | (Holds::List, Value::Array(_)) => false,
                (Holds::Number(low, high), Value::Number(n)) => {
                    let whole = n.as_i64().map(i128::from).or_else(|| n.as_u64().map(i128::from));
                    !whole.is_some_and(|n| (low..=high).contains(&n))
                }
                _ => true,
            }
        }

        /// What serde says in the words of the Rust it builds - none of it may reach the person who
        /// wrote the file (finding (g) of PR A). A variant is the Rust name of a rule type and of a step,
        /// and a word of the preset schema too (a parameter type, `unknown variant 'x'` of its label), so
        /// only serde's phrases are listed - serde quotes a name with backticks.
        const RUST_WORDS: [&str; 18] = [
            "Dto", "struct ", "enum ", "i64", "i32", "u32", "u64", "sequence", "map", "invalid length", "untagged",
            "newtype", "unknown variant `", "unit variant", "variant identifier", "variant of", "Option", "unit value",
        ];

        /// What a JSON parser says of text that is not JSON. Every file here is JSON, so a refusal in
        /// these words sends its author looking for a missing comma that is not there.
        const NOT_JSON_WORDS: [&str; 6] =
            ["expected value", "EOF while parsing", "trailing c", "key must be a string", "expected `,`", "expected `:`"];

        /// A value of each kind JSON has, with the edges of every width a field is read in.
        fn replacement() -> impl Strategy<Value = serde_json::Value> {
            let past_i64_low: serde_json::Value = serde_json::from_str("-9223372036854775809").expect("a number");
            prop::sample::select(vec![
                serde_json::json!(""),
                serde_json::json!("x"),
                serde_json::json!("2002"),
                serde_json::json!(0),
                serde_json::json!(-1),
                serde_json::json!(13),
                serde_json::json!(2_147_483_648_i64),
                serde_json::json!(4_294_967_296_i64),
                serde_json::json!(9_223_372_036_854_775_808_u64),
                past_i64_low,
                serde_json::json!(1.5),
                serde_json::json!(2.0),
                serde_json::json!(true),
                serde_json::json!(null),
                serde_json::json!([]),
                serde_json::json!(["x"]),
                serde_json::json!([1]),
                serde_json::json!({}),
            ])
        }

        /// Every catalogue file that ships, read once: whether it is a calendar, and its document.
        fn shipped() -> &'static [(bool, serde_json::Value)] {
            static SHIPPED: std::sync::OnceLock<Vec<(bool, serde_json::Value)>> = std::sync::OnceLock::new();
            SHIPPED.get_or_init(|| {
                let mut files = Vec::new();
                for (folder, calendar) in [("calendars", true), ("presets", false)] {
                    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../dates/catalogue").join(folder);
                    let mut paths: Vec<_> = std::fs::read_dir(&dir).expect("a shipped folder").map(|e| e.expect("an entry").path()).collect();
                    paths.sort();
                    for path in paths.into_iter().filter(|p| p.extension().is_some_and(|x| x == "json")) {
                        let text = std::fs::read_to_string(&path).expect("a shipped file");
                        files.push((calendar, serde_json::from_str(&text).expect("a shipped file is JSON")));
                    }
                }
                assert!(files.len() >= 17, "the shipped catalogue looks empty: {}", files.len());
                files
            })
        }

        /// Every place in `value`, as the keys and list positions that reach it.
        fn places(value: &serde_json::Value, path: &mut Vec<String>, found: &mut Vec<Vec<String>>) {
            found.push(path.clone());
            let children: Vec<(String, &serde_json::Value)> = match value {
                serde_json::Value::Array(items) => items.iter().enumerate().map(|(i, item)| (i.to_string(), item)).collect(),
                serde_json::Value::Object(map) => map.iter().map(|(key, item)| (key.clone(), item)).collect(),
                _ => Vec::new(),
            };
            for (step, child) in children {
                path.push(step);
                places(child, path, found);
                path.pop();
            }
        }

        /// The place written as the schema tables read it: a list position as `[]`.
        fn schema_path<'a>(document: &serde_json::Value, path: &'a [String]) -> Vec<&'a str> {
            let mut at = document;
            let mut words = Vec::new();
            for step in path {
                if let serde_json::Value::Array(items) = at {
                    words.push("[]");
                    at = &items[step.parse::<usize>().expect("a list position")];
                } else {
                    words.push(step.as_str());
                    at = &at[step.as_str()];
                }
            }
            words
        }

        fn replace(document: &mut serde_json::Value, path: &[String], value: serde_json::Value) {
            let mut at = document;
            for step in path {
                at = match at {
                    serde_json::Value::Array(items) => &mut items[step.parse::<usize>().expect("a list position")],
                    other => &mut other[step.as_str()],
                };
            }
            *at = value;
        }

        proptest! {
            /// Finding (g) of PR A, for any place in any shipped file. A value of another kind than the
            /// field holds, or a number past the width it is read in, is refused - and no refusal of a
            /// catalogue file speaks of Rust types, while one that names a place in the file names a
            /// line and a column an editor shows.
            #[test]
            fn a_wrong_kind_anywhere_is_refused_in_the_files_own_words(
                which in any::<prop::sample::Index>(),
                at in any::<prop::sample::Index>(),
                value in replacement(),
            ) {
                let (calendar, original) = which.get(shipped());
                let mut found = Vec::new();
                places(original, &mut Vec::new(), &mut found);
                let path = at.get(&found);
                let words = schema_path(original, path);
                let (holds, optional) = if *calendar {
                    calendar_field(&words).ok_or_else(|| TestCaseError::fail(format!("{words:?} is not in the calendar schema table")))?
                } else {
                    preset_field(&words)
                };
                let mut document = original.clone();
                replace(&mut document, path, value.clone());
                let text = document.to_string();
                let (kind, read) = if *calendar {
                    ("calendar", calendar_from_text(&text).err())
                } else {
                    ("preset", crate::preset::parse_preset(&text).err().map(|e| e.message().to_string()))
                };
                if must_refuse(holds, optional, &value) {
                    prop_assert!(read.is_some(), "{}: {:?} at {:?} ({:?}) was read", kind, value, words, holds);
                }
                let Some(refusal) = read else { return Ok(()) };
                for word in RUST_WORDS.iter().chain(&NOT_JSON_WORDS) {
                    prop_assert!(!refusal.contains(word), "{} at {:?}: says {:?} - {}", kind, words, word, refusal);
                }
                if let Some(rest) = refusal.strip_prefix(&format!("bad {kind} JSON")) {
                    let place = rest.split_once(": ").map_or(rest, |(place, _)| place);
                    let column = place.strip_prefix(" at line ").and_then(|p| p.split_once(", column ")).map(|(_, c)| c);
                    prop_assert!(
                        place.is_empty() || column.and_then(|c| c.parse::<u64>().ok()).is_some_and(|c| c >= 1),
                        "{} at {:?}: the place is not one an editor shows - {}", kind, words, refusal
                    );
                }
            }
        }

    }
}
