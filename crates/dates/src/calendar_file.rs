// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
// MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The calendar file, `chronomock.calendar/1`: its schema, read strictly, and the checks that turn it
//! into the engine's [`Calendar`](crate::calendar::Calendar).
//!
//! The file's shape (`CalendarDto` and friends) is separate from the engine types on purpose: a
//! calendar is user-facing data that must be validated before the engine ever sees it, and a bad
//! rule has to name its own field rather than fail somewhere downstream.
//!
//! The JSON schema is the contract (docs/04 section 5) and this is its reader. An unknown major schema
//! version is refused, and so is an unknown FIELD, at every level of the file (R4-N38, the owner's
//! decision R4-D11). A calendar is the catalogue people outside this project write by hand, and a
//! typo in an optional field - `valid_form` for `valid_from` - used to be dropped without a word, so
//! the holiday it was meant to limit counted in every year. Presets keep ignoring fields they do not
//! read, because a preset carries fields for the window that this reader has no use for.
//!
//! Finding a calendar file and reading it is the caller's: the program looks beside itself.

use serde::Deserialize;

use crate::calc_document::date_text;
use crate::calendar_catalogue::{NameJson, NoteJson};
use crate::calendar::{
    check_day, check_easter_offset, check_month, check_moves, check_order, check_weekday_from, RuleError,
    EASTER_OFFSET_RANGE, LONGEST_MOVE,
};
use crate::catalogue_file::{
    check_declared_id, from_object, json_refusal, refuse_hidden_characters, refuse_oversized_text, CatalogueError,
    CatalogueErrorKind,
};

/// The schema field on its own, read before the rest of the file. A file written to a later version
/// has to be refused as that - read strictly first, it would be refused over whichever of its new
/// fields came first, and the reader would chase a typo that is not there.
#[derive(Deserialize)]
#[serde(expecting = "a calendar - an object with schema, id, country, weekend, observed, valid_from, law_as_of, source and holidays")]
struct SchemaDto {
    schema: String,
}

// 🔴 EVERY DTO HERE AND IN THE PRESET READER NAMES WHAT IT EXPECTS IN THE FILE'S OWN WORDS (`expecting`), or
// serde names the Rust type instead - "expected struct NameDto", in front of somebody who wrote JSON.
// A test reads both files and refuses a derive without it. The rest of serde's words: `json_refusal`.
#[derive(Deserialize)]
#[serde(
    deny_unknown_fields,
    expecting = "a calendar - an object with schema, id, country, weekend, observed, valid_from, law_as_of, source and holidays"
)]
pub(crate) struct CalendarDto {
    // Read by `SchemaDto` before this struct is. Named here so the field itself is not unknown.
    #[serde(rename = "schema")]
    _schema: String,
    // Contract fields this reader has no use for (docs/04 section 5), named so that refusing unknown
    // fields does not refuse the shipped calendars: `stability` marks the format as not yet frozen,
    // `subregion` waits for states and regions, and `name` and `note` are the calendar's title and what
    // a person has to know about it, read by [`TitleDto`] for the list of calendars.
    #[serde(default, rename = "stability")]
    _stability: Option<String>,
    #[serde(default, rename = "subregion")]
    _subregion: Option<String>,
    #[serde(default, rename = "name")]
    _name: Option<NameDto>,
    #[serde(default, rename = "note")]
    _note: Option<NoteDto>,
    id: String,
    country: String,
    weekend: Vec<String>,
    observed: String,
    // The years the calendar answers for and the day its holidays were checked against the law, both
    // required (R4-S20, docs/04 section 5): a file without them would answer for every year the
    // calculator computes, which is how Poland's Constitution Day came out a day off in 1985.
    valid_from: i64,
    law_as_of: String,
    // Where the range, the weekend and the observance come from. Each holiday carries its own.
    #[serde(rename = "source")]
    _source: String,
    holidays: Vec<HolidayDto>,
}

/// The earliest `valid_from` a calendar may declare: the first full year of the Gregorian calendar.
/// Every rule here is Gregorian - Easter by Meeus included - so a year before it would be answered
/// with a calendar nobody kept.
pub(crate) const FIRST_GREGORIAN_YEAR: i64 = 1583;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, expecting = "a holiday - an object with id, name, rule and source")]
pub(crate) struct HolidayDto {
    id: String,
    name: NameDto,
    rule: RuleDto,
    #[serde(default)]
    valid_from: Option<i64>,
    #[serde(default)]
    valid_to: Option<i64>,
    #[serde(default)]
    every_years: Option<u32>,
    #[serde(default)]
    not_in_years: Option<Vec<i64>>,
    source: String,
}

// The languages of a name are the languages of the program, each a field of its own, so a slip in one
// (`ply`) is an unknown field like any other rather than a language nobody speaks.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, expecting = "a name - an object with en and local, and pl for the name in Polish")]
pub(crate) struct NameDto {
    en: String,
    local: String,
    #[serde(default)]
    pl: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, expecting = "a note - an object with en, and pl for the note in Polish")]
pub(crate) struct NoteDto {
    en: String,
    #[serde(default)]
    pl: Option<String>,
}

/// The days a fixed date moves by, one optional number for each weekday it can fall on.
#[derive(Deserialize)]
#[serde(
    deny_unknown_fields,
    expecting = "the moves of a date - an object with a number of days for a weekday, like \"sunday\": -1"
)]
pub(crate) struct MovesDto {
    #[serde(default)]
    sunday: i32,
    #[serde(default)]
    monday: i32,
    #[serde(default)]
    tuesday: i32,
    #[serde(default)]
    wednesday: i32,
    #[serde(default)]
    thursday: i32,
    #[serde(default)]
    friday: i32,
    #[serde(default)]
    saturday: i32,
}

impl MovesDto {
    /// By weekday, 0 = Sunday .. 6 = Saturday, the way the engine counts them.
    fn by_weekday(&self) -> [i32; 7] {
        [self.sunday, self.monday, self.tuesday, self.wednesday, self.thursday, self.friday, self.saturday]
    }
}

// `deny_unknown_fields` on an internally tagged enum was measured with this build's serde before it
// was relied on: a stray field in any rule is refused, the `type` tag itself is not, and it does not
// matter where in the object the tag stands.
#[derive(Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    deny_unknown_fields,
    expecting = "a rule - an object with type (fixed, nth_weekday, weekday_on_or_after or easter_offset) and its fields"
)]
pub(crate) enum RuleDto {
    Fixed {
        month: u32,
        day: u32,
        #[serde(default)]
        move_if: Option<MovesDto>,
    },
    NthWeekday { month: u32, weekday: String, order: i32 },
    WeekdayOnOrAfter { month: u32, day: u32, weekday: String },
    EasterOffset { offset: i32 },
}

/// Map a weekday name to a Sunday-based index 0..=6.
pub(crate) fn weekday_index(name: &str) -> Result<u32, String> {
    Ok(match name.to_ascii_lowercase().as_str() {
        "sunday" => 0,
        "monday" => 1,
        "tuesday" => 2,
        "wednesday" => 3,
        "thursday" => 4,
        "friday" => 5,
        "saturday" => 6,
        other => return Err(format!("unknown weekday '{other}' - write a day name, Monday to Sunday")),
    })
}

pub(crate) fn observed_from(s: &str) -> Result<crate::calendar::Observed, String> {
    use crate::calendar::Observed;
    Ok(match s {
        "none" => Observed::None,
        "sat_to_fri_sun_to_mon" => Observed::SatToFriSunToMon,
        "sun_to_mon" => Observed::SunToMon,
        "weekend_to_mon" => Observed::WeekendToMon,
        other => return Err(format!("unknown observed rule '{other}'")),
    })
}

/// Validate and map one holiday rule. The engine trusts its inputs, and a calendar is a data file from
/// outside the build - the one documented extension point of this tool - so an out-of-range field must be
/// refused HERE, naming the field. Left unchecked it does not fail, which is worse: `days_from_civil`
/// happily rolls month 13 into the next January and day 40 into the following month, so the calendar
/// silently marks the wrong dates as holidays and every business-day answer built on it is quietly wrong.
pub(crate) fn rule_from(id: &str, dto: RuleDto) -> Result<crate::calendar::HolidayRule, String> {
    use crate::calendar::HolidayRule;
    Ok(match dto {
        RuleDto::Fixed { month, day, move_if: Some(moves) } => {
            let moves = moves.by_weekday();
            check_moves(month, day, &moves).map_err(|e| rule_refusal(id, e))?;
            HolidayRule::FixedMoved { month, day, moves }
        }
        RuleDto::Fixed { month, day, move_if: None } => {
            // The month's longest length in ANY year, not a flat 1..=31. Two different things look
            // alike here and only one of them is legal. February 29 is a rule a calendar may
            // legitimately name - the engine answers "not this year" in a common year (R2-N7) - so
            // the bound has to let it through. April 31 is a day that exists in no year at all, so
            // it is a typo, and the engine would answer "not this year" for EVERY year: a holiday
            // silently absent forever. Refused here, naming the month's real length, because a
            // calendar is a data file from outside the build.
            check_day(month, day).map_err(|e| rule_refusal(id, e))?;
            HolidayRule::Fixed { month, day }
        }
        RuleDto::NthWeekday { month, weekday, order } => {
            check_month(month).map_err(|e| rule_refusal(id, e))?;
            // -1 = "the last such weekday in the month" - 1..=5 counts from the start. A fifth exists
            // only in some months, and the engine now answers "this holiday does not fall in that
            // year" rather than borrowing a day from the next month - which is what it actually did
            // while this comment claimed otherwise (R2-N4). Anything outside the range would walk
            // past the end for every month, so it stays a load error.
            check_order(order).map_err(|e| rule_refusal(id, e))?;
            // Named like every other rule field: in a file of many holidays, a bare "unknown weekday"
            // left the author to find which one.
            let weekday = weekday_index(&weekday).map_err(|e| format!("holiday '{id}': {e}"))?;
            HolidayRule::NthWeekday { month, weekday, order }
        }
        RuleDto::WeekdayOnOrAfter { month, day, weekday } => {
            let weekday = weekday_index(&weekday).map_err(|e| format!("holiday '{id}': {e}"))?;
            check_weekday_from(month, day, weekday).map_err(|e| rule_refusal(id, e))?;
            HolidayRule::WeekdayOnOrAfter { month, day, weekday }
        }
        RuleDto::EasterOffset { offset } => {
            // Kept inside the year of its own Easter (R4-N39, the owner's decision R4-D12). Easter
            // falls between 22 March, day 81 of a common year, and 25 April, day 115 (116 in a leap
            // year), so -80 is 1 January at the earliest and +250 is 31 December at the latest, in
            // every year. The bound used to be a year either side, and a holiday pushed into the
            // neighbouring year was a day the engine described two ways at once: `holiday_on` looks
            // for it in the date's own year and finds nothing, while the day-off cache looks a year
            // either side and finds it, so a report called one day "not a holiday" and "a holiday
            // shifted here from a weekend". Real observances sit well inside (Corpus Christi is +60).
            check_easter_offset(offset).map_err(|e| rule_refusal(id, e))?;
            HolidayRule::EasterOffset { offset }
        }
    })
}

/// The loader's sentence for a rule field outside the dates a year has, naming the holiday and the field.
/// The bounds are the engine's (`crate::calendar::RuleError`, R5-A11), the words are the loader's.
fn rule_refusal(id: &str, e: RuleError) -> String {
    match e {
        RuleError::Month(month) => format!("holiday '{id}': month {month} out of range (1..=12)"),
        RuleError::Day { month, day, longest } => {
            format!("holiday '{id}': day {day} out of range for month {month} (1..={longest})")
        }
        RuleError::Order(order) => format!("holiday '{id}': order {order} out of range (-1 for last, or 1..=5)"),
        // A file names its weekday as a word, read by `weekday_index`, so no file reaches this one.
        RuleError::Weekday(weekday) => format!("holiday '{id}': weekday {weekday} out of range (0..=6)"),
        RuleError::EasterOffset(offset) => format!(
            "holiday '{id}': easter offset {offset} out of range ({}..={} days, which keeps the holiday in the year of its Easter)",
            EASTER_OFFSET_RANGE.start(),
            EASTER_OFFSET_RANGE.end()
        ),
        RuleError::Move(by) => format!(
            "holiday '{id}': a move of {by} days in 'move_if' is out of range (-{LONGEST_MOVE}..={LONGEST_MOVE}, less than a week)"
        ),
        RuleError::NoMove => format!("holiday '{id}': 'move_if' moves the day by 0 whatever the weekday - leave it out"),
        RuleError::LeavesYear { month, day } => {
            format!("holiday '{id}': from month {month}, day {day}, the rule can give a day of another year")
        }
    }
}

/// How often a holiday comes round and the years it was left out of, each a thing the engine then only has
/// to look up. Every refusal here is a slip that would drop or keep a holiday without a word.
fn years_from(h: &HolidayDto, first_year: i64) -> Result<(Option<u32>, Vec<i64>), String> {
    if let Some(n) = h.every_years {
        if n < 2 {
            return Err(format!("holiday '{}': every_years is {n} - leave it out for a holiday kept every year", h.id));
        }
        if h.valid_from.is_none() {
            return Err(format!("holiday '{}': every_years needs valid_from, the year it is counted from", h.id));
        }
    }
    let mut left_out = h.not_in_years.clone().unwrap_or_default();
    left_out.sort_unstable();
    if let Some(twice) = left_out.windows(2).find(|pair| pair[0] == pair[1]) {
        return Err(format!("holiday '{}': not_in_years names {} twice", h.id, twice[0]));
    }
    // A year the holiday is not kept in anyway is a year typed wrong, and the one meant would still count.
    let from = h.valid_from.unwrap_or(first_year).max(first_year);
    let outside = |year: &&i64| **year < from || h.valid_to.is_some_and(|to| **year > to);
    if let Some(year) = left_out.iter().find(outside) {
        return Err(format!("holiday '{}': not_in_years names {year}, a year it is not kept in", h.id));
    }
    Ok((h.every_years, left_out))
}

/// What a person knows a calendar by and has to know before picking it, and counting has no use for. The
/// calendar catalogue lists it (`chrono calendars`, R5-D50). A file may leave the name and the note out
/// (docs/04 section 5), and a surface then shows the id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CalendarTitle {
    pub(crate) country: String,
    pub(crate) name: Option<NameJson>,
    pub(crate) note: Option<NoteJson>,
    pub(crate) valid_from: i64,
    pub(crate) law_as_of: String,
    pub(crate) fresh_until: String,
}

// The title, read from a text the strict reader has already accepted, so this one names its own fields
// and nothing else - every other word of the file has been judged by `CalendarDto`.
#[derive(Deserialize)]
#[serde(expecting = "a calendar - an object with schema, id, country, weekend, observed, valid_from, law_as_of, source and holidays")]
struct TitleDto {
    country: String,
    #[serde(default)]
    name: Option<NameDto>,
    #[serde(default)]
    note: Option<NoteDto>,
    valid_from: i64,
    law_as_of: String,
}

/// The title of a calendar, from the text of a file [`calendar_from_text`] has accepted. The strict reader
/// judges the file and this reads its title fields, so a caller that checks the file first gives a
/// calendar a title exactly when it can be counted in.
pub(crate) fn calendar_title(text: &str) -> Result<CalendarTitle, CatalogueError> {
    let title: TitleDto = from_object(text).map_err(json_fault)?;
    let law = law_as_of_from(&title.law_as_of).map_err(|e| CatalogueError::new(CatalogueErrorKind::Invalid, e))?;
    Ok(CalendarTitle {
        country: title.country,
        name: title.name.map(|name| NameJson { en: name.en, local: name.local, pl: name.pl }),
        note: title.note.map(|note| NoteJson { en: note.en, pl: note.pl }),
        valid_from: title.valid_from,
        fresh_until: date_text(&crate::calendar::fresh_until(&law)),
        law_as_of: title.law_as_of,
    })
}

/// Read and check a calendar file from its text, found by the id `id` - the one way a calendar file is
/// read: `--calendar` reads it so once it has found the file, and the calendar catalogue reads every
/// file it lists so, which keeps a calendar listed exactly when `--calendar` counts in it. `file` is how
/// a refusal names the file - its path, for a file read from disk.
pub fn read_calendar(
    text: &str,
    id: &str,
    file: impl std::fmt::Display,
) -> Result<crate::calendar::Calendar, CatalogueError> {
    let calendar = calendar_from_text(text).map_err(|e| e.in_file(&file))?;
    check_declared_id("calendar", &file, &calendar.id, id)?;
    Ok(calendar)
}

/// A calendar text serde could not read as a calendar, refused in the words of its author.
fn json_fault(error: serde_json::Error) -> CatalogueError {
    CatalogueError::new(CatalogueErrorKind::Json, json_refusal("calendar", &error))
}

/// The largest number of holidays a calendar may declare - see the note where it is enforced. The
/// shipped calendars hold about fourteen, so this is two orders of magnitude of room.
pub(crate) const MAX_HOLIDAYS: usize = 2000;

/// Parse and validate a calendar from its JSON text, mapping the `chronomock.calendar/1` schema to the
/// engine's types. Separated from the on-disk lookup (symmetry with `parse_preset`) so the shipped
/// calendars can be golden-tested against the real engine without the file-resolution step.
pub fn calendar_from_text(text: &str) -> Result<crate::calendar::Calendar, CatalogueError> {
    refuse_oversized_text("calendar", text)?;
    refuse_hidden_characters("calendar", text)?;
    let schema: SchemaDto = from_object(text).map_err(json_fault)?;
    // An unknown major schema version is refused, not half-understood (docs/04 section 3.1).
    if schema.schema != "chronomock.calendar/1" {
        return Err(CatalogueError::new(
            CatalogueErrorKind::Schema,
            format!("unsupported calendar schema '{}' (this build reads chronomock.calendar/1)", schema.schema),
        ));
    }
    let dto: CalendarDto = from_object(text).map_err(json_fault)?;
    calendar_from_dto(dto).map_err(|e| CatalogueError::new(CatalogueErrorKind::Invalid, e))
}

/// The values of a calendar file that has the shape of one, each refusal naming the field it is about.
fn calendar_from_dto(dto: CalendarDto) -> Result<crate::calendar::Calendar, String> {
    let mut weekend = dto.weekend.iter().map(|w| weekday_index(w)).collect::<Result<Vec<_>, _>>()?;
    // Duplicates are harmless to the engine (membership is a contains) but they hide a typo, and
    // they make the count below meaningless - so fold them away before counting.
    weekend.sort_unstable();
    weekend.dedup();
    // A holiday list has to stay a list of holidays. The cost of deciding "is this a business day" is
    // the number of holidays in force times three years, and a business-day WALK pays it again every
    // time it crosses a year - so the two multiply. Measured on this machine: 20 000 holidays and a
    // +200000bd walk took 4.6 s in release and 1 min 55 s in debug, against 0.47 s for the same walk
    // on a shipped calendar. The GUI's calc timeout would cut that off with a message, and the CLI has
    // no such ceiling. A number no real calendar approaches (the shipped ones hold about fourteen) is
    // cheap to refuse here, where the author can see it.
    if dto.holidays.len() > MAX_HOLIDAYS {
        return Err(format!(
            "calendar lists {} holidays, past the limit of {MAX_HOLIDAYS} this build reads",
            dto.holidays.len()
        ));
    }
    // A week with no working day leaves "+1 business day" with nothing to land on. The engine now
    // bounds its walk instead of hanging (S-1), but a file this broken should never reach it: say
    // which field is wrong, here, where the author can fix it.
    if weekend.len() >= 7 {
        return Err(
            "calendar 'weekend' lists all seven days - no business day would ever exist".to_string()
        );
    }
    // `observed` and `weekend` have to describe the SAME weekend. The engine's observance rules match
    // Saturday and Sunday by name - their variant names say so (`sun_to_mon`) - while `weekend` is a
    // free list of days. A file combining a Friday-Saturday weekend with a shift rule therefore
    // loaded cleanly and then did two wrong things quietly: a Friday holiday stayed put (the rule
    // never saw it) and a Sunday holiday moved to Monday although Sunday is a working day there. Both
    // come out as a wrong payment date with no message anywhere (R2-N8).
    //
    // Refused here rather than generalised in the engine. Generalising means new variant names - the
    // existing ones are ABOUT Saturday and Sunday, and reusing `weekend_to_mon` for a weekend that
    // ends on Saturday would produce a Sunday while the name promises Monday, which misleads worse
    // than the missing feature does. That wants a real market to define it, not a guess. A calendar
    // with a different weekend can still ship today with `"observed": "none"`.
    let observed = observed_from(&dto.observed)?;
    if observed != crate::calendar::Observed::None && weekend != [0, 6] {
        return Err(format!(
            "calendar 'observed' is '{}', which is defined for a Saturday-Sunday weekend, but 'weekend' is {:?} - use \"observed\": \"none\" until an observance rule exists for that weekend",
            dto.observed, dto.weekend
        ));
    }
    let law_as_of = law_as_of_from(&dto.law_as_of)?;
    // The range has to be one this engine can keep and one the check could have looked at: a first year
    // after the day the list was checked would claim rules nobody has read yet.
    if dto.valid_from < FIRST_GREGORIAN_YEAR || dto.valid_from > law_as_of.year {
        return Err(format!(
            "calendar 'valid_from' is {}, outside {FIRST_GREGORIAN_YEAR}..={} (the Gregorian calendar up to the year of 'law_as_of')",
            dto.valid_from, law_as_of.year
        ));
    }

    // A set, because a list made this check quadratic: 2.3 ms of the 3.4 ms a 2 000-holiday file took
    // to load, paid on every calculation the window runs with it (R5-WY2).
    let mut seen_ids: std::collections::HashSet<String> = std::collections::HashSet::with_capacity(dto.holidays.len());
    let holidays = dto
        .holidays
        .into_iter()
        .map(|h| {
            // A duplicate id makes the audit ambiguous - `holiday_on` names one of them and the reader
            // cannot tell which. Cheap to catch, impossible to diagnose later.
            if seen_ids.contains(&h.id) {
                return Err(format!("duplicate holiday id '{}'", h.id));
            }

            // An inverted window silently means "never a holiday", which reads as a missing entry
            // rather than as the mistake it is.
            if let (Some(from), Some(to)) = (h.valid_from, h.valid_to)
                && from > to {
                    return Err(format!(
                        "holiday '{}': valid_from {from} is after valid_to {to}",
                        h.id
                    ));
                }
            // A holiday that ended before the calendar's first year can never apply - a typo in a year,
            // or a range that was meant to reach further back and does not.
            if let Some(to) = h.valid_to
                && to < dto.valid_from {
                    return Err(format!(
                        "holiday '{}': valid_to {to} is before the calendar's valid_from {}, so it never applies",
                        h.id, dto.valid_from
                    ));
                }

            seen_ids.insert(h.id.clone());
            let (every_years, not_in_years) = years_from(&h, dto.valid_from)?;
            let rule = rule_from(&h.id, h.rule)?;
            Ok(crate::calendar::Holiday {
                id: h.id,
                name_en: h.name.en,
                name_local: h.name.local,
                name_pl: h.name.pl,
                rule,
                valid_from: h.valid_from,
                valid_to: h.valid_to,
                every_years,
                not_in_years,
                source: h.source,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(crate::calendar::Calendar {
        id: dto.id,
        country: dto.country,
        weekend,
        observed,
        valid_from: Some(dto.valid_from),
        law_as_of: Some(law_as_of),
        holidays,
    })
}

/// The calendar's `law_as_of`, a plain `YYYY-MM-DD` that names a real day, read through the same
/// civil-date parser as every other date here. The shape is checked first, because the parser takes any
/// run of digits in each field: `02026-1-01` and `2026-01-010` would read as real days.
fn law_as_of_from(text: &str) -> Result<crate::calc::CivilDateTime, String> {
    let refuse = || format!("calendar 'law_as_of' is '{text}', not a date written YYYY-MM-DD");
    let shaped = text.len() == 10
        && text.bytes().enumerate().all(|(i, c)| if i == 4 || i == 7 { c == b'-' } else { c.is_ascii_digit() });
    if !shaped {
        return Err(refuse());
    }
    crate::calc::parse_civil_datetime(&format!("{text}T00:00:00")).map_err(|_| refuse())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::read_data;

    /// S-1, first line. Calendars are the one catalogue outsiders are invited to write, so a file
    /// that makes "next business day" unanswerable has to be refused where its author can see it -
    /// not walked into by the engine. Duplicated weekend days are folded first, so the check counts
    /// distinct days and a repeated "saturday" is not mistaken for a full week.
    /// A holiday list has to stay a list of holidays.
    ///
    /// The cost of "is this a business day" is the number of holidays in force times three years, and a
    /// business-day walk pays it again on every year boundary it crosses - so the two multiply.
    /// Measured on this machine: 20 000 holidays and `+200000bd` took 4.6 s in release and 1 min 55 s
    /// in debug, against 0.47 s for the same walk on a shipped calendar. The GUI's calc timeout cuts
    /// that off with a message and the CLI has no such ceiling, so the refusal belongs here, where the
    /// file's author can see it. The shipped calendars hold about fourteen.
    #[test]
    fn a_calendar_with_an_implausible_number_of_holidays_is_refused() {
        let holiday = |i: usize| {
            format!(
                r#"{{"id":"h{i}","name":{{"en":"H","local":"H"}},"rule":{{"type":"easter_offset","offset":1}},"source":"probe"}}"#
            )
        };
        let with_holidays = |n: usize| {
            let list: Vec<String> = (0..n).map(holiday).collect();
            format!(
                r#"{{"schema":"chronomock.calendar/1","id":"probe","country":"XX","weekend":["saturday","sunday"],"observed":"none","valid_from":2000,"law_as_of":"2026-01-01","source":"t","holidays":[{}]}}"#,
                list.join(",")
            )
        };

        let err = calendar_from_text(&with_holidays(MAX_HOLIDAYS + 1))
            .expect_err("past the limit this build reads").to_string();
        assert!(err.contains("past the limit"), "the message names the limit, got: {err}");
        assert!(err.contains(&MAX_HOLIDAYS.to_string()), "and the number, got: {err}");

        // At the limit is fine - the bound is a ceiling on the implausible, not on the large.
        assert!(calendar_from_text(&with_holidays(MAX_HOLIDAYS)).is_ok());
    }

    /// A text or a key holding a character that does not show as itself is refused before anything
    /// else reads the file, by its place in the file and its code point (R5-B1). The characters go
    /// into the JSON as escapes, the way a shared file carries them, built at run time so this source
    /// holds none of them.
    #[test]
    fn a_calendar_text_or_key_with_a_hidden_character_is_refused_by_its_place() {
        let escape = |code: u32| format!("\\u{code:04x}");
        let calendar = |local: &str, extra: &str| {
            format!(
                r#"{{"schema":"chronomock.calendar/1","id":"probe","country":"XX","weekend":["saturday","sunday"],"observed":"none","valid_from":2000,"law_as_of":"2026-01-01","source":"t"{extra},"holidays":[{{"id":"h","name":{{"en":"H","local":"{local}"}},"rule":{{"type":"easter_offset","offset":1}},"source":"probe"}}]}}"#
            )
        };
        assert!(calendar_from_text(&calendar("Wielkanoc", "")).is_ok(), "a plain name passes");

        let err = calendar_from_text(&calendar(&format!("Wielka{}noc", escape(0x202E)), "")).unwrap_err().to_string();
        assert!(
            err.contains("the text in `holidays[0].name.local`") && err.contains("U+202E") && err.contains("character 7"),
            "{err}"
        );
        assert!(err.contains("Remove it, or retype the text"), "says what to do: {err}");
        // The measured attack: a carriage return and an erase-line sequence.
        let err = calendar_from_text(&calendar(&format!("ok{}{}[2K", escape(0x0D), escape(0x1B)), "")).unwrap_err().to_string();
        assert!(err.contains("U+000D"), "{err}");
        // A key too, because serde quotes an unknown field by its name.
        let err = calendar_from_text(&calendar("H", &format!(r#","x{}":1"#, escape(0x200B)))).unwrap_err().to_string();
        assert!(err.contains("a key at the top level") && err.contains("U+200B"), "{err}");
    }

    /// Each family of refusal says which kind of fault it is, so a program reading calendars it did not
    /// write can tell a file it could fix from one to leave out. One file per family, each with that one
    /// fault, so a refusal filed under the wrong kind is red here rather than in somebody's error handling.
    #[test]
    fn each_refusal_of_a_calendar_file_says_which_kind_of_fault_it_is() {
        use crate::catalogue_file::{CatalogueErrorKind as Kind, MAX_CATALOGUE_BYTES};
        let pl = read_data("calendars/pl.json");
        assert!(read_calendar(&pl, "pl", "pl.json").is_ok(), "the file the cases change reads as it is");
        let changed = |from: &str, to: &str| {
            assert!(pl.contains(from), "pl.json no longer holds {from:?}");
            pl.replacen(from, to, 1)
        };
        let cases = [
            ("too large", " ".repeat(MAX_CATALOGUE_BYTES + 1), "pl", Kind::TooLarge),
            ("hidden", changed(r#""country""#, &format!(r#""country{}""#, "\\u200b")), "pl", Kind::HiddenCharacter),
            ("not json", "{ not json".to_string(), "pl", Kind::Json),
            ("a list", "[]".to_string(), "pl", Kind::Json),
            ("unknown field", changed(r#""country""#, r#""contry""#), "pl", Kind::Json),
            ("later schema", changed("chronomock.calendar/1", "chronomock.calendar/2"), "pl", Kind::Schema),
            ("another id", pl.clone(), "other", Kind::IdMismatch),
            ("bad weekend", changed(r#""saturday""#, r#""funday""#), "pl", Kind::Invalid),
        ];
        for (what, text, id, kind) in cases {
            let err = read_calendar(&text, id, "pl.json").expect_err(what);
            assert_eq!(err.kind(), kind, "{what}: {err}");
            assert_eq!(err.to_string(), err.message(), "{what}: the sentence is the message");
        }
        // The file's name joins the sentence, and the kind stays what it was.
        let err = read_calendar(&changed(r#""saturday""#, r#""funday""#), "pl", "pl.json").unwrap_err();
        assert!(err.message().ends_with(" (in pl.json)"), "{err}");
    }

    /// R2-N8: `weekend` and `observed` must describe the same weekend. A Friday-Saturday weekend with
    /// a shift rule used to load and then be wrong twice over, silently - which is the one thing a
    /// calendar file must never do, since calendars are written by people outside this build.
    #[test]
    fn an_observance_rule_with_a_foreign_weekend_is_refused() {
        let cal = |weekend: &str, observed: &str| {
            format!(
                r#"{{"schema":"chronomock.calendar/1","id":"x","country":"XX","weekend":{weekend},
                "observed":"{observed}","valid_from":2000,"law_as_of":"2026-01-01","source":"t","holidays":[]}}"#
            )
        };

        for observed in ["sat_to_fri_sun_to_mon", "sun_to_mon", "weekend_to_mon"] {
            let err = calendar_from_text(&cal(r#"["friday","saturday"]"#, observed))
                .expect_err("a foreign weekend with an observance rule must be refused").to_string();
            assert!(err.contains("observed"), "the message must name the field: {err}");
            assert!(err.contains(observed), "the message must name the rule: {err}");
            assert!(err.contains("none"), "the message must say what to do instead: {err}");
        }

        // The same weekend with no observance rule is fine - this refuses a COMBINATION, and does not
        // ban weekends the project has not shipped a calendar for.
        calendar_from_text(&cal(r#"["friday","saturday"]"#, "none")).expect("a foreign weekend alone loads");
        // And the Saturday-Sunday weekend keeps every rule, in any listed order.
        for observed in ["sat_to_fri_sun_to_mon", "sun_to_mon", "weekend_to_mon", "none"] {
            calendar_from_text(&cal(r#"["sunday","saturday"]"#, observed))
                .unwrap_or_else(|e| panic!("{observed} on a Sat-Sun weekend must load: {e}"));
        }
    }

    #[test]
    fn calendar_with_every_day_as_weekend_is_refused() {
        let all_week = r#"{"schema":"chronomock.calendar/1","id":"x","country":"XX",
            "weekend":["monday","tuesday","wednesday","thursday","friday","saturday","sunday"],
            "observed":"none","valid_from":2000,"law_as_of":"2026-01-01","source":"t","holidays":[]}"#;
        let err = calendar_from_text(all_week).expect_err("a week with no working day is refused").to_string();
        assert!(err.contains("weekend"), "the message must name the field: {err}");

        // Duplicates alone are not an error - they fold, and the calendar still works.
        let dupes = r#"{"schema":"chronomock.calendar/1","id":"x","country":"XX",
            "weekend":["saturday","saturday","sunday"],"observed":"none","valid_from":2000,"law_as_of":"2026-01-01","source":"t","holidays":[]}"#;
        let cal = calendar_from_text(dupes).expect("duplicate weekend days fold");
        assert_eq!(cal.weekend.len(), 2);
    }

    /// S-17. Every rule field is refused out of range, naming the holiday and the field. Unchecked,
    /// none of these fail loudly - the civil-date maths rolls month 13 into January and day 40 into the
    /// next month, so the calendar quietly marks the WRONG dates and every business-day answer built on
    /// it is wrong with it. Calendars are the documented third-party extension point, so this is the
    /// place where a broken file has to stop.
    #[test]
    fn calendar_rules_out_of_range_are_refused_with_the_field_named() {
        let cal = |rule: &str| {
            format!(
                r#"{{"schema":"chronomock.calendar/1","id":"x","country":"XX","weekend":["saturday","sunday"],
                "observed":"none","valid_from":2000,"law_as_of":"2026-01-01","source":"t","holidays":[{{"id":"bad","name":{{"en":"B","local":"B"}},
                "rule":{rule},"source":"test"}}]}}"#
            )
        };

        for (rule, needle) in [
            (r#"{"type":"fixed","month":13,"day":1}"#, "month 13"),
            (r#"{"type":"fixed","month":1,"day":40}"#, "day 40"),
            // A day that exists in NO year is a typo, not a leap-year rule (R2-N7). The engine would
            // answer "not this year" for every year, so the holiday would be silently absent forever -
            // refused here instead, and the message names the month's real length.
            (r#"{"type":"fixed","month":4,"day":31}"#, "day 31"),
            (r#"{"type":"fixed","month":2,"day":30}"#, "day 30"),
            (r#"{"type":"nth_weekday","month":1,"weekday":"monday","order":9}"#, "order 9"),
            (r#"{"type":"nth_weekday","month":0,"weekday":"monday","order":1}"#, "month 0"),
            (r#"{"type":"nth_weekday","month":1,"weekday":"funday","order":1}"#, "unknown weekday 'funday' - write a day name"),
            (r#"{"type":"easter_offset","offset":5000}"#, "5000"),
            // R4-N39: one day past either end already leaves the year of its Easter in some year.
            (r#"{"type":"easter_offset","offset":-81}"#, "-81"),
            (r#"{"type":"easter_offset","offset":251}"#, "251"),
            (r#"{"type":"fixed","month":4,"day":27,"move_if":{"sunday":7}}"#, "a move of 7 days"),
            (r#"{"type":"fixed","month":4,"day":27,"move_if":{}}"#, "moves the day by 0 whatever the weekday"),
            (r#"{"type":"fixed","month":12,"day":31,"move_if":{"sunday":1}}"#, "month 12, day 31, the rule can give a day of another year"),
            (r#"{"type":"fixed","month":4,"day":31,"move_if":{"sunday":-1}}"#, "day 31"),
            (r#"{"type":"weekday_on_or_after","month":12,"day":26,"weekday":"monday"}"#, "month 12, day 26, the rule can give"),
            (r#"{"type":"weekday_on_or_after","month":6,"day":31,"weekday":"monday"}"#, "day 31"),
            (r#"{"type":"weekday_on_or_after","month":6,"day":20,"weekday":"Midsummer"}"#, "unknown weekday 'midsummer'"),
        ] {
            let err = calendar_from_text(&cal(rule)).expect_err("out of range must be refused").to_string();
            assert!(err.contains("bad"), "the message must name the holiday: {err}");
            assert!(err.contains(needle), "the message must name the value: {err}");
        }

        // The legitimate neighbours of those bounds still parse. February 29 is the one that matters:
        // it is impossible in most years and legal in the schema, so the bound is the month's longest
        // length in any year, never the length of some particular year.
        for rule in [
            r#"{"type":"fixed","month":2,"day":29}"#,
            r#"{"type":"fixed","month":4,"day":30}"#,
            r#"{"type":"fixed","month":1,"day":31}"#,
            r#"{"type":"nth_weekday","month":12,"weekday":"monday","order":-1}"#,
            r#"{"type":"nth_weekday","month":5,"weekday":"monday","order":5}"#,
            r#"{"type":"easter_offset","offset":60}"#,
            r#"{"type":"easter_offset","offset":-80}"#,
            r#"{"type":"easter_offset","offset":250}"#,
            r#"{"type":"fixed","month":4,"day":27,"move_if":{"sunday":-1}}"#,
            r#"{"type":"fixed","month":1,"day":1,"move_if":{"sunday":1,"saturday":6}}"#,
            r#"{"type":"weekday_on_or_after","month":12,"day":25,"weekday":"Monday"}"#,
        ] {
            calendar_from_text(&cal(rule)).unwrap_or_else(|e| panic!("{rule} should parse: {e}"));
        }
    }

    /// How often a holiday comes round and the years it was left out of: each slip that would keep or drop
    /// it without a word is refused by its name, and what is right arrives in the engine as written, the
    /// years in order.
    #[test]
    fn the_years_of_a_holiday_are_checked_against_each_other() {
        let cal = |years: &str| {
            format!(
                r#"{{"schema":"chronomock.calendar/1","id":"x","country":"XX","weekend":["saturday","sunday"],
                "observed":"none","valid_from":2000,"law_as_of":"2026-01-01","source":"t","holidays":[{{"id":"h","name":{{"en":"H","local":"H"}},
                "rule":{{"type":"fixed","month":7,"day":1}},"source":"t",{years}}}]}}"#
            )
        };
        for (years, said) in [
            (r#""every_years":6"#, "every_years needs valid_from"),
            (r#""every_years":1,"valid_from":2024"#, "every_years is 1 - leave it out"),
            (r#""every_years":0,"valid_from":2024"#, "every_years is 0 - leave it out"),
            (r#""not_in_years":[2002,2012,2002]"#, "not_in_years names 2002 twice"),
            (r#""not_in_years":[1999]"#, "not_in_years names 1999, a year it is not kept in"),
            (r#""not_in_years":[2009],"valid_from":2010"#, "names 2009, a year it is not kept in"),
            (r#""not_in_years":[2021],"valid_to":2020"#, "names 2021, a year it is not kept in"),
        ] {
            let err = calendar_from_text(&cal(years)).expect_err(years).to_string();
            assert!(err.contains("holiday 'h'") && err.contains(said), "{years}: {err}");
        }
        let read = calendar_from_text(&cal(r#""every_years":6,"valid_from":2024,"not_in_years":[2036,2030]"#)).expect("reads");
        assert_eq!((read.holidays[0].every_years, read.holidays[0].not_in_years.as_slice()), (Some(6), &[2030, 2036][..]));
        // The first possible year is even, and the turns counted from it stay the even years.
        let far = calendar_from_text(&cal(&format!(r#""every_years":2,"valid_from":{}"#, i64::MIN))).expect("reads");
        let kept = |year: i64| {
            let first_of_july = crate::calc::CivilDateTime { year, month: 7, day: 1, hour: 0, minute: 0, second: 0 };
            crate::calendar::holiday_on(&first_of_july, &far).is_some()
        };
        assert_eq!([2025, 2026, 2027, 2028].map(kept), [false, true, false, true]);
    }

    /// R4-N38, the owner's decision R4-D11: a field this reader does not know is refused, at every
    /// level of the file, and the message names it. `valid_form` for `valid_from` used to load, and the
    /// holiday meant to start in 2030 counted in every year.
    #[test]
    fn an_unknown_field_is_refused_at_every_level_and_named() {
        let cal = |root: &str, holiday: &str, name: &str, rule: &str| {
            format!(
                r#"{{"schema":"chronomock.calendar/1","id":"x","country":"XX","weekend":["saturday","sunday"],
                "observed":"none"{root},"valid_from":2000,"law_as_of":"2026-01-01","source":"t","holidays":[{{"id":"h","name":{{"en":"H","local":"H"{name}}},
                "rule":{{"type":"fixed","month":7,"day":1{rule}}},"source":"t"{holiday}}}]}}"#
            )
        };
        for (text, field) in [
            (cal(r#","obsreved":"none""#, "", "", ""), "obsreved"),
            (cal("", r#","valid_form":2030"#, "", ""), "valid_form"),
            (cal("", "", r#","ply":"H""#, ""), "ply"),
            (cal("", "", "", r#","dya":2"#), "dya"),
            (cal("", "", "", r#","move_if":{"sonntag":1}"#), "sonntag"),
            (cal(r#","note":{"en":"N","local":"N"}"#, "", "", ""), "local"),
        ] {
            let err = calendar_from_text(&text).expect_err("an unknown field is refused").to_string();
            assert!(err.contains("unknown field"), "the message says what is wrong: {err}");
            assert!(err.contains(&format!("`{field}`")), "and names the field: {err}");
        }
        // The calendar's own title is checked too - a typo there is as much a typo as anywhere else.
        let titled = cal(r#","name":{"en":"X","local":"X","loacl":"X"}"#, "", "", "");
        assert!(calendar_from_text(&titled).expect_err("a typo in the title").to_string().contains("`loacl`"));

        // The contract's own fields are not unknown, even though this reader does not use them.
        let contract = cal(
            r#","stability":"unstable","subregion":null,"name":{"en":"X","local":"X","pl":"X"},"note":{"en":"N","pl":"N"}"#,
            r#","every_years":2,"valid_from":2000,"not_in_years":[]"#,
            r#","pl":"H""#,
            r#","move_if":{"sunday":1}"#,
        );
        calendar_from_text(&contract).expect("the contract's fields load");
        calendar_from_text(&cal("", "", "", "")).expect("and a file without them loads as before");
    }

    /// PR A finding (g), the calendar half: a wrong JSON type anywhere in a calendar - the catalogue
    /// people outside the project are invited to write - is refused in the file's own words, place first.
    /// Measured before the fix: five positions named a Rust type (`SchemaDto`, `NameDto` twice,
    /// `HolidayDto`, "internally tagged enum RuleDto"), two said "i64" or "u32", two "map" or "sequence".
    #[test]
    fn a_wrong_type_anywhere_in_a_calendar_is_refused_in_the_files_own_words() {
        let shipped: serde_json::Value = serde_json::from_str(&read_data("calendars/pl.json")).expect("pl parses");
        let with = |change: &dyn Fn(&mut serde_json::Value)| {
            let mut calendar = shipped.clone();
            change(&mut calendar);
            calendar.to_string()
        };
        let cases = [
            ("a calendar as a list", "[]".to_string()),
            ("a weekend as a word", with(&|c| c["weekend"] = "saturday".into())),
            ("a first year as text", with(&|c| c["valid_from"] = "2002".into())),
            ("a title as plain text", with(&|c| c["name"] = "Poland".into())),
            ("holidays as an object", with(&|c| c["holidays"] = serde_json::json!({}))),
            ("a holiday as a word", with(&|c| c["holidays"] = serde_json::json!(["new-year"]))),
            ("a holiday name as plain text", with(&|c| c["holidays"][0]["name"] = "New Year".into())),
            ("a rule as a word", with(&|c| c["holidays"][0]["rule"] = "fixed".into())),
            ("a month as text", with(&|c| c["holidays"][0]["rule"]["month"] = "1".into())),
            // A file holding a list of calendars, which serde used to read as one calendar by position.
            ("a list of calendars in one file", format!("[{shipped},{shipped}]")),
            // Found by the search in step 2d: serde's "variant" for a rule type that is not text, and
            // for one it does not know.
            ("a rule type as a number", with(&|c| c["holidays"][0]["rule"]["type"] = 5.into())),
            ("a rule type it does not know", with(&|c| c["holidays"][0]["rule"]["type"] = "fxed".into())),
            ("moves as a number", with(&|c| c["holidays"][0]["rule"]["move_if"] = 1.into())),
            ("a move as text", with(&|c| c["holidays"][0]["rule"]["move_if"] = serde_json::json!({ "sunday": "-1" }))),
            ("a left-out year on its own", with(&|c| c["holidays"][0]["not_in_years"] = 2026.into())),
            ("a turn below zero", with(&|c| c["holidays"][0]["every_years"] = (-6).into())),
            ("a note as plain text", with(&|c| c["note"] = "Nationwide only".into())),
        ];
        for (what, text) in &cases {
            let refusal = calendar_from_text(text).expect_err(what).to_string();
            assert!(refusal.starts_with("bad calendar JSON at line "), "{what}: the place comes first - {refusal}");
            for word in ["Dto", "struct ", "enum ", "i64", "i32", "u32", "sequence", "map", "invalid length", "variant"] {
                assert!(!refusal.contains(word), "{what}: says {word:?} - {refusal}");
            }
        }

        let after_place = |text: &str| {
            let refusal = calendar_from_text(text).expect_err("refused").to_string();
            refusal.split_once(": ").map(|(_, said)| said.to_string()).unwrap_or_default()
        };
        assert_eq!(
            after_place(&cases[7].1),
            r#"invalid type: string "fixed", expected a rule - an object with type (fixed, nth_weekday, weekday_on_or_after or easter_offset) and its fields"#
        );
        assert_eq!(
            after_place(&cases[3].1),
            r#"invalid type: string "Poland", expected a name - an object with en and local, and pl for the name in Polish"#
        );
        assert_eq!(after_place(&cases[8].1), r#"invalid type: string "1", expected a whole number, zero or more"#);
        assert_eq!(after_place(&cases[9].1), after_place(&cases[0].1), "a list of calendars is a list, not a calendar");
        assert!(after_place(&cases[0].1).starts_with("invalid type: list, expected a calendar - "), "{}", after_place(&cases[0].1));
        assert_eq!(after_place(&cases[10].1), "invalid type: integer `5`, expected a name, written as text");
        assert_eq!(after_place(&cases[11].1), "unknown name `fxed`, expected one of `fixed`, `nth_weekday`, `weekday_on_or_after`, `easter_offset`");
        assert_eq!(
            after_place(&cases[12].1),
            r#"invalid type: integer `1`, expected the moves of a date - an object with a number of days for a weekday, like "sunday": -1"#
        );
    }

    /// A file written to a later schema is refused as that, not over its first new field. Read
    /// strictly in one pass, `chronomock.calendar/2` with an added field would be reported as a typo,
    /// and its author would go looking for one.
    #[test]
    fn a_later_schema_is_refused_as_a_schema_not_as_an_unknown_field() {
        let v2 = r#"{"schema":"chronomock.calendar/2","id":"x","country":"XX","weekend":[],
            "observed":"none","valid_from":2000,"law_as_of":"2026-01-01","source":"t","holidays":[],"range":[1990,2100]}"#;
        let err = calendar_from_text(v2).expect_err("a later schema").to_string();
        assert!(err.contains("unsupported calendar schema 'chronomock.calendar/2'"), "got: {err}");
        assert!(!err.contains("unknown field"), "got: {err}");
    }

    /// S-17, the whole-file checks: a repeated id makes the audit ambiguous (holiday_on names one of
    /// them and the reader cannot tell which), and an inverted validity window means "never a holiday",
    /// which reads as a missing entry instead of the mistake it is.
    #[test]
    fn duplicate_holiday_ids_and_inverted_validity_windows_are_refused() {
        let dupes = r#"{"schema":"chronomock.calendar/1","id":"x","country":"XX",
            "weekend":["saturday","sunday"],"observed":"none","valid_from":2000,"law_as_of":"2026-01-01","source":"t","holidays":[
            {"id":"same","name":{"en":"A","local":"A"},"rule":{"type":"fixed","month":1,"day":1},"source":"t"},
            {"id":"same","name":{"en":"B","local":"B"},"rule":{"type":"fixed","month":2,"day":2},"source":"t"}]}"#;
        assert!(calendar_from_text(dupes).expect_err("duplicate id").to_string().contains("same"));

        let inverted = r#"{"schema":"chronomock.calendar/1","id":"x","country":"XX",
            "weekend":["saturday","sunday"],"observed":"none","valid_from":2000,"law_as_of":"2026-01-01","source":"t","holidays":[
            {"id":"w","name":{"en":"A","local":"A"},"rule":{"type":"fixed","month":1,"day":1},
             "valid_from":2030,"valid_to":2020,"source":"t"}]}"#;
        assert!(calendar_from_text(inverted).expect_err("inverted window").to_string().contains("valid_from"));
    }

    #[test]
    fn shipped_calendars_parse_and_hit_golden_dates() {
        use crate::calc::CivilDateTime;
        use crate::calendar::{holiday_on, is_business_day};
        let d = |y: i64, m: u32, day: u32| CivilDateTime {
            year: y,
            month: m,
            day,
            hour: 0,
            minute: 0,
            second: 0,
        };

        let pl = calendar_from_text(&read_data("calendars/pl.json")).expect("pl parses");
        // Easter Monday 2026 = 2026-04-06 (Easter Sunday 2026-04-05): the easter_offset computus.
        assert_eq!(holiday_on(&d(2026, 4, 6), &pl).map(|h| h.id.as_str()), Some("easter_monday"));
        // Corpus Christi 2026 = Easter + 60 days = 2026-06-04: a larger easter_offset.
        assert_eq!(holiday_on(&d(2026, 6, 4), &pl).map(|h| h.id.as_str()), Some("corpus_christi"));
        // Epiphany was restored as a Polish public holiday from 2011 (valid_from:2011 - law of 24 Sept
        // 2010, abolished 1960): a holiday in 2026, NOT in 2010.
        assert_eq!(holiday_on(&d(2026, 1, 6), &pl).map(|h| h.id.as_str()), Some("epiphany"));
        assert!(holiday_on(&d(2010, 1, 6), &pl).is_none());
        // Christmas Eve became a non-working day from 2025 (valid_from:2025): a holiday in 2025, not 2024.
        assert_eq!(holiday_on(&d(2025, 12, 24), &pl).map(|h| h.id.as_str()), Some("christmas_eve"));
        assert!(holiday_on(&d(2024, 12, 24), &pl).is_none());

        let fed = calendar_from_text(&read_data("calendars/us-federal.json")).expect("us-federal parses");
        let bank = calendar_from_text(&read_data("calendars/us-banking.json")).expect("us-banking parses");
        // One country, two calendars: Independence Day 2026 falls on Saturday (Jul 4), so it is observed
        // on Friday Jul 3 federally (sat->fri) - not a business day - while banking (sun->mon only) does
        // not shift a Saturday holiday, so the same Friday IS a business day.
        assert!(!is_business_day(&d(2026, 7, 3), &fed));
        assert!(is_business_day(&d(2026, 7, 3), &bank));
        // Juneteenth is a federal holiday from 2021 (valid_from:2021): a holiday in 2021, not in 2020.
        assert_eq!(holiday_on(&d(2021, 6, 19), &fed).map(|h| h.id.as_str()), Some("juneteenth"));
        assert!(holiday_on(&d(2020, 6, 19), &fed).is_none());
        // MLK Day 2026 = the third Monday of January = 2026-01-19: an nth_weekday rule.
        assert_eq!(holiday_on(&d(2026, 1, 19), &fed).map(|h| h.id.as_str()), Some("mlk_day"));
        // And it is a holiday from 1986 (valid_from:1986). Public Law 98-144 was signed in 1983 with
        // effect from the first 1 January falling after a two-year period, so the third Monday of
        // January 1986 (the 20th) is the first observance and the third Monday of January 1985 (the
        // 21st) is an ordinary working day. Both calendars carry it, so both are asserted - the
        // entry read "always" until 2026-09-07, which made every date back to year 1 wrong.
        assert_eq!(holiday_on(&d(1986, 1, 20), &fed).map(|h| h.id.as_str()), Some("mlk_day"));
        assert!(holiday_on(&d(1985, 1, 21), &fed).is_none());
        // The banking calendar starts in 2008, so it carries the rule but judges neither year.
        assert!(!bank.judges_year(1986));
        // Banking observes a Sunday holiday on the Monday: New Year 2023-01-01 (Sun) -> Mon 2023-01-02.
        assert!(!is_business_day(&d(2023, 1, 2), &bank));
    }

    /// Four United States holidays have a history rather than one rule, and until 2026-09-07 both
    /// calendars answered with today's rule for every year back to year one. That put Washington's
    /// Birthday on the wrong February day for every date before 1971, invented a Columbus Day that
    /// did not exist, and missed the seven years Veterans Day spent in October.
    ///
    /// Public Law 90-363 (the Uniform Monday Holiday Act) took effect on 1971-01-01, and Public Law
    /// 94-97 returned Veterans Day to 11 November from 1978-01-01. Since R4-S20 only the federal
    /// calendar reaches back that far (from 1960) - the banking one starts in 2008, the oldest Federal
    /// Reserve schedule read, and judges none of these years.
    #[test]
    fn us_calendars_follow_the_uniform_monday_holiday_act() {
        use crate::calc::CivilDateTime;
        use crate::calendar::holiday_on;
        let fed = calendar_from_text(&read_data("calendars/us-federal.json")).expect("us-federal parses");
        let bank = calendar_from_text(&read_data("calendars/us-banking.json")).expect("us-banking parses");
        assert!(fed.judges_year(1960) && !fed.judges_year(1959), "us-federal answers from 1960");
        assert!(bank.judges_year(2008) && !bank.judges_year(2007), "us-banking answers from 2008");

        for (year, month, day, id) in [
            // Washington's Birthday: 22 February through 1970, the third Monday from 1971. In 1971
            // the 22nd was itself a Monday, which is why it is asserted - a rule that had merely
            // slipped a week would still pass on the 15th alone.
            (1970, 2, 22, Some("washingtons_birthday_pre_1971")),
            (1970, 2, 16, None),
            (1971, 2, 15, Some("washingtons_birthday")),
            (1971, 2, 22, None),
            // Memorial Day: 30 May through 1970, the last Monday from 1971.
            (1970, 5, 30, Some("memorial_day_pre_1971")),
            (1971, 5, 31, Some("memorial_day")),
            // Columbus Day did not exist as a federal holiday before the Act created it.
            (1970, 10, 12, None),
            (1971, 10, 11, Some("columbus_day")),
            // Veterans Day has three periods, and the middle one is the whole reason this test is
            // worth writing: for seven years 11 November was an ordinary working day.
            (1965, 11, 11, Some("veterans_day_pre_1971")),
            (1975, 11, 11, None),
            (1975, 10, 27, Some("veterans_day_october_monday")),
            (1978, 11, 11, Some("veterans_day")),
            (2026, 11, 11, Some("veterans_day")),
            // Both of its boundaries, on the exact years. The days above sit years away from the
            // switch, so a window off by one would pass every one of them - and this holiday has TWO
            // switches, which is twice the chance of that. 1970 is the last November before the Act
            // and 1971 the first October Monday under it, then 1977 is the last October Monday and
            // 1978 the return to 11 November.
            (1970, 11, 11, Some("veterans_day_pre_1971")),
            (1971, 11, 11, None),
            (1971, 10, 25, Some("veterans_day_october_monday")),
            (1977, 10, 24, Some("veterans_day_october_monday")),
            (1977, 11, 11, None),
            (1978, 10, 23, None),
        ] {
            let date = CivilDateTime { year, month, day, hour: 0, minute: 0, second: 0 };
            assert_eq!(holiday_on(&date, &fed).map(|h| h.id.as_str()), id, "us-federal on {year}-{month:02}-{day:02}");
        }
    }

    /// Every weekday a calendar closes in a year, the way a holiday table lists them - weekends left out,
    /// because a table does not list them either.
    fn weekdays_off(cal: &crate::calendar::Calendar, year: i64) -> Vec<(u32, u32)> {
        use crate::calc::CivilDateTime;
        let mut out = Vec::new();
        for month in 1..=12u32 {
            for day in 1..=31u32 {
                let date = CivilDateTime { year, month, day, hour: 0, minute: 0, second: 0 };
                if crate::calc::parse_civil_datetime(&date.to_iso()).is_err() {
                    continue; // 30 February and its kind
                }
                let weekend = crate::calc::metadata(&date, &date).weekday == "Saturday"
                    || crate::calc::metadata(&date, &date).weekday == "Sunday";
                if !weekend && !crate::calendar::is_business_day(&date, cal) {
                    out.push((month, day));
                }
            }
        }
        out
    }

    /// R4-S20: the banking calendar against its source - the Federal Reserve's K.8 table for 2008-2012,
    /// the oldest schedule read and the first year the calendar answers for. Every weekday the Banks
    /// closed, and no other: 4 July 2009, 25 December 2010 and 1 January 2011 fell on a Saturday and
    /// moved nowhere, while a Sunday holiday closed the Monday (5 July 2010, 26 December 2011, 2 January
    /// and 12 November 2012).
    #[test]
    fn us_banking_matches_the_federal_reserve_table_from_its_first_year() {
        let bank = calendar_from_text(&read_data("calendars/us-banking.json")).expect("us-banking parses");
        let table: [(i64, &[(u32, u32)]); 5] = [
            (2008, &[(1, 1), (1, 21), (2, 18), (5, 26), (7, 4), (9, 1), (10, 13), (11, 11), (11, 27), (12, 25)]),
            (2009, &[(1, 1), (1, 19), (2, 16), (5, 25), (9, 7), (10, 12), (11, 11), (11, 26), (12, 25)]),
            (2010, &[(1, 1), (1, 18), (2, 15), (5, 31), (7, 5), (9, 6), (10, 11), (11, 11), (11, 25)]),
            (2011, &[(1, 17), (2, 21), (5, 30), (7, 4), (9, 5), (10, 10), (11, 11), (11, 24), (12, 26)]),
            (2012, &[(1, 2), (1, 16), (2, 20), (5, 28), (7, 4), (9, 3), (10, 8), (11, 12), (11, 22), (12, 25)]),
        ];
        for (year, closed) in table {
            assert_eq!(weekdays_off(&bank, year), closed.to_vec(), "{year}");
        }
    }

    /// R4-S20 and Z1 on the Polish calendar: it answers from 2002, the first full year of the five-day
    /// week in the Labour Code, and it knows 12 November 2018, a day off by its own act (Dz.U. 2018 poz.
    /// 2117) that the file used to count as a working day. The 2018 list is every weekday off that year.
    #[test]
    fn pl_answers_from_2002_and_knows_the_centenary_day_off() {
        let pl = calendar_from_text(&read_data("calendars/pl.json")).expect("pl parses");
        assert!(pl.judges_year(2002) && !pl.judges_year(2001));
        assert_eq!(
            weekdays_off(&pl, 2018),
            vec![(1, 1), (4, 2), (5, 1), (5, 3), (5, 31), (8, 15), (11, 1), (11, 12), (12, 25), (12, 26)]
        );
        // One day, one year: 12 November 2019 is a Tuesday like any other.
        assert!(!weekdays_off(&pl, 2019).contains(&(11, 12)));
    }

    /// R4-S20: the three fields that say which years a calendar answers for are required, and each is
    /// refused when it cannot be true - named, so the author of a calendar knows what to fix.
    #[test]
    fn a_calendar_says_which_years_it_answers_for() {
        let cal = |root: &str, holiday: &str| {
            format!(
                r#"{{"schema":"chronomock.calendar/1","id":"x","country":"XX","weekend":["saturday","sunday"],
                "observed":"none"{root},"holidays":[{{"id":"h","name":{{"en":"H","local":"H"}},
                "rule":{{"type":"fixed","month":7,"day":1}},"source":"t"{holiday}}}]}}"#
            )
        };
        let full = r#","valid_from":2002,"law_as_of":"2026-10-06","source":"s""#;
        let loaded = calendar_from_text(&cal(full, "")).expect("a calendar with all three loads");
        assert_eq!(loaded.valid_from, Some(2002));
        assert_eq!(loaded.law_as_of.map(|d| (d.year, d.month, d.day)), Some((2026, 10, 6)));

        for (root, field) in [
            (r#","law_as_of":"2026-10-06","source":"s""#, "valid_from"),
            (r#","valid_from":2002,"source":"s""#, "law_as_of"),
            (r#","valid_from":2002,"law_as_of":"2026-10-06""#, "source"),
        ] {
            let err = calendar_from_text(&cal(root, "")).expect_err("a required field is missing").to_string();
            assert!(err.contains(&format!("`{field}`")), "names {field}: {err}");
        }
        for (root, needle) in [
            (r#","valid_from":1582,"law_as_of":"2026-10-06","source":"s""#, "1582"),
            (r#","valid_from":2027,"law_as_of":"2026-10-06","source":"s""#, "2027"),
            (r#","valid_from":2002,"law_as_of":"2026-02-30","source":"s""#, "2026-02-30"),
            (r#","valid_from":2002,"law_as_of":"6 October 2026","source":"s""#, "6 October 2026"),
            (r#","valid_from":2002,"law_as_of":"2026-10-06T00:00:00","source":"s""#, "YYYY-MM-DD"),
            // The civil parser takes any run of digits in each field, so the shape is what keeps these
            // out: a year with a leading zero, a one-digit month in ten bytes, a three-digit day.
            (r#","valid_from":2002,"law_as_of":"02026-10-06","source":"s""#, "02026-10-06"),
            (r#","valid_from":2002,"law_as_of":"02026-1-01","source":"s""#, "02026-1-01"),
            (r#","valid_from":2002,"law_as_of":"2026-01-010","source":"s""#, "2026-01-010"),
        ] {
            let err = calendar_from_text(&cal(root, "")).expect_err("an impossible range or date").to_string();
            assert!(err.contains(needle), "names the value: {err}");
        }
        // A holiday that ended before the calendar's first year can never apply.
        let err = calendar_from_text(&cal(full, r#","valid_to":2001"#)).expect_err("ends before the range").to_string();
        assert!(err.contains("valid_to 2001") && err.contains("valid_from 2002"), "got: {err}");
        calendar_from_text(&cal(full, r#","valid_to":2002"#)).expect("one that ends inside it loads");
    }

    /// A text past the catalogue limit is refused by its size, before the hidden-character walk and the
    /// JSON reader hold it whole. The program stops reading a file at the limit, a library caller hands
    /// over text of any length.
    #[test]
    fn a_calendar_text_past_the_size_limit_is_refused_before_it_is_read() {
        let text = format!("{{{}", " ".repeat(crate::catalogue_file::MAX_CATALOGUE_BYTES));
        let err = calendar_from_text(&text).expect_err("past the limit").to_string();
        assert!(err.starts_with("calendar text is 4194305 bytes, past the 4194304-byte limit"), "{err}");
    }

    #[test]
    fn calendar_loader_maps_weekdays_and_observed() {
        assert_eq!(weekday_index("Monday").unwrap(), 1);
        assert_eq!(weekday_index("sunday").unwrap(), 0);
        assert!(weekday_index("funday").is_err());
        assert!(matches!(observed_from("sun_to_mon").unwrap(), crate::calendar::Observed::SunToMon));
        assert!(observed_from("whenever").is_err());
    }

    mod properties {
        use super::*;
        use proptest::prelude::*;

        const WEEKDAYS: [&str; 7] = ["sunday", "monday", "tuesday", "wednesday", "thursday", "friday", "saturday"];

        /// How long each month runs in a leap year - the longest it runs in any year, which is the
        /// bound a fixed holiday is held to (February 29 is a holiday a calendar may name, R2-N7).
        const LONGEST: [u32; 12] = [31, 29, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];

        const OBSERVANCES: [(&str, crate::calendar::Observed); 4] = [
            ("none", crate::calendar::Observed::None),
            ("sat_to_fri_sun_to_mon", crate::calendar::Observed::SatToFriSunToMon),
            ("sun_to_mon", crate::calendar::Observed::SunToMon),
            ("weekend_to_mon", crate::calendar::Observed::WeekendToMon),
        ];

        /// Saturday and Sunday, the one weekend an observance rule is defined for (R2-N8).
        const SATURDAY_SUNDAY: u8 = 0b100_0001;

        fn days_in(year: i64, month: u32) -> u32 {
            let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
            if month == 2 && !leap { 28 } else { LONGEST[month as usize - 1] }
        }

        /// A day's name as an author may write it: lower case, capitalised or in capitals.
        fn written(day: u32, case: u8) -> String {
            let name = WEEKDAYS[day as usize];
            match case % 3 {
                0 => name.to_string(),
                1 => name[..1].to_uppercase() + &name[1..],
                _ => name.to_uppercase(),
            }
        }

        #[derive(Debug, Clone)]
        enum DrawnRule {
            Fixed(u32, u32),
            Moved { month: u32, day: u32, moves: [i32; 7] },
            Nth { month: u32, weekday: u32, case: u8, order: i32 },
            From { month: u32, day: u32, weekday: u32, case: u8 },
            Easter(i32),
        }

        #[derive(Debug, Clone)]
        struct DrawnHoliday {
            rule: DrawnRule,
            from: Option<i64>,
            to: Option<i64>,
            /// Every how many years, drawn only with a first year to count from.
            every: Option<u32>,
            /// Years left out, inside the holiday's own range, in the order they are written.
            left_out: Vec<i64>,
            polish: bool,
        }

        /// A calendar as its author writes it, every field within what the schema allows.
        #[derive(Debug, Clone)]
        struct DrawnCalendar {
            /// Each day off with the way its name is written - repeated, in any order.
            weekend: Vec<(u32, u8)>,
            observed: usize,
            valid_from: i64,
            law: (i64, u32, u32),
            holidays: Vec<DrawnHoliday>,
            /// With the contract's fields this reader does not use: a title, a stability, a subregion.
            titled: bool,
        }

        impl DrawnCalendar {
            fn json(&self) -> serde_json::Value {
                let holidays: Vec<serde_json::Value> = self.holidays.iter().enumerate().map(|(i, h)| holiday_json(i, h)).collect();
                let (year, month, day) = self.law;
                let mut calendar = serde_json::json!({
                    "schema": "chronomock.calendar/1",
                    "id": "drawn",
                    "country": "XX",
                    "weekend": self.weekend.iter().map(|&(day, case)| written(day, case)).collect::<Vec<_>>(),
                    "observed": OBSERVANCES[self.observed].0,
                    "valid_from": self.valid_from,
                    "law_as_of": format!("{year:04}-{month:02}-{day:02}"),
                    "source": "drawn",
                    "holidays": holidays,
                });
                if self.titled {
                    calendar["name"] = serde_json::json!({ "en": "Drawn", "local": "Drawn" });
                    calendar["note"] = serde_json::json!({ "en": "Drawn at random." });
                    calendar["stability"] = "unstable".into();
                    calendar["subregion"] = serde_json::Value::Null;
                }
                calendar
            }

            /// The calendar this file describes, worked out from the model.
            fn calendar(&self) -> crate::calendar::Calendar {
                use crate::calendar::{Calendar, Holiday, HolidayRule};
                let mut weekend: Vec<u32> = self.weekend.iter().map(|&(day, _)| day).collect();
                weekend.sort_unstable();
                weekend.dedup();
                let (year, month, day) = self.law;
                let holidays = self.holidays.iter().enumerate().map(|(i, h)| Holiday {
                    id: format!("h{i}"),
                    name_en: format!("Holiday {i}"),
                    name_local: format!("{}wi{}to {i}", char::from_u32(0x015A).expect("a letter"), char::from_u32(0x0119).expect("a letter")),
                    name_pl: h.polish.then(|| format!("Dzie {i}")),
                    rule: match h.rule {
                        DrawnRule::Fixed(month, day) => HolidayRule::Fixed { month, day },
                        DrawnRule::Moved { month, day, moves } => HolidayRule::FixedMoved { month, day, moves },
                        DrawnRule::Nth { month, weekday, order, .. } => HolidayRule::NthWeekday { month, weekday, order },
                        DrawnRule::From { month, day, weekday, .. } => HolidayRule::WeekdayOnOrAfter { month, day, weekday },
                        DrawnRule::Easter(offset) => HolidayRule::EasterOffset { offset },
                    },
                    valid_from: h.from,
                    valid_to: h.to,
                    every_years: h.every,
                    not_in_years: {
                        let mut years = h.left_out.clone();
                        years.sort_unstable();
                        years
                    },
                    source: format!("source {i}"),
                });
                Calendar {
                    id: "drawn".into(),
                    country: "XX".into(),
                    weekend,
                    observed: OBSERVANCES[self.observed].1,
                    valid_from: Some(self.valid_from),
                    law_as_of: Some(crate::calc::CivilDateTime { year, month, day, hour: 0, minute: 0, second: 0 }),
                    holidays: holidays.collect(),
                }
            }
        }

        fn rule_json(rule: &DrawnRule) -> serde_json::Value {
            match *rule {
                DrawnRule::Fixed(month, day) => serde_json::json!({ "type": "fixed", "month": month, "day": day }),
                DrawnRule::Moved { month, day, moves } => {
                    // A weekday that does not move is left out, as an author would leave it.
                    let moves: serde_json::Map<String, serde_json::Value> = WEEKDAYS
                        .iter()
                        .zip(moves)
                        .filter(|(_, by)| *by != 0)
                        .map(|(name, by)| (name.to_string(), by.into()))
                        .collect();
                    serde_json::json!({ "type": "fixed", "month": month, "day": day, "move_if": moves })
                }
                DrawnRule::From { month, day, weekday, case } => {
                    serde_json::json!({ "type": "weekday_on_or_after", "month": month, "day": day, "weekday": written(weekday, case) })
                }
                DrawnRule::Nth { month, weekday, case, order } => {
                    serde_json::json!({ "type": "nth_weekday", "month": month, "weekday": written(weekday, case), "order": order })
                }
                DrawnRule::Easter(offset) => serde_json::json!({ "type": "easter_offset", "offset": offset }),
            }
        }

        fn holiday_json(i: usize, holiday: &DrawnHoliday) -> serde_json::Value {
            let mut json = serde_json::json!({
                "id": format!("h{i}"),
                "name": { "en": format!("Holiday {i}"), "local": format!("{}wi{}to {i}", char::from_u32(0x015A).expect("a letter"), char::from_u32(0x0119).expect("a letter")) },
                "rule": rule_json(&holiday.rule),
                "source": format!("source {i}"),
            });
            if let Some(from) = holiday.from {
                json["valid_from"] = from.into();
            }
            if let Some(to) = holiday.to {
                json["valid_to"] = to.into();
            }
            if let Some(every) = holiday.every {
                json["every_years"] = every.into();
            }
            if !holiday.left_out.is_empty() {
                json["not_in_years"] = holiday.left_out.clone().into();
            }
            if holiday.polish {
                json["name"]["pl"] = format!("Dzie {i}").into();
            }
            json
        }

        fn drawn_rule() -> impl Strategy<Value = DrawnRule> {
            let fixed = (1u32..=12, any::<prop::sample::Index>(), any::<bool>()).prop_map(|(month, at, last)| {
                let longest = LONGEST[month as usize - 1];
                DrawnRule::Fixed(month, if last { longest } else { 1 + at.index(longest as usize) as u32 })
            });
            let nth = (1u32..=12, 0u32..7, any::<u8>(), prop_oneof![Just(-1i32), 1i32..=5])
                .prop_map(|(month, weekday, case, order)| DrawnRule::Nth { month, weekday, case, order });
            let easter = prop_oneof![Just(-80i32), Just(250), -80i32..=250].prop_map(DrawnRule::Easter);
            // Days a week from either end of the year, so no move and no weekday leaves it.
            let moved = (1u32..=12, 7u32..=25, prop::array::uniform7(-6i32..=6))
                .prop_filter("a move", |(_, _, moves)| moves.iter().any(|by| *by != 0))
                .prop_map(|(month, day, moves)| DrawnRule::Moved { month, day, moves });
            let from = (1u32..=12, 1u32..=25, 0u32..7, any::<u8>())
                .prop_map(|(month, day, weekday, case)| DrawnRule::From { month, day, weekday, case });
            prop_oneof![fixed, moved, nth, from, easter]
        }

        /// A holiday whose years fit the calendar's: a window that does not end before `first`, the
        /// calendar's first year, and does not end before it begins.
        fn drawn_holiday(first: i64) -> impl Strategy<Value = DrawnHoliday> {
            (drawn_rule(), prop::option::of(first - 40..=first + 40), any::<bool>(), 2u32..=9).prop_flat_map(
                move |(rule, from, polish, turns)| {
                    let lower = from.unwrap_or(first).max(first);
                    let to = prop::option::of(prop_oneof![Just(lower), lower..=lower + 40]);
                    let left_out = prop::collection::hash_set(0i64..=40, 0..=3);
                    (to, left_out).prop_map(move |(to, left_out)| DrawnHoliday {
                        rule: rule.clone(),
                        from,
                        to,
                        every: from.filter(|_| turns % 2 == 0).map(|_| turns),
                        left_out: left_out.into_iter().map(|y| lower + y).filter(|y| to.is_none_or(|to| *y <= to)).collect(),
                        polish,
                    })
                },
            )
        }

        fn drawn_calendar() -> impl Strategy<Value = DrawnCalendar> {
            let law = (prop_oneof![1583i64..=1600, 1900i64..=2100, 9990i64..=9999], 1u32..=12, any::<prop::sample::Index>())
                .prop_map(|(year, month, at)| (year, month, 1 + at.index(days_in(year, month) as usize) as u32));
            // Any weekend with a working day in it, Saturday and Sunday more often than the rest.
            let days_off = prop_oneof![2 => Just(SATURDAY_SUNDAY), 1 => 0u8..0x7F];
            (law, days_off, prop::collection::vec(any::<u8>(), 7), any::<bool>(), any::<bool>()).prop_flat_map(
                |(law, days_off, cases, repeated, titled)| {
                    let mut weekend: Vec<(u32, u8)> = (0..7u32).filter(|d| days_off & (1 << d) != 0).map(|d| (d, cases[d as usize])).collect();
                    if repeated && let Some(&(day, case)) = weekend.first() {
                        weekend.push((day, case.wrapping_add(1)));
                    }
                    let observed = if days_off == SATURDAY_SUNDAY { (0usize..4).boxed() } else { Just(0usize).boxed() };
                    let first = prop_oneof![Just(1583i64), Just(law.0), 1583i64..=law.0];
                    (Just(weekend).prop_shuffle(), observed, first).prop_flat_map(move |(weekend, observed, valid_from)| {
                        prop::collection::vec(drawn_holiday(valid_from), 0..=5).prop_map(move |holidays| DrawnCalendar {
                            weekend: weekend.clone(),
                            observed,
                            valid_from,
                            law,
                            holidays,
                            titled,
                        })
                    })
                },
            )
        }

        /// One thing wrong with a calendar, by name - each a refusal this reader owes, with its history.
        #[derive(Debug, Clone)]
        enum Flaw {
            /// S-1: a week with no working day.
            AllWeek,
            /// R2-N8: an observance rule over a weekend other than Saturday and Sunday.
            ForeignObserved { rule: usize, days_off: u8 },
            UnknownDay(&'static str),
            UnknownObserved(&'static str),
            /// S-17 and R2-N7: a month or a day past its range, an order past the fifth, and R4-N39: an
            /// Easter offset that leaves the year of its Easter.
            Month(u32),
            Day { month: u32, zero: bool },
            Order(i32),
            Easter(i32),
            /// A move of a week or more, one that leaves the year, and a weekday looked for past it.
            Move(i32),
            MoveOutOfYear,
            FromTooLate(u32),
            /// How often without a year to count from, and a left-out year typed twice or outside.
            EveryWithoutFrom,
            LeftOutTwice,
            LeftOutOutside,
            SameId,
            Inverted,
            EndsEarly,
            /// R4-S20: a first year before the Gregorian calendar or after the law was read.
            FirstYear(i64),
            LawNotADate(&'static str),
            /// R4-N38: an unknown field, at every level.
            Unknown { level: u8, field: &'static str },
            Schema(&'static str),
        }

        fn flaw() -> impl Strategy<Value = Flaw> {
            prop_oneof![
                Just(Flaw::AllWeek),
                (1usize..4, (0u8..0x7F).prop_filter_map("Saturday and Sunday", |d| (d != SATURDAY_SUNDAY).then_some(d)))
                    .prop_map(|(rule, days_off)| Flaw::ForeignObserved { rule, days_off }),
                prop::sample::select(vec!["funday", "sat", "saturday "]).prop_map(Flaw::UnknownDay),
                prop::sample::select(vec!["Sun_To_Mon", "sun-to-mon", "weekend", ""]).prop_map(Flaw::UnknownObserved),
                prop::sample::select(vec![0u32, 13, u32::MAX]).prop_map(Flaw::Month),
                (1u32..=12, any::<bool>()).prop_map(|(month, zero)| Flaw::Day { month, zero }),
                prop::sample::select(vec![0i32, 6, -2, i32::MIN, i32::MAX]).prop_map(Flaw::Order),
                prop::sample::select(vec![-81i32, 251, i32::MIN, i32::MAX]).prop_map(Flaw::Easter),
                prop::sample::select(vec![-7i32, 7, i32::MIN, i32::MAX]).prop_map(Flaw::Move),
                Just(Flaw::MoveOutOfYear),
                (26u32..=31).prop_map(Flaw::FromTooLate),
                Just(Flaw::EveryWithoutFrom),
                Just(Flaw::LeftOutTwice),
                Just(Flaw::LeftOutOutside),
                Just(Flaw::SameId),
                Just(Flaw::Inverted),
                Just(Flaw::EndsEarly),
                prop::sample::select(vec![1582i64, i64::MIN, -2026, 0]).prop_map(Flaw::FirstYear),
                Just(Flaw::FirstYear(i64::MAX)),
                prop::sample::select(vec!["2026-1-1", "2026-02-29", "2026-13-01", "26-01-01", "2026/01/01", "2026-01-01T00:00:00", "+2026-01-0", ""])
                    .prop_map(Flaw::LawNotADate),
                (0u8..5, prop::sample::select(vec!["obsreved", "valid_form", "loacl", "dya", "Id"]))
                    .prop_map(|(level, field)| Flaw::Unknown { level, field }),
                prop::sample::select(vec!["chronomock.calendar/2", "chronomock.calendar/10", "Chronomock.calendar/1", ""]).prop_map(Flaw::Schema),
            ]
        }

        /// A holiday kept in every year, so a flaw in its years is the only thing said about them.
        fn bare_years(holiday: &mut serde_json::Value) {
            for field in ["valid_from", "valid_to", "every_years", "not_in_years"] {
                holiday[field] = serde_json::Value::Null;
            }
        }

        /// `calendar` with `flaw` and nothing else wrong, and what the refusal has to say. A holiday-level
        /// flaw lands on the first holiday, which is added when the calendar has none.
        fn with_flaw(calendar: &DrawnCalendar, flaw: &Flaw) -> (serde_json::Value, String) {
            let mut json = calendar.json();
            let holidays = json["holidays"].as_array_mut().expect("a list");
            while holidays.len() < 2 {
                let extra = DrawnHoliday { rule: DrawnRule::Fixed(1, 1), from: None, to: None, every: None, left_out: Vec::new(), polish: false };
                holidays.push(holiday_json(holidays.len(), &extra));
            }
            let first = calendar.valid_from;
            let said = match *flaw {
                Flaw::AllWeek => {
                    json["weekend"] = (0..7).map(|d| written(d, 0)).collect::<Vec<_>>().into();
                    json["observed"] = "none".into();
                    "'weekend' lists all seven days".to_string()
                }
                Flaw::ForeignObserved { rule, days_off } => {
                    json["weekend"] = (0..7u32).filter(|d| days_off & (1 << d) != 0).map(|d| written(d, 1)).collect::<Vec<_>>().into();
                    json["observed"] = OBSERVANCES[rule].0.into();
                    format!("calendar 'observed' is '{}'", OBSERVANCES[rule].0)
                }
                Flaw::UnknownDay(name) => {
                    json["weekend"].as_array_mut().expect("a list").push(name.into());
                    format!("unknown weekday '{}'", name.to_ascii_lowercase())
                }
                Flaw::UnknownObserved(name) => {
                    json["observed"] = name.into();
                    format!("unknown observed rule '{name}'")
                }
                Flaw::Month(month) => {
                    json["holidays"][0]["rule"] = serde_json::json!({ "type": "fixed", "month": month, "day": 1 });
                    format!("holiday 'h0': month {month} out of range")
                }
                Flaw::Day { month, zero } => {
                    let day = if zero { 0 } else { LONGEST[month as usize - 1] + 1 };
                    json["holidays"][0]["rule"] = serde_json::json!({ "type": "fixed", "month": month, "day": day });
                    format!("holiday 'h0': day {day} out of range for month {month}")
                }
                Flaw::Order(order) => {
                    json["holidays"][0]["rule"] = serde_json::json!({ "type": "nth_weekday", "month": 5, "weekday": "monday", "order": order });
                    format!("holiday 'h0': order {order} out of range")
                }
                Flaw::Easter(offset) => {
                    json["holidays"][0]["rule"] = serde_json::json!({ "type": "easter_offset", "offset": offset });
                    format!("holiday 'h0': easter offset {offset} out of range")
                }
                Flaw::Move(by) => {
                    json["holidays"][0]["rule"] = serde_json::json!({ "type": "fixed", "month": 4, "day": 27, "move_if": { "sunday": by } });
                    format!("holiday 'h0': a move of {by} days in 'move_if' is out of range")
                }
                Flaw::MoveOutOfYear => {
                    json["holidays"][0]["rule"] = serde_json::json!({ "type": "fixed", "month": 1, "day": 1, "move_if": { "sunday": -1 } });
                    "holiday 'h0': from month 1, day 1, the rule can give a day of another year".to_string()
                }
                Flaw::FromTooLate(day) => {
                    json["holidays"][0]["rule"] = serde_json::json!({ "type": "weekday_on_or_after", "month": 12, "day": day, "weekday": "monday" });
                    format!("holiday 'h0': from month 12, day {day}, the rule can give a day of another year")
                }
                Flaw::EveryWithoutFrom => {
                    bare_years(&mut json["holidays"][0]);
                    json["holidays"][0]["every_years"] = 6.into();
                    "holiday 'h0': every_years needs valid_from".to_string()
                }
                Flaw::LeftOutTwice => {
                    bare_years(&mut json["holidays"][0]);
                    json["holidays"][0]["not_in_years"] = vec![first, first + 1, first].into();
                    format!("holiday 'h0': not_in_years names {first} twice")
                }
                Flaw::LeftOutOutside => {
                    bare_years(&mut json["holidays"][0]);
                    json["holidays"][0]["not_in_years"] = vec![first, first - 1].into();
                    format!("holiday 'h0': not_in_years names {}, a year it is not kept in", first - 1)
                }
                Flaw::SameId => {
                    json["holidays"][1]["id"] = "h0".into();
                    "duplicate holiday id 'h0'".to_string()
                }
                Flaw::Inverted => {
                    bare_years(&mut json["holidays"][0]);
                    json["holidays"][0]["valid_from"] = (first + 1).into();
                    json["holidays"][0]["valid_to"] = first.into();
                    format!("holiday 'h0': valid_from {} is after valid_to {first}", first + 1)
                }
                Flaw::EndsEarly => {
                    bare_years(&mut json["holidays"][0]);
                    json["holidays"][0]["valid_from"] = serde_json::Value::Null;
                    json["holidays"][0]["valid_to"] = (first - 1).into();
                    format!("holiday 'h0': valid_to {} is before the calendar's valid_from {first}", first - 1)
                }
                Flaw::FirstYear(year) => {
                    json["holidays"].as_array_mut().expect("a list").iter_mut().for_each(bare_years);
                    let year = if year == i64::MAX { calendar.law.0 + 1 } else { year };
                    json["valid_from"] = year.into();
                    format!("calendar 'valid_from' is {year}, outside")
                }
                Flaw::LawNotADate(text) => {
                    json["law_as_of"] = text.into();
                    format!("calendar 'law_as_of' is '{text}', not a date")
                }
                Flaw::Unknown { level, field } => {
                    let at = match level {
                        0 => &mut json,
                        1 => &mut json["holidays"][0],
                        2 => &mut json["holidays"][0]["name"],
                        3 => &mut json["holidays"][0]["rule"],
                        _ => {
                            json["name"] = serde_json::json!({ "en": "Drawn", "local": "Drawn" });
                            &mut json["name"]
                        }
                    };
                    at[field] = 1.into();
                    format!("unknown field `{field}`")
                }
                Flaw::Schema(schema) => {
                    json["schema"] = schema.into();
                    format!("unsupported calendar schema '{schema}'")
                }
            };
            (json, said)
        }

        proptest! {
            /// A calendar written within its schema loads as exactly the calendar it describes - its
            /// weekend however its days are written and repeated, its observance, its years, every
            /// holiday with its rule and its window. And the same calendar with ONE thing wrong, from
            /// the refusals this reader owes by name (S-1, S-17, R2-N7, R2-N8, R4-N38, R4-N39, R4-S20),
            /// is refused with a message that names that thing.
            #[test]
            fn a_calendar_reads_as_written_or_is_refused_for_its_one_flaw(
                calendar in drawn_calendar(),
                flaw in prop::option::weighted(0.6, flaw()),
            ) {
                match flaw {
                    None => {
                        let text = calendar.json().to_string();
                        let read = calendar_from_text(&text);
                        prop_assert_eq!(read, Ok(calendar.calendar()), "{}", text);
                    }
                    Some(flaw) => {
                        let (json, said) = with_flaw(&calendar, &flaw);
                        let text = json.to_string();
                        match calendar_from_text(&text) {
                            Ok(_) => prop_assert!(false, "{:?} loaded: {}", flaw, text),
                            Err(refusal) => prop_assert!(refusal.message().contains(&said), "{:?}: {} - owed {:?}", flaw, refusal, said),
                        }
                    }
                }
            }
        }
    }
}
