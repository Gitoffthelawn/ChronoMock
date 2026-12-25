# chronomock

Date arithmetic, a date calculator and holiday calendars for testing software that depends on dates.
It is the engine of [Chrono Mock](https://chronomock.donislawdev.com/), a tool that runs an application
as if it were another moment in time, and it works on its own on any system.

- **Steps on a date, one at a time.** Add or take away seconds, days, months, years or business days,
  move to the start or end of a month, quarter or year, find the next business day or the next 29
  February, set the time of day, read the moment in another zone. Every step's result is kept, so you
  see where a calculation turned.
- **Holiday calendars** of 21 countries - Austria, Belgium, Brazil, Canada, Czechia, Denmark, Finland,
  France, Germany, Ireland, Italy, Mexico, the Netherlands, Norway, Poland, Portugal, Slovakia, Spain,
  Sweden, the United Kingdom and the United States - and of the closing days of the euro area payment
  system (TARGET). They hold nationwide holidays, with the days they move to when they fall on a weekend
  and the date each calendar was last checked against the law.
- **Pasted dates read every way they can be read.** `04/08/2008` is 8 April in the USA and 4 August
  in Poland, and you get both.
- **Ready test dates** (presets): the end of a month or a quarter, 29 February, the 2038 limit, a
  payment due in N business days, the last day of a fiscal year.
- **No clock, no file, no system call.** You pass the present moment and the zone, so a test gets the
  same answer on every machine and in every year.

**[The library guide](https://chronomock.donislawdev.com/docs/library/)** explains it all with
examples in Rust, Python and Node: steps, business days and holidays, recipes for month ends, payment
terms, leap days and the 2038 limit, pasted dates, ready test dates, the fields of the answer and every
refusal. Every example in it runs as a test.

## Install

```sh
cargo add chronomock
```

## One call: JSON in, JSON out

`call_json` takes one request and always gives back one JSON document - an answer or a refusal that
says why. A step is written the way the Chrono Mock command line writes it (`{"shift": "+1month"}` is
`--shift +1month`).

```rust
// Three business days after 23 December 2026, counted in the Polish calendar: 24, 25 and 26 December
// are holidays and the 27th is a Sunday.
let answer = chronomock::call_json(r#"{
    "op": "calc",
    "now": "2026-12-01T09:30:00Z",
    "zone": "+01:00",
    "base": "2026-12-23T00:00:00",
    "steps": [{"shift": "+3bd"}],
    "calendar": "pl"
}"#);
assert!(answer.contains(r#""iso":"2026-12-30T00:00:00""#));

// A date that reads two ways.
let answer = chronomock::call_json(
    r#"{"op": "analyze", "now": "2026-12-01T09:30:00Z", "zone": "+00:00", "date": "04/08/2008"}"#,
);
assert!(answer.contains(r#""ambiguous":true"#));

// A refusal names what went wrong, with a key a program can match on.
let refusal = chronomock::call_json(
    r#"{"op": "calc", "now": "2026-12-01T09:30:00Z", "zone": "+01:00", "steps": [{"shift": "+3bd"}]}"#,
);
assert!(refusal.contains(r#""key":"calc.needs_calendar""#));
```

| `op` | Fields |
|---|---|
| `calc` | `now`, `zone`, then `base` (or `base_utc`) and `steps`, or `preset` and `params`. Optional: `calendar`, `format` |
| `analyze` | `now`, `zone`, `date`. Optional: `calendar` |
| `calendars` | none - lists the built-in calendars |
| `presets` | none - lists the built-in presets |

The guide describes [every step](https://chronomock.donislawdev.com/docs/library/#steps) and
[every refusal](https://chronomock.donislawdev.com/docs/library/#refusals).
[JSON output](https://chronomock.donislawdev.com/docs/json/) describes every field of the answers,
which are the documents the Chrono Mock command line prints with `--json`.

## With Rust types

Each piece is also there on its own, with Rust types and no JSON:

- [`calc`](https://docs.rs/chronomock/latest/chronomock/calc/) - a date and time
  (`CivilDateTime`), a base and its steps (`MomentExpr`), `eval`, pasted dates (`analyze_date`) and
  the formats of a moment.
- [`grammar`](https://docs.rs/chronomock/latest/chronomock/grammar/) - steps from the words a request
  uses, such as `parse_shift`.
- [`calendar`](https://docs.rs/chronomock/latest/chronomock/calendar/) - business days and holidays:
  `is_business_day`, `holiday_on`, `add_business_days`.
- [`builtin`](https://docs.rs/chronomock/latest/chronomock/builtin/) - the calendars and presets
  compiled in.
- [`calendar_file`](https://docs.rs/chronomock/latest/chronomock/calendar_file/) and
  [`preset`](https://docs.rs/chronomock/latest/chronomock/preset/) - a calendar or a preset of your
  own, read from the text of its file.
- [`calc_request`](https://docs.rs/chronomock/latest/chronomock/calc_request/) - a whole question and
  its document, with your own calendars and presets.

```rust
use chronomock::calc::{eval, parse_civil_datetime, Base, EvalContext, MomentExpr};
use chronomock::grammar::{parse_nearest, parse_shift};
use chronomock::calc::Step;

let calendar = chronomock::builtin::calendar("us-federal").expect("ships").expect("reads");
let now = parse_civil_datetime("2026-12-01T09:30:00").expect("a date");
let moment = MomentExpr {
    base: Base::Absolute(parse_civil_datetime("2026-07-02T00:00:00").expect("a date")),
    steps: vec![
        parse_shift("+1bd").expect("a step"),
        Step::Nearest(parse_nearest("next-business-day").expect("a target")),
    ],
};
let outcome = eval(&moment, &EvalContext { now, zone_bias_min: 0, calendar: Some(&calendar) })
    .expect("computes");
// Friday 3 July 2026 is the observed Independence Day, so the next business day is Monday the 6th.
assert_eq!(outcome.result().to_iso(), "2026-07-06T00:00:00");
```

## Learn more

- [Library guide](https://chronomock.donislawdev.com/docs/library/) - how to use the library, with
  examples.
- [Holiday calendars](https://chronomock.donislawdev.com/docs/holiday-calendars/) - what the calendars
  hold and how to write your own.
- [Scenarios](https://chronomock.donislawdev.com/docs/scenarios/) - the presets and how to write your
  own.
- [Date test scenarios](https://chronomock.donislawdev.com/date-test-scenarios/) - which dates are
  worth testing, and why.
- [Packages for Python, Node and Rust](https://chronomock.donislawdev.com/docs/packages/) - the same
  calculator in Python and Node, with the sessions on Windows.

## The Chrono Mock program

On Windows, [Chrono Mock](https://chronomock.donislawdev.com/) starts an application as if it were
another date and time, and can make that time run faster, without changing the system clock. This
library is its calculator. The program is a separate download under GPL-3.0-only.

## Licence

[MPL-2.0](https://www.mozilla.org/MPL/2.0/). Source code and issues:
[github.com/donislawdev/ChronoMock](https://github.com/donislawdev/ChronoMock).
