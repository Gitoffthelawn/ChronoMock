// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
// MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

'use strict';

const { parse } = require('./document.js');
const { ChronomockError } = require('./error.js');

// The shape of a refusal (chronomock.error/1 in crates/dates/src/request.rs).
const ERROR_SCHEMA = 'chronomock.error/1';

// The text the library reads as now (read_now in crates/dates/src/request.rs): a UTC time whose year
// may be signed and of any length, whose fields may be one digit, with a T or a space before the time
// and a fraction of a second the library drops.
const NOW_TEXT = /^(-?\d+)-(\d+)-(\d+)[T ](\d+):(\d+):(\d+)(?:\.\d+)?Z$/;

// questions are the four questions the library answers, asked of library. A request carries the
// fields of the library's JSON request, named as the library names them, and each answer is the
// library's document. The library has no clock and no zone, so a question that computes fills `now`
// and `zone` from this machine unless the request gives them. clock is the machine's clock, a
// parameter so the tests can stop it.
function questions(library, clock = () => new Date()) {
  function ask(request) {
    const document = parse(library.call(JSON.stringify(request)));
    if (document.schema === ERROR_SCHEMA) {
      throw new ChronomockError(document.key, document.message);
    }
    return document;
  }
  return {
    calc: (request = {}) => ask(withPresent('calc', request, clock)),
    analyze: (request) => ask(withPresent('analyze', request, clock)),
    presets: () => ask({ op: 'presets' }),
    calendars: () => ask({ op: 'calendars' }),
  };
}

// withPresent is the library's request for op: the caller's fields, the op, and the present moment
// and zone. A caller's own op would ask another question and get an answer of another shape, so it
// is refused rather than overwritten.
function withPresent(op, request, clock) {
  if (request === null || typeof request !== 'object' || Array.isArray(request)) {
    throw new TypeError(`${op}() takes one object of request fields, and was given ${described(request)}`);
  }
  if (Object.hasOwn(request, 'op')) {
    throw new TypeError(`${op}() asks the ${op} question itself - leave op out of the request`);
  }
  const now = request.now ?? clock();
  return { ...request, op, now: nowText(now), zone: request.zone ?? zoneAt(now, clock) };
}

// nowText is a Date as the UTC text the library reads, and anything else as given, for the library
// to read or refuse.
function nowText(now) {
  if (!(now instanceof Date)) {
    return now;
  }
  if (Number.isNaN(now.getTime())) {
    throw new TypeError('now is a Date that holds no time (an Invalid Date) - give a valid Date or a UTC text');
  }
  return now.toISOString();
}

// zoneAt is this machine's offset from UTC at the moment now names, as +HH:MM: the zone the machine
// was in then, so a request for a summer moment is read in summer time. When now names no moment
// the library can read, the offset at the clock's moment is taken, and the library refuses now.
// A Date gives the offset in minutes west of UTC, and before time zones were standard it can hold a
// fraction of a minute (a local mean time), which the library's +HH:MM cannot say, so it is rounded.
function zoneAt(now, clock) {
  let at = instantOf(now);
  if (at === null || Number.isNaN(at.getTime())) {
    at = clock();
  }
  const east = -Math.round(at.getTimezoneOffset());
  const minutes = Math.abs(east);
  const two = (n) => String(n).padStart(2, '0');
  return `${east < 0 ? '-' : '+'}${two(Math.floor(minutes / 60))}:${two(minutes % 60)}`;
}

// instantOf is the moment now names, read field by field the way the library reads it, or null for
// text of another shape, which the library refuses. The Date parser is not asked: it reads no year of five digits, no signed
// year of four and no field of one digit (measured on Node 26, 2026-12-02), and the offset would then
// come from the clock's moment rather than from the one the library computes from.
function instantOf(now) {
  if (now instanceof Date) {
    return now;
  }
  const fields = typeof now === 'string' ? NOW_TEXT.exec(now) : null;
  if (fields === null) {
    return null;
  }
  const [year, month, day, hour, minute, second] = fields.slice(1).map(Number);
  // setUTCFullYear rather than Date.UTC, which reads a year of 0 to 99 as 1900 to 1999.
  const at = new Date(0);
  at.setUTCFullYear(year, month - 1, day);
  at.setUTCHours(hour, minute, second, 0);
  return at;
}

function described(value) {
  if (value === undefined) {
    return 'nothing';
  }
  if (value === null) {
    return 'null';
  }
  return Array.isArray(value) ? 'an array' : `a ${typeof value}`;
}

module.exports = { questions, zoneAt };
