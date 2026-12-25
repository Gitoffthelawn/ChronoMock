# chronomock

Date arithmetic, a date calculator and holiday calendars for testing software that depends on dates.
It is the engine of [Chrono Mock](https://chronomock.donislawdev.com/), a tool that runs an application
as if it were another moment in time. The calculator works on Windows, Linux and macOS. On Windows the
package can also start an application on another clock and steer that clock from a test.

- **Steps on a date, one at a time.** Add or take away seconds, days, months, years or business days,
  move to the start or end of a month, quarter or year, find the next business day or the next 29
  February, set the time of day, read the moment in another zone.
- **Holiday calendars** of 21 countries - Austria, Belgium, Brazil, Canada, Czechia, Denmark, Finland,
  France, Germany, Ireland, Italy, Mexico, the Netherlands, Norway, Poland, Portugal, Slovakia, Spain,
  Sweden, the United Kingdom and the United States - and of the closing days of the euro area payment
  system (TARGET). They hold nationwide holidays, with the days they move to when they fall on a weekend
  and the date each calendar was last checked against the law.
- **Pasted dates read every way they can be read.** `04/08/2008` is 8 April in the USA and 4 August
  in Poland, and you get both.
- **Ready test dates** (presets): the end of a month or a quarter, 29 February, the 2038 limit, a
  payment due in N business days, the last day of a fiscal year.
- **The same answer on every machine.** Pass the present moment and the zone, and a test gets the
  same date in every year.
- **Sessions, on Windows.** Start an application from a test on the date you choose, freeze its clock,
  speed it up or jump while it runs, and read whether it really used that date. The clock of the
  computer stays as it is.

**[The library guide](https://chronomock.donislawdev.com/docs/library/)** explains it all with
examples: steps, business days and holidays, recipes for month ends, payment terms, leap days and the
2038 limit, pasted dates, ready test dates, the fields of the answer, every refusal and the sessions.
Every example in it runs as a test.

## Which systems

| What | Windows | Linux | macOS |
|---|---|---|---|
| Dates, holiday calendars and ready test dates: `calc`, `analyze`, `presets`, `calendars` | yes | yes | yes |
| Sessions, an application started on another clock: `session` | yes, on x64 | **no** | **no** |

**Sessions do not work on Linux or macOS.** A session runs the Chrono Mock program, and that program
is for Windows only. On Linux and macOS, `chronomock.session(...)` raises `ChronomockError` with the
key `run.unsupported_system`, and everything else in the package works as on Windows.

## Install

```sh
pip install chronomock
```

Python 3.11 or newer, on:

- Windows on x64.
- Linux on x64 and arm64 with glibc 2.34 or newer, such as Ubuntu 22.04, Debian 12 and RHEL 9 or later.
- Alpine Linux and other systems with musl 1.2, on x64 and arm64. This wheel also carries
  `libgcc_s.so.1`, the GCC runtime library the date library needs, so nothing else has to be installed.
  Its licence and the GCC Runtime Library Exception come with it in the wheel.
- macOS on Apple silicon and on Intel.

## A first test

```python
import chronomock

# The present moment and the zone, given in full, so the answer is the same on every day.
PRESENT = {"now": "2026-12-01T09:30:00Z", "zone": "+01:00"}

# Two business days after 23 December 2026, in the Polish calendar: 24, 25 and 26 December
# are holidays and the 27th is a Sunday.
answer = chronomock.calc(
    **PRESENT,
    base="2026-12-23T00:00:00",
    steps=[{"shift": "+2bd"}],
    calendar="pl",
)
assert answer["moment"]["iso"] == "2026-12-29T00:00:00"

# A date that reads two ways.
analysis = chronomock.analyze(**PRESENT, date="04/08/2008")["analysis"]
assert [r["iso"] for r in analysis["readings"]] == ["2008-04-08T00:00:00", "2008-08-04T00:00:00"]

# A ready test date: a payment due in 30 business days.
answer = chronomock.calc(
    **PRESENT,
    preset="payment-due-business-days",
    params={"days": "30bd"},
    calendar="pl",
)
assert answer["moment"]["iso"] == "2027-01-18T00:00:00"

# A refusal says why, with a key a test can match on.
try:
    chronomock.calc(**PRESENT, base="2026-02-30T00:00:00")
except chronomock.ChronomockError as err:
    assert err.key == "calc.bad_argument"
else:
    raise AssertionError("30 February was taken as a date")
```

Each function takes the fields of the library's request as keyword arguments and gives back the
library's answer as a dict, the same document the Chrono Mock command line prints with `--json`.
`chronomock.presets()` lists the ready test dates and `chronomock.calendars()` the holiday calendars.

## Sessions, on Windows

A session starts an application as if it were another date and time, without changing the clock of
the computer, and lets a test move that time while the application runs. On Windows, pip also installs
`chronomock-win32-x64`, the Chrono Mock program the session runs.

```python
with chronomock.session(
    "C:/app/app.exe", at="2038-01-19T03:14:07", zone="+02:00", mode="frozen"
) as s:
    s.jump("+1d")
    assert s.state()["fake"]["wall"] == "2038-01-20T03:14:07"
    s.set_speed(60)  # from here on a minute passes every second

# The session ends with the block. The application goes on, on the real clock.
assert s.result.verdict == "works"
```

The options, the verdict and the refusals are described in the guide's
[Sessions](https://chronomock.donislawdev.com/docs/library/#sessions) section.

## Learn more

- [Library guide](https://chronomock.donislawdev.com/docs/library/) - how to use the library, with
  examples.
- [JSON output](https://chronomock.donislawdev.com/docs/json/) - every field of every document.
- [Holiday calendars](https://chronomock.donislawdev.com/docs/holiday-calendars/) - what the calendars
  hold.
- [Scenarios](https://chronomock.donislawdev.com/docs/scenarios/) - the ready test dates.
- [Date test scenarios](https://chronomock.donislawdev.com/date-test-scenarios/) - which dates are
  worth testing, and why.

## Licence

[MPL-2.0](https://www.mozilla.org/MPL/2.0/). The Chrono Mock program in `chronomock-win32-x64` is
GPL-3.0-only. Source code and issues: [github.com/donislawdev/ChronoMock](https://github.com/donislawdev/ChronoMock).
