// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
// MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { test } = require('node:test');

const { ChronomockError } = require('../lib/error.js');
const { FUNCTIONS, KEPT_MEMORY, Library } = require('../lib/library.js');
const { NOW, library, tempDir, wasmFile } = require('./helpers.js');

const PRESETS = JSON.stringify({ op: 'presets' });
const compiled = new WebAssembly.Module(fs.readFileSync(wasmFile()));

// faulty is a library whose instances answer as the real one does, except where `fault` replaces one
// of its functions in the first instance. `started` counts the instances.
function faulty(fault) {
  const counts = { started: 0 };
  const lib = new Library(() => {
    counts.started += 1;
    const real = new WebAssembly.Instance(compiled, {}).exports;
    return counts.started === 1 ? { ...real, ...fault(real) } : real;
  });
  return { lib, counts };
}

test('a library that stops part way is a bug to report, and the next call starts afresh', () => {
  const { lib, counts } = faulty(() => ({
    chronomock_call: () => {
      throw new WebAssembly.RuntimeError('unreachable');
    },
  }));
  assert.throws(() => lib.call(PRESETS), (err) => {
    assert.ok(err instanceof ChronomockError);
    assert.equal(err.key, 'request.unanswered');
    assert.match(err.message, /^chronomock stopped on this request - this is a bug/);
    assert.ok(err.cause instanceof WebAssembly.RuntimeError && err.cause.message === 'unreachable');
    return true;
  });
  assert.equal(lib.memoryBytes, 0, 'the instance that stopped is still in use');
  assert.match(lib.call(PRESETS), /^\{"schema":"chronomock.presets\/1"/);
  assert.equal(counts.started, 2);
});

test('the answer is read from the memory as the call left it, grown or not', () => {
  // A call can grow the memory, which detaches every view taken before it. A request close to the
  // bound makes the library copy it, which a fresh instance has no room for until it grows.
  const sizes = [];
  const { lib } = faulty((real) => ({
    chronomock_call: (request, length) => {
      const before = real.memory.buffer.byteLength;
      const answer = real.chronomock_call(request, length);
      sizes.push([before, real.memory.buffer.byteLength]);
      return answer;
    },
  }));
  const refusal = JSON.parse(lib.call(JSON.stringify({ op: 'analyze', ...NOW, date: '1'.repeat(900 * 1024) })));
  assert.equal(refusal.schema, 'chronomock.error/1');
  const [[before, after]] = sizes;
  assert.ok(after > before, `the call did not grow the memory (${before} bytes before and after), so nothing here was read after growth`);
});

test('no answer is a bug to report, and the instance is not used again', () => {
  const { lib, counts } = faulty(() => ({ chronomock_call: () => 0 }));
  assert.throws(() => lib.call(PRESETS),
    (err) => err.key === 'request.unanswered' && /gave no answer to this request/.test(err.message));
  assert.match(lib.call(PRESETS), /chronomock.presets\/1/);
  assert.equal(counts.started, 2);
});

test('no room for a request is said with its size and the way out', () => {
  const { lib } = faulty(() => ({ chronomock_alloc: () => 0 }));
  assert.throws(() => lib.call(PRESETS), (err) => err.key === 'request.invalid' &&
    err.message === `the request is ${PRESETS.length} bytes, more than the library has room for - send a smaller request`);
});

test('neither the request nor the answer stays behind in the library\'s memory', () => {
  const lib = library();
  const calc = JSON.stringify({ op: 'calc', ...NOW, base: '2026-01-31T00:00:00', steps: [{ shift: '+1mo' }] });
  for (let i = 0; i < 50; i++) {
    lib.call(PRESETS);
    lib.call(calc);
  }
  const settled = lib.memoryBytes;
  assert.ok(settled > 0 && settled <= KEPT_MEMORY, `${settled} bytes after warming up`);
  // The presets answer is about 10 KB, so 300 of them kept would need some 3 MB more.
  for (let i = 0; i < 300; i++) {
    lib.call(PRESETS);
    lib.call(calc);
  }
  assert.equal(lib.memoryBytes, settled);
});

test('a request of megabytes is refused, and the memory it took goes with its instance', () => {
  const lib = library();
  lib.call(PRESETS);
  const fresh = lib.memoryBytes;
  const small = JSON.parse(lib.call(JSON.stringify({ op: 'presets', pad: 'x'.repeat(2 * 1024 * 1024) })));
  assert.equal(small.key, 'request.invalid');
  assert.ok(lib.memoryBytes > fresh && lib.memoryBytes <= KEPT_MEMORY, 'a request under the bound dropped its instance');
  const large = JSON.parse(lib.call(JSON.stringify({ op: 'presets', pad: 'x'.repeat(KEPT_MEMORY) })));
  assert.equal(large.key, 'request.invalid');
  assert.match(large.message, /bytes/);
  assert.equal(lib.memoryBytes, 0, 'an instance grown past the bound is kept');
  lib.call(PRESETS);
  assert.equal(lib.memoryBytes, fresh);
});

test('the module is read on the first call, and a missing one is named with the way out', (t) => {
  const missing = path.join(tempDir(t), 'chronomock.wasm');
  const lib = Library.fromFile(missing);
  assert.throws(() => lib.call(PRESETS), (err) => {
    assert.ok(!(err instanceof ChronomockError), 'a missing module is not a refused request');
    assert.equal(err.message,
      `chronomock cannot read ${missing}, the date library that comes with the package. Install the package again.`);
    assert.equal(err.cause?.code, 'ENOENT', 'the system\'s own error is not kept as the cause');
    return true;
  });
});

test('a damaged module and a module of something else are each named', (t) => {
  const dir = tempDir(t);
  const damaged = path.join(dir, 'damaged.wasm');
  fs.writeFileSync(damaged, fs.readFileSync(wasmFile()).subarray(0, 1000));
  assert.throws(() => Library.fromFile(damaged).call(PRESETS), (err) => {
    assert.equal(err.message,
      `${damaged}, the date library that comes with chronomock, is damaged. Install the package again.`);
    assert.ok(err.cause instanceof WebAssembly.CompileError, 'the compiler\'s own error is not kept as the cause');
    return true;
  });
  // The smallest valid module: the magic number and the version, and nothing in it.
  const empty = path.join(dir, 'empty.wasm');
  fs.writeFileSync(empty, Buffer.from([0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00]));
  assert.throws(() => Library.fromFile(empty).call(PRESETS),
    new RegExp(`is not the date library this version of chronomock was built with - it has no ${[...FUNCTIONS, 'memory'].join(', ')}\\.`));
});

test('the module under test exports the functions the package calls and imports nothing', () => {
  assert.deepEqual(WebAssembly.Module.imports(compiled), []);
  assert.deepEqual(WebAssembly.Module.exports(compiled).map((e) => e.name).sort(), [...FUNCTIONS, 'memory'].sort());
});
