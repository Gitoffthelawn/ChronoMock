//! Finding a calendar file and reading it off disk, for the date library to read.
//!
//! The file's schema and its checks are the library's (`chronomock::calendar_file`), and so is the
//! check that keeps an id from being a path. What stays here is the program's: where it looks for a
//! catalogue (beside itself, then the working directory), the size and the byte order mark of a file
//! read from disk, and the words after a catalogue command.

use chronomock::calendar_file::read_calendar;
use chronomock::catalogue_file::is_valid_catalogue_id;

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
    let named = crate::own_path::folder_named;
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

/// The files a catalogue listing reads: every `.json` file of `dir`, and a sentence for each entry that could not be
/// read. `Err` only when the folder itself cannot be read, and `what` names the catalogue in that message.
///
/// Said, not skipped: a folder whose listing broke half way is not a folder with fewer files. The files come by name
/// without case, the way Windows orders and finds them, so the order is the same on every machine.
pub(crate) fn catalogue_files(dir: &std::path::Path, what: &str) -> Result<(Vec<std::path::PathBuf>, Vec<String>), String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("cannot read the {what} folder {}: {e}", dir.display()))?;
    let mut files = Vec::new();
    let mut unread = Vec::new();
    for entry in entries {
        match entry {
            Ok(entry) => {
                let path = entry.path();
                let is_json = path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("json"));
                if is_json && path.is_file() {
                    files.push(path);
                }
            }
            Err(e) => unread.push(format!("an entry of {} could not be read: {e}", dir.display())),
        }
    }
    files.sort_by_key(|path| file_name(path).to_lowercase());
    Ok((files, unread))
}

/// The name of the file at `path` as text, for a listing.
pub(crate) fn file_name(path: &std::path::Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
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

/// Load and validate the calendar file at `path`, found as `id`: read off disk, then read the one way a
/// calendar file is read ([`chronomock::calendar_file::read_calendar`]), as the calendar catalogue reads
/// every file it lists. Apart from the lookup, so a caller can tell a calendar that is not there from one
/// that is there and cannot be used (R5-D5, item 2).
pub(crate) fn load_calendar_at(path: &std::path::Path, id: &str) -> Result<chronomock::calendar::Calendar, String> {
    let text = read_catalogue_file(path)?;
    read_calendar(&text, id, path.display()).map_err(|e| e.to_string())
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

/// The largest catalogue file (calendar or preset) this build will read: the library's bound, where its
/// reason stands ([`chronomock::catalogue_file::MAX_CATALOGUE_BYTES`]), as the size a file reports on
/// disk. Here it is applied before the read - `read_to_string` on a file with no ceiling would pull a
/// file that is not a catalogue into memory whole before the library could refuse its text.
pub(crate) const MAX_CATALOGUE_BYTES: u64 = chronomock::catalogue_file::MAX_CATALOGUE_BYTES as u64;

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
    use chronomock::calendar_file::calendar_from_text;
    use chronomock::catalogue_file::check_declared_id;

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
            check_declared_id("calendar", path.display(), calendar.id(), &stem).unwrap_or_else(|e| panic!("{e}"));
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

    }
}
