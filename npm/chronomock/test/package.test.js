// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
// MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

'use strict';

const assert = require('node:assert/strict');
const { execFileSync } = require('node:child_process');
const fs = require('node:fs');
const path = require('node:path');
const { test } = require('node:test');
const { pathToFileURL } = require('node:url');

const { ask, repo, tempDir, wasmFile } = require('./helpers.js');

const root = path.resolve(__dirname, '..');
const manifest = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8'));

// The question every package is asked: a moment two business days out, by the Polish calendar.
const QUESTION = "{ now: '2026-12-01T09:30:00Z', zone: '+01:00', base: '2026-12-23T00:00:00', steps: [{ shift: '+2bd' }], calendar: 'pl' }";

// published lays the package out as npm would publish it: the paths of "files" and nothing else, with
// the module under test where the release places it.
function published(t) {
  const dir = tempDir(t);
  for (const entry of manifest.files) {
    const from = entry === 'chronomock.wasm' ? wasmFile() : path.join(root, entry);
    fs.cpSync(from, path.join(dir, entry), { recursive: true });
  }
  fs.copyFileSync(path.join(root, 'package.json'), path.join(dir, 'package.json'));
  return dir;
}

function node(args) {
  return execFileSync(process.execPath, args, { encoding: 'utf8' }).trim();
}

test('the files the package publishes answer, from require and from import', (t) => {
  const dir = published(t);
  const required = node(['-e', `console.log(require(${JSON.stringify(dir)}).calc(${QUESTION}).moment.iso)`]);
  assert.equal(required, '2026-12-29T00:00:00');
  const url = JSON.stringify(pathToFileURL(path.join(dir, 'index.js')).href);
  const imported = node(['--input-type=module', '-e',
    `import { calc, ChronomockError } from ${url}; console.log(calc(${QUESTION}).moment.iso, typeof ChronomockError)`]);
  assert.equal(imported, '2026-12-29T00:00:00 function');
});

test('the package needs nothing but Node: no dependency, and only its own files and node: modules', () => {
  for (const field of ['dependencies', 'peerDependencies', 'optionalDependencies', 'bundleDependencies']) {
    assert.equal(manifest[field], undefined, `package.json has ${field}`);
  }
  const sources = ['index.js', ...fs.readdirSync(path.join(root, 'lib')).map((f) => path.join('lib', f))];
  let required = 0;
  for (const file of sources) {
    const text = fs.readFileSync(path.join(root, file), 'utf8');
    for (const [, name] of text.matchAll(/require\('([^']+)'\)/g)) {
      required += 1;
      assert.ok(name.startsWith('node:') || name.startsWith('./'), `${file} requires ${name}`);
    }
    assert.doesNotMatch(text, /\bimport\s*\(|process\.env|\bfetch\s*\(/, `${file} reaches past the package`);
  }
  assert.ok(required >= 8, `only ${required} requires were read`);
});

test('the package carries the licence of the library it is built from', () => {
  assert.equal(manifest.license, 'MPL-2.0');
  assert.deepEqual(fs.readFileSync(path.join(root, 'LICENSE')), fs.readFileSync(path.join(repo, 'crates/dates/LICENSE')));
});

// The values a closed set of the types names, read out of index.d.ts: `export type Name = 'a' | 'b';`.
function union(name) {
  const types = fs.readFileSync(path.join(root, 'index.d.ts'), 'utf8');
  const found = new RegExp(`export type ${name} =([^;]+);`).exec(types);
  assert.ok(found, `index.d.ts has no type ${name}`);
  return [...found[1].matchAll(/'([^']+)'/g)].map((m) => m[1]).sort();
}

// The values the library writes for a closed set, read out of its source. Each pattern reads the
// arms of the one function that writes the set, so a value added there and not to the types shows.
function written(file, pattern) {
  const text = fs.readFileSync(path.join(repo, 'crates/dates/src', file), 'utf8');
  return [...new Set([...text.matchAll(pattern)].map((m) => m[1]))].sort();
}

test('every closed set the types name holds exactly the values the library writes', () => {
  const sets = [
    ['Significance', written('calc.rs', /Significance::\w+ => "(\w+)"/g), 15],
    ['ReadingKind', written('calc.rs', /DateReading::\w+ => "(\w+)"/g), 6],
    ['Unit', written('grammar.rs', /Unit::\w+ => "(\w+)"/g), 9],
    ['SnapCode', written('grammar.rs', /SnapTarget::\w+ => "(\w+)"/g), 6],
    ['NearestCode', written('grammar.rs', /NearestTarget::\w+ => "([\w-]+)"/g), 3],
    ['ErrorKey', fs.readdirSync(path.join(repo, 'crates/dates/src')).filter((f) => f.endsWith('.rs'))
      .flatMap((f) => written(f, /"((?:calc|request)\.[a-z_]+)"/g)).filter((k, i, all) => all.indexOf(k) === i).sort(), 22],
    ['CalendarId', ask().calendars().calendars.map((c) => c.id).sort(), 3],
  ];
  for (const [name, values, floor] of sets) {
    assert.ok(values.length >= floor, `${name}: only ${values.length} values were read from the library - fix the pattern`);
    assert.deepEqual(union(name), values, name);
  }
});
