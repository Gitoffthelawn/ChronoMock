//! `chrono calendars` - the calendar catalogue, read by the engine for every surface (R5-D50, the
//! pattern of ADR-22).
//!
//! The catalogue itself - one shape for every surface, a calendar listed exactly when `calc --calendar
//! <id>` counts in it - is the date library's (`chronomock::calendar_catalogue`). What stays here is the
//! program's: the folder `--calendar` looks in, read off disk, the words after the command, and the
//! text for a person.

use std::path::Path;

use chronomock::calc_document::date_text;
use chronomock::calendar_catalogue::{calendar_entry, CalendarCatalogueJson, CalendarEntryJson, RefusedJson};

use crate::calendar::{catalogue_files, file_name, find_catalogue_dir, parse_catalogue_args, read_catalogue_file};
use crate::output::{diag, out, outln};

/// Read every calendar file in `dir`. `Err` only when the folder itself cannot be read - a file that
/// cannot be used is a refusal inside the answer, not a failure of it.
pub(crate) fn read_calendar_catalogue(dir: &Path) -> Result<CalendarCatalogueJson, String> {
    let (files, unread) = catalogue_files(dir, "calendar")?;
    let mut refused: Vec<RefusedJson> =
        unread.into_iter().map(|reason| RefusedJson { file: String::new(), id: None, reason }).collect();

    let mut calendars = Vec::new();
    for path in files {
        match calendar_entry(file_name(&path), path.display(), || read_catalogue_file(&path)) {
            Ok(entry) => calendars.push(entry),
            Err(refusal) => refused.push(refusal),
        }
    }
    Ok(CalendarCatalogueJson::new(dir.display().to_string(), calendars, refused))
}

/// What the folder line says for a catalogue with no folder - one the library holds, which this program
/// does not list today, and said rather than printed as an empty folder.
pub(crate) const BUILT_IN: &str = "(built into the library)";

/// `chrono calendars [--dir <folder>] [--json]`. Exit 0 when the folder was read, whatever it held - a
/// refused file is part of the answer. Exit 1 for a bad argument or a folder that is missing or cannot
/// be read.
pub(crate) fn calendars_run(args: &[String]) -> i32 {
    let parsed = match parse_catalogue_args("calendars", args) {
        Ok(parsed) => parsed,
        Err(e) => {
            diag!("chrono calendars: {e}");
            crate::cli::print_calendars_usage(crate::output::Stream::Err);
            return 1;
        }
    };
    let Some(dir) = parsed.dir.or_else(|| find_catalogue_dir("calendars")) else {
        diag!(
            "chrono calendars: no calendar folder ({}) (calendars.folder_missing)",
            crate::calendar::catalogue_search_places("calendars")
        );
        return 1;
    };
    let catalogue = match read_calendar_catalogue(&dir) {
        Ok(catalogue) => catalogue,
        Err(e) => {
            // Two keys, as for presets: a folder that is not there is an install to repair, one that is
            // there and refuses to be read is a permission to look at. Written out in full, so the
            // translation guard (wire_keys.rs) sees both.
            if dir.exists() {
                diag!("chrono calendars: {e} (calendars.folder_unreadable)");
            } else {
                diag!("chrono calendars: {e} (calendars.folder_missing)");
            }
            return 1;
        }
    };
    if parsed.json {
        match serde_json::to_string(&catalogue) {
            Ok(json) => outln!("{json}"),
            Err(e) => {
                diag!("chrono calendars: cannot write the catalogue: {e}");
                return 1;
            }
        }
    } else {
        // Today in this computer's own zone, the day its user would name.
        let today = match crate::calc::resolve_now_civil(Some(crate::zone::session_zone_default(None))) {
            Ok(now) => date_text(&now),
            Err(e) => {
                diag!("chrono calendars: {e}");
                return 1;
            }
        };
        out!("{}", render_calendar_catalogue(&catalogue, &today));
    }
    0
}

/// The catalogue for a person: one line per calendar with the years it answers for and the day it was last
/// checked, what each leaves out, then every file left out with its reason. `today` is `YYYY-MM-DD`, held
/// against the last day each check counts as fresh - the warning stands above the list, because somebody
/// who gets the program years later reads that first and not the dates one by one.
fn render_calendar_catalogue(catalogue: &CalendarCatalogueJson, today: &str) -> String {
    let mut out = String::from("Chrono Mock - calendar catalogue\n");
    out.push_str(&format!("  folder:    {}\n", catalogue.dir.as_deref().unwrap_or(BUILT_IN)));
    out.push_str(&format!(
        "  calendars: {} listed, {} left out\n",
        catalogue.calendars.len(),
        catalogue.refused.len()
    ));
    if !catalogue.calendars.is_empty() {
        out.push_str(&outdated_text(&catalogue.calendars, today));
        out.push_str(&calendars_table(&catalogue.calendars));
    }
    if !catalogue.refused.is_empty() {
        out.push_str("\n  left out - `--calendar` refuses these too:\n");
        for r in &catalogue.refused {
            out.push_str(&format!("    {}  {}\n", r.file, r.reason));
        }
    }
    out
}

/// Which calendars were checked against the law too long ago, or nothing when none was. Both dates are
/// `YYYY-MM-DD` with a four-digit year, so text order is the order of the days.
fn outdated_text(calendars: &[CalendarEntryJson], today: &str) -> String {
    let old: Vec<&str> = calendars.iter().filter(|c| c.fresh_until.as_str() < today).map(|c| c.id.as_str()).collect();
    let which = match old.len() {
        0 => return String::new(),
        n if n == calendars.len() => "every calendar here".to_string(),
        _ => old.join(", "),
    };
    format!(
        "\n  Checked against the law more than a year ago: {which}.\n  \
         A holiday made or moved since then may be missing. A newer version of Chrono Mock may have newer calendars.\n"
    )
}

/// The calendars as a table with its columns explained, then what each one leaves out.
fn calendars_table(calendars: &[CalendarEntryJson]) -> String {
    let id_width = calendars.iter().map(|c| c.id.len()).max().unwrap_or(0);
    let mut out = format!("\n  {:<id_width$}  country  from  checked     name\n", "id");
    for c in calendars {
        let name = c.name.as_ref().map(|n| n.en.as_str()).unwrap_or_default();
        let line = format!("  {:<id_width$}  {:<7}  {:<4}  {}  {name}", c.id, c.country, c.valid_from, c.law_as_of);
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out.push_str("\n  from     the first year the calendar answers for\n");
    out.push_str("  checked  the day its holidays were last checked against the law\n");

    let notes: Vec<_> = calendars.iter().filter_map(|c| c.note.as_ref().map(|note| (&c.id, &note.en))).collect();
    if !notes.is_empty() {
        out.push_str("\n  what to know before counting in them:\n");
        for (id, note) in notes {
            out.push_str(&format!("    {id}: {note}\n"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn shipped_calendars() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../dates/catalogue/calendars")
    }

    /// A folder holding the shipped Polish calendar under its own name, plus `files` written as given.
    fn folder_with(files: &[(&str, &str)]) -> PathBuf {
        let dir = crate::testutil::unique_temp_dir("chrono-calendar-catalogue");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::copy(shipped_calendars().join("pl.json"), dir.join("pl.json")).unwrap();
        for (name, text) in files {
            std::fs::write(dir.join(name), text).unwrap();
        }
        dir
    }

    /// Relative to the crate, where cargo runs its tests, so the folder reads the same on every machine.
    const RECORDED_SHIPPED: &str = "tests/data/calendars-shipped.json";

    /// The SHIPPED catalogue gives exactly the answer recorded beside the tests. That file is what the
    /// window's tests read as the real list of calendars, so this is one end of a bridge: a change to
    /// what the engine hands on turns this red, and a change to what the window makes of it turns that
    /// red. A deliberate change is recorded with `CHRONO_BLESS=1` and read as a diff.
    #[test]
    fn the_shipped_calendars_give_their_recorded_answer() {
        let catalogue = read_calendar_catalogue(Path::new("../dates/catalogue/calendars")).expect("the shipped calendars are readable");
        let got = serde_json::to_string_pretty(&catalogue).expect("the catalogue serialises") + "\n";
        if std::env::var_os("CHRONO_BLESS").is_some() {
            std::fs::write(RECORDED_SHIPPED, &got).expect("the recorded answer is writable");
            return;
        }
        let want = std::fs::read_to_string(RECORDED_SHIPPED).expect("the recorded answer exists").replace("\r\n", "\n");
        assert_eq!(got, want, "the shipped calendars no longer give the recorded answer - record a deliberate change with CHRONO_BLESS=1");
    }

    /// Every shipped calendar is listed and none is refused - a shipped file the catalogue leaves out is
    /// a calendar nobody can pick in the window.
    #[test]
    fn every_shipped_calendar_is_listed_with_its_name() {
        let dir = shipped_calendars();
        let catalogue = read_calendar_catalogue(&dir).expect("the shipped calendars are readable");
        let files = std::fs::read_dir(&dir).unwrap().filter(|e| e.as_ref().unwrap().path().extension().is_some_and(|x| x == "json")).count();
        assert!(catalogue.refused.is_empty(), "refused: {:?}", catalogue.refused);
        assert_eq!(catalogue.calendars.len(), files);
        assert!(files >= 3, "the shipped calendars look missing: {files}");
        assert!(catalogue.calendars.iter().all(|c| c.name.is_some()), "a shipped calendar without its name");
    }

    /// A calendar is listed exactly when `--calendar` counts in it: a file the reader refuses is left out
    /// with the very sentence `calc --calendar` gives for it, and a file name that cannot be an id is left
    /// out as that.
    #[test]
    fn a_calendar_is_listed_exactly_when_calendar_takes_it() {
        let pl = std::fs::read_to_string(shipped_calendars().join("pl.json")).unwrap();
        let other_id = pl.replacen("\"id\": \"pl\"", "\"id\": \"de\"", 1);
        let no_name =
            pl.replacen("\"name\": {\n    \"en\": \"Poland\",\n    \"local\": \"Polska\",\n    \"pl\": \"Polska\"\n  },\n", "", 1);
        assert_ne!(no_name, pl, "the fixture lost its name block");
        let dir = folder_with(&[
            ("broken.json", "{ not json"),
            ("other.json", &other_id),
            ("no-name.json", &no_name.replacen("\"id\": \"pl\"", "\"id\": \"no-name\"", 1)),
            ("two words.json", &pl),
            ("notes.txt", "not a catalogue file"),
        ]);
        let catalogue = read_calendar_catalogue(&dir).unwrap();

        let listed: Vec<&str> = catalogue.calendars.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(listed, ["no-name", "pl"], "listed: {listed:?}");
        let refused: Vec<&str> = catalogue.refused.iter().map(|r| r.file.as_str()).collect();
        assert_eq!(refused, ["broken.json", "other.json", "two words.json"], "refused: {refused:?}");

        for r in &catalogue.refused {
            match &r.id {
                Some(id) => {
                    let used = crate::calendar::load_calendar_at(&dir.join(&r.file), id).unwrap_err();
                    assert_eq!(r.reason, used, "{} is refused in other words than --calendar uses", r.file);
                }
                None => assert!(r.reason.contains("cannot be named by --calendar"), "{}", r.reason),
            }
        }
        let pl_entry = &catalogue.calendars[1];
        assert_eq!(pl_entry.country, "PL");
        let name = pl_entry.name.as_ref().expect("pl has its name");
        assert_eq!((name.en.as_str(), name.local.as_str(), name.pl.as_deref()), ("Poland", "Polska", Some("Polska")));
        assert!(catalogue.calendars[0].name.is_none(), "a file without a name is listed without one");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_folder_is_an_error_not_an_empty_catalogue() {
        let missing = crate::testutil::unique_temp_dir("chrono-no-calendars");
        let err = read_calendar_catalogue(&missing).unwrap_err();
        assert!(err.contains("cannot read the calendar folder"), "{err}");
    }

    #[test]
    fn the_text_names_the_folder_counts_and_every_file_left_out() {
        let dir = folder_with(&[("broken.json", "{ not json")]);
        let catalogue = read_calendar_catalogue(&dir).unwrap();
        let text = render_calendar_catalogue(&catalogue, "2026-12-24");
        assert!(text.contains("calendars: 1 listed, 1 left out"), "{text}");
        let pl = &catalogue.calendars[0];
        assert!(text.contains(&format!("  pl  PL       {}  {}  Poland\n", pl.valid_from, pl.law_as_of)), "{text}");
        assert!(text.contains("left out - `--calendar` refuses these too:"), "{text}");
        assert!(text.contains("broken.json"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The list warns before anything is counted: on the last day a check is fresh nothing is said, on the
    /// next one the calendar is named, and when all of them are old one sentence says so.
    #[test]
    fn the_text_says_which_calendars_were_checked_too_long_ago() {
        let read = |id: &str| {
            let text = std::fs::read_to_string(shipped_calendars().join(format!("{id}.json"))).unwrap();
            calendar_entry(format!("{id}.json"), id, || Ok(text)).expect("a shipped calendar is listed")
        };
        let dated = |id: &str, fresh_until: &str| CalendarEntryJson { fresh_until: fresh_until.to_string(), ..read(id) };
        let catalogue = |entries| CalendarCatalogueJson::new("calendars".to_string(), entries, Vec::new());
        let two = catalogue(vec![dated("de", "2027-12-24"), dated("pl", "2027-10-28")]);

        let fresh = render_calendar_catalogue(&two, "2027-10-28");
        assert!(!fresh.contains("more than a year ago"), "{fresh}");
        let one_old = render_calendar_catalogue(&two, "2027-10-29");
        assert!(one_old.contains("Checked against the law more than a year ago: pl.\n"), "{one_old}");
        let all_old = render_calendar_catalogue(&two, "2030-01-01");
        assert!(all_old.contains("more than a year ago: every calendar here.\n"), "{all_old}");

        // What a calendar leaves out stands under its own id, and one with no note has no line there.
        assert!(fresh.contains("    de: Only the holidays kept in every state."), "{fresh}");
        assert!(!fresh.contains("    pl: "), "{fresh}");
    }

    #[test]
    fn calendars_names_itself_when_it_refuses_an_argument() {
        let words = ["--calendar".to_string()];
        assert_eq!(parse_catalogue_args("calendars", &words).unwrap_err(), "unknown argument '--calendar' for calendars");
    }
}
