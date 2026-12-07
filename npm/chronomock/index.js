// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
// MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

'use strict';

const path = require('node:path');

const { ChronomockError } = require('./lib/error.js');
const { Library } = require('./lib/library.js');
const { questions } = require('./lib/questions.js');
const { session } = require('./lib/session.js');

// The date library, built for WebAssembly from crates/dates-ffi, which the release places beside this
// file. It is read on the first question, not when the package loads.
const ask = questions(Library.fromFile(path.join(__dirname, 'chronomock.wasm')));

// Each export is assigned on its own line, the form Node reads the names of when an ES module imports
// this file, so `import { calc } from 'chronomock'` works as well as require does.
exports.calc = ask.calc;
exports.analyze = ask.analyze;
exports.presets = ask.presets;
exports.calendars = ask.calendars;
exports.session = session;
exports.ChronomockError = ChronomockError;
