//! The texts that say which countries the calendars cover, held to the calendars themselves.
//!
//! The list stands in the README and in the page of each package, and the number also in the crate's
//! description, in what WinGet and Chocolatey say about the program and in the picture shown beside a link to
//! the project, all written by hand. A calendar added without them is a calendar nobody learns of, and one
//! taken away would leave a promise the program does not keep.

use std::collections::BTreeSet;
use std::path::Path;

use chronomock::builtin;

/// The country a calendar is for, in the words its English name begins with: `Germany` for
/// `Germany - nationwide holidays`.
fn place(name: &str) -> &str {
    name.split(" - ").next().unwrap_or(name)
}

/// The countries `text` does not name, and their number when it gives another one or none.
fn missing(text: &str, places: &BTreeSet<&str>, countries: usize) -> Vec<String> {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    let mut out: Vec<String> =
        places.iter().filter(|place| !text.contains(&place.to_lowercase())).map(|place| (*place).to_string()).collect();
    if !text.contains(&format!("{countries} countries")) {
        out.push(format!("the number of countries, {countries}"));
    }
    out
}

#[test]
fn every_list_of_countries_names_the_ones_the_calendars_cover() {
    let catalogue = builtin::calendar_catalogue();
    let names = catalogue.calendars.iter().map(|c| c.name.as_ref().expect("a shipped calendar has a name").en.as_str());
    let places: BTreeSet<&str> = names.map(place).collect();
    // The euro area is no country, so the number leaves it out.
    let countries: BTreeSet<&str> = catalogue.calendars.iter().map(|c| c.country.as_str()).filter(|c| *c != "EU").collect();
    assert_eq!(places.len(), countries.len() + 1, "two names for one country: {places:?}");

    // The canary: a text that leaves one out and counts wrong is told so.
    let short = "Holiday calendars of 2 countries: Poland and Germany.";
    let left = missing(short, &BTreeSet::from(["Poland", "Germany", "France"]), 3);
    assert_eq!(left, ["France", "the number of countries, 3"]);

    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let read = |file: &str| std::fs::read_to_string(root.join(file)).expect("a text of the repository");
    for file in ["README.md", "crates/dates/README.md", "npm/chronomock/README.md", "python/chronomock/README.md"] {
        let left = missing(&read(file), &places, countries.len());
        assert!(left.is_empty(), "{file} does not name {left:?}");
    }
    for file in ["CONTRIBUTING.md", "crates/dates/Cargo.toml", "packaging/build-feeds.ps1", "site/assets/social-preview.svg"] {
        assert!(missing(&read(file), &BTreeSet::new(), countries.len()).is_empty(), "{file}: not {} countries", countries.len());
    }
}
