// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
// MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The calculator's answer, `chronomock.calc/1`: a moment built from steps, or a pasted date read every
//! way it can be read.
//!
//! Built from the engine's typed results ([`EvalOutcome`](crate::calc::EvalOutcome),
//! [`DateAnalysis`](crate::calc::DateAnalysis)) and the "now" the caller
//! hands over - no clock and no file here. The program writes it for `calc --json` and the window reads
//! it over the same boundary the substitution side uses (ADR-6), so the text a person reads and the
//! document a program reads come from one evaluation and cannot disagree. Contract keys are public names
//! (rule 17): an added field does not bump the schema, a changed one does (docs/04 3).

use serde::Serialize;

use crate::calc::{CivilDateTime, DateAnalysis, DateReading, EvalOutcome, Significance};
use crate::calendar::Calendar;
use crate::calendar_catalogue::NameJson;

/// The machine shape of the calculator's answer - additive fields only, like every other `chronomock.*/1`.
pub const CALC_SCHEMA: &str = "chronomock.calc/1";

#[derive(Serialize)]
struct CalcJson {
    schema: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    moment: Option<MomentJson>,
    #[serde(skip_serializing_if = "Option::is_none")]
    analysis: Option<AnalysisJson>,
}

/// One step whose day was clamped to a shorter month, with both days so a client can word it itself.
/// `step` is 1-based, matching the human render and every other step reference in this contract.
#[derive(Serialize)]
struct ClampedStepJson {
    step: usize,
    requested_day: u32,
    clamped_to: u32,
}

#[derive(Serialize)]
struct MomentJson {
    /// The result moment as ISO wall-clock in `zone_bias_min`.
    iso: String,
    /// Result-zone bias in minutes (UTC = local + bias) - a `zone` step may move it off the session zone.
    zone_bias_min: i32,
    base: String,
    /// The intermediate result after each step, in order.
    steps: Vec<String>,
    formats: FormatsJson,
    metadata: MetadataJson,
    /// Stable significance tokens (Significance::key) - empty when the date hits no landmark.
    significance: Vec<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    custom_format: Option<String>,
    /// Letter runs in the mask that are not format tokens, so a client can say so instead of showing
    /// raw mask letters as if they were a rendered date. Omitted when the mask was fully understood,
    /// which keeps the common result unchanged (an added field does not bump the schema, docs/04 3).
    #[serde(skip_serializing_if = "Option::is_none")]
    custom_format_unknown: Option<Vec<String>>,
    /// Steps where a month-folding shift clamped the day to a shorter month. Omitted when none did.
    /// The GUI shows no intermediate steps, so without this a clamp is invisible there: the reader
    /// sees a day that changed and no reason for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    clamped_steps: Option<Vec<ClampedStepJson>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    preset: Option<PresetJson>,
}

#[derive(Serialize)]
struct FormatsJson {
    iso_date: String,
    iso_datetime: String,
    us: String,
    pl: String,
    /// Instant-based formats are null outside the representable FILETIME range (never a wrong number).
    epoch_seconds: Option<i64>,
    epoch_millis: Option<i64>,
    filetime: Option<i64>,
    rfc1123: Option<String>,
}

#[derive(Serialize)]
struct MetadataJson {
    weekday: &'static str,
    iso_week_year: i64,
    iso_week: u32,
    us_week: u32,
    day_of_year: u32,
    quarter: u32,
    is_leap_year: bool,
    days_from_today: i64,
    /// null when no calendar was supplied, or when the date is before the years it covers
    /// (`calendar_valid_from`) - otherwise whether the date is a business day.
    business_day: Option<bool>,
    /// The holiday's English name, or null (no calendar, a date it does not cover, or not a holiday -
    /// business_day disambiguates).
    holiday: Option<String>,
    /// The same holiday's names in every language its calendar gives - English, the country's own, and
    /// Polish - or null where `holiday` is. Additive.
    holiday_names: Option<NameJson>,
    /// The calendar id that decided the two fields above, or null when none was supplied. Added because
    /// they are a JUDGEMENT rather than a fact: a Sunday is not a business day under the calendars we
    /// ship and is one under a calendar whose weekend is Friday and Saturday. The text output has always
    /// named it ("business day  no  (us-banking)") and the machine output did not, so a consumer reading
    /// the JSON could not tell which calendar it was reading. Additive, so no schema version (docs/04 3).
    calendar: Option<String>,
    /// The first year that calendar answers for, or null without one. A date before it has
    /// `business_day` and `holiday` null and the `before_calendar` mark (R4-S20). Additive.
    calendar_valid_from: Option<i64>,
    /// The day that calendar's holidays were checked against the law (`YYYY-MM-DD`), or null without
    /// one - what the `calendar_outdated` mark is measured from (R4/20). Additive.
    calendar_law_as_of: Option<String>,
}

/// The preset a moment came from, named in the answer with its authored framing (docs/04 4.2).
#[derive(Serialize)]
pub struct PresetJson {
    /// The id of the preset.
    pub id: String,
    /// The preset's name in English.
    pub name: String,
    /// What the preset tests and why, in English.
    pub explains: String,
}

#[derive(Serialize)]
struct AnalysisJson {
    input: String,
    ambiguous: bool,
    /// The session zone the analysis was read in (UTC = local + bias). An epoch reading is an instant,
    /// and its `iso` is a wall clock in this zone - without the field a client got that wall clock
    /// with no way to say whose it was (R4-N36). `days_from_today` counts from today in it too. A
    /// date written as fields does not move with it. Additive, so no schema version (docs/04 3).
    zone_bias_min: i32,
    readings: Vec<ReadingJson>,
}

#[derive(Serialize)]
struct ReadingJson {
    /// Stable reading token (DateReading::key): iso / us_month_day / pl_day_month / epoch_seconds /
    /// epoch_millis.
    reading: &'static str,
    iso: String,
    /// Whether the reading is an instant (a number of seconds or milliseconds since 1970) - its wall
    /// clock is the analysis zone's, which a date written as fields is not. Additive (R4-S23).
    instant: bool,
    /// The time of day the reading has to show, `HH:MM:SS`, or null - the rule the text output follows
    /// (`reading_shows_time`), so a client shows what the CLI shows instead of deciding it again from
    /// `iso`, where every date reads as midnight. Additive (R4-S23).
    time: Option<String>,
    significance: Vec<&'static str>,
    metadata: MetadataJson,
}

fn formats_json(civil: &CivilDateTime, bias: i32) -> FormatsJson {
    let f = crate::calc::formats(civil, bias);
    FormatsJson {
        iso_date: f.iso_date,
        iso_datetime: f.iso_datetime,
        us: f.us,
        pl: f.pl,
        epoch_seconds: f.epoch_seconds,
        epoch_millis: f.epoch_millis,
        filetime: f.filetime,
        rfc1123: f.rfc1123,
    }
}

fn metadata_json(civil: &CivilDateTime, now: &CivilDateTime, calendar: Option<&Calendar>) -> MetadataJson {
    let m = crate::calc::metadata(civil, now);
    // A calendar says nothing about a date before its first year - not "a business day", not "no
    // holiday" - where its rules were not the ones in force (R4-S20).
    let judging = calendar.filter(|cal| cal.judges_year(civil.year));
    let business_day = judging.map(|cal| crate::calendar::is_business_day(civil, cal));
    let holiday = judging.and_then(|cal| crate::calendar::holiday_on(civil, cal));
    MetadataJson {
        weekday: m.weekday,
        iso_week_year: m.iso_week_year,
        iso_week: m.iso_week,
        us_week: m.us_week,
        day_of_year: m.day_of_year,
        quarter: m.quarter,
        is_leap_year: m.is_leap_year,
        days_from_today: m.days_from_today,
        business_day,
        holiday: holiday.map(|h| h.name_en.clone()),
        holiday_names: holiday.map(|h| NameJson { en: h.name_en.clone(), local: h.name_local.clone(), pl: h.name_pl.clone() }),
        calendar: calendar.map(|cal| cal.id.clone()),
        calendar_valid_from: calendar.and_then(|cal| cal.valid_from),
        calendar_law_as_of: calendar.and_then(|cal| cal.law_as_of).map(|law| date_text(&law)),
    }
}

/// A civil date as `YYYY-MM-DD`, the way a calendar file writes `law_as_of`.
pub fn date_text(civil: &CivilDateTime) -> String {
    let iso = civil.to_iso();
    iso.split('T').next().unwrap_or(&iso).to_string()
}

/// What `civil` lands on, with the calendar's say about itself. `before_calendar` comes from the engine.
/// `calendar_outdated` is added here, where today is known: the calendar decided something after the day
/// its holidays were checked against the law, more than a year ago - about `civil` itself, or about
/// `reach`, the latest day a business-day step judged on the way (R4/20, the owner's case of data from
/// 2030 read in 2032). One list for the document and for the text a person reads.
pub fn significance_of(
    civil: &CivilDateTime,
    bias: i32,
    calendar: Option<&Calendar>,
    today: &CivilDateTime,
    reach: Option<&CivilDateTime>,
) -> Vec<Significance> {
    let mut marks = crate::calc::significance(civil, bias, calendar);
    if let Some(cal) = calendar {
        let judged_here = cal.judges_year(civil.year) && crate::calendar::outdated(cal, today, civil);
        if judged_here || reach.is_some_and(|day| crate::calendar::outdated(cal, today, day)) {
            marks.push(Significance::CalendarOutdated);
        }
    }
    marks
}

fn significance_keys(
    civil: &CivilDateTime,
    bias: i32,
    calendar: Option<&Calendar>,
    today: &CivilDateTime,
    reach: Option<&CivilDateTime>,
) -> Vec<&'static str> {
    significance_of(civil, bias, calendar, today, reach).iter().map(|s| s.key()).collect()
}

/// The answer for a moment built from steps, as one line of JSON.
pub fn calc_moment_json(
    outcome: &EvalOutcome,
    // Now, read in the RESULT's zone (`outcome.result_bias`), which is where `days_from_today` has to
    // count from (R4-N31): from -12:00 re-expressed in +14:00, the very same instant was a day away.
    today: &CivilDateTime,
    calendar: Option<&Calendar>,
    format_mask: Option<&str>,
    preset: Option<PresetJson>,
) -> String {
    let result = outcome.result();
    let bias = outcome.result_bias;
    let rendered_mask = format_mask.map(|m| crate::calc::format_with_mask(&result, m));
    let moment = MomentJson {
        iso: result.to_iso(),
        zone_bias_min: bias,
        base: outcome.base.to_iso(),
        steps: outcome.after_each.iter().map(|c| c.to_iso()).collect(),
        formats: formats_json(&result, bias),
        metadata: metadata_json(&result, today, calendar),
        significance: significance_keys(&result, bias, calendar, today, outcome.calendar_reach.as_ref()),
        custom_format: rendered_mask.as_ref().map(|r| r.text.clone()),
        custom_format_unknown: rendered_mask
            .as_ref()
            .filter(|r| !r.unknown.is_empty())
            .map(|r| r.unknown.clone()),
        clamped_steps: (!outcome.clamped.is_empty()).then(|| {
            outcome
                .clamped
                .iter()
                .map(|(i, asked)| ClampedStepJson {
                    step: i + 1,
                    requested_day: *asked,
                    clamped_to: outcome.after_each[*i].day,
                })
                .collect()
        }),
        preset,
    };
    let doc = CalcJson { schema: CALC_SCHEMA, moment: Some(moment), analysis: None };
    serde_json::to_string(&doc).unwrap_or_else(|e| format!(r#"{{"error":"serialize: {e}"}}"#))
}

/// The answer for a pasted date read every way it can be read, as one line of JSON.
pub fn calc_analysis_json(
    analysis: &DateAnalysis,
    input: &str,
    now: &CivilDateTime,
    zone_bias_min: Option<i32>,
    calendar: Option<&Calendar>,
) -> String {
    let bias = zone_bias_min.unwrap_or(0);
    let written = time_written(input);
    let readings = analysis
        .readings
        .iter()
        .map(|(reading, civil)| ReadingJson {
            reading: reading.key(),
            iso: civil.to_iso(),
            instant: reading.is_instant(),
            time: reading_shows_time(*reading, written)
                .then(|| format!("{:02}:{:02}:{:02}", civil.hour, civil.minute, civil.second)),
            significance: significance_keys(civil, bias, calendar, now, None),
            metadata: metadata_json(civil, now, calendar),
        })
        .collect();
    let doc = CalcJson {
        schema: CALC_SCHEMA,
        moment: None,
        analysis: Some(AnalysisJson {
            input: input.to_string(),
            ambiguous: analysis.is_ambiguous(),
            zone_bias_min: bias,
            readings,
        }),
    };
    serde_json::to_string(&doc).unwrap_or_else(|e| format!(r#"{{"error":"serialize: {e}"}}"#))
}

/// Whether the input wrote a time of day, read the way `analyze_date` reads it. A time written as
/// midnight is still a time someone wrote, and the reading repeats it rather than dropping it.
pub fn time_written(input: &str) -> bool {
    input.trim().contains(['T', ' '])
}

/// Whether a reading has a time of day to show: always for an epoch reading, which names an instant
/// down to the second, and for an ISO reading when the input wrote a time. One rule for the `time`
/// field of the document, which the window shows, and for the text output.
pub fn reading_shows_time(reading: DateReading, time_written: bool) -> bool {
    match reading {
        DateReading::Iso => time_written,
        _ => reading.is_instant(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calc::{Base, EvalContext, MomentExpr};

    fn test_calendar() -> Calendar {
        use crate::calendar::{Holiday, HolidayRule, Observed};
        Calendar {
            id: "us-test".into(),
            country: "US".into(),
            weekend: vec![0, 6],
            observed: Observed::SunToMon,
            valid_from: None,
            law_as_of: None,
            holidays: vec![Holiday {
                id: "independence_day".into(),
                name_en: "Independence Day".into(),
                name_local: "Independence Day".into(),
                name_pl: None,
                rule: HolidayRule::Fixed { month: 7, day: 4 },
                valid_from: None,
                valid_to: None,
                every_years: None,
                not_in_years: Vec::new(),
                source: "test".into(),
            }],
        }
    }

    #[test]
    fn calc_moment_json_carries_the_contract_fields() {
        let base = CivilDateTime { year: 2026, month: 9, day: 30, hour: 23, minute: 59, second: 59 };
        let now = CivilDateTime { year: 2026, month: 8, day: 26, hour: 0, minute: 0, second: 0 };
        let expr = MomentExpr { base: Base::Absolute(base), steps: vec![] };
        let outcome = crate::calc::eval(&expr, &EvalContext { now, zone_bias_min: 0, calendar: None }).unwrap();
        let json = calc_moment_json(&outcome, &now, None, None, None);
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["schema"], "chronomock.calc/1");
        assert_eq!(v["moment"]["iso"], "2026-09-30T23:59:59");
        assert_eq!(v["moment"]["formats"]["iso_date"], "2026-09-30");
        // No calendar supplied, so the calendar-dependent metadata is null (never guessed) - including
        // the calendar name itself, which is null rather than an empty string a reader could mistake
        // for a calendar with no id.
        assert!(v["moment"]["metadata"]["business_day"].is_null());
        assert!(v["moment"]["metadata"]["calendar"].is_null());
        let sig = v["moment"]["significance"].as_array().unwrap();
        assert!(sig.iter().any(|s| s == "end_of_quarter"), "got: {sig:?}");
    }

    #[test]
    fn calc_moment_json_names_the_calendar_that_decided_the_business_day() {
        // The text output has always named it beside the verdict, and the machine output did not, so
        // a GUI reading business_day over the wire could not say whose rule it was showing.
        let base = CivilDateTime { year: 2026, month: 7, day: 4, hour: 0, minute: 0, second: 0 };
        let now = CivilDateTime { year: 2026, month: 1, day: 1, hour: 0, minute: 0, second: 0 };
        let expr = MomentExpr { base: Base::Absolute(base), steps: vec![] };
        let cal = test_calendar();
        let outcome = crate::calc::eval(&expr, &EvalContext { now, zone_bias_min: 0, calendar: None }).unwrap();
        let json = calc_moment_json(&outcome, &now, Some(&cal), None, None);
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["moment"]["metadata"]["calendar"], "us-test");
        assert_eq!(v["moment"]["metadata"]["business_day"], false);
    }

    #[test]
    fn calc_analysis_json_shows_both_readings_with_stable_keys() {
        let analysis = crate::calc::analyze_date("04/08/2008", 0).unwrap();
        let now = CivilDateTime { year: 2026, month: 8, day: 26, hour: 0, minute: 0, second: 0 };
        let json = calc_analysis_json(&analysis, "04/08/2008", &now, Some(0), None);
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["schema"], "chronomock.calc/1");
        assert_eq!(v["analysis"]["ambiguous"], true);
        let readings = v["analysis"]["readings"].as_array().unwrap();
        assert_eq!(readings.len(), 2);
        // `iso` is the full ISO datetime (midnight for a date reading), consistent with moment.iso.
        assert_eq!(readings[0]["reading"], "us_month_day");
        assert_eq!(readings[0]["iso"], "2008-04-08T00:00:00");
        assert_eq!(readings[1]["reading"], "pl_day_month");
        assert_eq!(readings[1]["iso"], "2008-08-04T00:00:00");
    }

    /// R4-N36: the JSON analysis carried wall clocks in the session zone and no zone at all.
    #[test]
    fn the_analysis_json_names_its_zone() {
        let analysis = crate::calc::analyze_date("0", -120).unwrap();
        let now = CivilDateTime { year: 2026, month: 1, day: 1, hour: 0, minute: 0, second: 0 };
        let v: serde_json::Value =
            serde_json::from_str(&calc_analysis_json(&analysis, "0", &now, Some(-120), None)).unwrap();
        assert_eq!(v["analysis"]["zone_bias_min"], -120);
        assert_eq!(v["analysis"]["readings"][0]["iso"], "1970-01-01T02:00:00");
    }

    /// R4-S23: the window cut every reading to its date, so an epoch reading lost the time it names and
    /// nothing said it was an instant. Each reading now says both, by the rule the text output prints by.
    #[test]
    fn each_reading_says_whether_it_is_an_instant_and_which_time_to_show() {
        let now = CivilDateTime { year: 2026, month: 1, day: 1, hour: 0, minute: 0, second: 0 };
        let readings = |input: &str| {
            let analysis = crate::calc::analyze_date(input, -120).unwrap();
            let v: serde_json::Value =
                serde_json::from_str(&calc_analysis_json(&analysis, input, &now, Some(-120), None)).unwrap();
            v["analysis"]["readings"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| (r["reading"].as_str().unwrap().to_string(), r["instant"].clone(), r["time"].clone()))
                .collect::<Vec<_>>()
        };
        let instant = |key: &str, time: &str| (key.to_string(), serde_json::json!(true), serde_json::json!(time));
        let date = |key: &str| (key.to_string(), serde_json::json!(false), serde_json::Value::Null);

        assert_eq!(
            readings("1740607200"),
            [instant("epoch_seconds", "00:00:00"), instant("epoch_millis", "05:30:07")],
            "an instant always shows its time, midnight included"
        );
        assert_eq!(readings("2026-01-31T13:45:00"), [("iso".to_string(), serde_json::json!(false), serde_json::json!("13:45:00"))]);
        assert_eq!(readings("2026-01-31T00:00:00"), [("iso".to_string(), serde_json::json!(false), serde_json::json!("00:00:00"))]);
        assert_eq!(readings("2026-01-31"), [date("iso")]);
        assert_eq!(readings("04/08/2008"), [date("us_month_day"), date("pl_day_month")]);
    }
}
