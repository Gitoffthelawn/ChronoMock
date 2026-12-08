// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
// MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

'use strict';

// npm/release/try.cjs, the check npm.yml runs on the tarballs of a release before they are staged: how it
// stops. A check that stops on the first difference is the whole point, so the way it says why, and what it
// leaves behind, is tested here, where the package's tests run on every system.

const assert = require('node:assert/strict');
const { spawnSync } = require('node:child_process');
const fs = require('node:fs');
const path = require('node:path');
const { test } = require('node:test');

const { repo, tempDir } = require('./helpers.js');

const TRY = path.join(repo, 'npm', 'release', 'try.cjs');
const VERSION = '9.9.9';

// The project folder try.cjs makes, in the temporary folder it is given.
const PROJECT = 'chronomock-try-';

// Run try.cjs with its temporary folder in `tmp`, so what it leaves there can be read. `preload` is a module
// node loads first.
function tryRun(args, tmp, preload) {
  const env = { ...process.env, TEMP: tmp, TMP: tmp, TMPDIR: tmp };
  const argv = [...(preload ? ['--require', preload] : []), TRY, ...args];
  return spawnSync(process.execPath, argv, { encoding: 'utf8', env, timeout: 120000 });
}

// A folder of tarballs that npm cannot install: the files are there, and empty.
function brokenTarballs(dir) {
  const folder = path.join(dir, 'tarballs');
  fs.mkdirSync(folder);
  for (const name of ['chronomock', 'chronomock-win32-x64']) fs.writeFileSync(path.join(folder, `${name}-${VERSION}.tgz`), '');
  return folder;
}

function temporary(dir) {
  const tmp = path.join(dir, 'tmp');
  fs.mkdirSync(tmp);
  return tmp;
}

function projects(tmp) {
  return fs.readdirSync(tmp).filter((name) => name.startsWith(PROJECT));
}

test('try.cjs used wrongly ends with 1 and its usage, and writes nothing to standard output', (t) => {
  const tmp = temporary(tempDir(t));
  const run = tryRun([], tmp);
  assert.equal(run.status, 1, run.stderr);
  assert.equal(run.stdout, '');
  assert.equal(run.stderr, 'try: usage: try.cjs <tarballs> <version> [--session]\n');
});

test('try.cjs without the tarball ends with 1, names the file, and leaves no project behind', (t) => {
  const dir = tempDir(t);
  const tmp = temporary(dir);
  const run = tryRun([dir, VERSION], tmp);
  assert.equal(run.status, 1, run.stderr);
  assert.equal(run.stderr, `try: ${path.resolve(dir)} has no chronomock-${VERSION}.tgz\n`);
  assert.deepEqual(projects(tmp), []);
});

test('a failed install ends with 1 and the words of npm, and the project folder is removed', (t) => {
  const dir = tempDir(t);
  const tmp = temporary(dir);
  const run = tryRun([brokenTarballs(dir), VERSION], tmp);
  assert.equal(run.status, 1, run.stderr);
  assert.match(run.stderr, /^try: npm install --no-audit\.\.\. ended with \d+:/);
  assert.deepEqual(projects(tmp), []);
});

test('a project folder that cannot be removed is said, and the reason the run stopped is still given', (t) => {
  const dir = tempDir(t);
  const tmp = temporary(dir);
  // Removing the project fails, as it does on Windows while a process still holds a file in it.
  const held = path.join(dir, 'held.js');
  fs.writeFileSync(held, [
    "const fs = require('node:fs');",
    'const rmSync = fs.rmSync;',
    `fs.rmSync = (target, options) => { if (String(target).includes(${JSON.stringify(PROJECT)})) throw new Error('held'); return rmSync(target, options); };`,
  ].join('\n'));
  const run = tryRun([brokenTarballs(dir), VERSION], tmp, held);
  assert.equal(run.status, 1, run.stderr);
  assert.match(run.stderr, /^try: the project folder .*chronomock-try-.* could not be removed: held$/m);
  assert.match(run.stderr, /^try: npm install --no-audit\.\.\. ended with \d+:/m);
  assert.equal(projects(tmp).length, 1, 'the stand-in kept the folder, so this run did not measure the removal');
});

test('an error that is not a reason to stop is thrown, with its stack, rather than said as one', (t) => {
  const dir = tempDir(t);
  // A temporary folder that does not exist: making the project fails inside Node, not in a check.
  const run = tryRun([brokenTarballs(dir), VERSION], path.join(dir, 'missing'));
  assert.equal(run.status, 1, run.stderr);
  assert.doesNotMatch(run.stderr, /^try: /m);
  assert.match(run.stderr, /ENOENT/);
  assert.match(run.stderr, /at main \(/);
});
