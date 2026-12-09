// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
// MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The Rust examples of the library guide (`site/pages/library/en.html`), run.
//!
//! Each block of Rust the guide shows is the body of one test below, line for line, and
//! `every_rust_example_of_the_guide_is_a_test_here` holds the page to that: a block whose lines do not
//! stand in this file in the same order fails, so the page cannot show code that was never compiled.
//! The examples of Python and Node run straight from the page, in the tests of those packages.
//!
//! The test reads the page from the repository, so the crate's package leaves this file out
//! (`exclude` in Cargo.toml): a copy of the crate has no site to read.

use std::path::Path;

#[test]
fn the_first_question() {
    let answer = chronomock::call_json(
        r#"{"op": "calc", "now": "2026-12-01T09:30:00Z", "zone": "+01:00",
            "base": "2026-12-23T00:00:00", "steps": [{"shift": "+2bd"}],
            "calendar": "pl"}"#,
    );
    let answer: serde_json::Value = serde_json::from_str(&answer).expect("JSON");
    assert_eq!(answer["moment"]["iso"], "2026-12-29T00:00:00");
}

#[test]
fn a_refusal() {
    let refusal = chronomock::call_json(
        r#"{"op": "calc", "now": "2026-12-01T09:30:00Z", "zone": "+01:00",
            "base": "2026-12-23T00:00:00", "steps": [{"shift": "+3bd"}]}"#,
    );
    let refusal: serde_json::Value = serde_json::from_str(&refusal).expect("JSON");
    assert_eq!(refusal["schema"], "chronomock.error/1");
    assert_eq!(refusal["key"], "calc.needs_calendar");
}

#[test]
fn steps_with_rust_types() {
    use chronomock::calc::{
        eval, parse_civil_datetime, Base, EvalContext, MomentExpr, Step,
    };
    use chronomock::grammar::{parse_nearest, parse_snap};

    let calendar = chronomock::builtin::calendar("pl").expect("built in").expect("reads");
    let base = parse_civil_datetime("2026-05-15T00:00:00").expect("a date");
    let moment = MomentExpr {
        base: Base::Absolute(base),
        steps: vec![
            Step::Snap(parse_snap("end-of-month").expect("a target")),
            Step::Nearest(parse_nearest("prev-business-day").expect("a target")),
        ],
    };
    let context = EvalContext {
        now: parse_civil_datetime("2026-12-01T10:30:00").expect("a date"), // 09:30 UTC
        zone_bias_min: -60, // +01:00, as UTC = local time + bias
        calendar: Some(&calendar),
    };
    let outcome = eval(&moment, &context).expect("computes");
    assert_eq!(outcome.result().to_iso(), "2026-05-29T23:59:59");
    assert_eq!(outcome.after_each()[0].to_iso(), "2026-05-31T23:59:59");
}

#[test]
fn steps_from_text() {
    use chronomock::calc::{eval, parse_civil_datetime, Base, EvalContext, MomentExpr};
    use chronomock::grammar::{parse_set_time, parse_shift};

    let base = parse_civil_datetime("2026-01-31T10:15:00").expect("a date");
    let moment = MomentExpr {
        base: Base::Absolute(base),
        steps: vec![
            parse_shift("+1mo").expect("a step"),
            parse_set_time("23:59:59").expect("a step"),
        ],
    };
    let now = parse_civil_datetime("2026-12-01T09:30:00").expect("a date");
    let context = EvalContext { now, zone_bias_min: 0, calendar: None };
    let outcome = eval(&moment, &context).expect("computes");
    assert_eq!(outcome.result().to_iso(), "2026-02-28T23:59:59");
    // Step 0 asked for 31 February and got the 28th.
    assert_eq!(outcome.clamped(), [(0, 31)]);
}

#[test]
fn business_days_and_holidays() {
    use chronomock::calc::CivilDateTime;
    use chronomock::calendar::{
        add_business_days, holiday_on, is_business_day, nearest_business_day,
    };

    let pl = chronomock::builtin::calendar("pl").expect("built in").expect("reads");
    let christmas_eve = CivilDateTime::new(2026, 12, 24, 0, 0, 0).expect("a date");
    assert!(!is_business_day(&christmas_eve, &pl));
    let name = holiday_on(&christmas_eve, &pl).map(|h| h.name_en());
    assert_eq!(name, Some("Christmas Eve"));

    let due = add_business_days(&christmas_eve, 3, &pl).expect("a business day");
    assert_eq!(due.to_iso(), "2026-12-30T00:00:00");

    let saturday = CivilDateTime::new(2026, 12, 5, 0, 0, 0).expect("a date");
    let monday = nearest_business_day(&saturday, true, &pl).expect("a business day");
    assert_eq!(monday.to_iso(), "2026-12-07T00:00:00");
}

#[test]
fn every_holiday_of_a_year() {
    use chronomock::calc::CivilDateTime;
    use chronomock::calendar::holiday_on;

    let us = chronomock::builtin::calendar("us-federal")
        .expect("built in")
        .expect("reads");
    let mut found = Vec::new();
    for month in 1..=12 {
        for day in 1..=31 {
            // CivilDateTime::new refuses a day the month lacks, such as 30 February.
            let Ok(date) = CivilDateTime::new(2027, month, day, 0, 0, 0) else {
                continue;
            };
            if let Some(holiday) = holiday_on(&date, &us) {
                found.push(format!("{} {}", &date.to_iso()[..10], holiday.name_en()));
            }
        }
    }
    assert_eq!(found.len(), 11);
    assert_eq!(found[0], "2027-01-01 New Year's Day");
}

#[test]
fn a_pasted_date() {
    use chronomock::calc::{analyze_date, DateReading};

    let analysis = analyze_date("04/08/2008", 0).expect("reads");
    assert!(analysis.is_ambiguous());
    let readings: Vec<(DateReading, String)> =
        analysis.readings.iter().map(|(r, d)| (*r, d.to_iso())).collect();
    assert_eq!(
        readings,
        [
            (DateReading::UsMonthDay, "2008-04-08T00:00:00".to_string()),
            (DateReading::PlDayMonth, "2008-08-04T00:00:00".to_string()),
        ]
    );
}

#[test]
fn formats_and_masks() {
    use chronomock::calc::{format_with_mask, formats, CivilDateTime};

    let limit = CivilDateTime::new(2038, 1, 19, 3, 14, 7).expect("a date");
    assert_eq!(formats(&limit, 0).epoch_seconds, Some(2_147_483_647));
    assert_eq!(format_with_mask(&limit, "dd.MM.yyyy HH:mm").text, "19.01.2038 03:14");
    let long_form = format_with_mask(&limit, "dddd, d MMMM yyyy h:mm tt");
    assert_eq!(long_form.text, "Tuesday, 19 January 2038 3:14 AM");
}

// ------------------------------------------------------------------------------- the page --

/// The guide, from the repository.
fn guide() -> String {
    let page = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../site/pages/library/en.html");
    std::fs::read_to_string(&page).unwrap_or_else(|e| panic!("{}: {e}", page.display()))
}

/// The text of every `<pre>` block of the page marked `data-example="rust"`: tags out, entities back to
/// their characters.
fn rust_blocks(page: &str) -> Vec<String> {
    let opening = r#"<pre class="term" data-example="rust">"#;
    let mut blocks = Vec::new();
    let mut rest = page;
    while let Some(i) = rest.find(opening) {
        rest = &rest[i + opening.len()..];
        let end = rest.find("</pre>").expect("every <pre> is closed");
        blocks.push(text_of(&rest[..end]));
        rest = &rest[end..];
    }
    blocks
}

fn text_of(html: &str) -> String {
    let mut text = String::with_capacity(html.len());
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => text.push(c),
            _ => {}
        }
    }
    text.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&amp;", "&")
}

/// Whether the lines of `block` stand in `source` one after another, each compared without the space
/// before it, so a block can be indented on the page as it reads best there.
fn stands_in(block: &str, source: &str) -> bool {
    let wanted: Vec<&str> = block.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let lines: Vec<&str> = source.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    !wanted.is_empty() && lines.windows(wanted.len()).any(|w| w == wanted.as_slice())
}

#[test]
fn every_rust_example_of_the_guide_is_a_test_here() {
    let source = include_str!("guide.rs");
    let blocks = rust_blocks(&guide());
    // Counted, because a page that lost its marks would pass by checking nothing.
    assert!(blocks.len() >= 8, "the guide shows {} Rust examples", blocks.len());
    for block in &blocks {
        assert!(stands_in(block, source), "this example of the guide is not a test in tests/guide.rs:\n{block}");
    }
}

#[test]
fn a_block_this_file_does_not_hold_is_found() {
    // The check above, on a block that differs from a test in one character.
    let changed = "let due = add_business_days(&christmas_eve, 4, &pl).expect(\"a business day\");";
    assert!(!stands_in(changed, include_str!("guide.rs")));
    assert!(stands_in("assert!(!is_business_day(&christmas_eve, &pl));", include_str!("guide.rs")));
    assert_eq!(text_of("<span class=\"c\">// a &lt;b&gt; &amp; &quot;c&quot;</span>"), "// a <b> & \"c\"");
}
