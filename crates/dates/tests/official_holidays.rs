// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
// MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The calendars that ship, held to the days off each country announced.
//!
//! A calendar is written from the law, as rules, and a rule can be right in the years its author looked at
//! and wrong in others. The lists in `data/official-holidays.json` were published by somebody else - a
//! government, a central bank, the Official Journal of the European Union - so they are the one thing here
//! that does not come from the same reading of the law. A calendar added without such a list is red.

use std::collections::{BTreeMap, BTreeSet};

use chronomock::builtin;
use chronomock::calc::{metadata, CivilDateTime};
use chronomock::calc_document::date_text;
use chronomock::calendar::{is_business_day, Calendar};
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
struct Published {
    lists: Vec<Announced>,
}

/// One year of one calendar as it was published.
#[derive(Debug, Clone, Deserialize)]
struct Announced {
    calendar: String,
    year: i64,
    source: String,
    days: Vec<String>,
    /// Days of the published list that are no holidays by law, each with the reason.
    #[serde(default)]
    left_out: BTreeMap<String, String>,
}

fn published() -> Vec<Announced> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/official-holidays.json");
    let text = std::fs::read_to_string(&path).expect("the published lists are readable");
    serde_json::from_str::<Published>(&text).expect("the published lists parse").lists
}

/// Whether this calendar's own weekend holds the day.
fn on_weekend(date: &CivilDateTime) -> bool {
    matches!(metadata(date, date).weekday, "Saturday" | "Sunday")
}

fn date(text: &str) -> CivilDateTime {
    let part = |from: usize, to: usize| text[from..to].parse::<u32>().expect("a date as YYYY-MM-DD");
    CivilDateTime::new(i64::from(part(0, 4)), part(5, 7), part(8, 10), 0, 0, 0).expect("a day the calendar has")
}

/// The days from Monday to Friday this calendar takes off in `year`.
fn days_off(calendar: &Calendar, year: i64) -> BTreeSet<String> {
    let days = (1..=12u32).flat_map(|month| (1..=31u32).map(move |day| (month, day)));
    days.filter_map(|(month, day)| CivilDateTime::new(year, month, day, 0, 0, 0).ok())
        .filter(|day| !on_weekend(day) && !is_business_day(day, calendar))
        .map(|day| date_text(&day))
        .collect()
}

/// What the calendars and the published lists say differently, one line a day.
fn differences(lists: &[Announced]) -> Vec<String> {
    let mut out = Vec::new();
    for list in lists {
        let calendar = builtin::calendar(&list.calendar).expect("a calendar that ships").expect("it reads");
        let announced: BTreeSet<String> = list
            .days
            .iter()
            .filter(|day| !list.left_out.contains_key(*day) && !on_weekend(&date(day)))
            .cloned()
            .collect();
        let ours = days_off(&calendar, list.year);
        let say = |day: &String, what: &str| format!("{} {day}: {what} ({})", list.calendar, list.source);
        out.extend(announced.difference(&ours).map(|day| say(day, "announced as a day off, a working day here")));
        out.extend(ours.difference(&announced).map(|day| say(day, "a day off here, not announced")));
    }
    out
}

#[test]
fn the_calendars_give_the_days_off_each_country_announced() {
    let lists = published();
    // The canary: a list with one day a week later is told apart, both ways round.
    let mut moved = lists[0].clone();
    let at = moved.days.iter().position(|day| !on_weekend(&date(day))).expect("a list with a weekday");
    let was = std::mem::replace(&mut moved.days[at], format!("{}-01-08", moved.year));
    let found = differences(&[moved]);
    assert!(found.iter().any(|line| line.contains(&was) && line.contains("not announced")), "{found:#?}");
    assert!(found.iter().any(|line| line.contains("-01-08") && line.contains("a working day here")), "{found:#?}");

    let found = differences(&lists);
    assert!(found.is_empty(), "{found:#?}");
}

#[test]
fn every_calendar_has_a_published_list_and_every_list_its_reasons() {
    let lists = published();
    let held: BTreeSet<&str> = lists.iter().map(|list| list.calendar.as_str()).collect();
    let catalogue = builtin::calendar_catalogue();
    let without: Vec<&str> = catalogue.calendars.iter().map(|c| c.id.as_str()).filter(|id| !held.contains(id)).collect();
    assert!(without.is_empty(), "no published list of days off to hold these calendars to: {without:?}");
    for list in &lists {
        assert!(!list.source.is_empty() && list.days.len() >= 5, "{} {}: too short a list", list.calendar, list.year);
        assert!(list.days.iter().all(|day| date(day).year() == list.year), "{} {}: a day of another year", list.calendar, list.year);
        let stray: Vec<&String> = list.left_out.keys().filter(|day| !list.days.contains(day)).collect();
        assert!(stray.is_empty(), "{} {}: left out of a list it is not in: {stray:?}", list.calendar, list.year);
        assert!(list.left_out.values().all(|why| !why.is_empty()), "{} {}: left out without a reason", list.calendar, list.year);
    }
}

/// Every English name with the Polish ones given beside it. One holiday is kept in many countries, so a
/// name translated twice in two ways is a slip in one of the files.
fn translations<'a>(names: impl Iterator<Item = (&'a str, Option<&'a str>)>) -> Vec<String> {
    let mut given: BTreeMap<&str, BTreeSet<Option<&str>>> = BTreeMap::new();
    for (en, pl) in names {
        given.entry(en).or_default().insert(pl);
    }
    given.into_iter().filter(|(_, pl)| pl.len() != 1 || pl.contains(&None)).map(|(en, pl)| format!("{en}: {pl:?}")).collect()
}

#[test]
fn every_shipped_name_is_given_in_polish_and_in_one_way() {
    // The canary: two translations of one name, and a name with none.
    let found = translations([("A", Some("a")), ("A", Some("b")), ("B", None), ("C", Some("c"))].into_iter());
    assert_eq!(found.len(), 2, "{found:?}");

    let catalogue = builtin::calendar_catalogue();
    let calendars: Vec<Calendar> =
        catalogue.calendars.iter().map(|c| builtin::calendar(&c.id).expect("listed").expect("reads")).collect();
    let found = translations(calendars.iter().flat_map(Calendar::holidays).map(|h| (h.name_en(), h.name_pl())));
    assert!(found.is_empty(), "{found:#?}");
    for entry in &catalogue.calendars {
        assert!(entry.name.as_ref().is_some_and(|name| name.pl.is_some()), "{}: no name in Polish", entry.id);
        assert!(entry.note.as_ref().is_none_or(|note| note.pl.is_some()), "{}: no note in Polish", entry.id);
    }
}
