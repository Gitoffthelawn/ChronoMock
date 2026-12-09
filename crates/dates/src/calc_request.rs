// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
// MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! One question to the calculator and its answer: a moment built from steps or from a preset, or a
//! pasted date read every way it can be read, with the calendar to count in and "now" given as data.
//!
//! Two surfaces ask it - `chrono calc` from its flags, [`crate::call_json`] from a JSON request - and
//! both go through [`answer`](crate::calc_request::answer), so the same question cannot get two answers. The calculation has steps
//! that are easy to get subtly wrong apart from each other: a preset's market names the calendar when
//! nobody else did, and "today" is read in the zone of the RESULT, not of the session (R4-N31). Written
//! twice, they drift, as two readers of the preset file once did (ADR-22).
//!
//! Where the calendars and presets come from is the caller's: the program reads its folders off disk,
//! and [`crate::builtin::BuiltIn`] holds the ones compiled into this library. Each refusal has a stable
//! key ([`CalcRefusal::key`](crate::calc_request::CalcRefusal::key)), and each surface says it in its own words - the program names its flags,
//! a JSON answer the fields of the request.

use std::collections::HashMap;

use crate::calc::{analyze_date, eval, CivilDateTime, DateAnalysis, EvalContext, EvalError, EvalOutcome, MomentExpr};
use crate::calc_document::{calc_analysis_json, calc_moment_json, PresetJson};
use crate::calendar::Calendar;
use crate::catalogue_file::is_valid_catalogue_id;
use crate::preset::{calendar_for_market, Preset, PresetError, PresetRefusal, PresetStage, Surface};

/// What the calculator is asked: everything `chrono calc` reads from its flags and [`crate::call_json`]
/// from a request.
#[derive(Debug, Clone)]
pub struct CalcRequest {
    /// What to compute.
    pub question: Question,
    /// The present moment, as a UTC wall clock. The library has no clock: the caller reads its own.
    pub now_utc: CivilDateTime,
    /// The session zone, in minutes with UTC = local + bias, as `--zone +01:00` gives -60. Refused
    /// outside [`crate::ZONE_BIAS_MAX_MIN`] either side of UTC.
    pub zone_bias_min: i32,
    /// The calendar to count business days and mark holidays in, by id. `None`: a preset's market names
    /// one, or there is none and the answer has no business-day facts.
    pub calendar: Option<String>,
}

/// The three questions the calculator answers.
#[derive(Debug, Clone)]
pub enum Question {
    /// A moment built from a base and steps, with a custom format mask for the result if `format` names
    /// one.
    Moment {
        /// The base and the steps.
        moment: MomentExpr,
        /// A custom format mask for the result, like `dd.MM.yyyy`, or `None`.
        format: Option<String>,
    },
    /// The moment the preset `id` builds, its parameters filled from `params` (id to value, in the words
    /// `--param id=value` takes) and its file's defaults.
    Preset {
        /// The id of the preset, like `end-of-month`.
        id: String,
        /// A value for each parameter given, by the parameter's id.
        params: HashMap<String, String>,
        /// A custom format mask for the result, like `dd.MM.yyyy`, or `None`.
        format: Option<String>,
    },
    /// A pasted date, read every way it can be read.
    Analyze {
        /// The date as it was pasted, like `04/08/2008`.
        date: String,
    },
}

/// Where a calculation finds a calendar or a preset by its id.
pub trait Catalogue {
    /// The calendar `id`, read, or why there is none to count in.
    fn calendar(&self, id: &str) -> Result<Calendar, CalendarLookup>;
    /// The preset `id`, read, or why there is none - [`PresetError::NotFound`] when the catalogue has no
    /// such preset.
    fn preset(&self, id: &str) -> Result<Preset, PresetError>;
}

/// Why a catalogue has no calendar to give, in its own words.
#[derive(Debug, Clone)]
pub enum CalendarLookup {
    /// No calendar under that id - or an id that cannot name one.
    NotFound(String),
    /// A calendar is there and cannot be used.
    Unreadable(String),
}

/// Why the calculator gave no answer. [`CalcRefusal::key`] says which failure it is.
#[derive(Debug)]
pub enum CalcRefusal {
    /// The session zone is outside [`crate::ZONE_BIAS_MAX_MIN`] either side of UTC.
    Zone(i32),
    /// "Now" cannot be read in a zone the calculation needs: it lies outside the year band.
    Now,
    /// The calendar `id` is not in the catalogue, said in the catalogue's words.
    CalendarNotFound {
        /// The id asked for.
        id: String,
        /// Why there is no such calendar, in the catalogue's words.
        message: String,
    },
    /// The calendar is in the catalogue and cannot be used.
    CalendarUnreadable(String),
    /// The preset could not be read or filled, and at which stage: its file, or the values given for its
    /// parameters.
    Preset {
        /// What is wrong.
        error: PresetError,
        /// Whether the file or the values given are wrong.
        stage: PresetStage,
    },
    /// The preset is a question for the session, not for the calculator.
    PresetNotForCalculator {
        /// The id of the preset.
        id: String,
        /// Where the preset is a question instead, such as `substitution`.
        applies_to: String,
    },
    /// The calendar a preset's market names cannot be used.
    MarketCalendar(String),
    /// The pasted date reads no way the calculator knows.
    Analyze(String),
    /// The moment does not compute.
    Eval(EvalError),
}

impl CalcRefusal {
    /// The stable key of this refusal: the one `chrono calc` ends its sentence with and the window
    /// translates, and the one a JSON answer carries.
    pub fn key(&self) -> &'static str {
        match self {
            CalcRefusal::Zone(_) | CalcRefusal::Now => "calc.bad_argument",
            // An id that cannot be a file name is an argument to fix, not a calendar to install (R5-D5).
            CalcRefusal::CalendarNotFound { id, .. } if !is_valid_catalogue_id(id) => "calc.bad_argument",
            CalcRefusal::CalendarNotFound { .. } => "calc.calendar_not_found",
            CalcRefusal::CalendarUnreadable(_) => "calc.calendar_invalid",
            CalcRefusal::Preset { error: PresetError::NotFound(_), .. } => "calc.preset_not_found",
            CalcRefusal::Preset { error: PresetError::NotBuilt(_), .. } => "calc.preset_not_built",
            // A bad file is fixed in the file at one stage and in the values at the other.
            CalcRefusal::Preset { error: PresetError::BadFile(_), stage: PresetStage::Parameters } => "calc.preset_parameter",
            CalcRefusal::Preset { error: PresetError::BadFile(_), stage: PresetStage::File } => "calc.preset_invalid",
            CalcRefusal::PresetNotForCalculator { .. } => "calc.preset_not_for_calculator",
            CalcRefusal::MarketCalendar(_) => "calc.market_calendar_unavailable",
            CalcRefusal::Analyze(_) => "calc.analyze_unrecognized",
            CalcRefusal::Eval(e) => e.key(),
        }
    }

    /// What went wrong, in one sentence for a person. `name_a_calendar` is how the surface asks for a
    /// calendar - `pass --calendar` on the command line - and a catalogue's refusal comes in the
    /// catalogue's own words.
    pub fn message(&self, name_a_calendar: &str) -> String {
        match self {
            CalcRefusal::Zone(bias) => {
                format!("zone {} is past the widest offset, 14:59 either side of UTC", crate::bias_label(*bias))
            }
            CalcRefusal::Now => format!(
                "now, read in the zone of this calculation, lies outside the years this build computes on ({}..={}) - give a present moment inside them",
                crate::CIVIL_YEAR_MIN,
                crate::CIVIL_YEAR_MAX
            ),
            CalcRefusal::CalendarNotFound { message, .. }
            | CalcRefusal::CalendarUnreadable(message)
            | CalcRefusal::MarketCalendar(message)
            | CalcRefusal::Analyze(message) => message.clone(),
            CalcRefusal::Preset { error, .. } => error.message().to_string(),
            CalcRefusal::PresetNotForCalculator { id, applies_to } => {
                format!("preset '{id}' targets {applies_to}, not the calculator")
            }
            CalcRefusal::Eval(e) => e.message(name_a_calendar),
        }
    }
}

/// The calculator's answer: a moment, or the readings of a pasted date. Each carries a calendar and the
/// whole of what it read, so both are boxed to keep the answer small to move.
#[derive(Debug)]
pub enum Answer {
    /// A moment, built from steps or from a preset.
    Moment(Box<MomentAnswer>),
    /// The readings of a pasted date.
    Analysis(Box<AnalysisAnswer>),
}

/// A computed moment, with what it was computed from. Built by [`answer`] alone.
#[derive(Debug)]
pub struct MomentAnswer {
    moment: MomentExpr,
    outcome: EvalOutcome,
    today: CivilDateTime,
    calendar: Option<Calendar>,
    calendar_from_market: bool,
    preset: Option<Preset>,
    format: Option<String>,
}

impl MomentAnswer {
    /// The moment computed: the steps asked for, or the ones the preset filled in.
    pub fn moment(&self) -> &MomentExpr {
        &self.moment
    }

    /// The base, the value after each step, and the zone of the result.
    pub fn outcome(&self) -> &EvalOutcome {
        &self.outcome
    }

    /// Now, read in the zone of the result: what "days from today" counts from.
    pub fn today(&self) -> &CivilDateTime {
        &self.today
    }

    /// The calendar counted in, if any.
    pub fn calendar(&self) -> Option<&Calendar> {
        self.calendar.as_ref()
    }

    /// Whether the calendar came from the preset's market rather than from the question.
    pub fn calendar_from_market(&self) -> bool {
        self.calendar_from_market
    }

    /// The preset the moment came from, if it came from one.
    pub fn preset(&self) -> Option<&Preset> {
        self.preset.as_ref()
    }

    /// The custom format mask asked for, if any.
    pub fn format(&self) -> Option<&str> {
        self.format.as_deref()
    }

    /// The answer as the `chronomock.calc/1` document, on one line.
    pub fn document(&self) -> String {
        let preset = self.preset.as_ref().map(|p| PresetJson {
            id: p.id().to_string(),
            name: p.name_en().to_string(),
            explains: p.explains_en().to_string(),
        });
        calc_moment_json(&self.outcome, &self.today, self.calendar.as_ref(), self.format.as_deref(), preset)
    }
}

/// The readings of a pasted date. Built by [`answer`] alone.
#[derive(Debug)]
pub struct AnalysisAnswer {
    analysis: DateAnalysis,
    date: String,
    now: CivilDateTime,
    zone_bias_min: i32,
    calendar: Option<Calendar>,
}

impl AnalysisAnswer {
    /// Every reading of the date.
    pub fn analysis(&self) -> &DateAnalysis {
        &self.analysis
    }

    /// The date as it was pasted.
    pub fn date(&self) -> &str {
        &self.date
    }

    /// Now, read in the session zone.
    pub fn now(&self) -> &CivilDateTime {
        &self.now
    }

    /// The session zone the date was read in.
    pub fn zone_bias_min(&self) -> i32 {
        self.zone_bias_min
    }

    /// The calendar the readings are marked in, if any.
    pub fn calendar(&self) -> Option<&Calendar> {
        self.calendar.as_ref()
    }

    /// The answer as the `chronomock.calc/1` document, on one line.
    pub fn document(&self) -> String {
        calc_analysis_json(&self.analysis, &self.date, &self.now, Some(self.zone_bias_min), self.calendar.as_ref())
    }
}

/// Answer `request`, finding calendars and presets in `catalogue`.
///
/// The order of the refusals is the order `chrono calc` has always said them in: the zone, the calendar
/// named, then the question - for a preset its file, its surface, its market's calendar and its values.
pub fn answer(request: &CalcRequest, catalogue: &impl Catalogue) -> Result<Answer, CalcRefusal> {
    let zone = request.zone_bias_min;
    if !crate::zone_bias_in_range(zone) {
        return Err(CalcRefusal::Zone(zone));
    }
    let now = request.now_utc.rezoned(0, zone).ok_or(CalcRefusal::Now)?;
    // Before the question: a calendar that cannot be used is said before any result, never dropped from
    // the answer in silence.
    let mut calendar = match &request.calendar {
        Some(id) => Some(catalogue.calendar(id).map_err(|lookup| match lookup {
            CalendarLookup::NotFound(message) => CalcRefusal::CalendarNotFound { id: id.clone(), message },
            CalendarLookup::Unreadable(message) => CalcRefusal::CalendarUnreadable(message),
        })?),
        None => None,
    };
    let (moment, format, preset, calendar_from_market) = match &request.question {
        Question::Analyze { date } => {
            let analysis = analyze_date(date, zone).map_err(CalcRefusal::Analyze)?;
            let readings = AnalysisAnswer { analysis, date: date.clone(), now, zone_bias_min: zone, calendar };
            return Ok(Answer::Analysis(Box::new(readings)));
        }
        Question::Moment { moment, format } => (moment.clone(), format.clone(), None, false),
        Question::Preset { id, params, format } => {
            let preset = catalogue
                .preset(id)
                .map_err(|error| CalcRefusal::Preset { error, stage: PresetStage::File })?
                .for_surface(Surface::Calculator)
                .map_err(|refusal| match refusal {
                    PresetRefusal::Unreadable(error) => CalcRefusal::Preset { error, stage: PresetStage::File },
                    PresetRefusal::NotForSurface { id, applies_to } => CalcRefusal::PresetNotForCalculator { id, applies_to },
                })?;
            // The market's calendar before the values, so a calendar that cannot be used is said first.
            let from_market = calendar.is_none() && adopt_market_calendar(&preset, &mut calendar, catalogue)?;
            // The calculator has no target, so no file date fills a parameter.
            let (_, moment) = preset.fill(params, None).map_err(|(error, stage)| CalcRefusal::Preset { error, stage })?;
            (moment, format.clone(), Some(preset), from_market)
        }
    };
    let outcome = eval(&moment, &EvalContext { now, zone_bias_min: zone, calendar: calendar.as_ref() })
        .map_err(CalcRefusal::Eval)?;
    // The same instant as `now`, read where the result is (R4-N31).
    let today = request.now_utc.rezoned(0, outcome.result_bias()).ok_or(CalcRefusal::Now)?;
    Ok(Answer::Moment(Box::new(MomentAnswer { moment, outcome, today, calendar, calendar_from_market, preset, format })))
}

/// Count a preset's business days in its market's calendar when no calendar was named (docs/05 3.5),
/// as the window and `run --preset` do. Whether a calendar was taken.
fn adopt_market_calendar(
    preset: &Preset,
    calendar: &mut Option<Calendar>,
    catalogue: &impl Catalogue,
) -> Result<bool, CalcRefusal> {
    let Some(id) = calendar_for_market(preset.market()) else {
        return Ok(false);
    };
    let found = catalogue.calendar(id).map_err(|lookup| {
        let (CalendarLookup::NotFound(e) | CalendarLookup::Unreadable(e)) = lookup;
        CalcRefusal::MarketCalendar(format!("preset '{}' counts in the {id} calendar: {e}", preset.id()))
    })?;
    *calendar = Some(found);
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builtin::BuiltIn;
    use crate::calc::{Base, Step};
    use crate::grammar::parse_shift;

    fn utc(text: &str) -> CivilDateTime {
        crate::calc::parse_civil_datetime(text).expect("a moment")
    }

    fn ask(question: Question, zone: i32, calendar: Option<&str>) -> Result<Answer, CalcRefusal> {
        let request = CalcRequest {
            question,
            now_utc: utc("2026-12-01T23:30:00"),
            zone_bias_min: zone,
            calendar: calendar.map(str::to_string),
        };
        answer(&request, &BuiltIn)
    }

    fn moment(base: &str, steps: &[&str]) -> Question {
        let steps: Vec<Step> = steps.iter().map(|s| parse_shift(s).expect("a shift")).collect();
        Question::Moment { moment: MomentExpr { base: Base::Absolute(utc(base)), steps }, format: None }
    }

    /// "Now" is read in the session zone, and "today" in the zone of the result: at 23:30 UTC it is
    /// already the next day an hour east, and still this day in UTC (R4-N31).
    #[test]
    fn now_is_read_in_the_session_zone_and_today_in_the_result_zone() {
        let Ok(Answer::Moment(east)) = ask(Question::Moment { moment: MomentExpr { base: Base::Now, steps: vec![] }, format: None }, -60, None) else {
            panic!("a moment");
        };
        assert_eq!(east.outcome().result().to_iso(), "2026-12-02T00:30:00");
        assert_eq!(east.today().to_iso(), "2026-12-02T00:30:00");
        let to_utc = Question::Moment { moment: MomentExpr { base: Base::Now, steps: vec![Step::Zone(0)] }, format: None };
        let Ok(Answer::Moment(back)) = ask(to_utc, -60, None) else { panic!("a moment") };
        assert_eq!(back.today().to_iso(), "2026-12-01T23:30:00");
    }

    /// A market preset counts in its market's calendar when none was named, and says so - and a named
    /// calendar wins over the market's.
    #[test]
    fn a_market_preset_counts_in_its_markets_calendar_unless_one_is_named() {
        let preset = || Question::Preset { id: "payment-due-business-days".into(), params: HashMap::new(), format: None };
        let Ok(Answer::Moment(implied)) = ask(preset(), 0, None) else { panic!("a moment") };
        assert!(implied.calendar_from_market());
        assert_eq!(implied.calendar().map(Calendar::id), Some("us-banking"));
        let Ok(Answer::Moment(named)) = ask(preset(), 0, Some("pl")) else { panic!("a moment") };
        assert!(!named.calendar_from_market());
        assert_eq!(named.calendar().map(Calendar::id), Some("pl"));
        assert!(named.document().contains(r#""preset":{"id":"payment-due-business-days""#));
    }

    /// Each refusal has its key, in the order `chrono calc` says them.
    #[test]
    fn each_refusal_has_its_key() {
        let key = |r: Result<Answer, CalcRefusal>| r.err().map(|e| e.key());
        assert_eq!(key(ask(moment("2026-01-01T00:00:00", &[]), 15 * 60, None)), Some("calc.bad_argument"));
        assert_eq!(key(ask(moment("2026-01-01T00:00:00", &[]), 0, Some("xx"))), Some("calc.calendar_not_found"));
        assert_eq!(key(ask(moment("2026-01-01T00:00:00", &[]), 0, Some("../pl"))), Some("calc.bad_argument"));
        assert_eq!(key(ask(moment("2026-01-01T00:00:00", &["+1bd"]), 0, None)), Some("calc.needs_calendar"));
        let preset = |id: &str, params: &[(&str, &str)]| Question::Preset {
            id: id.into(),
            params: params.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            format: None,
        };
        assert_eq!(key(ask(preset("nope", &[]), 0, None)), Some("calc.preset_not_found"));
        assert_eq!(key(ask(preset("year-rollover", &[]), 0, None)), Some("calc.preset_not_for_calculator"));
        assert_eq!(key(ask(preset("payment-due-business-days", &[("days", "x")]), 0, None)), Some("calc.preset_parameter"));
        assert_eq!(key(ask(Question::Analyze { date: "not a date".into() }, 0, None)), Some("calc.analyze_unrecognized"));
        // The zone is said before the calendar, and the calendar before the question.
        assert_eq!(key(ask(preset("nope", &[]), 15 * 60, Some("xx"))), Some("calc.bad_argument"));
        assert_eq!(key(ask(preset("nope", &[]), 0, Some("xx"))), Some("calc.calendar_not_found"));
    }

    /// A "now" at the edge of the year band that a zone carries past it is refused, not computed.
    #[test]
    fn a_now_that_leaves_the_year_band_in_the_zone_is_refused() {
        let request = CalcRequest {
            question: moment("2026-01-01T00:00:00", &[]),
            now_utc: utc(&format!("{}-12-31T23:59:59", crate::CIVIL_YEAR_MAX)),
            zone_bias_min: -60,
            calendar: None,
        };
        assert!(matches!(answer(&request, &BuiltIn), Err(CalcRefusal::Now)));
    }
}
