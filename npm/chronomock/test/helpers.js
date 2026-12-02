// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
// MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

'use strict';

const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

const { Library } = require('../lib/library.js');
const { questions } = require('../lib/questions.js');

const repo = path.resolve(__dirname, '..', '..', '..');

// wasmFile is the module these tests run: CHRONOMOCK_WASM, or the one
// `cargo build -p chronomock-ffi --target wasm32-unknown-unknown` leaves in target. Neither is a
// failure, and not a skip - a suite that skips without a module is green while testing nothing.
function wasmFile() {
  const file = process.env.CHRONOMOCK_WASM ||
    path.join(repo, 'target', 'wasm32-unknown-unknown', 'debug', 'chronomock_ffi.wasm');
  if (!fs.existsSync(file)) {
    throw new Error(`No WebAssembly module at ${file}. Build one from the repository root with ` +
      'cargo build -p chronomock-ffi --target wasm32-unknown-unknown, or set CHRONOMOCK_WASM.');
  }
  return file;
}

// A present moment and zone given in full, so an answer is the same on every day and every machine.
const NOW = { now: '2026-12-01T09:30:00Z', zone: '+01:00' };

// library is a fresh library from the module under test, and ask its four questions.
function library() {
  return Library.fromFile(wasmFile());
}

function ask(clock) {
  return questions(library(), clock);
}

// raw is the library's own answer to a request, as text, for comparing with what the package makes of it.
function raw(request) {
  return library().call(JSON.stringify(request));
}

function tempDir(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'chronomock-npm-test-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return dir;
}

module.exports = { NOW, ask, library, raw, repo, tempDir, wasmFile };
