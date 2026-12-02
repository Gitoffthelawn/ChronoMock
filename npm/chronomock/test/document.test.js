// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
// MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

'use strict';

const assert = require('node:assert/strict');
const { test } = require('node:test');

const { exact, parse } = require('../lib/document.js');
const { ask, raw } = require('./helpers.js');

const { calc } = ask();
const UTC = { now: '2026-12-01T09:30:00Z', zone: '+00:00' };

test('a FILETIME is read to the last digit, where a number would round it', () => {
  const last = calc({ ...UTC, base: '9999-12-31T23:59:59' }).moment.formats.filetime;
  assert.equal(last, 2650467743990000000n);
  // The control: the same text read as a number lands on another integer, so the test above can fail.
  assert.notEqual(BigInt(JSON.parse('2650467743990000000')), 2650467743990000000n);
  assert.equal(calc({ ...UTC, base: '1601-01-01T00:00:00' }).moment.formats.filetime, 0n);
  assert.equal(calc({ ...UTC, base: '2026-12-01T09:30:00' }).moment.formats.filetime, 134405910000000000n);
  // Past the years Windows can hold there is no FILETIME, and null stays null.
  assert.equal(calc({ ...UTC, base: '40000-01-01T00:00:00' }).moment.formats.filetime, null);
});

test('every other number of a document is one a JavaScript number holds exactly', () => {
  // The ends of the library's years, the ends of a FILETIME and of a 32-bit time, and dates read from
  // numbers - where the largest numbers of each document are.
  const requests = [
    ...['-262143-01-01T00:00:00', '262143-12-31T23:59:59', '1601-01-01T00:00:00', '30828-09-14T02:48:05',
      '9999-12-31T23:59:59', '1969-12-31T23:59:59', '2038-01-19T03:14:08']
      .map((base) => ({ op: 'calc', ...UTC, base, calendar: 'us-federal' })),
    { op: 'calc', ...UTC, base: '2026-01-31T00:00:00', steps: [{ shift: '-264000y' }] },
    { op: 'analyze', ...UTC, date: '9007199254740' },
    { op: 'analyze', ...UTC, date: '-62135596800' },
    { op: 'presets' },
    { op: 'calendars' },
  ];
  let numbers = 0;
  for (const request of requests) {
    const document = JSON.parse(raw(request), (key, value, context) => {
      if (typeof value === 'number' && key !== 'filetime') {
        numbers += 1;
        assert.equal(String(value), context.source, `${key} in ${JSON.stringify(request)}`);
      }
      return value;
    });
    assert.notEqual(document.schema, 'chronomock.error/1', `refused: ${JSON.stringify(request)}`);
  }
  // 127 on 2026-12-02. Far fewer would mean the documents lost the fields this reads.
  assert.ok(numbers >= 120, `only ${numbers} numbers were read`);
});

test('without the text of the number a FILETIME is refused, never rounded', () => {
  assert.throws(() => exact('filetime', 2650467743990000000, undefined), /Node\.js 22 or newer/);
  assert.equal(exact('filetime', null, undefined), null);
  assert.equal(exact('epoch_seconds', 5, undefined), 5);
  assert.deepEqual(parse('{"formats":{"filetime":1},"filetime_note":2}'), { formats: { filetime: 1n }, filetime_note: 2 });
});
