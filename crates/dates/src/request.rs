// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
// MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The whole library behind one call: a JSON request in, a JSON document out ([`call_json`]).
//!
//! This is the contract the packages for JavaScript and Python reach through the C interface, so its
//! words are the ones the rest of Chrono Mock already speaks. A step is written as the command line
//! writes it (`{"shift": "+1month"}` is `--shift +1month`), and the answer is the very document
//! `chrono calc --json`, `chrono calendars --json` and `chrono presets --json` print. The calendars and
//! presets are the ones built into the library ([`crate::builtin`]), and the question goes through the
//! calculator's one driver ([`crate::calc_request::answer`]), so a package cannot answer differently
//! from the program.
//!
//! The library has no clock and no zone: a request that computes names `now` and `zone`, and the
//! packages fill both from the machine they run on.

use std::collections::HashMap;

use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};

use crate::builtin::{calendar_catalogue, preset_catalogue, BuiltIn};
use crate::calc::{parse_civil_datetime, Base, CivilDateTime, MomentExpr, Step};
use crate::calc_request::{answer, Answer, CalcRefusal, CalcRequest, Question};
use crate::grammar::{parse_base, parse_nearest, parse_set_time, parse_shift, parse_snap, parse_zone_to_bias};

/// The shape of a refusal: `{"schema": "chronomock.error/1", "key": ..., "message": ...}`.
pub const ERROR_SCHEMA: &str = "chronomock.error/1";

/// The longest request read, in bytes: 1 MiB. A request is a question of a few hundred bytes, and a
/// caller handing over more is refused before anything is parsed (untouchable rule 34).
pub const MAX_REQUEST_BYTES: usize = 1024 * 1024;

/// The key of a request that cannot be read: not JSON, not one of the four questions, or a field this
/// version does not know. A value the calculator cannot use is one of the `calc.*` keys instead.
const REQUEST_INVALID: &str = "request.invalid";

/// The key of an answer the library failed to write. Every document is plain strings and numbers, which
/// serde always writes, so this is a bug in the library, and its sentence says so.
const UNANSWERED: &str = "request.unanswered";

/// The sentence of [`UNANSWERED`].
const A_BUG: &str = "the answer could not be written - this is a bug in chronomock, please report it at \
                     https://github.com/donislawdev/ChronoMock/issues";

/// The key of a value the calculator cannot use - the one `chrono calc` gives a flag it refuses.
const BAD_ARGUMENT: &str = "calc.bad_argument";

/// How a JSON answer asks for a calendar, in a refusal that needs one.
const NAME_A_CALENDAR: &str = "name one in \"calendar\"";

/// Answer a JSON request with a JSON document - always one, and on one line.
///
/// The request is an object whose `op` names the question:
///
/// * `calc`: a moment. `now` (UTC, like `2026-12-01T09:30:00Z` - a fraction of a second is dropped)
///   and `zone` (like `+01:00`). Then `base` (`today`, `now` or a date like `2026-01-31T00:00:00`, read
///   in `zone`) or `base_utc` (read in UTC), and `steps`, each an object with one of `shift`
///   (`+1month`), `set_time` (`23:59:59`), `snap` (`end-of-month`), `nearest` (`next-business-day`) or
///   `to_zone` (`+05:45`). Or `preset` and its `params` instead of a base and steps. Optional:
///   `calendar` (`pl`, `us-federal`, `us-banking`) and `format` (a mask like `dd.MM.yyyy`).
/// * `analyze`: a pasted date read every way it can be read - `now`, `zone`, `date` and optionally
///   `calendar`.
/// * `calendars`, `presets`: the built-in catalogue.
///
/// The answer is `chronomock.calc/1`, `chronomock.calendars/1` or `chronomock.presets/1`, or a refusal,
/// `chronomock.error/1`, whose `key` says which failure it is.
///
/// ```
/// let answer = chronomock::call_json(
///     r#"{"op": "calc", "now": "2026-12-01T09:30:00Z", "zone": "+01:00",
///         "base": "2026-01-31T00:00:00", "steps": [{"shift": "+1month"}]}"#,
/// );
/// assert!(answer.contains(r#""iso":"2026-02-28T00:00:00""#));
///
/// let refusal = chronomock::call_json(r#"{"op": "calc", "now": "2026-12-01T09:30:00Z", "zone": "+01:00",
///     "steps": [{"shift": "+3bd"}]}"#);
/// assert!(refusal.contains(r#""key":"calc.needs_calendar""#));
/// ```
pub fn call_json(request: &str) -> String {
    match answer_request(request) {
        Ok(document) => document,
        Err((key, message)) => error_document(key, &message),
    }
}

/// The answer, or the key and sentence of the refusal.
fn answer_request(request: &str) -> Result<String, (&'static str, String)> {
    if request.len() > MAX_REQUEST_BYTES {
        return Err((
            REQUEST_INVALID,
            format!("the request is {} bytes - the most one request may be is {MAX_REQUEST_BYTES}", request.len()),
        ));
    }
    let parsed: RequestDto = serde_json::from_str(request).map_err(|e| {
        // serde names the field, the value it expected and the place: kept, with what a request is.
        let what = "send one JSON object whose \"op\" is calc, analyze, calendars or presets, with the fields that question takes";
        (REQUEST_INVALID, format!("the request cannot be read: {e} - {what}"))
    })?;
    let request = match parsed {
        RequestDto::Calendars(NoFields {}) => return Ok(to_line(&calendar_catalogue())),
        RequestDto::Presets(NoFields {}) => return Ok(to_line(&preset_catalogue())),
        RequestDto::Calc(calc) => calc_request(calc)?,
        RequestDto::Analyze(analyze) => CalcRequest {
            now_utc: read_now(&analyze.now)?,
            zone_bias_min: read_zone(&analyze.zone)?,
            calendar: analyze.calendar,
            question: Question::Analyze { date: analyze.date },
        },
    };
    match answer(&request, &BuiltIn) {
        Ok(Answer::Moment(moment)) => Ok(moment.document()),
        Ok(Answer::Analysis(analysis)) => Ok(analysis.document()),
        Err(refusal) => Err(refusal_of(&refusal)),
    }
}

/// A refusal of the calculator as a JSON answer says it: its key, and the sentence naming the request's
/// fields where the program names its flags.
fn refusal_of(refusal: &CalcRefusal) -> (&'static str, String) {
    (refusal.key(), refusal.message(NAME_A_CALENDAR))
}

/// A document on one line. These shapes are plain strings and numbers, which serde always writes, so
/// the fallback is a refusal said in the document's own shape rather than a panic.
fn to_line(document: &impl Serialize) -> String {
    serde_json::to_string(document)
        .unwrap_or_else(|e| error_document(UNANSWERED, &format!("{A_BUG} ({e})")))
}

#[derive(Serialize)]
struct ErrorJson<'a> {
    schema: &'static str,
    key: &'a str,
    message: &'a str,
}

/// The refusal document. Written by serde, so any sentence - quotes, control characters, text a caller
/// sent - comes out as valid JSON.
fn error_document(key: &str, message: &str) -> String {
    serde_json::to_string(&ErrorJson { schema: ERROR_SCHEMA, key, message })
        .unwrap_or_else(|_| format!(r#"{{"schema":"{ERROR_SCHEMA}","key":"{UNANSWERED}","message":"{A_BUG}"}}"#))
}

/// A request, by its `op`.
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum RequestDto {
    Calc(CalcDto),
    Analyze(AnalyzeDto),
    Calendars(NoFields),
    Presets(NoFields),
}

/// A question that takes nothing but its `op` - and refuses a field it would ignore.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NoFields {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CalcDto {
    now: String,
    zone: String,
    base: Option<String>,
    base_utc: Option<String>,
    steps: Option<Vec<StepDto>>,
    preset: Option<String>,
    #[serde(default, deserialize_with = "params_once")]
    params: Option<HashMap<String, String>>,
    calendar: Option<String>,
    format: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AnalyzeDto {
    now: String,
    zone: String,
    date: String,
    calendar: Option<String>,
}

/// One step: an object with one key, the command line's flag without its dashes, and the flag's value.
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum StepDto {
    Shift(String),
    SetTime(String),
    Snap(String),
    Nearest(String),
    ToZone(String),
}

/// The calculator's request from a `calc` request: every value read by the parser its flag uses, and
/// the combinations `chrono calc` refuses refused here too, in the request's words.
fn calc_request(dto: CalcDto) -> Result<CalcRequest, (&'static str, String)> {
    let bad = |message: String| (BAD_ARGUMENT, message);
    let now_utc = read_now(&dto.now)?;
    let zone_bias_min = read_zone(&dto.zone)?;
    if dto.format.as_deref() == Some("") {
        return Err(bad("format is empty - leave it out, or give a mask like dd.MM.yyyy".into()));
    }
    let question = match dto.preset {
        // A preset builds its own moment: a base or steps beside it would be a second answer to one
        // question, so they are refused rather than one of them dropped.
        Some(_) if dto.base.is_some() || dto.base_utc.is_some() || dto.steps.is_some() => {
            return Err(bad("preset builds the moment on its own - leave out base, base_utc and steps".into()));
        }
        Some(id) => Question::Preset { id, params: dto.params.unwrap_or_default(), format: dto.format },
        None if dto.params.is_some() => {
            return Err(bad("params fill the parameters of a preset - name the preset in \"preset\"".into()));
        }
        None => {
            let base = match (dto.base, dto.base_utc) {
                (Some(_), Some(_)) => {
                    return Err(bad(
                        "base and base_utc both set the base - give one (base is read in the zone, base_utc in UTC)".into(),
                    ))
                }
                (Some(text), None) => parse_base(&text).map_err(|e| bad(format!("base: {e}")))?,
                (None, Some(text)) => Base::AbsoluteUtc(
                    parse_civil_datetime(text.strip_suffix('Z').unwrap_or(&text)).map_err(|e| bad(format!("base_utc: {e}")))?,
                ),
                (None, None) => Base::Today,
            };
            let steps = dto
                .steps
                .unwrap_or_default()
                .iter()
                .enumerate()
                .map(|(i, step)| read_step(step).map_err(|e| bad(format!("step {}: {e}", i + 1))))
                .collect::<Result<Vec<Step>, _>>()?;
            Question::Moment { moment: MomentExpr { base, steps }, format: dto.format }
        }
    };
    Ok(CalcRequest { question, now_utc, zone_bias_min, calendar: dto.calendar })
}

/// A step, read by the parser of the flag it is named after.
fn read_step(step: &StepDto) -> Result<Step, String> {
    match step {
        StepDto::Shift(text) => parse_shift(text),
        StepDto::SetTime(text) => parse_set_time(text),
        StepDto::Snap(text) => parse_snap(text).map(Step::Snap),
        StepDto::Nearest(text) => parse_nearest(text).map(Step::Nearest),
        StepDto::ToZone(text) => parse_zone_to_bias(text).map(Step::Zone),
    }
}

/// `now`: a UTC time ending in `Z`. A fraction of a second is dropped, as the calculator counts whole
/// seconds - so the text `Date.prototype.toISOString` writes is taken as it is.
fn read_now(text: &str) -> Result<CivilDateTime, (&'static str, String)> {
    let refused = || (BAD_ARGUMENT, format!("now must be a UTC time like 2026-12-01T09:30:00Z, got '{text}'"));
    let body = text.strip_suffix('Z').ok_or_else(refused)?;
    let whole = match body.split_once('.') {
        Some((whole, fraction)) if !fraction.is_empty() && fraction.bytes().all(|b| b.is_ascii_digit()) => whole,
        Some(_) => return Err(refused()),
        None => body,
    };
    parse_civil_datetime(whole).map_err(|e| (BAD_ARGUMENT, format!("now: {e}")))
}

/// `zone`: the words `--zone` takes, like `+01:00`.
fn read_zone(text: &str) -> Result<i32, (&'static str, String)> {
    parse_zone_to_bias(text).map_err(|e| (BAD_ARGUMENT, format!("zone: {e}")))
}

/// `params`, each parameter at most once. serde keeps the last of two equal keys without a word, and
/// `chrono calc` refuses a `--param` given twice - a second value is a contradiction, not a correction.
fn params_once<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<HashMap<String, String>>, D::Error> {
    struct Once;
    impl<'de> Visitor<'de> for Once {
        type Value = Option<HashMap<String, String>>;

        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("an object of parameter values, each a string like \"30days\" or \"2026-01-31\"")
        }

        fn visit_unit<E>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut params = HashMap::new();
            while let Some((id, value)) = map.next_entry::<String, String>()? {
                if params.contains_key(&id) {
                    return Err(serde::de::Error::custom(format!("parameter '{id}' is given twice - give each once")));
                }
                params.insert(id, value);
            }
            Ok(Some(params))
        }
    }
    deserializer.deserialize_any(Once)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: &str = r#""now": "2026-12-01T09:30:00Z", "zone": "+01:00""#;

    fn call(fields: &str) -> serde_json::Value {
        let text = call_json(&format!(r#"{{"op": "calc", {NOW}{fields}}}"#));
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("not JSON ({e}): {text}"))
    }

    fn key(document: &serde_json::Value) -> &str {
        assert_eq!(document["schema"], ERROR_SCHEMA, "{document}");
        document["key"].as_str().expect("a key")
    }

    /// A moment from steps, a preset and an analysis are answered with the documents `chrono calc --json`
    /// prints, and the catalogues with `dir` null.
    #[test]
    fn each_question_is_answered_with_the_programs_document() {
        let moment = call(r#", "base": "2026-01-31T00:00:00", "steps": [{"shift": "+1mo"}, {"set_time": "23:59:59"}]"#);
        assert_eq!(moment["schema"], "chronomock.calc/1");
        assert_eq!(moment["moment"]["iso"], "2026-02-28T23:59:59");
        assert_eq!(moment["moment"]["zone_bias_min"], -60);

        let preset = call(r#", "preset": "trial-last-day", "params": {"start_date": "2026-02-10"}"#);
        assert_eq!(preset["moment"]["preset"]["id"], "trial-last-day", "{preset}");

        let read = call_json(&format!(r#"{{"op": "analyze", {NOW}, "date": "04/08/2008", "calendar": "us-federal"}}"#));
        let read: serde_json::Value = serde_json::from_str(&read).unwrap();
        assert_eq!(read["analysis"]["ambiguous"], true, "{read}");

        for (op, schema, list) in [("calendars", "chronomock.calendars/1", "calendars"), ("presets", "chronomock.presets/1", "presets")] {
            let doc: serde_json::Value = serde_json::from_str(&call_json(&format!(r#"{{"op": "{op}"}}"#))).unwrap();
            assert_eq!((doc["schema"].as_str(), doc["dir"].is_null()), (Some(schema), true), "{doc}");
            assert!(doc[list].as_array().is_some_and(|l| !l.is_empty()), "{doc}");
        }
    }

    /// `now` takes the text `Date.prototype.toISOString` writes, fraction and all, and a time that is not
    /// UTC is refused rather than read in some zone.
    #[test]
    fn now_is_utc_and_a_fraction_of_a_second_is_dropped() {
        let at = |now: &str| call_json(&format!(r#"{{"op": "calc", "now": "{now}", "zone": "+00:00", "base": "now"}}"#));
        assert!(at("2026-12-01T09:30:00.123Z").contains(r#""iso":"2026-12-01T09:30:00""#));
        for refused in ["2026-12-01T09:30:00", "2026-12-01T09:30:00+01:00", "2026-12-01T09:30:00.Z", "2026-12-01T09:30:00.1xZ", "today"] {
            assert!(at(refused).contains(r#""key":"calc.bad_argument""#), "{refused}: {}", at(refused));
        }
    }

    /// A request that cannot be read is `request.invalid`, and a value the calculator cannot use is the
    /// `calc.*` key `chrono calc` gives it.
    #[test]
    fn a_refusal_says_which_kind_it_is() {
        for text in ["", "not json", "[]", r#"{"op": "fly"}"#, r#"{"now": "x"}"#, r#"{"op": "presets", "dir": "C:\\"}"#] {
            let doc: serde_json::Value = serde_json::from_str(&call_json(text)).unwrap();
            assert_eq!(key(&doc), "request.invalid", "{text}: {doc}");
        }
        let invalid = [
            r#", "stepz": []"#,
            r#", "steps": [{"shift": "+1d", "snap": "end-of-month"}]"#,
            r#", "steps": [{"jump": "+1d"}]"#,
            r#", "steps": ["+1d"]"#,
            r#", "preset": "month-end", "params": {"a": "1", "a": "2"}"#,
            r#", "params": 5"#,
        ];
        for fields in invalid {
            assert_eq!(key(&call(fields)), "request.invalid", "{fields}");
        }
        let bad = [
            r#", "steps": [{"shift": "1d"}]"#,
            r#", "base": "tomorrow""#,
            r#", "base": "now", "base_utc": "1970-01-01T00:00:00Z""#,
            r#", "preset": "month-end", "steps": []"#,
            r#", "params": {"days": "1"}"#,
            r#", "format": """#,
        ];
        for fields in bad {
            assert_eq!(key(&call(fields)), "calc.bad_argument", "{fields}");
        }
        let needs = call(r#", "steps": [{"shift": "+1d"}, {"shift": "+3bd"}]"#);
        assert_eq!(key(&needs), "calc.needs_calendar");
        assert_eq!(needs["message"], r#"step 2 needs a calendar - name one in "calendar""#);
        assert_eq!(key(&call(r#", "calendar": "mars""#)), "calc.calendar_not_found");
        assert_eq!(key(&call(r#", "preset": "year-rollover""#)), "calc.preset_not_for_calculator");
        let step = call(r#", "steps": [{"to_zone": "+05:45"}, {"snap": "end-of-week"}]"#);
        assert!(step["message"].as_str().is_some_and(|m| m.starts_with("step 2: ")), "{step}");
    }

    /// A request over the bound is refused before it is parsed, whatever it holds.
    #[test]
    fn a_request_over_the_bound_is_refused_unread() {
        let huge = format!(r#"{{"op": "presets", "pad": "{}"}}"#, "x".repeat(MAX_REQUEST_BYTES));
        let doc: serde_json::Value = serde_json::from_str(&call_json(&huge)).unwrap();
        assert_eq!(key(&doc), "request.invalid");
        assert!(doc["message"].as_str().is_some_and(|m| m.contains("bytes")), "{doc}");
    }
}
