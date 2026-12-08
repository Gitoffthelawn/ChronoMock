// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
// MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

'use strict';

// Installs chronomock from the tarballs of a release, as npm installs it from the registry, and uses it.
//
//     node npm/release/try.cjs <tarballs> <version> [--session]
//
// <tarballs> is the folder `npm pack` wrote the packages to, <version> the version of the release tag without
// its v. A fresh project installs chronomock's tarball, and on Windows the program package's beside it, which
// stands for the optional dependency the registry would give. The package then answers a question from that
// project, so it is the installed one that answers, and with --session runs a session of this Node, which ends
// with the code it is given. Ends with 1 and the reason when anything differs.

const { execFileSync, execSync } = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

const QUESTION = `
const chronomock = require('chronomock');
const answer = chronomock.calc({ now: '2026-12-01T09:30:00Z', zone: '+01:00', base: '2026-12-23T00:00:00',
  steps: [{ shift: '+2bd' }], calendar: 'pl' });
console.log(JSON.stringify([answer.moment.iso, require('chronomock/package.json').version, require.resolve('chronomock')]));
`;

// The application is this Node, given as the first argument. The session ends once the application has ended,
// so its exit code is there to read.
const SESSION = `
const { session } = require('chronomock');
const pause = () => new Promise((done) => setTimeout(done, 100));
(async () => {
  const s = await session(process.argv[1], { args: '-e "process.exit(3)"' });
  for (const until = Date.now() + 60000; Date.now() < until; await pause()) {
    try { await s.state(); } catch (err) { if (err.key === 'run.ended') break; throw err; }
  }
  const result = await s.end();
  const program = require('@chronomock/win32-x64');
  console.log(JSON.stringify([result.target_exit_code, require('@chronomock/win32-x64/package.json').version, program.program]));
})().catch((err) => { console.error(err); process.exitCode = 1; });
`;

// A reason to stop. Thrown rather than exiting at once, so that the run's project folder is still removed.
class Failure extends Error {}

function fail(message) {
  throw new Failure(message);
}

function expect(what, found, wanted) {
  if (found !== wanted) fail(`${what} is ${JSON.stringify(found)}, and it should be ${JSON.stringify(wanted)}`);
}

function inside(file, folder) {
  const relative = path.relative(fs.realpathSync(folder), fs.realpathSync(file));
  return relative !== '' && !relative.startsWith('..') && !path.isAbsolute(relative);
}

function run(command, args, cwd) {
  const options = { cwd, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] };
  try {
    // npm is a script on Windows, which only a shell starts, so it goes as one command line. Its arguments are
    // fixed words and paths of this run, quoted where a path may hold a space.
    return command === 'npm' ? execSync([command, ...args].join(' '), options) : execFileSync(command, args, options);
  } catch (err) {
    fail(`${command} ${args.slice(0, 2).join(' ')}... ended with ${err.status}:\n${err.stdout}\n${err.stderr}`);
  }
  return '';
}

function main(argv) {
  const session = argv.includes('--session');
  const rest = argv.filter((arg) => arg !== '--session');
  if (rest.length !== 2) fail('usage: try.cjs <tarballs> <version> [--session]');
  const [folder, version] = [path.resolve(rest[0]), rest[1]];
  const tarball = (name) => {
    const file = path.join(folder, `${name}-${version}.tgz`);
    if (!fs.existsSync(file)) fail(`${folder} has no ${path.basename(file)}`);
    return `"${file}"`;
  };
  const project = fs.mkdtempSync(path.join(os.tmpdir(), 'chronomock-try-'));
  try {
    fs.writeFileSync(path.join(project, 'package.json'), '{"private": true}\n');
    const packages = [tarball('chronomock')];
    if (process.platform === 'win32') packages.push(tarball('chronomock-win32-x64'));
    // Off Windows the optional dependency is left out, as npm leaves it out for its os and cpu.
    const optional = process.platform === 'win32' ? [] : ['--omit=optional'];
    run('npm', ['install', '--no-audit', '--no-fund', '--no-package-lock', ...optional, ...packages], project);
    const [iso, installed, file] = JSON.parse(run(process.execPath, ['-e', QUESTION], project));
    console.log(`installed chronomock ${installed} from ${file}`);
    expect('the installed version', installed, version);
    expect('the answer to the question', iso, '2026-12-29T00:00:00');
    if (!inside(file, project)) fail(`chronomock was loaded from ${file}, not from the project`);
    if (session) {
      const [code, programVersion, program] = JSON.parse(run(process.execPath, ['-e', SESSION, process.execPath], project));
      console.log(`a session ran ${process.execPath} with @chronomock/win32-x64 ${programVersion} from ${program}`);
      expect('the exit code of the application the session ran', code, 3);
      expect('the installed version of the program', programVersion, version);
      if (!inside(program, project)) fail(`the session ran the program ${program}, not the project's`);
    }
  } finally {
    removeProject(project);
  }
}

// The project folder goes also when a check failed. A folder that cannot be removed, such as one a process still
// holds a file in on Windows, is said, and never takes the place of the reason the run stopped.
function removeProject(project) {
  try {
    fs.rmSync(project, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
  } catch (err) {
    console.error(`try: the project folder ${project} could not be removed: ${err.message}`);
  }
}

try {
  main(process.argv.slice(2));
} catch (err) {
  if (!(err instanceof Failure)) throw err;
  console.error(`try: ${err.message}`);
  process.exitCode = 1;
}
