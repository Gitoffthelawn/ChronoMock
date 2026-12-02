// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
// MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

'use strict';

// parse reads a document of the library as JSON.parse does, except for a Windows FILETIME, which it
// reads as a BigInt. A FILETIME counts 100-nanosecond steps from 1601, so every one after 1629 is past
// 2^53, where a JavaScript number stops holding every integer. Most still land on one it holds, and
// from the year 5254 on some do not: 9999-12-31T23:59:59 is 2650467743990000000, and a number reads it
// as 2650467743990000128 (measured 2026-12-02). Every other number in these documents stays within
// what a number holds exactly - test/document.test.js holds them to it at the ends of the calendar.
function parse(text) {
  return JSON.parse(text, exact);
}

function exact(key, value, context) {
  if (key !== 'filetime' || typeof value !== 'number') {
    return value;
  }
  // The text of the number, which JSON.parse hands a reviver from Node.js 22 on (the package's
  // engines). Without it the digits are gone, so this stops rather than give a wrong FILETIME.
  const source = context?.source;
  if (typeof source !== 'string') {
    throw new Error('chronomock reads a FILETIME exactly from the text of the number, and this ' +
      'JavaScript engine does not give JSON.parse that text. Run it on Node.js 22 or newer.');
  }
  return BigInt(source);
}

module.exports = { exact, parse };
