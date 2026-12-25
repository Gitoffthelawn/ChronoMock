// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
// MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The calendar catalogue, `chronomock.calendars/1`: every calendar of a folder, in the one shape every
//! surface reads (R5-D50, the pattern of ADR-22).
//!
//! The window offered three calendars written into its own code, and a preset whose market named a
//! fourth left the calendar already picked in place without a word, so a business-day step counted
//! in the wrong country (R5-P12). The engine is the one reader of the calendar files, so it is the one
//! that says which there are. Each file of a calendar folder is read through
//! [`read_calendar`](crate::calendar_file::read_calendar) - the
//! reader `--calendar` uses once it has found a file - and handed on as a calendar with its title, or
//! as a refusal with the sentence `--calendar` gives for it. Listing the folder is the caller's: the
//! program reads it off disk.
//!
//! The invariant is the point: a calendar is listed exactly when `calc --calendar <id>` counts in it.

use serde::Serialize;

use crate::calendar_file::{calendar_title, read_calendar};
use crate::catalogue_file::is_valid_catalogue_id;

/// The machine shape of the catalogue - additive fields only, like every other `chronomock.*/1`.
pub const CALENDARS_SCHEMA: &str = "chronomock.calendars/1";

/// The whole catalogue: where it was read from, the calendars it holds, and the files it left out.
#[derive(Debug, Serialize)]
pub struct CalendarCatalogueJson {
    /// Always [`CALENDARS_SCHEMA`], `chronomock.calendars/1`.
    pub schema: &'static str,
    /// The folder it was read from, or `None` - `null` in the document - for the catalogue built into
    /// the library ([`crate::builtin::calendar_catalogue`]), which has no folder.
    pub dir: Option<String>,
    /// The calendars that can be used, in the order the caller gave them.
    pub calendars: Vec<CalendarEntryJson>,
    /// The files left out, each with the reason.
    pub refused: Vec<RefusedJson>,
}

impl CalendarCatalogueJson {
    /// The catalogue read from the folder `dir`: the calendars it lists and the files it left out.
    pub fn new(dir: String, calendars: Vec<CalendarEntryJson>, refused: Vec<RefusedJson>) -> Self {
        CalendarCatalogueJson { schema: CALENDARS_SCHEMA, dir: Some(dir), calendars, refused }
    }
}

/// One calendar, by the id `--calendar` takes, with what a person knows it by and how old its holiday list
/// is. The dates stand on the list, before anything is counted: somebody who gets the program years after
/// it was made sees at once from when its calendars are.
#[derive(Debug, Serialize)]
pub struct CalendarEntryJson {
    /// The name of the file, like `pl.json`.
    pub file: String,
    /// The id the calendar is asked for by: its file name without `.json`.
    pub id: String,
    /// The country the calendar is for, as its two-letter code, like `PL`.
    pub country: String,
    /// The file's own name for the calendar, absent when the file gives none.
    pub name: Option<NameJson>,
    /// What a person has to know before counting in it, such as days off it leaves out, absent when the
    /// file says nothing.
    pub note: Option<NoteJson>,
    /// The first year it answers for.
    pub valid_from: i64,
    /// The day its holidays were last checked against the law, `YYYY-MM-DD`.
    pub law_as_of: String,
    /// The last day that check counts as fresh, a year after it, `YYYY-MM-DD`. From the next day on a
    /// holiday made since may be missing, and a later result carries the mark `calendar_outdated`.
    pub fresh_until: String,
}

/// A name of a calendar or of a holiday: in English, in the country's language, and in Polish when the
/// file gives it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NameJson {
    /// The name in English, like `Germany`.
    pub en: String,
    /// The name in the country's language, like `Deutschland`.
    pub local: String,
    /// The name in Polish, like `Niemcy`, absent when the file gives none.
    pub pl: Option<String>,
}

/// A calendar's note, in English, and in Polish when the file gives it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NoteJson {
    /// The note in English.
    pub en: String,
    /// The note in Polish, absent when the file gives none.
    pub pl: Option<String>,
}

/// A file the catalogue left out, with the sentence `--calendar` gives for it. `id` is the name the
/// file is found by, absent when that name cannot be one.
#[derive(Debug, Serialize)]
pub struct RefusedJson {
    /// The name of the file.
    pub file: String,
    /// The id the file would be asked for by, or `None` when its name cannot be an id.
    pub id: Option<String>,
    /// Why it was left out, the sentence `chrono calc --calendar` gives.
    pub reason: String,
}

/// One file of a calendar folder, listed or refused: `file` is its name, `place` how a refusal names it
/// (its path), and `read` gives its text - asked only once the name is one `--calendar` can take, so a
/// file that can never be named is never read.
pub fn calendar_entry(
    file: String,
    place: impl std::fmt::Display,
    read: impl FnOnce() -> Result<String, String>,
) -> Result<CalendarEntryJson, RefusedJson> {
    let stem = std::path::Path::new(&file).file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_string();
    // `--calendar` takes an id, and an id is the file name - a name it refuses can never be used.
    if !is_valid_catalogue_id(&stem) {
        return Err(RefusedJson {
            reason: format!(
                "'{file}' cannot be named by --calendar - a calendar's file name is its id, made of letters, digits, '-' and '_'"
            ),
            file,
            id: None,
        });
    }
    // The title through the reader `--calendar` uses, one read of the file, so a calendar has a title
    // here exactly when `calc --calendar <id>` can count in it.
    let title = read().and_then(|text| {
        read_calendar(&text, &stem, &place).map_err(|e| e.to_string())?;
        calendar_title(&text).map_err(|e| e.in_file(&place).to_string())
    });
    match title {
        Ok(title) => Ok(CalendarEntryJson {
            file,
            id: stem,
            country: title.country,
            name: title.name,
            note: title.note,
            valid_from: title.valid_from,
            law_as_of: title.law_as_of,
            fresh_until: title.fresh_until,
        }),
        Err(reason) => Err(RefusedJson { file, id: Some(stem), reason }),
    }
}
