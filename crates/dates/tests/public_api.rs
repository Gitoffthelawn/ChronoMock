// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
// MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! No public function of the date library panics, whatever a caller hands it.
//!
//! The library is published, so a caller is anyone, and a panic is the worst answer it can give: in
//! WebAssembly it ends the whole module, and in a native library it unwinds into a caller that is not
//! Rust. So every public function either answers or refuses. This file holds that from where a caller
//! stands - an integration test sees the public API and nothing else. Every value here is built the way
//! a caller builds it: through the library's own constructors and readers, and by writing ANY value
//! into the fields the library leaves public. While the fields of a date and of a calendar were public,
//! fourteen functions panicked on a value nobody had checked (measured 2026-11-30).
//!
//! `no_public_function_trusts_a_value_its_caller_wrote` in `crates/cli/tests/hygiene.rs` holds this
//! file to the library: a public function nobody calls here is red there, so a new one cannot ship
//! unexamined. A method counts there only when it is called with its type named
//! (`Calendar::id(calendar)`), because `key`, `message`, `label` and `id` are each a method of several
//! types, and a call through a value does not say which one it reached.

use std::collections::HashMap;
use std::path::PathBuf;

use chronomock::builtin::{self, BuiltIn};
use chronomock::calc::{
    analyze_date, eval, fixed_shift_ticks, format_with_mask, formats, metadata, parse_civil_datetime, significance,
    step_instant, Base, CivilDateTime, DateAnalysis, DateReading, EvalContext, EvalError, EvalOutcome, MomentExpr,
    NearestTarget, Sign, Significance, SnapTarget, Step, Unit,
};
use chronomock::calc_request::{
    answer, AnalysisAnswer, Answer, CalcRefusal, CalcRequest, CalendarLookup, Catalogue, MomentAnswer, Question,
};
use chronomock::calc_document::{
    calc_analysis_json, calc_moment_json, date_text, reading_shows_time, significance_of, time_written, PresetJson,
};
use chronomock::calendar::{
    add_business_days, holiday_on, is_business_day, nearest_business_day, outdated, Calendar, Holiday, HolidayRule,
};
use chronomock::calendar_catalogue::{calendar_entry, CalendarCatalogueJson, CalendarEntryJson, NameJson, NoteJson};
use chronomock::calendar_file::{calendar_from_text, read_calendar};
use chronomock::catalogue_file::{check_declared_id, is_valid_catalogue_id, CatalogueError};
use chronomock::grammar::{parse_base, parse_nearest, parse_set_time, parse_shift, parse_snap, parse_zone_to_bias};
use chronomock::preset::{
    calendar_for_market, duration_value, parameter_provenance, parse_preset, read_preset, ParamKind, ParamValue, Parameter,
    Preset, PresetError, PresetStage, Surface,
};
use chronomock::preset_catalogue::{
    preset_entry, BaseJson, CatalogueJson, ChoiceJson, MomentJson, ParameterJson, PresetEntryJson, StepJson, TimeModeJson,
};
// Both catalogues name their refusal `RefusedJson`, so each is written with its module.
use chronomock::{calendar_catalogue, preset_catalogue};
use chronomock::text::is_hidden_char;
use chronomock::{
    bias_label, call_json, civil_year_in_band, filetime_utc_to_wall, is_ascii_digits, zone_bias_in_range, CIVIL_YEAR_MAX,
    CIVIL_YEAR_MIN,
};
use proptest::prelude::*;

// --- What a caller can build ---------------------------------------------------------------------

/// A year: mostly ones people use, the band's own edges, and any year at all.
fn any_year() -> impl Strategy<Value = i64> {
    prop_oneof![
        4 => 1500i64..=2100,
        2 => CIVIL_YEAR_MIN..=CIVIL_YEAR_MAX,
        1 => prop::sample::select(vec![
            CIVIL_YEAR_MIN, CIVIL_YEAR_MAX, CIVIL_YEAR_MIN - 1, CIVIL_YEAR_MAX + 1, 0, -1, 1, 1601, 1970, 2038, 30_828,
            30_829, i64::MIN, i64::MAX,
        ]),
        1 => any::<i64>(),
    ]
}

/// A field: mostly inside `range`, its edges and one past them, and any value at all.
fn any_field(range: std::ops::RangeInclusive<u32>) -> impl Strategy<Value = u32> {
    let (low, high) = (*range.start(), *range.end());
    prop_oneof![
        6 => range,
        1 => prop::sample::select(vec![0, low, high, high + 1, u32::MAX]),
        1 => any::<u32>(),
    ]
}

/// A real date and time, built the one way a caller can: through [`CivilDateTime::new`].
fn a_date() -> impl Strategy<Value = CivilDateTime> {
    let year = prop_oneof![
        4 => 1500i64..=2100,
        2 => CIVIL_YEAR_MIN..=CIVIL_YEAR_MAX,
        1 => prop::sample::select(vec![CIVIL_YEAR_MIN, CIVIL_YEAR_MAX, 0, -1, 1601, 1970, 2038, 30_828, 30_829]),
    ];
    (year, 1u32..=12, 1u32..=31, 0u32..=23, 0u32..=59, 0u32..=59)
        .prop_filter_map("a day the month does not have", |(y, mo, d, h, mi, s)| CivilDateTime::new(y, mo, d, h, mi, s).ok())
}

/// A zone bias: inside the band, its edges, and any `i32`.
fn any_bias() -> impl Strategy<Value = i32> {
    prop_oneof![
        4 => -900i32..=900,
        1 => prop::sample::select(vec![-899, 899, -900, 900, i32::MIN, i32::MAX, 0]),
        1 => any::<i32>(),
    ]
}

/// A count: mostly small, and any `i64`.
fn any_count() -> impl Strategy<Value = i64> {
    prop_oneof![6 => -400i64..=400, 1 => prop::sample::select(vec![0, i64::MIN, i64::MAX, 100_001, -100_001]), 1 => any::<i64>()]
}

/// A text: anything at all, or a word the library reads, with or without a character changed.
fn any_text() -> impl Strategy<Value = String> {
    let words = prop::sample::select(vec![
        "today", "now", "2026-01-31T00:00:00", "2026-01-31", "04/08/2008", "31.01.2026", "1700000000", "1700000000000",
        "2026-01-31T00:00:00+02:00", "+1mo", "-3bd", "+18years", "end-of-month", "next-business-day", "23:59:59",
        "+05:45", "-12:00", "+14:59", "yyyy-MM-dd HH:mm:ss dddd MMMM tt", "us", "pl", "us-banking", "month-end", "",
        "-0009-05-05T00:00:00", "262143-12-31T23:59:59",
    ]);
    prop_oneof![
        3 => any::<String>(),
        3 => words.clone().prop_map(str::to_string),
        2 => (words, any::<prop::sample::Index>(), any::<char>()).prop_map(|(w, at, c)| {
            let mut chars: Vec<char> = w.chars().collect();
            if chars.is_empty() {
                return c.to_string();
            }
            let i = at.index(chars.len());
            chars[i] = c;
            chars.into_iter().collect()
        }),
    ]
}

/// The catalogue the library ships, read off disk the way a caller holding the files would.
fn shipped(kind: &str) -> Vec<(String, String)> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("catalogue").join(kind);
    let mut files: Vec<(String, String)> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|entry| {
            let path = entry.expect("a catalogue entry").path();
            let id = path.file_stem().and_then(|s| s.to_str()).expect("a file name").to_string();
            (id, std::fs::read_to_string(&path).expect("a catalogue file"))
        })
        .collect();
    files.sort();
    assert!(files.len() >= 3, "{}: the shipped catalogue is gone", dir.display());
    files
}

/// A drawn calendar file, mostly one the reader takes - the calendars a caller can hold - at the edges
/// of what a file may say: any weekend that leaves a working day, the earliest and latest years, holidays
/// in force from the first year a number can name to the last. Now and then a field reaches past what the
/// reader takes, and what comes back is nothing: the reader is the one door to a calendar.
fn a_calendar_text() -> impl Strategy<Value = String> {
    let weekday = prop::sample::select(vec!["sunday", "monday", "tuesday", "wednesday", "thursday", "friday", "saturday"]);
    // A weekend and the observance rule that goes with it: the shift rules are defined for Saturday and
    // Sunday, and any other weekend observes nothing.
    let week = prop_oneof![
        3 => prop::sample::select(vec!["sat_to_fri_sun_to_mon", "sun_to_mon", "weekend_to_mon", "none"])
            .prop_map(|observed| (vec!["saturday", "sunday"], observed)),
        2 => prop::collection::vec(weekday.clone(), 0..=6).prop_map(|days| (days, "none")),
        1 => (prop::collection::vec(weekday.clone(), 0..=7), prop::sample::select(vec!["sun_to_mon", "none", "every_day"])),
    ];
    let month = prop_oneof![8 => 1u32..=12, 1 => any_field(1..=12)];
    let rule = prop_oneof![
        (month.clone(), prop_oneof![8 => 1u32..=28, 2 => 29u32..=31, 1 => any_field(1..=31)])
            .prop_map(|(m, d)| format!(r#"{{"type":"fixed","month":{m},"day":{d}}}"#)),
        (month.clone(), any_field(1..=28), weekday.clone(), prop_oneof![8 => -6i32..=6, 1 => any::<i32>()])
            .prop_map(|(m, d, w, by)| format!(r#"{{"type":"fixed","month":{m},"day":{d},"move_if":{{"{w}":{by}}}}}"#)),
        (month.clone(), any_field(1..=31), weekday.clone())
            .prop_map(|(m, d, w)| format!(r#"{{"type":"weekday_on_or_after","month":{m},"day":{d},"weekday":"{w}"}}"#)),
        (month, weekday, prop_oneof![8 => prop::sample::select(vec![-1i64, 1, 2, 3, 4, 5]), 1 => any::<i32>().prop_map(i64::from)])
            .prop_map(|(m, w, o)| format!(r#"{{"type":"nth_weekday","month":{m},"weekday":"{w}","order":{o}}}"#)),
        prop_oneof![8 => -80i32..=250, 1 => any::<i32>()]
            .prop_map(|o| format!(r#"{{"type":"easter_offset","offset":{o}}}"#)),
    ];
    // The years a holiday is in force: open, or bounded anywhere a number reaches.
    let year = prop_oneof![2 => 1583i64..=2100, 1 => prop::sample::select(vec![i64::MIN, i64::MAX, 0, 9999]), 1 => any::<i64>()];
    let range = (prop::option::weighted(0.4, year.clone()), prop::option::weighted(0.4, year)).prop_map(|(from, to)| {
        match (from, to) {
            (Some(f), Some(t)) if f > t => (Some(t), Some(f)),
            other => other,
        }
    });
    let every = prop::option::weighted(0.3, prop_oneof![4 => 2u32..=9, 1 => any::<u32>()]);
    let left_out = prop::collection::vec(prop_oneof![4 => 1990i64..=2040, 1 => any::<i64>()], 0..=2);
    let holiday = (rule, range, every, left_out).prop_map(|(rule, (from, to), every, left_out)| {
        let every = every.map(|n| format!(r#","every_years":{n}"#)).unwrap_or_default();
        let left_out = if left_out.is_empty() { String::new() } else { format!(r#","not_in_years":{left_out:?}"#) };
        let from = from.map(|y| format!(r#","valid_from":{y}"#)).unwrap_or_default();
        let to = to.map(|y| format!(r#","valid_to":{y}"#)).unwrap_or_default();
        format!(r#""name":{{"en":"H","local":"H"}},"rule":{rule}{from}{to}{every}{left_out},"source":"s""#)
    });
    // The day the list was checked, and the first year it answers for, at most that day's year.
    let law = prop::sample::select(vec!["1583-01-01", "1900-02-28", "2026-07-01", "2028-02-29", "9999-12-31"]);
    let span = law.prop_flat_map(|law| {
        let law_year: i64 = law[..4].parse().expect("a year");
        (Just(law), prop_oneof![1583i64..=law_year, Just(1583), Just(law_year)])
    });
    (week, span, prop::collection::vec(holiday, 0..=5)).prop_map(|((weekend, observed), (law, valid_from), holidays)| {
        let weekend: Vec<String> = weekend.iter().map(|d| format!("\"{d}\"")).collect();
        // A holiday whose last year is before the calendar's first one never applies, and the reader
        // says so - kept, since that is a refusal too.
        let holidays: Vec<String> =
            holidays.iter().enumerate().map(|(i, body)| format!(r#"{{"id":"h{i}",{body}}}"#)).collect();
        format!(
            r#"{{"schema":"chronomock.calendar/1","id":"drawn","country":"XX","weekend":[{}],"observed":"{observed}","valid_from":{valid_from},"law_as_of":"{law}","source":"s","holidays":[{}]}}"#,
            weekend.join(","),
            holidays.join(",")
        )
    })
}

/// A calendar, or none: a shipped one, or one read from a drawn file.
fn a_calendar() -> impl Strategy<Value = Option<Calendar>> {
    let shipped: Vec<Calendar> =
        shipped("calendars").iter().map(|(id, text)| read_calendar(text, id, id).expect("a shipped calendar reads")).collect();
    prop_oneof![
        1 => Just(None),
        2 => prop::sample::select(shipped).prop_map(Some),
        2 => a_calendar_text().prop_map(|text| calendar_from_text(&text).ok()),
    ]
}

fn a_unit() -> impl Strategy<Value = Unit> {
    prop::sample::select(vec![
        Unit::Seconds, Unit::Minutes, Unit::Hours, Unit::Days, Unit::Weeks, Unit::Months, Unit::Quarters, Unit::Years,
        Unit::BusinessDays,
    ])
}

/// A step, with any value in each of its fields - `Step` is a public enum, so a caller builds it whole.
fn a_step() -> impl Strategy<Value = Step> {
    prop_oneof![
        (prop::sample::select(vec![Sign::Plus, Sign::Minus]), any_count(), a_unit())
            .prop_map(|(sign, amount, unit)| Step::Shift { sign, amount, unit }),
        (any_field(0..=23), any_field(0..=59), any_field(0..=59))
            .prop_map(|(hour, minute, second)| Step::SetTime { hour, minute, second }),
        prop::sample::select(vec![
            SnapTarget::StartOfMonth, SnapTarget::EndOfMonth, SnapTarget::StartOfQuarter, SnapTarget::EndOfQuarter,
            SnapTarget::StartOfYear, SnapTarget::EndOfYear,
        ])
        .prop_map(Step::Snap),
        prop::sample::select(vec![NearestTarget::NextBusinessDay, NearestTarget::PrevBusinessDay, NearestTarget::NextLeapDay])
            .prop_map(Step::Nearest),
        any_bias().prop_map(Step::Zone),
    ]
}

fn a_base() -> impl Strategy<Value = Base> {
    prop_oneof![Just(Base::Today), Just(Base::Now), a_date().prop_map(Base::Absolute), a_date().prop_map(Base::AbsoluteUtc)]
}

fn a_reading() -> impl Strategy<Value = DateReading> {
    prop::sample::select(vec![
        DateReading::Iso, DateReading::IsoOffset, DateReading::UsMonthDay, DateReading::PlDayMonth, DateReading::EpochSeconds,
        DateReading::EpochMillis,
    ])
}

/// A preset the library ships, read the way a caller reads it.
fn a_preset() -> impl Strategy<Value = Preset> {
    let texts = shipped("presets");
    prop::sample::select(texts).prop_map(|(id, text)| read_preset(&text, &id, &id).expect("a shipped preset reads"))
}

/// The text a caller passes for one parameter of each kind - mostly one that kind takes, at its edges,
/// and now and then any text. The property picks the one its parameter's kind reads.
fn a_param_text() -> impl Strategy<Value = (String, String, String, String, u8)> {
    let duration = (any_count(), prop::sample::select(vec!["days", "d", "business_days", "bd", "months", "years", "weeks", "hours", ""]))
        .prop_map(|(n, unit)| format!("{}{unit}", n.unsigned_abs()));
    let variant = prop::sample::select(chronomock::preset::VARIANTS.iter().map(|(word, _)| word.to_string()).collect::<Vec<_>>());
    (a_date().prop_map(|d| d.to_iso()), duration, variant, any_text(), 0u8..8)
}

/// A parameter value, with any value in its fields - `ParamValue` is a public enum.
fn a_param_value() -> impl Strategy<Value = ParamValue> {
    prop_oneof![
        a_date().prop_map(ParamValue::Date),
        (any_count(), a_unit()).prop_map(|(amount, unit)| ParamValue::Duration { amount, unit }),
        any_count().prop_map(ParamValue::Variant),
    ]
}

/// A word the library writes from a fixed set, as a caller can write any such word: one it knows, an
/// empty one, one it does not.
fn a_static_word() -> impl Strategy<Value = &'static str> {
    prop::sample::select(vec!["", "x", "days", "end_of_month", "next_business_day", "+", "-", "date", "on_day", "us-banking"])
}

/// Words by language, with any keys and texts.
fn some_texts() -> impl Strategy<Value = std::collections::BTreeMap<String, String>> {
    prop::collection::btree_map(any_text(), any_text(), 0..=2)
}

/// A calendar catalogue's entry and refusal, every field any value - the document takes them as given.
fn a_calendar_entry() -> impl Strategy<Value = CalendarEntryJson> {
    let name = prop::option::of((any_text(), any_text(), prop::option::of(any_text())));
    let note = prop::option::of((any_text(), prop::option::of(any_text())));
    (any_text(), any_text(), any_text(), name, note, any::<i64>(), any_text(), any_text()).prop_map(
        |(file, id, country, name, note, valid_from, law_as_of, fresh_until)| CalendarEntryJson {
            file,
            id,
            country,
            name: name.map(|(en, local, pl)| NameJson { en, local, pl }),
            note: note.map(|(en, pl)| NoteJson { en, pl }),
            valid_from,
            law_as_of,
            fresh_until,
        },
    )
}

fn a_calendar_refusal() -> impl Strategy<Value = calendar_catalogue::RefusedJson> {
    (any_text(), prop::option::of(any_text()), any_text())
        .prop_map(|(file, id, reason)| calendar_catalogue::RefusedJson { file, id, reason })
}

/// A preset catalogue's entry, every field any value.
fn a_preset_entry() -> impl Strategy<Value = PresetEntryJson> {
    let choice = (a_static_word(), any_count()).prop_map(|(label, days)| ChoiceJson { label, days });
    let default = prop_oneof![
        Just(serde_json::Value::Null),
        any_text().prop_map(serde_json::Value::String),
        any_count().prop_map(|n| serde_json::json!({ "amount": n, "unit": "d" })),
    ];
    let parameter = (any_text(), a_static_word(), some_texts(), default, prop::option::of(any_text()), prop::option::of(prop::collection::vec(choice, 0..=3)))
        .prop_map(|(id, kind, label, default, default_hint, choices)| ParameterJson { id, kind, label, default, default_hint, choices });
    let base = prop_oneof![
        Just(()).prop_map(|()| BaseJson::Today),
        Just(()).prop_map(|()| BaseJson::Now),
        any_text().prop_map(|at| BaseJson::Absolute { at }),
        any_text().prop_map(|at| BaseJson::AbsoluteUtc { at }),
        any_text().prop_map(|parameter| BaseJson::Parameter { parameter }),
    ];
    let step = prop_oneof![
        (prop::option::of(a_static_word()), prop::option::of(any_count()), prop::option::of(a_static_word()), prop::option::of(any_text()))
            .prop_map(|(sign, amount, unit, parameter)| StepJson::Shift { sign, amount, unit, parameter }),
        a_static_word().prop_map(|target| StepJson::Snap { target }),
        a_static_word().prop_map(|target| StepJson::Nearest { target }),
        any_text().prop_map(|time| StepJson::SetTime { time }),
        any_text().prop_map(|offset| StepJson::Zone { offset }),
    ];
    let moment = (base, prop::collection::vec(step, 0..=3)).prop_map(|(base, steps)| MomentJson { base, steps });
    let time_mode = (any_count(), any::<bool>()).prop_map(|(multiplier, scale_duration_clock)| TimeModeJson { multiplier, scale_duration_clock });
    (
        (any_text(), any_text(), any_text(), prop::option::of(any_text()), prop::option::of(a_static_word())),
        (some_texts(), some_texts(), time_mode, prop::collection::vec(parameter, 0..=2), moment),
    )
        .prop_map(|((file, id, applies_to, market, calendar), (name, explains, time_mode, parameters, moment))| PresetEntryJson {
            file, id, applies_to, market, calendar, name, explains, time_mode, parameters, moment,
        })
}

fn a_preset_refusal() -> impl Strategy<Value = preset_catalogue::RefusedJson> {
    (any_text(), prop::option::of(any_text()), any_text(), any::<i32>())
        .prop_map(|(file, id, reason, exit_code)| preset_catalogue::RefusedJson { file, id, reason, exit_code })
}

/// Everything an answer tells, read through its methods.
fn read_answer(outcome: &EvalOutcome) {
    let _ = (EvalOutcome::result(outcome), EvalOutcome::base(outcome), EvalOutcome::after_each(outcome));
    let _ = (EvalOutcome::result_bias(outcome), EvalOutcome::clamped(outcome), EvalOutcome::calendar_reach(outcome));
}

/// The words of what a date lands on.
fn read_marks(marks: Vec<Significance>) {
    for mark in marks {
        let _ = (Significance::key(&mark), Significance::label(&mark));
    }
}

/// Everything a holiday tells, its rule checked.
fn read_holiday(holiday: &Holiday) {
    let _ = (Holiday::id(holiday), Holiday::name_en(holiday), Holiday::name_local(holiday), Holiday::valid_from(holiday));
    let _ = (Holiday::valid_to(holiday), Holiday::source(holiday), HolidayRule::check(Holiday::rule(holiday)));
    let _ = (Holiday::name_pl(holiday), Holiday::every_years(holiday), Holiday::not_in_years(holiday));
}

/// A calendar refusal says what kind of fault it is, and why.
fn read_catalogue_refusal(e: &CatalogueError) {
    assert!(!CatalogueError::message(e).is_empty(), "a refusal with no sentence");
    let _ = CatalogueError::kind(e);
}

/// A preset refusal says why, and the code a command ends with for it.
fn read_preset_refusal(e: &PresetError) {
    let _ = (PresetError::exit_code(e), PresetError::message(e));
}

/// A preset refusal, with any sentence - `PresetError` is a public enum, so a caller builds it whole.
fn a_preset_refusal_of_any_words() -> impl Strategy<Value = PresetError> {
    prop_oneof![
        any_text().prop_map(PresetError::NotFound),
        any_text().prop_map(PresetError::BadFile),
        any_text().prop_map(PresetError::NotBuilt),
    ]
}

/// A refusal of the calculator says which failure it is, and why, whatever words it carries.
fn read_calc_refusal(refusal: &CalcRefusal) {
    let key = CalcRefusal::key(refusal);
    assert!(key.starts_with("calc."), "{refusal:?} is keyed {key}");
    let _ = (CalcRefusal::message(refusal, "pass --calendar"), CalcRefusal::message(refusal, ""));
}

/// Everything a computed moment tells, read through its methods, and its document written.
fn read_moment_answer(moment: &MomentAnswer) {
    let _ = (MomentAnswer::moment(moment), MomentAnswer::today(moment), MomentAnswer::calendar(moment));
    let _ = (MomentAnswer::calendar_from_market(moment), MomentAnswer::preset(moment), MomentAnswer::format(moment));
    read_answer(MomentAnswer::outcome(moment));
    let document = MomentAnswer::document(moment);
    assert!(document.starts_with(r#"{"schema":"chronomock.calc/1""#), "{document}");
}

/// Everything the readings of a date tell, and their document written.
fn read_analysis_answer(analysis: &AnalysisAnswer) {
    let _ = (DateAnalysis::is_ambiguous(AnalysisAnswer::analysis(analysis)), AnalysisAnswer::date(analysis));
    let _ = (AnalysisAnswer::now(analysis), AnalysisAnswer::zone_bias_min(analysis), AnalysisAnswer::calendar(analysis));
    let document = AnalysisAnswer::document(analysis);
    assert!(document.starts_with(r#"{"schema":"chronomock.calc/1""#), "{document}");
}

/// A refusal of a step, with any index and year in its fields - `EvalError` is a public enum.
fn an_eval_error() -> impl Strategy<Value = EvalError> {
    let index = prop_oneof![3 => 0usize..8, 1 => prop::sample::select(vec![usize::MAX, usize::MAX - 1]), 1 => any::<usize>()];
    prop_oneof![
        (prop::sample::select(vec!["zone", ""]), index.clone()).prop_map(|(kind, index)| EvalError::StepUnsupported { kind, index }),
        index.clone().prop_map(|index| EvalError::NeedsCalendar { index }),
        index.clone().prop_map(|index| EvalError::DegenerateCalendar { index }),
        index.clone().prop_map(|index| EvalError::Overflow { index }),
        index.clone().prop_map(|index| EvalError::BadSetTime { index }),
        Just(EvalError::BaseYearOutOfRange),
        Just(EvalError::BaseOverflow),
        Just(EvalError::BaseNotACivilDate),
        index.clone().prop_map(|index| EvalError::YearOutOfRange { index }),
        index.clone().prop_map(|index| EvalError::TooManyBusinessDays { index }),
        (index, any::<i64>()).prop_map(|(index, first_year)| EvalError::BeforeCalendar { index, first_year }),
    ]
}

/// A refusal of the calculator with any words in it - `CalcRefusal` is a public enum, so a caller writes it.
fn a_calc_refusal() -> impl Strategy<Value = CalcRefusal> {
    prop_oneof![
        any_bias().prop_map(CalcRefusal::Zone),
        Just(()).prop_map(|()| CalcRefusal::Now),
        (any_text(), any_text()).prop_map(|(id, message)| CalcRefusal::CalendarNotFound { id, message }),
        any_text().prop_map(CalcRefusal::CalendarUnreadable),
        (a_preset_refusal_of_any_words(), any::<bool>()).prop_map(|(error, file)| CalcRefusal::Preset {
            error,
            stage: if file { PresetStage::File } else { PresetStage::Parameters },
        }),
        (any_text(), any_text()).prop_map(|(id, applies_to)| CalcRefusal::PresetNotForCalculator { id, applies_to }),
        any_text().prop_map(CalcRefusal::MarketCalendar),
        any_text().prop_map(CalcRefusal::Analyze),
        an_eval_error().prop_map(CalcRefusal::Eval),
    ]
}

/// An id for the catalogue: mostly one it holds, in any case, and now and then any text.
fn a_catalogue_id(kind: &'static str) -> impl Strategy<Value = String> {
    let ids: Vec<String> = shipped(kind).into_iter().map(|(id, _)| id).collect();
    prop_oneof![
        4 => prop::sample::select(ids.clone()),
        1 => prop::sample::select(ids).prop_map(|id| id.to_uppercase()),
        1 => any_text(),
    ]
}

/// A question with any value in each of its fields - a public enum, so a caller writes it whole. A preset
/// is mostly one the library holds, filled with values its parameters take.
fn a_question() -> impl Strategy<Value = Question> {
    let format = || prop::option::weighted(0.3, any_text());
    let moment = (a_base(), prop::collection::vec(a_step(), 0..=4), format())
        .prop_map(|(base, steps, format)| Question::Moment { moment: MomentExpr { base, steps }, format });
    let preset = (a_preset(), a_catalogue_id("presets"), any::<bool>(), prop::collection::vec(a_param_text(), 3), format())
        .prop_map(|(preset, other, named_by_file, values, format)| {
            let mut params = HashMap::new();
            for (parameter, (date, duration, variant, text, odd)) in preset.parameters().iter().zip(values) {
                let value = match (odd, parameter.kind()) {
                    (0, _) => continue,
                    (1, _) => text,
                    (_, ParamKind::Date) => date,
                    (_, ParamKind::Duration) => duration,
                    (_, ParamKind::Variant) => variant,
                };
                params.insert(parameter.id().to_string(), value);
            }
            let id = if named_by_file { preset.id().to_string() } else { other };
            Question::Preset { id, params, format }
        });
    prop_oneof![3 => moment, 3 => preset, 1 => a_pasted_date().prop_map(|date| Question::Analyze { date })]
}

/// A request with any value in each of its fields - `CalcRequest` is a public struct, so a caller writes it.
fn a_request() -> impl Strategy<Value = CalcRequest> {
    (a_question(), a_now(), a_zone(), prop::option::weighted(0.6, a_catalogue_id("calendars")))
        .prop_map(|(question, now_utc, zone_bias_min, calendar)| CalcRequest { question, now_utc, zone_bias_min, calendar })
}

/// A catalogue a caller writes: for every id the same calendar, or a refusal in any words, and the
/// library's presets or a refusal of each.
#[derive(Debug)]
struct Drawn {
    calendar: Result<Calendar, CalendarLookup>,
    preset: Option<(u8, String)>,
}

impl Catalogue for Drawn {
    fn calendar(&self, _id: &str) -> Result<Calendar, CalendarLookup> {
        self.calendar.clone()
    }

    fn preset(&self, id: &str) -> Result<Preset, PresetError> {
        match &self.preset {
            None => BuiltIn.preset(id),
            Some((0, words)) => Err(PresetError::NotFound(words.clone())),
            Some((1, words)) => Err(PresetError::BadFile(words.clone())),
            Some((_, words)) => Err(PresetError::NotBuilt(words.clone())),
        }
    }
}

fn a_drawn_catalogue() -> impl Strategy<Value = Drawn> {
    let calendar = prop_oneof![
        3 => a_calendar().prop_filter_map("a calendar", |c| c).prop_map(Ok::<Calendar, CalendarLookup>),
        1 => any_text().prop_map(|e| Err(CalendarLookup::NotFound(e))),
        1 => any_text().prop_map(|e| Err(CalendarLookup::Unreadable(e))),
    ];
    (calendar, prop::option::weighted(0.25, (0u8..3, any_text()))).prop_map(|(calendar, preset)| Drawn { calendar, preset })
}

/// A zone a request names: mostly one inside the band, and any bias now and then.
fn a_zone() -> impl Strategy<Value = i32> {
    prop_oneof![6 => -899i32..=899, 1 => any_bias()]
}

/// "Now": mostly a present a machine's clock can give, and now and then any date.
fn a_now() -> impl Strategy<Value = CivilDateTime> {
    prop_oneof![
        4 => (1970i64..=2100, 1u32..=12, 1u32..=28, 0u32..=23, 0u32..=59, 0u32..=59)
            .prop_map(|(y, mo, d, h, mi, s)| CivilDateTime::new(y, mo, d, h, mi, s).expect("a date")),
        1 => a_date(),
    ]
}

/// A pasted date: mostly one written a way the calculator reads, and now and then any text.
fn a_pasted_date() -> impl Strategy<Value = String> {
    prop_oneof![
        2 => prop::sample::select(vec![
            "04/08/2008", "31.01.2026", "1700000000", "1700000000000", "2026-01-31T00:00:00+02:00", "2026-01-31T10:00:00",
            "2026-01-31",
        ])
        .prop_map(str::to_string),
        1 => any_text(),
    ]
}

/// A request as text, shaped like its question - a moment from steps, a preset, a pasted date or a
/// catalogue - with a value each field takes or any text in it, and now and then any text at all, or
/// fields of one question in another. Built through serde_json, so a drawn string is always written as
/// valid JSON and the request is read past its JSON.
fn a_request_text() -> impl Strategy<Value = String> {
    let calendar = || prop::option::weighted(0.5, a_catalogue_id("calendars"));
    let preset = (at(), a_question(), calendar()).prop_filter_map("a preset", |((now, zone), question, calendar)| {
        let Question::Preset { id, params, format } = question else { return None };
        let mut request = serde_json::json!({ "op": "calc", "now": now, "zone": zone, "preset": id });
        if !params.is_empty() {
            let params: serde_json::Map<String, serde_json::Value> = params.into_iter().map(|(k, v)| (k, v.into())).collect();
            request["params"] = params.into();
        }
        put(&mut request, "calendar", calendar);
        put(&mut request, "format", format);
        Some(request.to_string())
    });
    let pasted = (at(), a_pasted_date(), calendar()).prop_map(|((now, zone), date, calendar)| {
        let mut request = serde_json::json!({ "op": "analyze", "now": now, "zone": zone, "date": date });
        put(&mut request, "calendar", calendar);
        request.to_string()
    });
    let catalogue = prop::sample::select(vec![r#"{"op":"calendars"}"#, r#"{"op":"presets"}"#]).prop_map(str::to_string);
    // Fields of one question in another.
    let mixed = (a_steps_request(), prop::sample::select(vec!["date", "preset", "params", "op", "dir", "now"]), any_text())
        .prop_map(|(request, key, value)| {
            let mut request: serde_json::Value = serde_json::from_str(&request).expect("a request");
            request[key] = value.into();
            request.to_string()
        });
    prop_oneof![4 => a_steps_request(), 4 => preset, 2 => pasted, 1 => catalogue, 1 => mixed, 1 => any_text(), 1 => any::<String>()]
}

/// A word a field takes, or any text now and then.
fn word(words: Vec<&'static str>) -> impl Strategy<Value = String> {
    prop_oneof![5 => prop::sample::select(words).prop_map(str::to_string), 1 => any_text()]
}

/// `now` and `zone` as a request writes them.
fn at() -> impl Strategy<Value = (String, String)> {
    // Any text in either is refused before the question is read, so it comes seldom enough for most
    // requests to reach the calculator.
    let now = prop_oneof![
        8 => a_now().prop_map(|d| format!("{}Z", d.to_iso())),
        2 => a_now().prop_map(|d| format!("{}.123Z", d.to_iso())),
        1 => any_text(),
    ];
    let zone = prop_oneof![
        12 => prop::sample::select(vec!["+01:00", "-05:00", "+00:00", "+14:59", "-14:59", "+05:45"]).prop_map(str::to_string),
        1 => Just("+15:00".to_string()),
        1 => any_text(),
    ];
    (now, zone)
}

/// A `calc` request for a moment from a base and steps, as text.
fn a_steps_request() -> impl Strategy<Value = String> {
    // A step and a value its flag takes, mostly, and now and then any key with any text.
    let step = prop_oneof![
        8 => prop::sample::select(vec![
            ("shift", "+1mo"), ("shift", "-3bd"), ("shift", "+18years"), ("shift", "+90d"), ("set_time", "23:59:59"),
            ("snap", "end-of-month"), ("snap", "start-of-quarter"), ("nearest", "next-business-day"),
            ("nearest", "prev-business-day"), ("to_zone", "+05:45"),
        ])
        .prop_map(|(key, value)| (key, value.to_string())),
        1 => (prop::sample::select(vec!["shift", "set_time", "snap", "nearest", "to_zone", "zone"]), any_text()),
    ];
    let base = prop::option::weighted(
        0.6,
        prop_oneof![
            4 => prop::sample::select(vec![
                (false, "today"), (false, "now"), (false, "2026-01-31T00:00:00"), (true, "1970-01-01T00:00:00Z"),
                (true, "2038-01-19T03:14:07"),
            ])
            .prop_map(|(utc, base)| (utc, base.to_string())),
            1 => (any::<bool>(), any_text()),
        ],
    );
    let calendar = prop::option::weighted(0.5, a_catalogue_id("calendars"));
    let format = prop::option::weighted(0.2, word(vec!["dd.MM.yyyy", "yyyy-MM-dd HH:mm:ss dddd", "MMMM tt"]));
    (at(), base, prop::option::weighted(0.8, prop::collection::vec(step, 0..=4)), calendar, format).prop_map(
        |((now, zone), base, steps, calendar, format)| {
            let mut request = serde_json::json!({ "op": "calc", "now": now, "zone": zone });
            if let Some((utc, base)) = base {
                request[if utc { "base_utc" } else { "base" }] = base.into();
            }
            if let Some(steps) = steps {
                request["steps"] = steps.into_iter().map(|(key, value)| serde_json::json!({ key: value })).collect();
            }
            put(&mut request, "calendar", calendar);
            put(&mut request, "format", format);
            request.to_string()
        },
    )
}

/// A field of a request, when there is a value for it.
fn put(request: &mut serde_json::Value, key: &str, value: Option<String>) {
    if let Some(value) = value {
        request[key] = value.into();
    }
}

/// A count of cases that keeps a run of the whole file under a minute in a debug build, where the
/// business-day walks are slowest. The weekly long run raises it through `PROPTEST_CASES`.
fn config() -> ProptestConfig {
    ProptestConfig { cases: 96, ..ProptestConfig::default() }
}

// --- What a caller does with it ------------------------------------------------------------------

proptest! {
    #![proptest_config(config())]

    /// Any six fields give a date or the sentence refusing them, and a date gives its fields back.
    #[test]
    fn a_date_is_built_from_any_fields_or_refused(
        year in any_year(), month in any_field(1..=12), day in any_field(1..=31),
        hour in any_field(0..=23), minute in any_field(0..=59), second in any_field(0..=59),
    ) {
        match CivilDateTime::new(year, month, day, hour, minute, second) {
            Ok(date) => {
                let fields = (CivilDateTime::year(&date), CivilDateTime::month(&date), CivilDateTime::day(&date));
                let time = (CivilDateTime::hour(&date), CivilDateTime::minute(&date), CivilDateTime::second(&date));
                prop_assert_eq!((fields, time), ((year, month, day), (hour, minute, second)));
                prop_assert_eq!(parse_civil_datetime(&CivilDateTime::to_iso(&date)), Ok(date));
            }
            Err(refusal) => prop_assert!(!refusal.to_string().is_empty()),
        }
    }

    /// Every function of a date, a zone and a calendar answers.
    #[test]
    fn every_function_of_a_date_answers(
        date in a_date(), today in a_date(), bias in any_bias(), calendar in a_calendar(),
        mask in any_text(), count in any_count(), year in any_year(), instant in any::<i64>(),
    ) {
        let _ = (CivilDateTime::to_filetime_utc(&date, bias), CivilDateTime::at_midnight(&date), formats(&date, bias));
        let _ = format_with_mask(&date, &mask);
        let _ = (metadata(&date, &today), date_text(&date));
        read_marks(significance(&date, bias, calendar.as_ref()));
        let _ = significance_of(&date, bias, calendar.as_ref(), &today, Some(&date));
        let _ = (filetime_utc_to_wall(instant, bias), bias_label(bias), zone_bias_in_range(bias), civil_year_in_band(year));
        if let Some(calendar) = &calendar {
            let _ = (holiday_on(&date, calendar), is_business_day(&date, calendar), outdated(calendar, &today, &date));
            let walks = [nearest_business_day(&date, true, calendar), nearest_business_day(&date, false, calendar)];
            for day in walks.into_iter().chain([add_business_days(&date, count, calendar)]).flatten() {
                // A date the library hands back is one it can take: a walk does not leave the year band.
                prop_assert!(civil_year_in_band(CivilDateTime::year(&day)), "a walk from {:?} reached {:?}", date, day);
            }
            let _ = Calendar::judges_year(calendar, year);
            let _ = (Calendar::id(calendar), Calendar::country(calendar), Calendar::weekend(calendar), Calendar::observed(calendar));
            let _ = (Calendar::valid_from(calendar), Calendar::law_as_of(calendar), Calendar::fresh_until(calendar));
            Calendar::holidays(calendar).iter().for_each(read_holiday);
        }
    }

    /// A moment of any base and any steps is evaluated or refused, and its answer is written.
    #[test]
    fn a_moment_of_any_steps_is_evaluated_or_refused(
        base in a_base(), steps in prop::collection::vec(a_step(), 0..=6), now in a_date(), bias in any_bias(),
        calendar in a_calendar(), mask in prop::option::of(any_text()), instant in any::<i64>(), today in a_date(),
    ) {
        for step in &steps {
            let _ = (fixed_shift_ticks(step), step_instant(instant, bias, step));
            let _ = match step {
                Step::Shift { unit, .. } => Unit::name(unit),
                Step::Snap(target) => SnapTarget::label(target),
                Step::Nearest(target) => NearestTarget::label(target),
                Step::SetTime { .. } | Step::Zone(_) => "",
            };
        }
        let expr = MomentExpr { base, steps };
        match eval(&expr, &EvalContext { now, zone_bias_min: bias, calendar: calendar.as_ref() }) {
            Ok(outcome) => {
                read_answer(&outcome);
                let preset = PresetJson { id: "p".into(), name: "P".into(), explains: "E".into() };
                let _ = calc_moment_json(&outcome, &today, calendar.as_ref(), mask.as_deref(), Some(preset));
            }
            Err(e) => {
                let _ = format!("{e:?}");
            }
        }
    }

    /// An analysis whose readings a caller wrote, any of them, is still written. Its one field is public
    /// on purpose: the readings stand on their own, each a reading and the date it gives.
    #[test]
    fn an_analysis_with_any_readings_is_still_written(
        readings in prop::collection::vec((a_reading(), a_date()), 0..=3), input in any_text(),
        now in a_date(), zone in prop::option::of(any_bias()), calendar in a_calendar(), written in any::<bool>(),
    ) {
        for (reading, _) in &readings {
            let _ = (reading_shows_time(*reading, written), DateReading::key(reading), DateReading::label(reading));
            let _ = DateReading::is_instant(reading);
        }
        let analysis = DateAnalysis { readings };
        let _ = (analysis.is_ambiguous(), calc_analysis_json(&analysis, &input, &now, zone, calendar.as_ref()));
    }

    /// Any text is read or refused by every reader of text the library has.
    #[test]
    fn any_text_is_read_or_refused(text in any_text(), other in any_text(), bias in any_bias(), amount in any_count(), c in any::<char>()) {
        let _ = (parse_civil_datetime(&text), time_written(&text), is_ascii_digits(&text), is_hidden_char(c));
        if let Ok(analysis) = analyze_date(&text, bias) {
            let _ = analysis.is_ambiguous();
        }
        let _ = (parse_base(&text), parse_shift(&text), parse_snap(&text), parse_nearest(&text), parse_set_time(&text));
        let _ = (parse_zone_to_bias(&text), is_valid_catalogue_id(&text), calendar_for_market(Some(&text)));
        let _ = (calendar_from_text(&text), read_calendar(&text, &other, &other), check_declared_id("calendar", &other, &text, &other));
        let _ = (parse_preset(&text), read_preset(&text, &other, &other), duration_value(&other, amount, &text));
        let _ = (Surface::takes(Surface::Calculator, &text), Surface::takes(Surface::Substitution, &text));
        let calendar = calendar_entry(other.clone(), &other, || Ok(text.clone()));
        let preset = preset_entry(other.clone(), &other, || Ok(text.clone()));
        let _ = CalendarCatalogueJson::new(other.clone(), calendar.ok().into_iter().collect(), Vec::new());
        let _ = CatalogueJson::new(other, preset.ok().into_iter().collect(), Vec::new());
        let _ = (builtin::calendar(&text), builtin::preset(&text), BuiltIn.calendar(&text), BuiltIn.preset(&text));
    }

    /// A shipped catalogue file with one character changed is read or refused, and a refusal says why.
    #[test]
    fn a_catalogue_file_with_a_character_changed_is_read_or_refused(
        at in any::<prop::sample::Index>(), c in any::<char>(), calendar in any::<bool>(), pick in any::<prop::sample::Index>(),
    ) {
        let files = shipped(if calendar { "calendars" } else { "presets" });
        let (id, text) = &files[pick.index(files.len())];
        let mut chars: Vec<char> = text.chars().collect();
        let i = at.index(chars.len());
        chars[i] = c;
        let changed: String = chars.into_iter().collect();
        if calendar {
            if let Err(e) = read_calendar(&changed, id, id) {
                read_catalogue_refusal(&e);
            }
        } else if let Err(e) = read_preset(&changed, id, id) {
            read_preset_refusal(&e);
        }
    }

    /// A shipped preset is filled from any values or refused, and the moment it fills is evaluated or refused.
    #[test]
    fn a_preset_is_filled_from_any_values_or_refused(
        preset in a_preset(), values in prop::collection::vec(a_param_text(), 3), target in prop::option::of(a_date()),
        now in a_date(), bias in any_bias(), calendar in a_calendar(), substitution in any::<bool>(),
        drawn in prop::collection::vec(a_param_value(), 3),
    ) {
        let _ = (Preset::id(&preset), Preset::name_en(&preset), Preset::explains_en(&preset), Preset::names(&preset));
        let _ = (Preset::explanations(&preset), Preset::applies_to(&preset), Preset::time_mode(&preset));
        let _ = (Preset::market(&preset), calendar_for_market(preset.market()));
        let mut given = HashMap::new();
        let mut any_values = HashMap::new();
        for ((parameter, (date, duration, variant, text, odd)), drawn) in Preset::parameters(&preset).iter().zip(values).zip(drawn) {
            let _ = (Parameter::id(parameter), ParamKind::name(Parameter::kind(parameter)), Parameter::labels(parameter));
            // One in eight is left out, so the default or the hint fills it, and one in eight is any text.
            let value = match (odd, parameter.kind()) {
                (0, _) => continue,
                (1, _) => text,
                (_, ParamKind::Date) => date,
                (_, ParamKind::Duration) => duration,
                (_, ParamKind::Variant) => variant,
            };
            given.insert(parameter.id().to_string(), value);
            any_values.insert(parameter.id().to_string(), drawn);
        }
        let _ = parameter_provenance(preset.parameters(), &given, &any_values);
        let surface = if substitution { Surface::Substitution } else { Surface::Calculator };
        let Ok(preset) = Preset::for_surface(preset, surface) else { return Ok(()) };
        match Preset::fill(&preset, &given, target) {
            Ok((filled, expr)) => {
                let _ = parameter_provenance(preset.parameters(), &given, &filled);
                let _ = eval(&expr, &EvalContext { now, zone_bias_min: bias, calendar: calendar.as_ref() });
            }
            Err((e, _stage)) => read_preset_refusal(&e),
        }
    }

    /// A catalogue document takes the entries it is given, any of them, and is written as JSON.
    #[test]
    fn a_catalogue_document_holds_any_entries(
        dir in any_text(),
        calendars in prop::collection::vec(a_calendar_entry(), 0..=2), calendar_refusals in prop::collection::vec(a_calendar_refusal(), 0..=2),
        presets in prop::collection::vec(a_preset_entry(), 0..=2), preset_refusals in prop::collection::vec(a_preset_refusal(), 0..=2),
    ) {
        let calendars = CalendarCatalogueJson::new(dir.clone(), calendars, calendar_refusals);
        let presets = CatalogueJson::new(dir, presets, preset_refusals);
        prop_assert!(serde_json::to_string(&calendars).is_ok());
        prop_assert!(serde_json::to_string(&presets).is_ok());
        // And the documents of the built-in catalogue, which take nothing from a caller.
        prop_assert!(builtin::calendar_catalogue().refused.is_empty() && builtin::preset_catalogue().refused.is_empty());
    }

    /// A preset refusal a caller wrote, with any sentence, still says its code and its words.
    #[test]
    fn a_preset_refusal_of_any_words_is_read(e in a_preset_refusal_of_any_words()) {
        read_preset_refusal(&e);
    }

    /// A refusal a caller wrote, with any words and any step number, is keyed and said.
    #[test]
    fn a_refusal_of_any_words_is_said(refusal in a_calc_refusal(), e in an_eval_error(), hint in any_text()) {
        read_calc_refusal(&refusal);
        prop_assert!(EvalError::key(&e).starts_with("calc."));
        let _ = EvalError::message(&e, &hint);
    }

    /// A request with any value in each field is answered or refused, through the built-in catalogue and
    /// through one a caller writes.
    #[test]
    fn any_request_is_answered_or_refused(request in a_request(), drawn in a_drawn_catalogue(), built_in in any::<bool>()) {
        let result = if built_in { answer(&request, &BuiltIn) } else { answer(&request, &drawn) };
        match result {
            Ok(Answer::Moment(moment)) => read_moment_answer(&moment),
            Ok(Answer::Analysis(analysis)) => read_analysis_answer(&analysis),
            Err(refusal) => read_calc_refusal(&refusal),
        }
    }

    /// Any text gets one JSON document back: an answer or a refusal, never a panic and never nothing.
    #[test]
    fn any_text_gets_one_json_document(text in a_request_text()) {
        let document = call_json(&text);
        let parsed: serde_json::Value = serde_json::from_str(&document).map_err(|e| TestCaseError::fail(format!("{e}: {document}")))?;
        let schema = parsed["schema"].as_str().unwrap_or("none");
        prop_assert!(
            ["chronomock.calc/1", "chronomock.calendars/1", "chronomock.presets/1", "chronomock.error/1"].contains(&schema),
            "{}", document
        );
        prop_assert!(!document.contains('\n'), "{}", document);
    }

    /// A holiday rule is a public enum, so any rule a caller writes is checked or refused.
    #[test]
    fn any_holiday_rule_is_checked(
        month in any::<u32>(),
        day in any::<u32>(),
        weekday in any::<u32>(),
        order in any::<i32>(),
        offset in any::<i32>(),
        moves in prop::array::uniform7(any::<i32>()),
    ) {
        for rule in [
            HolidayRule::Fixed { month, day },
            HolidayRule::FixedMoved { month, day, moves },
            HolidayRule::FixedMoved { month: 1 + month % 12, day: 1 + day % 31, moves },
            HolidayRule::WeekdayOnOrAfter { month, day, weekday },
            HolidayRule::NthWeekday { month, weekday, order },
            HolidayRule::EasterOffset { offset },
        ] {
            let _ = rule.check();
        }
    }
}
