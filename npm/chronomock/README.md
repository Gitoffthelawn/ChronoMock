# chronomock

Date arithmetic, a date calculator and holiday calendars for testing software that depends on dates.
It is the engine of [Chrono Mock](https://chronomock.donislawdev.com/), a tool that runs an application
as if it were another moment in time, built for WebAssembly, so the calculator works in Node on every
system. On Windows the package can also start an application on another clock and steer that clock
from a test.

- **Steps on a date, one at a time.** Add or take away seconds, days, months, years or business days,
  move to the start or end of a month, quarter or year, find the next business day or the next 29
  February, set the time of day, read the moment in another zone.
- **Holiday calendars** for Poland and the USA (federal holidays and the banking calendar), with the
  days a holiday is observed on and the date the law was last checked.
- **Pasted dates read every way they can be read.** `04/08/2008` is 8 April in the USA and 4 August
  in Poland, and you get both.
- **Ready test dates** (presets): the end of a month or a quarter, 29 February, the 2038 limit, a
  payment due in N business days, the last day of a fiscal year.
- **The same answer on every machine.** Pass the present moment and the zone, and a test gets the
  same date in every year.

Try the same calculator in the browser: [date calculator](https://chronomock.donislawdev.com/date-calculator/).

## Install

```sh
npm install chronomock
```

Node 22 or newer. Types for TypeScript come with the package.

## Dates

```js
const chronomock = require('chronomock');

// Two business days after 23 December 2026, counted in the Polish calendar: 24, 25 and 26 December are
// holidays and the 27th is a Sunday.
const moment = chronomock.calc({ base: '2026-12-23T00:00:00', steps: [{ shift: '+2bd' }], calendar: 'pl' });
moment.moment.iso; // '2026-12-29T00:00:00'

// A date that reads two ways.
const analysis = chronomock.analyze({ date: '04/08/2008' });
analysis.analysis.readings.map((reading) => reading.iso);
// [ '2008-04-08T00:00:00', '2008-08-04T00:00:00' ]

// A ready test date: a payment due in 30 business days.
chronomock.calc({ preset: 'payment-due-business-days', params: { days: '30bd' }, calendar: 'pl' });

chronomock.presets();   // the ready test dates, with their parameters
chronomock.calendars(); // the holiday calendars: pl, us-federal, us-banking
```

Each function takes the library's request as an object and gives back the library's answer, the same
document the Chrono Mock command line prints with `--json`.

- `now` is the present moment: a `Date`, or UTC text like `2026-12-01T09:30:00Z`. Without it, the
  present is this computer's clock. Give it, and a test gets the same answer on every day.
- `zone` is the offset from UTC the calculation starts in, like `+01:00` or `-05:00`. The base is read
  in it, and so is the result, unless a `to_zone` step moves the moment to another zone - every step
  after it, and the result, are then read there. Without it, the zone is this computer's offset at
  `now`.
- `base` is `today`, `now` or a date and time like `2026-01-31T00:00:00`, read in `zone`. `base_utc`
  takes a date and time in UTC instead.
- `steps` are applied in order, each an object with one key: `shift` (`+1month`, `-3bd`, `+18years`),
  `snap` (`end-of-month`, `start-of-quarter`), `nearest` (`next-business-day`, `next-leap-day`),
  `set_time` (`23:59:59`) or `to_zone` (`+05:45`). Business days (`bd`) need a `calendar`.
- `calendar` is `pl`, `us-federal` or `us-banking`. `format` adds one more rendering of the result in
  a .NET or Java style mask, like `dd.MM.yyyy HH:mm`.

A request the library cannot answer throws `ChronomockError`, whose `key` a test can match on:

```js
try {
  chronomock.calc({ base: '2026-02-30T00:00:00' });
} catch (err) {
  err.key; // 'calc.bad_argument'
}
```

## Sessions, on Windows

A session starts an application as if it were another date and time, without changing the clock of
the computer, and lets a test move that time while the application runs. On Windows on x64, npm also
installs `@chronomock/win32-x64`, the Chrono Mock program the session runs. A test with a session,
run with `node --test`:

```js
const test = require('node:test');
const assert = require('node:assert');
const { session } = require('chronomock');

test('the application a day after 19 January 2038', async () => {
  const s = await session('C:/app/app.exe', { at: '2038-01-19T03:14:07', zone: '+02:00', mode: 'frozen' });
  try {
    await s.jump('+1d');
    assert.equal((await s.state()).fake.wall, '2038-01-20T03:14:07');
    await s.setSpeed(60); // from now on a minute passes every second
  } finally {
    await s.end();
  }
  assert.equal(s.result.verdict, 'works');
});
```

- Each option of `session` is the option of `chrono run` with the same name, such as `at`, `zone`,
  `mode` (`flow`, `frozen` or `x60`), `preset`, `args` and `report`, with `_` where the option has `-`
  (`scale_duration` is `--scale-duration`). The
  [command-line reference](https://chronomock.donislawdev.com/cli-reference/) describes each one.
- `end()` ends the session and gives its result, which `result` keeps. The application is not closed:
  it goes on, on the real clock. A session is also an `AsyncDisposable`, so where your Node supports
  `await using`, the session ends at the end of the block.
- `verdict` says whether the application took the session's clock: `works`, `partial`, `fails` or
  `undetermined`. `exit_code` is the program's exit code, described on
  [exit codes](https://chronomock.donislawdev.com/docs/exit-codes/).
- A session that does not start rejects with `ChronomockError`, with the reason as its `key`, such as
  `target.launch_failed`.

## Learn more

- [JSON output](https://chronomock.donislawdev.com/docs/json/) - every field of every document.
- [Holiday calendars](https://chronomock.donislawdev.com/docs/holiday-calendars/) - what the calendars
  hold.
- [Scenarios](https://chronomock.donislawdev.com/docs/scenarios/) - the ready test dates.
- [Date test scenarios](https://chronomock.donislawdev.com/date-test-scenarios/) - which dates are
  worth testing, and why.
- [Running an application](https://chronomock.donislawdev.com/docs/run-an-app/) - what a session does
  and what its report says.

## Licence

[MPL-2.0](https://www.mozilla.org/MPL/2.0/). The Chrono Mock program in `@chronomock/win32-x64` is
GPL-3.0-only. Source code and issues: [github.com/donislawdev/ChronoMock](https://github.com/donislawdev/ChronoMock).
