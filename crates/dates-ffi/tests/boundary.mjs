// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
// MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The C interface of crates/dates-ffi seen from JavaScript, the way the npm package loads it: the
// WebAssembly build, given nothing to import. The Rust tests of the crate call the same functions from
// inside, and this file asks what only the other side can see - the exports, the memory a call may grow,
// and the bytes as JavaScript writes and reads them.
//
//   cargo build -p chronomock-ffi --target wasm32-unknown-unknown
//   node --test crates/dates-ffi/tests/boundary.mjs
//
// CHRONOMOCK_WASM names another build of the library.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const path =
  process.env.CHRONOMOCK_WASM ??
  fileURLToPath(new URL('../../../target/wasm32-unknown-unknown/debug/chronomock_ffi.wasm', import.meta.url));
const module = new WebAssembly.Module(readFileSync(path));
const library = new WebAssembly.Instance(module, {}).exports;

const encoder = new TextEncoder();
// Fatal, so an answer that is not UTF-8 fails here rather than reading as replacement characters.
const decoder = new TextDecoder('utf-8', { fatal: true });

// An address in the library's memory. WebAssembly hands a pointer to JavaScript as a signed 32-bit
// number, so one past 2 GiB would read as negative without this.
const address = (pointer) => pointer >>> 0;

// The answer to `bytes`, or null when the library gave none: the request written into room the library
// gives, the answer read up to its zero byte, and both given back.
function call(bytes) {
  const room = address(library.chronomock_alloc(bytes.length));
  assert.notEqual(room, 0, 'the library had no room for the request');
  new Uint8Array(library.memory.buffer, room, bytes.length).set(bytes);
  const answer = address(library.chronomock_call(room, bytes.length));
  library.chronomock_dealloc(room, bytes.length);
  if (answer === 0) {
    return null;
  }
  // Read after the call: a call that grows the memory detaches every view made before it.
  const memory = new Uint8Array(library.memory.buffer);
  const end = memory.indexOf(0, answer);
  assert.ok(end >= answer, 'the answer has no end');
  const text = decoder.decode(memory.subarray(answer, end));
  library.chronomock_free(answer);
  return text;
}

const ask = (request) => JSON.parse(call(encoder.encode(JSON.stringify(request))));
const now = { now: new Date(Date.UTC(2026, 11, 1, 9, 30, 0, 123)).toISOString(), zone: '+01:00' };

test('the module needs nothing from its host and gives the four functions', () => {
  assert.deepEqual(WebAssembly.Module.imports(module), []);
  const functions = WebAssembly.Module.exports(module)
    .filter((e) => e.kind === 'function')
    .map((e) => e.name)
    .sort();
  assert.deepEqual(functions, ['chronomock_alloc', 'chronomock_call', 'chronomock_dealloc', 'chronomock_free']);
});

test('a question gets its document, with now as Date writes it', () => {
  const moment = ask({ op: 'calc', ...now, base: '2026-01-31T00:00:00', steps: [{ shift: '+1month' }] });
  assert.equal(moment.schema, 'chronomock.calc/1');
  assert.equal(moment.moment.iso, '2026-02-28T00:00:00');
  const calendars = ask({ op: 'calendars' });
  assert.equal(calendars.schema, 'chronomock.calendars/1');
  assert.equal(calendars.dir, null);
});

test('a refusal is a document with its key', () => {
  assert.equal(ask({ op: 'calc', ...now, steps: [{ shift: '+3bd' }] }).key, 'calc.needs_calendar');
  assert.equal(ask({ op: 'fly' }).key, 'request.invalid');
});

test('text outside ASCII goes in and comes back as written', () => {
  const refusal = ask({ op: 'calc', ...now, calendar: 'żółw' });
  assert.equal(refusal.key, 'calc.bad_argument');
  assert.match(refusal.message, /'żółw'/);
});

test('a zero the request writes comes back escaped, and the answer is still whole', () => {
  const moment = ask({ op: 'calc', ...now, base: '2026-01-31T00:00:00', format: 'dd\0MM' });
  assert.equal(moment.schema, 'chronomock.calc/1');
  assert.ok(JSON.stringify(moment).includes('31\\u000001'), JSON.stringify(moment));
});

test('a request over the bound is refused, after the memory grew to take it', () => {
  const before = library.memory.buffer.byteLength;
  const refusal = JSON.parse(call(encoder.encode(JSON.stringify({ op: 'presets', pad: 'x'.repeat(1024 * 1024) }))));
  assert.equal(refusal.key, 'request.invalid');
  assert.match(refusal.message, /bytes/);
  assert.ok(library.memory.buffer.byteLength > before, 'the memory did not grow, so the fresh view was not needed');
});

test('bytes that are not UTF-8 get no answer', () => {
  assert.equal(call(new Uint8Array([0x7b, 0xff, 0x7d])), null);
});

test('room is given and taken back, and three hundred calls leave the memory as it was', () => {
  const nothing = address(library.chronomock_alloc(0));
  assert.notEqual(nothing, 0, 'zero bytes came back as null, which means no memory');
  library.chronomock_dealloc(nothing, 0);
  library.chronomock_free(0);

  const request = encoder.encode(JSON.stringify({ op: 'presets' }));
  for (let i = 0; i < 50; i += 1) {
    call(request);
  }
  const settled = library.memory.buffer.byteLength;
  for (let i = 0; i < 300; i += 1) {
    call(request);
  }
  // The answer is about 10 KB, so three hundred kept would need some 3 MB more.
  assert.equal(library.memory.buffer.byteLength, settled, 'the memory grew, so something was not given back');
});
