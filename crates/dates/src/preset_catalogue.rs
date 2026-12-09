// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
// MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The preset catalogue, `chronomock.presets/1`: every preset of a folder, in the one shape every surface
//! reads (R4/18, ADR-22).
//!
//! The window used to read the preset files itself, with its own copy of the step grammar, and the
//! copy had drifted: a default of one `month` became one day, a variant it did not know became
//! `day_before`, a step the engine refuses was computed, and a file the engine reads was offered as
//! "fill in the parameters" with no parameters to fill (R4-S22). Two readers of one file format give
//! two answers sooner or later, so now there is one. Each file of a catalogue folder is read through
//! [`read_preset`](crate::preset::read_preset) - the same function `--preset` uses once it has found a file - and handed on in one
//! of two shapes:
//!
//! * a preset in its CANONICAL form: every word written the way the step grammar reads it, derived
//!   from the engine's own types rather than copied from the file, so the window maps words to its
//!   controls and never has to interpret one, or
//! * a refusal, with the sentence `--preset` gives for the same file.
//!
//! The invariant is the point: a file is listed exactly when `calc --preset` and `run --preset`
//! accept it, with values for its parameters or without, as the file decides. Everything the moment
//! says that does not depend on a parameter's value is checked here by the functions that check it
//! when the preset is used, with a stand-in value of the declared type wherever a parameter goes.
//! Listing the folder is the caller's: the program reads it off disk.

use std::collections::{BTreeMap, HashMap};

use serde::Serialize;

use crate::calc::{Base, CivilDateTime, Step, Unit};
use crate::catalogue_file::is_valid_catalogue_id;
use crate::grammar::{nearest_code, sign_code, snap_code, unit_code};
use crate::preset::{
    base_from, calendar_for_market, read_preset, step_from, variant_label, BaseDto, ParamKind, ParamValue, Parameter,
    Preset, PresetError, ShiftDto, StepDto, VARIANTS,
};

/// The machine shape of the catalogue - additive fields only, like every other `chronomock.*/1`.
pub const PRESETS_SCHEMA: &str = "chronomock.presets/1";

/// The whole catalogue: where it was read from, the presets it holds, and the files it left out.
#[derive(Debug, Serialize)]
pub struct CatalogueJson {
    /// Always [`PRESETS_SCHEMA`], `chronomock.presets/1`.
    pub schema: &'static str,
    /// The folder it was read from, or `None` - `null` in the document - for the catalogue built into
    /// the library ([`crate::builtin::preset_catalogue`]), which has no folder.
    pub dir: Option<String>,
    /// The presets that can be used, in the order the caller gave them.
    pub presets: Vec<PresetEntryJson>,
    /// The files left out, each with the reason.
    pub refused: Vec<RefusedJson>,
}

impl CatalogueJson {
    /// The catalogue read from the folder `dir`: the presets it lists and the files it left out.
    pub fn new(dir: String, presets: Vec<PresetEntryJson>, refused: Vec<RefusedJson>) -> Self {
        CatalogueJson { schema: PRESETS_SCHEMA, dir: Some(dir), presets, refused }
    }
}

/// One preset, ready for a surface that shows it: the texts in every language the file has, which
/// module it is for, the calendar its market implies, and its parameters and moment in canonical form.
#[derive(Debug, Serialize)]
pub struct PresetEntryJson {
    /// The name of the file, like `end-of-month.json`.
    pub file: String,
    /// The id the preset is asked for by: its file name without `.json`.
    pub id: String,
    /// Where the preset is a question: `calculator`, `substitution` (a session) or `both`.
    pub applies_to: String,
    /// The market the file names, like `us` or `pl`, or `None` when it names none.
    pub market: Option<String>,
    /// The calendar a business-day step counts in when nobody names one - the pairs of
    /// `calendar_for_market`, so no surface keeps a copy of that table.
    pub calendar: Option<&'static str>,
    /// The preset's name per language code, like `en` and `pl`.
    pub name: BTreeMap<String, String>,
    /// What the preset tests and why, per language code.
    pub explains: BTreeMap<String, String>,
    /// How fast a session started from this preset runs its clock.
    pub time_mode: TimeModeJson,
    /// The values a user can give, in the file's order.
    pub parameters: Vec<ParameterJson>,
    /// The moment the preset builds, in canonical form.
    pub moment: MomentJson,
}

/// How fast a session started from a preset runs its clock. The calculator reads none of it.
#[derive(Debug, Serialize)]
pub struct TimeModeJson {
    /// How many times faster than real time the clock runs: 1 is real speed, 60 a minute every
    /// second.
    pub multiplier: i64,
    /// Whether the clocks an application measures durations with run faster too.
    pub scale_duration_clock: bool,
}

/// A parameter as a surface needs it to offer an input: its type, its default in canonical form (a
/// date as ISO, a duration as an amount and a unit code, a variant as its label), and for a variant
/// the choices with the day offset each one moves the boundary by.
#[derive(Debug, Serialize)]
pub struct ParameterJson {
    /// The id a value is given under, as `--param id=value` takes it.
    pub id: String,
    /// The type, written `type` in the document: `date`, `duration` or `variant`.
    #[serde(rename = "type")]
    pub kind: &'static str,
    /// What a reader calls it, per language - always present, and empty when the file names none, in
    /// which case a surface shows the id (R4/19).
    pub label: BTreeMap<String, String>,
    /// The value used when none is given: a date as `2026-12-31T00:00:00`, a duration as
    /// `{"amount": 30, "unit": "bd"}`, a variant as its label, or null when the user has to give one.
    pub default: serde_json::Value,
    /// Where a session proposes a value from when there is no default, such as
    /// `target_file_creation`. The calculator has no target and asks the user instead.
    pub default_hint: Option<String>,
    /// For a variant, the three choices. Left out of the document for the other types.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub choices: Option<Vec<ChoiceJson>>,
}

/// One choice of a variant parameter: the day before a boundary, the day itself or the day after.
#[derive(Debug, Serialize)]
pub struct ChoiceJson {
    /// `day_before`, `on_day` or `day_after`.
    pub label: &'static str,
    /// How many days the choice moves the boundary: -1, 0 or 1.
    pub days: i64,
}

/// A preset's moment in canonical form: where it starts and its steps.
#[derive(Debug, Serialize)]
pub struct MomentJson {
    /// Where the moment starts.
    pub base: BaseJson,
    /// The steps, applied in order.
    pub steps: Vec<StepJson>,
}

/// Where a preset's moment starts, written with its `kind`.
#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BaseJson {
    /// Today at 00:00:00 in the session zone.
    Today,
    /// The present moment in the session zone.
    Now,
    /// A date and time read in the session zone.
    Absolute {
        /// The moment, like `2038-01-19T03:14:07`.
        at: String,
    },
    /// A date and time in UTC, read again in the session zone before the steps.
    AbsoluteUtc {
        /// The moment in UTC, like `1970-01-01T00:00:00`.
        at: String,
    },
    /// The value of a date parameter.
    Parameter {
        /// The id of the parameter.
        parameter: String,
    },
}

/// One step in canonical form. A shift is literal (`sign`, `amount`, `unit`), filled by a duration
/// parameter (`sign`, `parameter`), or filled by a variant parameter (`parameter` alone - a variant
/// carries its own direction). Absent fields are left out rather than written as null.
#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StepJson {
    /// Add or take away an amount of a unit.
    Shift {
        /// `+` or `-`. Left out for a variant parameter, whose choice carries the direction.
        #[serde(skip_serializing_if = "Option::is_none")]
        sign: Option<&'static str>,
        /// How many units. Left out when a parameter gives the amount.
        #[serde(skip_serializing_if = "Option::is_none")]
        amount: Option<i64>,
        /// The unit code, like `d`, `mo` or `bd`. Left out when a parameter gives the amount.
        #[serde(skip_serializing_if = "Option::is_none")]
        unit: Option<&'static str>,
        /// The id of the duration or variant parameter that fills the step.
        #[serde(skip_serializing_if = "Option::is_none")]
        parameter: Option<String>,
    },
    /// Jump to the start or end of a period.
    Snap {
        /// `som`, `eom`, `soq`, `eoq`, `soy` or `eoy`.
        target: &'static str,
    },
    /// Move to the nearest day of a kind.
    Nearest {
        /// `nbd`, `pbd` or `next-leap-day`.
        target: &'static str,
    },
    /// Set the time of day.
    SetTime {
        /// The time, like `23:59:59`.
        time: String,
    },
    /// Read the moment in another zone.
    Zone {
        /// The zone, like `+05:45`.
        offset: String,
    },
}

/// A file the catalogue left out, with the sentence `--preset` gives for it and the exit code it would
/// end with. `id` is the name the file is found by, absent when that name cannot be one.
#[derive(Debug, Serialize)]
pub struct RefusedJson {
    /// The name of the file.
    pub file: String,
    /// The id the file would be asked for by, or `None` when its name cannot be an id.
    pub id: Option<String>,
    /// Why it was left out, the sentence `chrono calc --preset` gives.
    pub reason: String,
    /// The exit code `chrono calc --preset` would end with: 1 for a file to fix, 5 for a step not
    /// built yet.
    pub exit_code: i32,
}

/// One file of a preset folder, listed or refused: `file` is its name, `place` how a refusal names it
/// (its path), and `read` gives its text - asked only once the name is one `--preset` can take, so a
/// file that can never be named is never read.
pub fn preset_entry(
    file: String,
    place: impl std::fmt::Display,
    read: impl FnOnce() -> Result<String, String>,
) -> Result<PresetEntryJson, RefusedJson> {
    let stem = std::path::Path::new(&file).file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_string();
    // `--preset` takes an id, and an id is the file name - a name it refuses can never be used.
    if !is_valid_catalogue_id(&stem) {
        return Err(RefusedJson {
            reason: format!(
                "'{file}' cannot be named by --preset - a preset's file name is its id, made of letters, digits, '-' and '_'"
            ),
            file,
            id: None,
            exit_code: 1,
        });
    }
    let refusal = |e: PresetError, file: String, id: String| RefusedJson {
        reason: e.message().to_string(),
        exit_code: e.exit_code(),
        file,
        id: Some(id),
    };
    let preset = read()
        .map_err(PresetError::BadFile)
        .and_then(|text| read_preset(&text, &stem, place))
        .map_err(|e| refusal(e, file.clone(), stem.clone()))?;
    canonical_entry(&preset, file.clone()).map_err(|e| refusal(e, file, stem))
}

/// A stand-in value of a parameter's type. The catalogue checks a moment before anybody has filled
/// it, and a stand-in lets the functions that resolve a preset check every piece that does not depend
/// on the value - a base filled by a duration is refused whatever the duration is.
fn stand_in(kind: ParamKind) -> ParamValue {
    match kind {
        ParamKind::Date => ParamValue::Date(CivilDateTime { year: 2000, month: 1, day: 1, hour: 0, minute: 0, second: 0 }),
        ParamKind::Duration => ParamValue::Duration { amount: 1, unit: Unit::Days },
        ParamKind::Variant => ParamValue::Variant(0),
    }
}

fn canonical_entry(preset: &Preset, file: String) -> Result<PresetEntryJson, PresetError> {
    let stand_ins: HashMap<String, ParamValue> =
        preset.parameters.iter().map(|p| (p.id.clone(), stand_in(p.kind))).collect();
    let base = canonical_base(&preset.moment.base, &stand_ins)?;
    // A step is named by its number, as `--preset` names it: the window shows this refusal, and a
    // preset's steps are a list (found by the search in step 2d, the class of R5-D5 item 2).
    let steps = preset
        .moment
        .steps
        .iter()
        .enumerate()
        .map(|(i, step)| canonical_step(step, &stand_ins, &preset.parameters).map_err(|e| e.at_step(i)))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(PresetEntryJson {
        file,
        id: preset.id.clone(),
        applies_to: preset.applies_to.clone(),
        market: preset.market.clone(),
        calendar: calendar_for_market(preset.market.as_deref()),
        name: preset.name_texts.clone(),
        explains: preset.explains_texts.clone(),
        time_mode: TimeModeJson {
            multiplier: preset.time_mode.multiplier.unwrap_or(1),
            scale_duration_clock: preset.time_mode.scale_duration,
        },
        parameters: preset.parameters.iter().map(canonical_parameter).collect(),
        moment: MomentJson { base, steps },
    })
}

fn canonical_base(base: &BaseDto, stand_ins: &HashMap<String, ParamValue>) -> Result<BaseJson, PresetError> {
    let resolved = base_from(base.clone(), stand_ins)?;
    if let BaseDto::Object { parameter: Some(id), .. } = base {
        return Ok(BaseJson::Parameter { parameter: id.clone() });
    }
    Ok(match resolved {
        Base::Today => BaseJson::Today,
        Base::Now => BaseJson::Now,
        Base::Absolute(at) => BaseJson::Absolute { at: at.to_iso() },
        Base::AbsoluteUtc(at) => BaseJson::AbsoluteUtc { at: at.to_iso() },
    })
}

fn canonical_step(
    step: &StepDto,
    stand_ins: &HashMap<String, ParamValue>,
    parameters: &[Parameter],
) -> Result<StepJson, PresetError> {
    let typed = step_from(step.clone(), stand_ins)?;
    if let StepDto::Shift(ShiftDto { parameter: Some(id), .. }) = step {
        let variant = parameters.iter().any(|p| &p.id == id && p.kind == ParamKind::Variant);
        let sign = match typed {
            Step::Shift { sign, .. } if !variant => Some(sign_code(sign)),
            _ => None,
        };
        return Ok(StepJson::Shift { sign, amount: None, unit: None, parameter: Some(id.clone()) });
    }
    Ok(match typed {
        Step::Shift { sign, amount, unit } => {
            StepJson::Shift { sign: Some(sign_code(sign)), amount: Some(amount), unit: Some(unit_code(unit)), parameter: None }
        }
        Step::SetTime { hour, minute, second } => {
            let time = format!("{hour:02}:{minute:02}:{second:02}");
            // Refused at every use whatever the moment (the evaluator's own range check), so a file
            // carrying it is a file `--preset` never accepts.
            if !crate::calc::is_time_of_day(hour, minute, second) {
                return Err(PresetError::BadFile(format!(
                    "set_time {time} is not a time of day (00:00:00 to 23:59:59)"
                )));
            }
            StepJson::SetTime { time }
        }
        Step::Snap(target) => StepJson::Snap { target: snap_code(target) },
        Step::Nearest(target) => StepJson::Nearest { target: nearest_code(target) },
        Step::Zone(bias) => StepJson::Zone { offset: crate::bias_label(bias) },
    })
}

fn canonical_parameter(p: &Parameter) -> ParameterJson {
    let default = match &p.default {
        None => serde_json::Value::Null,
        Some(ParamValue::Date(date)) => serde_json::Value::String(date.to_iso()),
        Some(ParamValue::Duration { amount, unit }) => serde_json::json!({ "amount": amount, "unit": unit_code(*unit) }),
        Some(ParamValue::Variant(days)) => {
            variant_label(*days).map_or(serde_json::Value::Null, |label| serde_json::Value::String(label.to_string()))
        }
    };
    let choices = (p.kind == ParamKind::Variant)
        .then(|| VARIANTS.iter().map(|&(label, days)| ChoiceJson { label, days }).collect());
    ParameterJson {
        id: p.id.clone(),
        kind: p.kind.name(),
        label: p.label_texts.clone(),
        default,
        default_hint: p.default_hint.clone(),
        choices,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calc::{parse_civil_datetime, MomentExpr};
    use crate::grammar::{parse_nearest, parse_set_time, parse_shift, parse_snap, parse_zone_to_bias};
    use crate::preset::resolve_moment;

    /// A value for every parameter of a preset, each its own: a date a year apart, a duration a day
    /// apart, the variant offsets in turn. With one stand-in for every parameter of a kind, a canonical
    /// form naming the wrong parameter resolved to the same moment and passed.
    fn distinct_values(parameters: &[Parameter]) -> HashMap<String, ParamValue> {
        parameters
            .iter()
            .zip(0i64..)
            .map(|(p, i)| {
                let value = match p.kind {
                    ParamKind::Date => {
                        ParamValue::Date(CivilDateTime { year: 2001 + i, month: 1, day: 1, hour: 0, minute: 0, second: 0 })
                    }
                    ParamKind::Duration => ParamValue::Duration { amount: 1 + i, unit: crate::calc::Unit::Days },
                    ParamKind::Variant => ParamValue::Variant(VARIANTS[usize::try_from(i).unwrap() % VARIANTS.len()].1),
                };
                (p.id.clone(), value)
            })
            .collect()
    }

    /// The moment a listed preset resolves to, rebuilt from its CANONICAL form through the step grammar
    /// alone - the words the window sends back as flags - with each parameter it names read from
    /// `values` by that name.
    fn moment_from_canonical(entry: &serde_json::Value, values: &HashMap<String, ParamValue>) -> MomentExpr {
        let at = |v: &serde_json::Value| parse_civil_datetime(v["at"].as_str().unwrap()).unwrap();
        let base_json = &entry["moment"]["base"];
        let base = match base_json["kind"].as_str().unwrap() {
            "today" => Base::Today,
            "now" => Base::Now,
            "absolute" => Base::Absolute(at(base_json)),
            "absolute_utc" => Base::AbsoluteUtc(at(base_json)),
            "parameter" => {
                let id = base_json["parameter"].as_str().expect("a parameter base names its parameter");
                match values.get(id) {
                    Some(ParamValue::Date(date)) => Base::Absolute(*date),
                    other => panic!("the base names '{id}', which is {other:?}, not a date parameter"),
                }
            }
            other => panic!("unknown base kind {other}"),
        };
        let steps = entry["moment"]["steps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| {
                let text = |key: &str| s[key].as_str().unwrap().to_string();
                match s["kind"].as_str().unwrap() {
                    "shift" => match s.get("parameter").and_then(|p| p.as_str()) {
                        Some(id) => match values.get(id) {
                            Some(ParamValue::Duration { amount, .. }) => parse_shift(&format!("{}{amount}d", text("sign"))).unwrap(),
                            Some(ParamValue::Variant(days)) => parse_shift(&format!("{days:+}d")).unwrap(),
                            other => panic!("a shift names '{id}', which is {other:?}"),
                        },
                        None => parse_shift(&format!("{}{}{}", text("sign"), s["amount"], text("unit"))).unwrap(),
                    },
                    "snap" => Step::Snap(parse_snap(&text("target")).unwrap()),
                    "nearest" => Step::Nearest(parse_nearest(&text("target")).unwrap()),
                    "set_time" => parse_set_time(&text("time")).unwrap(),
                    "zone" => Step::Zone(parse_zone_to_bias(&text("offset")).unwrap()),
                    other => panic!("unknown step kind {other}"),
                }
            })
            .collect();
        MomentExpr { base, steps }
    }

    /// What the canonical form says is what the engine resolves - for every preset listed in the shipped
    /// catalogue and in the CLI's test catalogue, which the window's tests read too. Without this, the
    /// catalogue could hand the window a word that reads as another unit, target or zone, and every
    /// surface would agree on the wrong date. Each folder lists at least as many presets as it did when
    /// this was written, so a test that reads fewer files is red rather than quietly smaller.
    #[test]
    fn the_canonical_form_says_what_the_engine_resolves() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        // The CLI's test catalogue lives beside this crate in the repository, not in the package that goes
        // to crates.io, so it is read wherever the CLI crate is - and required there.
        let mut folders = vec![(root.join("catalogue/presets"), 14)];
        if root.join("../cli/Cargo.toml").is_file() {
            folders.push((root.join("../cli/tests/data/preset-catalogue"), 16));
        }
        for (dir, least) in folders {
            let mut listed = 0;
            for path in std::fs::read_dir(&dir).expect("a preset folder").map(|e| e.expect("an entry").path()) {
                if path.extension().is_none_or(|x| x != "json") {
                    continue;
                }
                let file = path.file_name().expect("a file name").to_string_lossy().into_owned();
                let read = || std::fs::read_to_string(&path).map_err(|e| e.to_string());
                let Ok(entry) = preset_entry(file.clone(), path.display(), read) else { continue };
                let json = serde_json::to_value(&entry).unwrap();
                let text = std::fs::read_to_string(&path).unwrap();
                let preset = read_preset(&text, &file[..file.len() - 5], path.display()).unwrap();
                let values = distinct_values(&preset.parameters);
                let engine = resolve_moment(preset.moment.clone(), &values).unwrap();
                assert_eq!(moment_from_canonical(&json, &values), engine, "{} in {}", entry.id, dir.display());
                listed += 1;
            }
            assert!(listed >= least, "{}: {listed} presets listed, at least {least} expected", dir.display());
        }
    }

    mod properties {
        use super::*;
        use crate::preset::{duration_value, parse_param_date, parse_preset, variant_days};
        use crate::search::{drawn_preset, preset_flaw, with_preset_flaw, DrawnPreset, PresetFlaw};
        use proptest::prelude::*;

        /// The calendar each market counts in - restated, not read from `calendar_for_market`.
        fn market_calendar(market: Option<&str>) -> serde_json::Value {
            match market {
                Some("us") => "us-banking".into(),
                Some("pl") => "pl".into(),
                _ => serde_json::Value::Null,
            }
        }

        fn fail(e: &PresetError) -> TestCaseError {
            TestCaseError::fail(e.message().to_string())
        }

        /// What the catalogue hands on for a preset with no flaw says what the engine resolves: the
        /// moment rebuilt from its words through the step grammar alone, every default read back from
        /// its canonical form, the choices of a variant and nothing else, and the market's calendar.
        fn listed_as_resolved(preset: &DrawnPreset) -> Result<(), TestCaseError> {
            let text = preset.json().to_string();
            let read = parse_preset(&text).map_err(|e| fail(&e))?;
            let entry = canonical_entry(&read, "drawn.json".to_string()).map_err(|e| fail(&e))?;
            let json = serde_json::to_value(&entry).expect("an entry serialises");
            let values = distinct_values(&read.parameters);
            let engine = crate::preset::resolve_moment(read.moment.clone(), &values).map_err(|e| fail(&e))?;
            prop_assert_eq!(moment_from_canonical(&json, &values), engine, "{}", text);
            prop_assert_eq!(&json["calendar"], &market_calendar(preset.market));
            // Every declared parameter, in its order: pairing two lists stops at the shorter one, so a
            // catalogue that dropped one would leave nothing to compare.
            let listed_parameters = json["parameters"].as_array().expect("a list");
            prop_assert_eq!(listed_parameters.len(), preset.parameters.len(), "{}", text);
            for (listed, drawn) in listed_parameters.iter().zip(&preset.parameters) {
                let id = drawn.id.as_str();
                prop_assert_eq!(listed["id"].as_str(), Some(id));
                let default = &listed["default"];
                let read_back = match (drawn.kind, default) {
                    (_, serde_json::Value::Null) => None,
                    (ParamKind::Date, serde_json::Value::String(at)) => parse_param_date(at).ok().map(ParamValue::Date),
                    (ParamKind::Duration, d) => {
                        d["amount"].as_i64().zip(d["unit"].as_str()).and_then(|(amount, unit)| duration_value(id, amount, unit).ok())
                    }
                    (ParamKind::Variant, serde_json::Value::String(label)) => variant_days(id, label).ok().map(ParamValue::Variant),
                    (_, other) => return Err(TestCaseError::fail(format!("{id}: a default written as {other}"))),
                };
                let owed = drawn.default.as_ref().map(|d| d.value());
                prop_assert_eq!(format!("{read_back:?}"), format!("{owed:?}"), "{}: the default reads back as another value", id);
                // The choices the window offers, written out rather than read from VARIANTS, so a table
                // emptied or moved is a red case. Another kind of parameter offers none.
                let choices = if drawn.kind == ParamKind::Variant {
                    serde_json::json!([
                        { "label": "day_before", "days": -1 },
                        { "label": "on_day", "days": 0 },
                        { "label": "day_after", "days": 1 }
                    ])
                } else {
                    serde_json::Value::Null
                };
                prop_assert_eq!(&listed["choices"], &choices, "{}", id);
            }
            Ok(())
        }

        fn case() -> impl Strategy<Value = (DrawnPreset, Option<PresetFlaw>)> {
            prop_oneof![
                2 => drawn_preset(false).prop_map(|preset| (preset, None)),
                3 => (drawn_preset(true), preset_flaw()).prop_map(|(preset, flaw)| (preset, Some(flaw))),
            ]
        }

        proptest! {
            /// R4-S22 and R4/18. A preset is listed exactly when `--preset` accepts it: one with no flaw
            /// is listed in a canonical form that says what the engine resolves, and one with a flaw is
            /// left out with the sentence and the exit code `--preset` gives for it - a step by its
            /// number - plus the one flaw only the evaluator would meet, a time past the day.
            #[test]
            fn the_catalogue_lists_a_preset_exactly_when_it_can_be_used((preset, flaw) in case()) {
                let Some(flaw) = flaw else { return listed_as_resolved(&preset) };
                let (json, owed) = with_preset_flaw(&preset, &flaw);
                let text = json.to_string();
                let listed = parse_preset(&text).and_then(|read| canonical_entry(&read, "drawn.json".to_string()).map(|_| ()));
                let Err(left_out) = listed else {
                    return Err(TestCaseError::fail(format!("{flaw:?} is listed: {text}")));
                };
                for piece in &owed.said {
                    prop_assert!(left_out.message().contains(piece.as_str()), "{:?}: {} - owed {:?}", flaw, left_out.message(), piece);
                }
                prop_assert_eq!(left_out.exit_code(), owed.exit_code, "{:?}: {}", flaw, left_out.message());
                if !owed.unused_until_evaluated {
                    let used = parse_preset(&text).and_then(|read| crate::preset::resolve_moment(read.moment, &owed.values).map(|_| ()));
                    let refused = used.err().map(|e| e.message().to_string());
                    prop_assert_eq!(Some(left_out.message()), refused.as_deref(), "{:?}: the catalogue and --preset say different things", flaw);
                }
            }
        }
    }
}
