// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
// MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

'use strict';

const assert = require('node:assert/strict');
const { execFileSync } = require('node:child_process');
const fs = require('node:fs');
const path = require('node:path');
const { test } = require('node:test');
const { pathToFileURL } = require('node:url');

const { ask, published, repo, tempDir } = require('./helpers.js');

const root = path.resolve(__dirname, '..');
const manifest = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8'));

// The question every package is asked: a moment two business days out, by the Polish calendar.
const QUESTION = "{ now: '2026-12-01T09:30:00Z', zone: '+01:00', base: '2026-12-23T00:00:00', steps: [{ shift: '+2bd' }], calendar: 'pl' }";

function node(args) {
  return execFileSync(process.execPath, args, { encoding: 'utf8' }).trim();
}

test('the files the package publishes answer, from require and from import', (t) => {
  const dir = published(tempDir(t));
  const required = node(['-e', `console.log(require(${JSON.stringify(dir)}).calc(${QUESTION}).moment.iso)`]);
  assert.equal(required, '2026-12-29T00:00:00');
  const url = JSON.stringify(pathToFileURL(path.join(dir, 'index.js')).href);
  const imported = node(['--input-type=module', '-e',
    `import { calc, ChronomockError } from ${url}; console.log(calc(${QUESTION}).moment.iso, typeof ChronomockError)`]);
  assert.equal(imported, '2026-12-29T00:00:00 function');
});

// The modules that reach past the package, each with the one file that may require it: sessions start
// the Chrono Mock program, and nothing else in the package starts anything.
const CONFINED = { 'node:child_process': 'lib/session.js', '@chronomock/win32-x64': 'lib/session.js' };

// What every file may take from Node. A list and not any `node:` module, because Node carries its network
// clients there too (node:https, node:net), and the package never opens a connection.
const FROM_NODE = ['node:fs', 'node:path'];

// What a file of the package requires, and what in it reaches past the package. Whole-line comments are not
// code, so a file can write about `require` in one.
function reach(file, source) {
  const text = source.replace(/^\s*\/\/.*$/gm, '');
  const required = [...text.matchAll(/require\('([^']+)'\)/g)].map(([, name]) => name);
  const past = required.filter((name) => CONFINED[name] !== file && !FROM_NODE.includes(name) && !name.startsWith('./'));
  if (required.length !== [...text.matchAll(/\brequire\b/g)].length) {
    past.push('a require whose module cannot be read');
  }
  const other = /\bimport\s*\(|process\.env|\bfetch\s*\(|\bWebSocket\b|\bEventSource\b|getBuiltinModule/.exec(text);
  return { required, past: other ? [...past, other[0]] : past };
}

test('a file that reaches past the package is seen, however it does', () => {
  for (const text of ["require('node:https')", "require('https')", "require('node:net')", 'require("node:https")',
    "const load = require; load('node:https')", "await import('node:https')", "fetch('https://example.com')",
    "new WebSocket('wss://example.com')", "process.getBuiltinModule('node:https')", 'process.env.HOME',
    "require('node:child_process')"]) {
    assert.notDeepEqual(reach('lib/questions.js', text).past, [], text);
  }
  assert.deepEqual(reach('lib/session.js', "require('node:child_process'), require('node:fs'), require('./error.js')").past, []);
});

test('the package needs nothing but Node and, for sessions, the program package: its own files, node: modules and that one', () => {
  for (const field of ['dependencies', 'peerDependencies', 'bundleDependencies']) {
    assert.equal(manifest[field], undefined, `package.json has ${field}`);
  }
  // Optional: npm installs it where it fits, Windows on x64, and the date questions work without it.
  // Its version is this package's, as the two are released together.
  assert.deepEqual(manifest.optionalDependencies, { '@chronomock/win32-x64': manifest.version });
  const sources = ['index.js', ...fs.readdirSync(path.join(root, 'lib')).map((f) => `lib/${f}`)];
  let required = 0;
  const confinedSeen = new Set();
  for (const file of sources) {
    const text = fs.readFileSync(path.join(root, file), 'utf8');
    const found = reach(file, text);
    assert.deepEqual(found.past, [], `${file} reaches past the package`);
    required += found.required.length;
    found.required.filter((name) => name in CONFINED).forEach((name) => confinedSeen.add(name));
  }
  assert.ok(required >= 10, `only ${required} requires were read`);
  assert.deepEqual([...confinedSeen].sort(), Object.keys(CONFINED).sort(), 'a confined module the sessions no longer require');
});

test('the program package is the program under its own licence, for Windows on x64 alone, released with this one', () => {
  const program = JSON.parse(fs.readFileSync(path.join(repo, 'npm', 'win32-x64', 'package.json'), 'utf8'));
  assert.equal(program.name, Object.keys(manifest.optionalDependencies)[0]);
  assert.equal(program.version, manifest.version);
  assert.equal(program.license, 'GPL-3.0-only');
  assert.deepEqual([program.os, program.cpu], [['win32'], ['x64']]);
  assert.deepEqual(program.files, ['index.js', 'program/']);
  assert.equal(program.engines.node, manifest.engines.node);
  assert.equal(program.publishConfig.access, 'public', 'a package under a scope is published private otherwise');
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
    ['CalendarId', ask().calendars().calendars.map((c) => c.id).sort(), 25],
  ];
  for (const [name, values, floor] of sets) {
    assert.ok(values.length >= floor, `${name}: only ${values.length} values were read from the library - fix the pattern`);
    assert.deepEqual(union(name), values, name);
  }
});
