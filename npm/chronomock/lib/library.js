// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
// MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

'use strict';

const fs = require('node:fs');

const { ChronomockError, unanswered } = require('./error.js');

// The functions of the library's C interface (crates/dates-ffi), which the module exports beside its
// memory and imports nothing.
const FUNCTIONS = ['chronomock_call', 'chronomock_free', 'chronomock_alloc', 'chronomock_dealloc'];

// The most memory an instance keeps between calls. It starts at about 1 MiB, and a request of a few
// hundred bytes and an answer of about 10 KB at most leave it there (measured 2026-12-02). WebAssembly
// memory never shrinks, so an instance a call has grown past this - with a request of megabytes, which
// the library refuses anyway - is dropped, and the next call starts a fresh one.
const KEPT_MEMORY = 8 * 1024 * 1024;

const encoder = new TextEncoder();
const decoder = new TextDecoder('utf-8', { fatal: true });

// Library is the WebAssembly module of the date library and the one instance of it that answers. The
// instance starts on the first call, so loading the package costs nothing until it is used. An instance
// that stopped part way through a call is never used again: a trap leaves its memory in no known state.
class Library {
  #start;
  #exports = null;

  // start gives the exports of a fresh instance each time it is called.
  constructor(start) {
    this.#start = start;
  }

  // fromFile is the library in the module at file, compiled once and instantiated as often as needed.
  static fromFile(file) {
    let module = null;
    return new Library(() => {
      module ??= compile(file);
      return exportsOf(new WebAssembly.Instance(module, {}), file);
    });
  }

  // call gives the library's answer to request, a JSON text, as a JSON text. A failure of the library
  // is thrown as a ChronomockError, and a refusal of the request comes back as its document.
  call(request) {
    this.#exports ??= this.#start();
    const library = this.#exports;
    let answer;
    try {
      answer = exchange(library, encoder.encode(request));
    } catch (err) {
      this.#exports = null;
      throw err instanceof ChronomockError ? err : unanswered('stopped on this request', err);
    }
    if (library.memory.buffer.byteLength > KEPT_MEMORY) {
      this.#exports = null;
    }
    if (answer === null) {
      this.#exports = null;
      throw unanswered('gave no answer to this request');
    }
    return answer;
  }

  // memoryBytes is the memory of the instance that answers next, or 0 when the next call starts one.
  get memoryBytes() {
    return this.#exports === null ? 0 : this.#exports.memory.buffer.byteLength;
  }
}

// exchange hands the request to the library and reads its answer, or null when it gave none. Every
// view of the memory is taken after the call that could have grown it, because growing detaches the
// buffer a view was made on. Pointers come back as signed 32-bit numbers, hence the >>> 0.
function exchange(library, bytes) {
  const room = library.chronomock_alloc(bytes.length) >>> 0;
  if (room === 0) {
    throw new ChronomockError('request.invalid',
      `the request is ${bytes.length} bytes, more than the library has room for - send a smaller request`);
  }
  new Uint8Array(library.memory.buffer, room, bytes.length).set(bytes);
  const answer = library.chronomock_call(room, bytes.length) >>> 0;
  library.chronomock_dealloc(room, bytes.length);
  if (answer === 0) {
    return null;
  }
  try {
    const memory = new Uint8Array(library.memory.buffer);
    // The answer ends at its one zero byte - JSON never holds a raw one.
    const end = memory.indexOf(0, answer);
    return end < 0 ? null : decoder.decode(memory.subarray(answer, end));
  } finally {
    library.chronomock_free(answer);
  }
}

// compile is the date library in file. A file that cannot be read or is damaged is said in words with
// the way out, and the error of the system or of WebAssembly is kept as the cause, which Node prints
// with the error.
function compile(file) {
  let bytes;
  try {
    bytes = fs.readFileSync(file);
  } catch (err) {
    throw new Error(`chronomock cannot read ${file}, the date library that comes with the package. ` +
      'Install the package again.', { cause: err });
  }
  try {
    return new WebAssembly.Module(bytes);
  } catch (err) {
    throw new Error(`${file}, the date library that comes with chronomock, is damaged. ` +
      'Install the package again.', { cause: err });
  }
}

// exportsOf checks that an instance is the library this package speaks to, so a wrong module is named
// as such rather than failing on its first call.
function exportsOf(instance, file) {
  const library = instance.exports;
  const missing = FUNCTIONS.filter((name) => typeof library[name] !== 'function');
  if (!(library.memory instanceof WebAssembly.Memory)) {
    missing.push('memory');
  }
  if (missing.length > 0) {
    throw new Error(`${file} is not the date library this version of chronomock was built with - it has no ` +
      `${missing.join(', ')}. Install the package again.`);
  }
  return library;
}

module.exports = { FUNCTIONS, KEPT_MEMORY, Library };
