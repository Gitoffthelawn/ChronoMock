// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
// MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The catalogue built into the library: the calendars and presets the Chrono Mock program ships in its
//! `calendars` and `presets` folders, compiled in from the same files (`catalogue/` in this crate).
//!
//! A caller of the library has no folder to read - the packages for JavaScript and Python carry no data
//! files of their own - so these are the calendars it counts in and the presets it offers. The program
//! reads the same files off disk instead, where a person can put their own beside them.
//!
//! An id is found the way the program finds a file on Windows, ignoring the case of its letters, and the
//! file is then read the one way every calendar and preset file is read, so a built-in calendar answers
//! exactly as the program's copy of it does.

use crate::calc_request::{CalendarLookup, Catalogue};
use crate::calendar::Calendar;
use crate::calendar_catalogue::{calendar_entry, CalendarCatalogueJson, CALENDARS_SCHEMA};
use crate::calendar_file::read_calendar;
use crate::catalogue_file::{is_valid_catalogue_id, CatalogueError};
use crate::preset::{read_preset, Preset, PresetError};
use crate::preset_catalogue::{preset_entry, CatalogueJson, PRESETS_SCHEMA};

/// The built-in calendars, as `(file name, text)`, in the order of their names.
const CALENDARS: &[(&str, &str)] = &[
    ("at.json", include_str!("../catalogue/calendars/at.json")),
    ("be.json", include_str!("../catalogue/calendars/be.json")),
    ("br.json", include_str!("../catalogue/calendars/br.json")),
    ("ca.json", include_str!("../catalogue/calendars/ca.json")),
    ("cz.json", include_str!("../catalogue/calendars/cz.json")),
    ("de.json", include_str!("../catalogue/calendars/de.json")),
    ("dk.json", include_str!("../catalogue/calendars/dk.json")),
    ("es.json", include_str!("../catalogue/calendars/es.json")),
    ("eu-target.json", include_str!("../catalogue/calendars/eu-target.json")),
    ("fi.json", include_str!("../catalogue/calendars/fi.json")),
    ("fr.json", include_str!("../catalogue/calendars/fr.json")),
    ("gb-england-wales.json", include_str!("../catalogue/calendars/gb-england-wales.json")),
    ("gb-northern-ireland.json", include_str!("../catalogue/calendars/gb-northern-ireland.json")),
    ("gb-scotland.json", include_str!("../catalogue/calendars/gb-scotland.json")),
    ("ie.json", include_str!("../catalogue/calendars/ie.json")),
    ("it.json", include_str!("../catalogue/calendars/it.json")),
    ("mx.json", include_str!("../catalogue/calendars/mx.json")),
    ("nl.json", include_str!("../catalogue/calendars/nl.json")),
    ("no.json", include_str!("../catalogue/calendars/no.json")),
    ("pl.json", include_str!("../catalogue/calendars/pl.json")),
    ("pt.json", include_str!("../catalogue/calendars/pt.json")),
    ("se.json", include_str!("../catalogue/calendars/se.json")),
    ("sk.json", include_str!("../catalogue/calendars/sk.json")),
    ("us-banking.json", include_str!("../catalogue/calendars/us-banking.json")),
    ("us-federal.json", include_str!("../catalogue/calendars/us-federal.json")),
];

/// The built-in presets, as `(file name, text)`, in the order of their names.
const PRESETS: &[(&str, &str)] = &[
    ("age-of-majority.json", include_str!("../catalogue/presets/age-of-majority.json")),
    ("clock-skew-plus-90s.json", include_str!("../catalogue/presets/clock-skew-plus-90s.json")),
    ("date-before-install.json", include_str!("../catalogue/presets/date-before-install.json")),
    ("epoch-zero.json", include_str!("../catalogue/presets/epoch-zero.json")),
    ("feb-29.json", include_str!("../catalogue/presets/feb-29.json")),
    ("fiscal-year-end.json", include_str!("../catalogue/presets/fiscal-year-end.json")),
    ("license-expired-year-ago.json", include_str!("../catalogue/presets/license-expired-year-ago.json")),
    ("month-end.json", include_str!("../catalogue/presets/month-end.json")),
    ("payment-due-business-days.json", include_str!("../catalogue/presets/payment-due-business-days.json")),
    ("quarter-end.json", include_str!("../catalogue/presets/quarter-end.json")),
    ("trial-first-day-after.json", include_str!("../catalogue/presets/trial-first-day-after.json")),
    ("trial-last-day.json", include_str!("../catalogue/presets/trial-last-day.json")),
    ("year-2038.json", include_str!("../catalogue/presets/year-2038.json")),
    ("year-rollover.json", include_str!("../catalogue/presets/year-rollover.json")),
];

/// The built-in calendar `id`, read, or `None` when no calendar ships under that id.
///
/// `Some(Err(..))` would be a shipped file its own reader refuses, and the tests below read every one.
pub fn calendar(id: &str) -> Option<Result<Calendar, CatalogueError>> {
    let (file, text) = find(CALENDARS, id)?;
    Some(read_calendar(text, id, built_in(file)))
}

/// The built-in preset `id`, read, or `None` when no preset ships under that id.
///
/// `Some(Err(..))` would be a shipped file its own reader refuses, and the tests below read every one.
pub fn preset(id: &str) -> Option<Result<Preset, PresetError>> {
    let (file, text) = find(PRESETS, id)?;
    Some(read_preset(text, id, built_in(file)))
}

/// The built-in calendars as the `chronomock.calendars/1` document, `dir` null: what `chrono calendars
/// --json` gives for a folder, for the catalogue that has none.
pub fn calendar_catalogue() -> CalendarCatalogueJson {
    let mut calendars = Vec::new();
    let mut refused = Vec::new();
    for (file, text) in CALENDARS {
        // Listed through the reader the folder's catalogue uses, so a refusal would be said, not dropped -
        // and the tests below hold every built-in file to being listed.
        match calendar_entry(file.to_string(), built_in(file), || Ok(text.to_string())) {
            Ok(entry) => calendars.push(entry),
            Err(refusal) => refused.push(refusal),
        }
    }
    CalendarCatalogueJson { schema: CALENDARS_SCHEMA, dir: None, calendars, refused }
}

/// The built-in presets as the `chronomock.presets/1` document, `dir` null: what `chrono presets --json`
/// gives for a folder, for the catalogue that has none.
pub fn preset_catalogue() -> CatalogueJson {
    let mut presets = Vec::new();
    let mut refused = Vec::new();
    for (file, text) in PRESETS {
        match preset_entry(file.to_string(), built_in(file), || Ok(text.to_string())) {
            Ok(entry) => presets.push(entry),
            Err(refusal) => refused.push(refusal),
        }
    }
    CatalogueJson { schema: PRESETS_SCHEMA, dir: None, presets, refused }
}

/// The file whose name, without `.json`, is `id` - letters in any case, as the program finds a file on
/// Windows and as [`crate::catalogue_file::check_declared_id`] compares the id the file declares.
fn find(files: &'static [(&'static str, &'static str)], id: &str) -> Option<(&'static str, &'static str)> {
    files
        .iter()
        .copied()
        .find(|(file, _)| file.strip_suffix(".json").is_some_and(|stem| stem.eq_ignore_ascii_case(id)))
}

/// How a refusal names a built-in file, which has no path to give.
fn built_in(file: &str) -> String {
    format!("the built-in {file}")
}

/// The ids of a built-in list, for a refusal that has to say which ids would have worked.
fn ids(files: &[(&str, &str)]) -> String {
    files.iter().map(|(file, _)| file.trim_end_matches(".json")).collect::<Vec<_>>().join(", ")
}

/// The built-in catalogue as the calculator looks a calendar or a preset up: [`calendar`] and
/// [`preset`], refused in the words the program uses for its folders.
#[derive(Debug, Clone, Copy, Default)]
pub struct BuiltIn;

impl Catalogue for BuiltIn {
    fn calendar(&self, id: &str) -> Result<Calendar, CalendarLookup> {
        if !is_valid_catalogue_id(id) {
            return Err(CalendarLookup::NotFound(format!("invalid calendar id '{id}' (use letters, digits, '-' or '_')")));
        }
        match calendar(id) {
            Some(read) => read.map_err(|e| CalendarLookup::Unreadable(e.to_string())),
            None => Err(CalendarLookup::NotFound(format!(
                "calendar '{id}' not found - the built-in calendars are {}",
                ids(CALENDARS)
            ))),
        }
    }

    fn preset(&self, id: &str) -> Result<Preset, PresetError> {
        if !is_valid_catalogue_id(id) {
            return Err(PresetError::NotFound(format!("invalid preset id '{id}' (use letters, digits, '-' or '_')")));
        }
        preset(id).unwrap_or_else(|| {
            Err(PresetError::NotFound(format!("preset '{id}' not found - the built-in presets are {}", ids(PRESETS))))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The `.json` files of a folder of the shipped catalogue, by name, sorted.
    fn folder(kind: &str) -> Vec<String> {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("catalogue").join(kind);
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap_or_else(|e| panic!("cannot list {}: {e}", dir.display()))
            .map(|entry| entry.expect("a folder entry").file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".json"))
            .collect();
        names.sort();
        names
    }

    /// What a built-in list says that its folder does not: a file left out, a file listed that is not
    /// there, a text other than the file's, or names out of order.
    fn differences(listed: &[(&str, &str)], kind: &str) -> Vec<String> {
        let names: Vec<String> = listed.iter().map(|(name, _)| name.to_string()).collect();
        let mut out = Vec::new();
        let on_disk = folder(kind);
        for name in &on_disk {
            if !names.contains(name) {
                out.push(format!("{kind}/{name} ships and is not built in"));
            }
        }
        for (name, text) in listed {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("catalogue").join(kind).join(name);
            match std::fs::read_to_string(&path) {
                Ok(file) if file == *text => {}
                Ok(_) => out.push(format!("{kind}/{name} is built in with a text other than the file's")),
                Err(_) => out.push(format!("{kind}/{name} is built in and is not in the folder")),
            }
        }
        if names.windows(2).any(|pair| pair[0] >= pair[1]) {
            out.push(format!("the built-in {kind} are not in the order of their names"));
        }
        out
    }

    /// The library offers exactly what the program ships: every file of `catalogue/calendars` and
    /// `catalogue/presets`, its text unchanged. A file added to a folder and not here would be a calendar
    /// the program counts in and the packages do not know.
    #[test]
    fn the_built_in_catalogue_is_the_shipped_folders() {
        // The canary: a list with a file left out and one written in is told apart from the folder.
        let short: Vec<(&str, &str)> = CALENDARS[1..].iter().copied().chain([("zz.json", "{}")]).collect();
        let found = differences(&short, "calendars");
        let left_out = format!("{} ships and is not built in", CALENDARS[0].0);
        assert!(found.iter().any(|d| d.contains(&left_out)), "{found:?}");
        assert!(found.iter().any(|d| d.contains("zz.json is built in and is not in the folder")), "{found:?}");

        let mut found = differences(CALENDARS, "calendars");
        found.extend(differences(PRESETS, "presets"));
        assert!(found.is_empty(), "{found:#?}");
        assert_eq!((CALENDARS.len(), PRESETS.len()), (folder("calendars").len(), folder("presets").len()));
    }

    /// Every built-in file is one the catalogue lists rather than refuses, so a caller never meets a
    /// shipped calendar or preset that does not read - and the documents have no folder.
    #[test]
    fn every_built_in_file_reads() {
        let calendars = calendar_catalogue();
        assert!(calendars.refused.is_empty(), "{:?}", calendars.refused);
        assert_eq!((calendars.calendars.len(), calendars.dir), (CALENDARS.len(), None));
        let presets = preset_catalogue();
        assert!(presets.refused.is_empty(), "{:?}", presets.refused);
        assert_eq!((presets.presets.len(), presets.dir), (PRESETS.len(), None));
        for (file, _) in CALENDARS {
            let id = file.trim_end_matches(".json");
            assert!(matches!(calendar(id), Some(Ok(_))), "{id}");
        }
        for (file, _) in PRESETS {
            let id = file.trim_end_matches(".json");
            assert!(matches!(preset(id), Some(Ok(_))), "{id}");
        }
    }

    /// An id is found whatever the case of its letters, as the program finds the file on Windows, and an
    /// id with no file is not found rather than refused.
    #[test]
    fn an_id_is_found_in_any_case_and_a_missing_one_is_none() {
        let pl = calendar("PL").expect("found").expect("reads");
        assert_eq!(pl.id(), "pl");
        assert!(preset("Month-End").is_some_and(|p| p.is_ok()));
        assert!(calendar("pl.json").is_none());
        assert!(calendar("").is_none());
        assert!(preset("../presets/month-end").is_none());
    }
}
