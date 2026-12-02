// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
// MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

'use strict';

// Writes documents.generated.ts: real answers of the library under test, each held by `satisfies` to the
// document type index.d.ts gives it. The compiler then checks every field of the types against what
// the library writes - a field the types lack is an excess property, a wrong type or a null the types
// do not allow is an error. The requests reach every field that is present only sometimes.

const fs = require('node:fs');
const path = require('node:path');

const { ask } = require('../helpers.js');

const { calc, analyze, presets, calendars } = ask();
const NOW = { now: '2026-12-01T09:30:00Z', zone: '+01:00' };

const moments = [
  calc({ ...NOW, base: '2026-12-23T00:00:00', steps: [{ shift: '+3bd' }], calendar: 'pl' }),
  calc({ ...NOW, base: '2026-12-25T00:00:00', calendar: 'pl' }),
  calc({ ...NOW, base: '2026-01-31T00:00:00', steps: [{ shift: '+1mo' }], format: 'dd.MM.yyyy QQ' }),
  calc({ ...NOW, preset: 'payment-due-business-days', params: { days: '30bd' }, calendar: 'pl' }),
  calc({ ...NOW, base_utc: '2038-01-19T03:14:08Z', steps: [{ to_zone: '+05:45' }, { set_time: '23:59:59' }] }),
  calc({ ...NOW, base: '9999-12-31T23:59:59', steps: [{ snap: 'end-of-quarter' }, { nearest: 'next-leap-day' }] }),
  calc({ ...NOW, base: '40000-01-01T00:00:00' }),
  calc({ ...NOW, base: '1900-01-01T00:00:00', calendar: 'us-federal' }),
];
const analyses = [
  analyze({ ...NOW, date: '04/08/2008', calendar: 'us-federal' }),
  analyze({ ...NOW, date: '2026-03-08T14:30:00+02:00' }),
  analyze({ ...NOW, date: '1700000000' }),
  analyze({ ...NOW, date: '2026-11-11', calendar: 'pl' }),
];

// TypeScript text of a value: JSON, with a BigInt written as a BigInt literal.
function literal(value) {
  const marked = JSON.stringify(value, (key, v) => (typeof v === 'bigint' ? `@bigint@${v}` : v), 2);
  return marked.replace(/"@bigint@(-?\d+)"/g, '$1n');
}

const text = `// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
// MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Written by documents.js from the answers of the library under test. Not committed.

import type { AnalysisDocument, CalendarsDocument, MomentDocument, PresetsDocument } from '../../index.js';

export const moments = ${literal(moments)} satisfies MomentDocument[];

export const analyses = ${literal(analyses)} satisfies AnalysisDocument[];

export const presetList = ${literal(presets())} satisfies PresetsDocument;

export const calendarList = ${literal(calendars())} satisfies CalendarsDocument;
`;
const out = path.join(__dirname, 'documents.generated.ts');
fs.writeFileSync(out, text);
console.log(`${out}: ${moments.length} moments, ${analyses.length} analyses and both catalogues`);
