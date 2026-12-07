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

// programFile is the chrono.exe the sessions run on Windows: CHRONOMOCK_PROGRAM, or the debug build
// `cargo build --workspace` leaves in target, with the library it injects beside it. Its absence is a
// failure, not a skip, for the same reason as the module's.
function programFile() {
  const file = process.env.CHRONOMOCK_PROGRAM || path.join(repo, 'target', 'debug', 'chrono.exe');
  if (!fs.existsSync(file) || !fs.existsSync(path.join(path.dirname(file), 'chrono_hook.dll'))) {
    throw new Error(`No program at ${file}, or no chrono_hook.dll beside it. Build both from the repository root ` +
      'with cargo build --workspace, or set CHRONOMOCK_PROGRAM.');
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

// published lays the package out in dir as npm would publish it: the paths of "files" and nothing else,
// with the module under test where the release places it.
function published(dir) {
  const root = path.join(repo, 'npm', 'chronomock');
  const manifest = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8'));
  for (const entry of manifest.files) {
    const from = entry === 'chronomock.wasm' ? wasmFile() : path.join(root, entry);
    fs.cpSync(from, path.join(dir, entry), { recursive: true });
  }
  fs.copyFileSync(path.join(root, 'package.json'), path.join(dir, 'package.json'));
  return dir;
}

module.exports = { NOW, ask, library, programFile, published, raw, repo, tempDir, wasmFile };
