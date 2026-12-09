// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
// MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The Node examples of the library guide (site/pages/library/en.html) and of this package's README, run.
//
// Every block the guide marks data-example="node" runs here on the package as npm publishes it. The first
// is the lines the guide says every later block starts from, so it runs before each of them. The README's
// blocks run on their own. A block that fails is an example that does not do what its page says. The
// examples of sessions need an application of the reader's and are left out: the guide marks them
// node-session, and in the README they are the blocks that start a session.

'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { test } = require('node:test');
const vm = require('node:vm');

const { published, repo, tempDir } = require('./helpers.js');

const GUIDE = path.join(repo, 'site', 'pages', 'library', 'en.html');
const README = path.join(repo, 'npm', 'chronomock', 'README.md');

// textOf is the text of a block of the page: tags out, entities back to their characters.
function textOf(html) {
  return html.replace(/<[^>]+>/g, '').replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&quot;/g, '"')
    .replace(/&#39;/g, '\'').replace(/&amp;/g, '&');
}

function guideBlocks(page) {
  return [...page.matchAll(/<pre class="term" data-example="node">([\s\S]*?)<\/pre>/g)].map((m) => textOf(m[1]));
}

// readmeBlocks are the JavaScript blocks of a README that run without an application.
function readmeBlocks(text) {
  return [...text.matchAll(/^```js\n([\s\S]*?)^```/gm)].map((m) => m[1]).filter((block) => !block.includes('session('));
}

// run runs an example as a reader would, with require('chronomock') giving the package laid out in
// packageDir. It runs in this realm, so an array the package gives and one the example writes have the
// same prototype, as deepEqual needs.
function run(source, name, packageDir) {
  const exampleRequire = (id) => (id === 'chronomock' ? require(packageDir) : require(id));
  vm.runInThisContext(`(function (require) {\n${source}\n})`, { filename: name })(exampleRequire);
}

test('every example of the guide runs, and its asserts hold', async (t) => {
  const packageDir = published(tempDir(t));
  const blocks = guideBlocks(fs.readFileSync(GUIDE, 'utf8'));
  // Counted, because a page that lost its marks would pass by running nothing.
  assert.ok(blocks.length >= 25, `the guide has ${blocks.length} Node examples`);
  const [start, ...examples] = blocks;
  assert.match(start, /const PRESENT =/, 'the first block is the one the others start from');
  for (const [i, block] of examples.entries()) {
    const number = i + 2;
    await t.test(`block ${number}: ${block.trim().split('\n')[0]}`, () => {
      run(`${start}\n${block}`, `guide block ${number}`, packageDir);
    });
  }
});

test('every example of the README runs, and its asserts hold', async (t) => {
  const packageDir = published(tempDir(t));
  const blocks = readmeBlocks(fs.readFileSync(README, 'utf8'));
  assert.ok(blocks.length >= 1, 'the README has lost its example');
  for (const [i, block] of blocks.entries()) {
    await t.test(`README block ${i + 1}`, () => run(block, `README block ${i + 1}`, packageDir));
  }
});

test('an example whose result is wrong fails', (t) => {
  // The checks above, on examples that are wrong on purpose.
  const packageDir = published(tempDir(t));
  const start = 'const assert = require(\'node:assert/strict\');\nconst chronomock = require(\'chronomock\');\n' +
    'const PRESENT = { now: \'2026-12-01T09:30:00Z\', zone: \'+01:00\' };\n';
  assert.throws(() => run(`${start}assert.equal(chronomock.calc(PRESENT).moment.iso, '2026-12-02T00:00:00');`, 'canary', packageDir),
    { name: 'AssertionError' });
  run(`${start}assert.equal(chronomock.calc(PRESENT).moment.iso, '2026-12-01T00:00:00');`, 'canary', packageDir);
});

test('a block is read as its text, and only Node blocks are read', () => {
  const page = '<pre class="term" data-example="node">x <span class="c">// a &lt;b&gt; &amp; &quot;c&quot;</span></pre>\n' +
    '<pre class="term" data-example="node-session">s</pre>\n<pre class="term" data-example="python">y</pre>';
  assert.deepEqual(guideBlocks(page), ['x // a <b> & "c"']);
  const readme = '```js\nconst a = 1;\n```\n\n```js\nconst s = await chronomock.session(\'x\');\n```\n';
  assert.deepEqual(readmeBlocks(readme), ['const a = 1;\n']);
});
