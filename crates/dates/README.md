# chronomock

Date arithmetic, a date calculator and holiday calendars for testing software that depends on dates.
It is the engine of [Chrono Mock](https://chronomock.donislawdev.com/), a tool that runs an application
as if it were another moment in time, and it works on its own on any system.

- **Steps on a date, one at a time.** Add or take away seconds, days, months, years or business days,
  move to the start or end of a month, quarter or year, find the next business day or the next 29
  February, set the time of day, read the moment in another zone. Every step's result is kept, so you
  see where a calculation turned.
- **Holiday calendars** for Poland and the USA (federal holidays and the banking calendar), with the
  days a holiday is observed on and the date the law was last checked.
- **Pasted dates read every way they can be read.** `04/08/2008` is 8 April in the USA and 4 August
  in Poland, and you get both.
- **Ready test dates** (presets): the end of a month or a quarter, 29 February, the 2038 limit, a
  payment due in N business days, the last day of a fiscal year.
- **No clock, no file, no system call.** You pass the present moment and the zone, so a test gets the
  same answer on every machine and in every year.

Try the same calculator in the browser: [date calculator](https://chronomock.donislawdev.com/date-calculator/).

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

### The request

| `op` | Fields |
|---|---|
| `calc` | `now`, `zone`, then `base` (or `base_utc`) and `steps`, or `preset` and `params`. Optional: `calendar`, `format` |
| `analyze` | `now`, `zone`, `date`. Optional: `calendar` |
| `calendars` | none - lists the built-in calendars |
| `presets` | none - lists the built-in presets |

- `now`: the present moment in UTC, like `2026-12-01T09:30:00Z`. A fraction of a second is dropped,
  so `new Date().toISOString()` from JavaScript can be passed as it is.
- `zone`: the offset from UTC the calculation starts in, like `+01:00` or `-05:00`. The base is read
  in it, and so is the result, unless a `to_zone` step moves the moment to another zone - every step
  after it, and the result, are then read there.
- `base`: `today`, `now` or a date and time like `2026-01-31T00:00:00`. Without it, the base is today.
  `base_utc` takes a date and time in UTC instead, for a moment that is the same instant everywhere,
  like `1970-01-01T00:00:00Z`.
- `steps`, each an object with one key:
  - `shift`: `+1month`, `-3bd`, `+18years`, `+90d`. Units: `s`, `m`, `h`, `d`, `w`, `mo`, `q`, `y` and
    `bd` (business days, which need a calendar), or their full names.
  - `snap`: `start-of-month`, `end-of-month`, `start-of-quarter`, `end-of-quarter`, `start-of-year`,
    `end-of-year`.
  - `nearest`: `next-business-day`, `prev-business-day`, `next-leap-day`.
  - `set_time`: `23:59:59`.
  - `to_zone`: `+05:45` - the same instant, read in another zone.
- `calendar`: `pl`, `us-federal` or `us-banking`.
- `preset` and `params`: a ready test date by its id and the values of its parameters, like
  `{"preset": "payment-due-business-days", "params": {"days": "30bd"}}`. `{"op": "presets"}` lists
  them with their parameters.
- `format`: a .NET or Java style mask for one more rendering of the result, like `dd.MM.yyyy HH:mm`.

### The answer

The documents are the ones the Chrono Mock command line prints with `--json`, described field by
field on [JSON output](https://chronomock.donislawdev.com/docs/json/): `chronomock.calc/1` for a
calculation or a pasted date, `chronomock.calendars/1` and `chronomock.presets/1` for the catalogues.
A refusal is `{"schema": "chronomock.error/1", "key": "...", "message": "..."}`. The key is
`request.invalid` when the request cannot be read, and a `calc.*` key when a value in it cannot be
used, such as `calc.needs_calendar` or `calc.calendar_not_found`. `request.unanswered` would mean the
library failed to write its answer: a bug to report.

## From Rust

Each piece is also there on its own, with Rust types:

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

- [Date calculator](https://chronomock.donislawdev.com/date-calculator/) - the calculator in the
  browser.
- [JSON output](https://chronomock.donislawdev.com/docs/json/) - every field of every document.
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
