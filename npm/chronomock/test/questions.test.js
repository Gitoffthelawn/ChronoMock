// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
// MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { test } = require('node:test');

const { ChronomockError } = require('../lib/error.js');
const { zoneAt } = require('../lib/questions.js');
const { NOW, ask, raw, repo } = require('./helpers.js');

const { calc, analyze, presets, calendars } = ask();

// What the package makes of a document, with its one BigInt back as the number JSON carries - exact
// for a FILETIME of this century, so the two can be compared whole.
function asJson(document) {
  return JSON.parse(JSON.stringify(document, (key, value) => (typeof value === 'bigint' ? Number(value) : value)));
}

test('calc answers with the library\'s own document, untouched', () => {
  const request = { ...NOW, base: '2026-12-23T00:00:00', steps: [{ shift: '+3bd' }], calendar: 'pl', format: 'dd.MM.yyyy' };
  const moment = calc(request);
  // 24, 25 and 26 December are holidays in Poland and the 27th is a Sunday.
  assert.equal(moment.moment.iso, '2026-12-30T00:00:00');
  assert.equal(moment.moment.custom_format, '30.12.2026');
  assert.deepEqual(asJson(moment), JSON.parse(raw({ op: 'calc', ...request })));
});

test('analyze answers with every reading of the date', () => {
  const read = analyze({ ...NOW, date: '04/08/2008', calendar: 'us-federal' });
  assert.equal(read.schema, 'chronomock.calc/1');
  assert.equal(read.analysis.ambiguous, true);
  assert.deepEqual(read.analysis.readings.map((r) => [r.reading, r.iso]),
    [['us_month_day', '2008-04-08T00:00:00'], ['pl_day_month', '2008-08-04T00:00:00']]);
  assert.deepEqual(asJson(read), JSON.parse(raw({ op: 'analyze', ...NOW, date: '04/08/2008', calendar: 'us-federal' })));
});

test('the catalogues are the built-in ones, and a preset from them computes', () => {
  const calendarList = calendars();
  assert.equal(calendarList.dir, null);
  assert.deepEqual(calendarList.refused, []);
  const files = fs.readdirSync(path.join(repo, 'crates/dates/catalogue/calendars')).sort();
  assert.ok(files.length >= 25, `only ${files.length} calendar files were found`);
  assert.deepEqual(calendarList.calendars.map((c) => c.file).sort(), files);
  assert.ok(calendarList.calendars.every((c) => /^\d{4}-\d\d-\d\d$/.test(c.law_as_of) && c.fresh_until > c.law_as_of));

  const presetList = presets();
  assert.equal(presetList.schema, 'chronomock.presets/1');
  assert.equal(presetList.dir, null);
  const due = presetList.presets.find((p) => p.id === 'payment-due-business-days');
  assert.ok(due, 'the catalogue has lost the preset this test computes');
  const moment = calc({ ...NOW, preset: due.id, params: { days: '30bd' }, calendar: 'pl' });
  assert.equal(moment.moment.preset.id, due.id);
  assert.equal(moment.moment.iso, '2027-01-18T00:00:00');
});

test('a refusal is thrown with its key and the library\'s sentence', () => {
  assert.throws(() => calc({ ...NOW, steps: [{ shift: '+1d' }, { shift: '+3bd' }] }), (err) => {
    assert.ok(err instanceof ChronomockError && err instanceof Error);
    assert.equal(err.name, 'ChronomockError');
    assert.equal(err.key, 'calc.needs_calendar');
    assert.equal(err.message, 'step 2 needs a calendar - name one in "calendar"');
    return true;
  });
  const keys = [
    [() => calc({ ...NOW, stepz: [] }), 'request.invalid'],
    [() => calc({ ...NOW, calendar: 'mars' }), 'calc.calendar_not_found'],
    [() => calc({ ...NOW, base: 'tomorrow' }), 'calc.bad_argument'],
    [() => analyze({ ...NOW, date: 'not a date' }), 'calc.analyze_unrecognized'],
  ];
  for (const [question, key] of keys) {
    assert.throws(question, (err) => err instanceof ChronomockError && err.key === key, key);
  }
});

test('text the library cannot read is refused, not replaced', () => {
  // A lone surrogate is no character at all. JSON.stringify writes it as an escape and the library
  // refuses it - an encoder would have turned it into U+FFFD without a word.
  assert.throws(() => analyze({ ...NOW, date: `2026-12-${String.fromCharCode(0xd800)}` }),
    (err) => err instanceof ChronomockError && err.key === 'request.invalid');
  // Text outside ASCII goes through as written.
  assert.throws(() => calc({ ...NOW, calendar: 'żółw' }), (err) => err.message.includes("'żółw'"));
});

test('a request that is not an object of fields is refused before the library sees it', () => {
  for (const request of [null, [], 'base=now', 5]) {
    assert.throws(() => calc(request), TypeError);
  }
  assert.throws(() => analyze(), /analyze\(\) takes one object of request fields, and was given nothing/);
  assert.throws(() => calc({ op: 'presets' }), /calc\(\) asks the calc question itself - leave op out/);
  assert.throws(() => analyze({ op: 'calc', date: '2026-01-01' }), TypeError);
});

test('now is a Date or UTC text, with the fraction of a second dropped', () => {
  const at = new Date('2026-12-01T09:30:00.987Z');
  const fromDate = calc({ now: at, zone: '+00:00', base: 'now' });
  const fromText = calc({ now: '2026-12-01T09:30:00Z', zone: '+00:00', base: 'now' });
  assert.equal(fromDate.moment.iso, '2026-12-01T09:30:00');
  assert.deepEqual(fromDate, fromText);
  assert.throws(() => calc({ now: new Date('no such day'), zone: '+00:00' }), /holds no time/);
  assert.throws(() => calc({ now: '2026-12-01T09:30:00', zone: '+00:00' }),
    (err) => err.key === 'calc.bad_argument' && err.message.includes('UTC'));
});

test('without now the machine\'s clock is read, once for each question', () => {
  let reads = 0;
  const stopped = ask(() => {
    reads += 1;
    return new Date('2031-03-04T05:06:07Z');
  });
  assert.equal(stopped.calc({ zone: '+00:00', base: 'now' }).moment.iso, '2031-03-04T05:06:07');
  assert.equal(reads, 1);
  // The real clock, through the default the package uses.
  const before = Math.floor(Date.now() / 1000);
  const epoch = calc({ zone: '+00:00', base: 'now' }).moment.formats.epoch_seconds;
  assert.ok(epoch >= before && epoch <= Math.ceil(Date.now() / 1000), `${epoch} is not now`);
});

// keepZone gives this machine's time zone back when the test t ends, so the test may change it.
function keepZone(t) {
  const kept = process.env.TZ;
  t.after(() => {
    if (kept === undefined) {
      delete process.env.TZ;
    } else {
      process.env.TZ = kept;
    }
  });
}

test('without zone the machine\'s offset at now is taken, in summer time for a summer moment', (t) => {
  keepZone(t);
  const cases = [
    ['Europe/Warsaw', '2026-12-01T09:30:00Z', -60, '2026-12-01T10:30:00'],
    ['Europe/Warsaw', '2026-07-01T09:30:00Z', -120, '2026-07-01T11:30:00'],
    ['Asia/Kathmandu', '2026-12-01T09:30:00Z', -345, '2026-12-01T15:15:00'],
    ['America/St_Johns', '2026-12-01T09:30:00Z', 210, '2026-12-01T06:00:00'],
    ['UTC', '2026-12-01T09:30:00Z', 0, '2026-12-01T09:30:00'],
  ];
  for (const [zone, now, bias, iso] of cases) {
    process.env.TZ = zone;
    const moment = calc({ now, base: 'now' }).moment;
    assert.deepEqual([moment.zone_bias_min, moment.iso], [bias, iso], `${zone} at ${now}`);
  }
});

test('without zone the offset is taken at the moment the library reads, however now is written', (t) => {
  keepZone(t);
  process.env.TZ = 'Europe/Warsaw';
  // The clock stands in winter, so an offset taken at the clock's moment instead of at now's shows.
  const winter = new Date('2026-12-01T00:00:00Z');
  const { calc: stopped } = ask(() => winter);
  // A moment the library wrote, in the form of the standard that holds any year: a sign and six digits.
  const standard = (iso) => {
    const [, sign, year, rest] = /^(-?)(\d+)(-.*)$/.exec(iso);
    return `${sign || '+'}${year.padStart(6, '0')}${rest}Z`;
  };
  // Text the library reads and the Date parser does not: one-digit fields, a year of five digits, a
  // signed year of four. And a space before the time, which both read.
  for (const now of ['2026-7-1T9:30:0Z', '02026-07-01T09:30:00Z', '10000-07-01T00:00:00Z', '-0009-07-01T00:00:00Z',
    '2026-07-01 09:30:00Z']) {
    const read = stopped({ now, zone: '+00:00', base: 'now' }).moment.iso;
    const offset = Math.round(new Date(standard(read)).getTimezoneOffset());
    assert.notEqual(offset, winter.getTimezoneOffset(), `${now} cannot tell its own moment from the clock's`);
    assert.equal(stopped({ now, base: 'now' }).moment.zone_bias_min, offset, now);
  }
});

test('an offset that holds a fraction of a minute is rounded to the minute the library can read', () => {
  // A local mean time from before standard zones, such as +00:19:32.
  const lmt = Object.assign(new Date('1900-01-01T00:00:00Z'), { getTimezoneOffset: () => -19.5333 });
  assert.equal(zoneAt(lmt, () => new Date()), '+00:20');
  const west = Object.assign(new Date('1900-01-01T00:00:00Z'), { getTimezoneOffset: () => 75 });
  assert.equal(zoneAt(west, () => new Date()), '-01:15');
  // Text that names no moment takes the offset at the clock's moment, and the library refuses the text.
  const clock = Object.assign(new Date('2026-12-01T00:00:00Z'), { getTimezoneOffset: () => -330 });
  assert.equal(zoneAt('yesterday', () => clock), '+05:30');
});
