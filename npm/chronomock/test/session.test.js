// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
// MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

'use strict';

// Sessions: the flags they become, where the program comes from, how the program's output is read,
// and real sessions on Windows - commands answered, a refusal rejected with its key, the end and its
// result, a session that does not start, and a session nobody ended.

const assert = require('node:assert/strict');
const { execFile } = require('node:child_process');
const { EventEmitter } = require('node:events');
const fs = require('node:fs');
const path = require('node:path');
const { PassThrough } = require('node:stream');
const { test } = require('node:test');

const { programFile, published, repo, tempDir } = require('./helpers.js');
const { ChronomockError, session } = require('../index.js');
const {
  MAX_LINE, NOT_EVENTS_KEPT, OPTIONS, SWITCHES, VALUE_FLAGS, Session, commandLine, findProgram, jumpTarget, notStarted, runFlags,
  runs,
} = require('../lib/session.js');

const windows = process.platform === 'win32';
// A session that never answers fails its test in a minute, rather than holding the run until the runner
// gives up on it.
const onWindows = { skip: !windows && 'sessions run on Windows - the refusal elsewhere is tested above', timeout: 60000 };
const quick = { timeout: 10000 };

// The exit codes of a session that reached its verdict (docs/08 section 8 of the program): not 3, a
// core lost, nor 6, a session the program cut short.
const VERDICTS = [0, 4, 10, 11];

// The flags of `chrono run` that do not go with commands, or start no session.
const NOT_SESSION_FLAGS = new Set(['ticks', 'set-after', 'jump-after', 'dry-run', 'json', 'commands']);

function state(wall) {
  return { type: 'state', v: 1, fake: { wall, zone_bias_min: 0 }, multiplier: 0 };
}

// fake is a program that writes what the test tells it to, and records the commands it is sent.
function fake() {
  const child = new EventEmitter();
  child.stdin = new PassThrough();
  child.stdout = new PassThrough();
  child.stderr = new PassThrough();
  const sent = [];
  child.stdin.on('data', (data) => sent.push(...data.toString().split('\n').filter(Boolean).map((l) => JSON.parse(l))));
  child.stdin.on('finish', () => {
    for (const stream of [child.stdout, child.stderr]) {
      if (!stream.writableEnded) {
        stream.end();
      }
    }
    child.emit('exit', 10);
  });
  const say = (...lines) => lines.forEach((l) => child.stdout.write(typeof l === 'string' ? l : `${JSON.stringify(l)}\n`));
  return { child, sent, say };
}

const turn = () => new Promise((done) => setImmediate(done));

test('each option is a flag of chrono run, and each switch and value is one', () => {
  const cli = fs.readFileSync(path.join(repo, 'crates/cli/src/cli.rs'), 'utf8');
  const usage = cli.split('\n').find((line) => line.includes('usage: chrono run <target>'));
  const flags = new Set([...usage.matchAll(/--([a-z][a-z-]*)/g)].map((m) => m[1]));
  assert.ok(flags.size >= 20, `only ${[...flags]} were read from the usage of chrono run`);
  const expected = [...flags].filter((f) => !NOT_SESSION_FLAGS.has(f)).map((f) => (f === 'param' ? 'params' : f.replaceAll('-', '_')));
  assert.deepEqual(OPTIONS.filter((o) => o !== 'program').sort(), expected.sort());
  assert.deepEqual([...VALUE_FLAGS, ...SWITCHES, 'params'].sort(), expected.sort());
  const types = fs.readFileSync(path.join(__dirname, '..', 'index.d.ts'), 'utf8');
  const body = /export interface SessionOptions \{([\s\S]*?)\n\}/.exec(types);
  assert.ok(body, 'index.d.ts has no SessionOptions');
  assert.deepEqual([...body[1].matchAll(/^ {2}(\w+)\?:/gm)].map((m) => m[1]).sort(), [...OPTIONS].sort());
});

test('values and switches become the flags of the same names', () => {
  const given = {
    at: '2038-01-19T03:14:07', preset: undefined, params: { start_date: '2026-01-01', days: '14' }, zone: '+02:00',
    mode: 'x60', scale_duration: true, scale_qpc: false, timeout: 90, args: '"a b" c', cwd: 'C:\\work',
    no_embedded: true, force: null, program: 'C:\\chrono.exe',
  };
  assert.deepEqual(runFlags(given), [
    '--at', '2038-01-19T03:14:07', '--param', 'start_date=2026-01-01', '--param', 'days=14', '--zone', '+02:00',
    '--mode', 'x60', '--scale-duration', '--timeout', '90', '--args', '"a b" c', '--cwd', 'C:\\work', '--no-embedded',
  ]);
});

test('a value of the wrong kind, or an option that is no flag, is refused in words', () => {
  for (const [given, said] of [
    [{ force: 'yes' }, 'force is true or false'], [{ timeout: '90' }, 'timeout is a whole number'],
    [{ timeout: 1.5 }, 'timeout is a whole number'], [{ at: 2038 }, 'at is a string'], [{ params: ['a=b'] }, 'params is an object'],
    [{ params: { days: 14 } }, 'the parameter days is a string'], [{ programm: 'x' }, 'programm is not an option'],
    [{ timeout: 10n }, 'was given bigint 10'],
  ]) {
    assert.throws(() => runFlags(given), (err) => err instanceof TypeError && err.message.includes(said), JSON.stringify(Object.keys(given)));
  }
});

test('a jump is a step when it starts with a sign and a moment otherwise', () => {
  assert.deepEqual(jumpTarget('+1d'), { kind: 'relative', delta: '+1d' });
  assert.deepEqual(jumpTarget('-2h'), { kind: 'relative', delta: '-2h' });
  assert.deepEqual(jumpTarget('2031-06-15T12:00:00'), { kind: 'absolute', local: '2031-06-15T12:00:00' });
});

test('sessions are refused outside Windows with their key', async () => {
  for (const platform of ['linux', 'darwin']) {
    assert.throws(() => findProgram(null, platform), (err) => err.key === 'run.unsupported_system' && err.message.includes(platform));
  }
  if (!windows) {
    await assert.rejects(session('app.exe'), { key: 'run.unsupported_system' });
  }
});

test('the program comes from the option or from the program package', (t) => {
  const dir = tempDir(t);
  const program = path.join(dir, 'chrono.exe');
  fs.writeFileSync(program, 'MZ');
  const missing = path.join(dir, 'missing.exe');
  assert.equal(findProgram(program, 'win32'), program);
  assert.throws(() => findProgram(missing, 'win32'), { key: 'run.program_missing' });
  const absent = () => {
    throw Object.assign(new Error("Cannot find module '@chronomock/win32-x64'"), { code: 'MODULE_NOT_FOUND' });
  };
  assert.throws(() => findProgram(null, 'win32', absent), (err) => err.key === 'run.program_missing' &&
    err.message.includes('@chronomock/win32-x64') && err.cause.code === 'MODULE_NOT_FOUND');
  assert.equal(findProgram(null, 'win32', () => ({ program })), program);
  assert.throws(() => findProgram(null, 'win32', () => ({ program: missing })), { key: 'run.program_missing' });
});

test('each answer comes with the clock reported last before it, and a refusal or the end rejects', quick, async () => {
  const { child, sent, say } = fake();
  const running = new Session(child, 'chrono.exe');
  // A jump answers with its ack and then the clock, a query with the clock and then its ack, so with
  // both in flight the query's clock is the one just before its ack, not the jump's after the jump's.
  const jumped = running.jump('+1d');
  const asked = running.state();
  await turn();
  assert.deepEqual(sent.map((c) => [c.v, c.type, c.id]), [[1, 'jump', 2], [1, 'query', 3]]);
  assert.deepEqual(sent[0].to, { kind: 'relative', delta: '+1d' });
  say(state('2030-01-01T00:00:00'), { type: 'ack', id: 2 }, state('2031-01-01T00:00:00'), state('2031-01-01T00:00:01'),
    { type: 'ack', id: 3 }, state('2031-01-01T00:00:02'));
  await jumped;
  assert.equal((await asked).fake.wall, '2031-01-01T00:00:01');

  const refused = running.setSpeed(-5);
  await turn();
  say({ type: 'error', id: 4, key: 'time.bad_multiplier', origin: 'core' });
  await assert.rejects(refused, (err) => err instanceof ChronomockError && err.key === 'time.bad_multiplier' && err.result === null);

  // A command the program could not read is refused before it is sent, by its type and not its value,
  // and the session goes on: the program would refuse the line without its id, and nothing would answer.
  await assert.rejects(running.jump(`+${'1'.repeat(MAX_LINE)}`), (err) => err.key === 'protocol.line_too_long' &&
    err.message.includes('a jump command of') && err.message.length < 200);
  assert.equal(sent.length, 3, 'a command the program could not read was sent');

  const lost = running.state();
  await turn();
  say(...Array.from({ length: NOT_EVENTS_KEPT + 1 }, (_, i) => `not json ${i}\n`), '["an array"]\n',
    { type: 'session_verdict', verdict: 'partial', reason_key: 'session.family_partial', warning_keys: ['session.left_running'] },
    { type: 'ended', target_exit_code: 3 });
  child.stdout.end();
  await assert.rejects(lost, { key: 'run.ended' });
  const result = await running.end();
  assert.deepEqual([result.exit_code, result.verdict, result.reason_key, result.warning_keys, result.target_exit_code],
    [10, 'partial', 'session.family_partial', ['session.left_running'], 3]);
  // The clock the program reports each second is not kept event by event, so a long session does not grow.
  assert.deepEqual(result.events.map((e) => e.type), ['ack', 'ack', 'error', 'session_verdict', 'ended']);
  assert.equal(result.stderr.split('a line of standard output that is not an event').length - 1, NOT_EVENTS_KEPT, result.stderr);
  assert.ok(result.stderr.includes(`kept the first ${NOT_EVENTS_KEPT} lines of standard output that are not events and left 2 more`), result.stderr);
  assert.equal(await running.end(), result, 'end gives the same result again');
  await assert.rejects(running.jump('+1d'), { key: 'run.ended' });
});

test('a command is the line the program reads, up to the longest line it reads', () => {
  const wire = fs.readFileSync(path.join(repo, 'crates/cli/src/wire.rs'), 'utf8');
  const limit = /const MAX_PROTOCOL_LINE: usize = ([\d_ *]+);/.exec(wire);
  assert.ok(limit, 'crates/cli/src/wire.rs has no MAX_PROTOCOL_LINE');
  assert.equal(MAX_LINE, limit[1].split('*').reduce((product, factor) => product * Number(factor.trim().replaceAll('_', '')), 1));
  const bare = commandLine({ type: 'jump', pad: '' });
  assert.equal(bare, '{"type":"jump","pad":""}\n');
  const fits = { type: 'jump', pad: 'x'.repeat(MAX_LINE - Buffer.byteLength(bare)) };
  assert.equal(Buffer.byteLength(commandLine(fits)), MAX_LINE);
  // Counted in bytes, as the program reads it: one character more, of two bytes, is past it.
  assert.throws(() => commandLine({ ...fits, pad: `${fits.pad.slice(1)}${String.fromCharCode(0xe9)}` }), { key: 'protocol.line_too_long' });
});

test('only an opening verdict that keeps the application opens the session', () => {
  const works = { type: 'verdict', id: 1, verdict: 'works', refuse_start: false, reason_key: 'coverage.ok' };
  const fails = { type: 'verdict', id: 1, verdict: 'fails', refuse_start: true, reason_key: 'coverage.none' };
  const refused = { type: 'error', id: 1, key: 'session.already_active' };
  assert.deepEqual([works, fails, refused, null, { type: 'verdict', id: 1 }].map(runs), [true, false, false, false, true]);
  // The program's sentence, then its usage, whose lines after the first are indented.
  const result = { exit_code: 11, stderr: 'chrono: said this\nusage: chrono run <target> [--at <local-moment>]\n' +
    '       --dry-run prints what the session would be and starts nothing\n' };
  for (const [opening, key, said] of [[fails, 'coverage.none', 'force: true'], [refused, 'session.already_active', 'exit code 11'],
    [null, 'run.not_started', 'chrono did not start the session']]) {
    const err = notStarted(opening, result, null, 'chrono.exe');
    assert.equal(err.key, key);
    assert.equal(err.result, result);
    assert.ok(err.message.includes(said) && err.message.includes('chrono: said this'), err.message);
    assert.ok(!err.message.includes('usage:') && !err.message.includes('--dry-run prints'), err.message);
  }
});

// The application of the real sessions: Node itself, reading the clock for as long as its folder is
// there, so the session stays open while the commands go in, and the test's cleanup lets it go.
function waiter(t) {
  const dir = tempDir(t);
  const script = path.join(dir, 'waiter.js');
  fs.writeFileSync(script, "const fs = require('node:fs');\nconst end = performance.now() + 60000;\n" +
    '(function tick() {\n  Date.now();\n  if (fs.existsSync(process.argv[2]) && performance.now() < end) setTimeout(tick, 50);\n})();\n');
  return { args: `"${script}" "${dir}"` };
}

function waiting(t, extra = {}) {
  const { args } = waiter(t);
  return session(process.execPath, { args, program: programFile(), at: '2030-01-01T00:00:00', zone: '+00:00', mode: 'frozen', ...extra });
}

test('a session answers its commands and ends with its result', onWindows, async (t) => {
  const running = await waiting(t);
  assert.equal((await running.state()).fake.wall, '2030-01-01T00:00:00');
  await running.jump('2031-06-15T12:00:00');
  assert.equal((await running.state()).fake.wall, '2031-06-15T12:00:00');
  await running.jump('+1d');
  assert.equal((await running.state()).fake.wall, '2031-06-16T12:00:00');
  await running.setSpeed(1440);
  assert.equal((await running.state()).multiplier, 1440);
  await assert.rejects(running.setSpeed(-5), { key: 'time.bad_multiplier' });
  await assert.rejects(running.jump('soon'), { key: 'moment.invalid' });
  assert.equal((await running.state()).multiplier, 1440, 'a refused command cost the session nothing');
  assert.equal(running.result, null);
  const result = await running.end();
  assert.ok(VERDICTS.includes(result.exit_code), JSON.stringify(result));
  assert.ok(['works', 'partial'].includes(result.verdict), result.verdict);
  assert.ok(result.warning_keys.includes('session.left_running'), 'the session ended with the application running');
  assert.equal(result.target_exit_code, null);
  assert.equal(result.events.at(-1).type, 'ended');
  assert.ok(result.coverage.length > 0);
  assert.equal(running.result, result);
  await assert.rejects(running.jump('+1d'), { key: 'run.ended' });
});

test('a session that does not start rejects with its key and the words of the program', onWindows, async () => {
  for (const [target, options, key, code, said] of [
    [process.execPath, { mode: 'fast' }, 'run.not_started', 1, 'mode must be flow, frozen, or xN'],
    [path.join(repo, 'no-such-folder', 'app.exe'), {}, 'target.launch_failed', 2, 'CreateProcessW failed'],
  ]) {
    await assert.rejects(session(target, { program: programFile(), ...options }), (err) => {
      assert.deepEqual([err.key, err.result.exit_code], [key, code]);
      assert.ok(err.message.includes(said) && !err.message.includes('usage:') && !err.message.includes('--dry-run prints'), err.message);
      return true;
    });
  }
});

// endedByItself waits until the application has ended the session, after which the session answers no
// command. Ending it first would end it while the application may still run, with no exit code yet.
async function endedByItself(running) {
  for (const until = Date.now() + 30000; Date.now() < until; await new Promise((done) => setTimeout(done, 100))) {
    try {
      await running.state();
    } catch (err) {
      if (err.key === 'run.ended') {
        return;
      }
      throw err;
    }
  }
  assert.fail('the application did not end the session in 30 s');
}

test('an application that ends ends the session, and disposing of it gives the same end', onWindows, async () => {
  const running = await session(process.execPath, { args: '-e "process.exit(3)"', program: programFile() });
  await endedByItself(running);
  await running[Symbol.asyncDispose]();
  const result = running.result;
  assert.equal(result.target_exit_code, 3, JSON.stringify(result));
  assert.ok(VERDICTS.includes(result.exit_code), JSON.stringify(result));
});

// chronomock and @chronomock/win32-x64 side by side in node_modules, as npm installs them, with the debug
// build as the program, and a session given no program, in a Node process run from elsewhere.
test('a session given no program runs the one the program package carries', onWindows, async (t) => {
  const modules = path.join(tempDir(t), 'node_modules');
  const library = published(path.join(modules, 'chronomock'));
  const carrier = path.join(modules, '@chronomock', 'win32-x64');
  for (const entry of ['package.json', 'index.js']) {
    fs.cpSync(path.join(repo, 'npm', 'win32-x64', entry), path.join(carrier, entry));
  }
  fs.mkdirSync(path.join(carrier, 'program'));
  for (const file of ['chrono.exe', 'chrono_hook.dll']) {
    fs.copyFileSync(path.join(path.dirname(programFile()), file), path.join(carrier, 'program', file));
  }
  // The session is ended once the application has ended it, as endedByItself waits for above.
  const script = `const { session } = require(${JSON.stringify(library)});\n` +
    'const pause = () => new Promise((done) => setTimeout(done, 100));\n' +
    '(async () => {\n' +
    `  const s = await session(process.execPath, { args: '-e "process.exit(3)"' });\n` +
    '  for (const until = Date.now() + 20000; Date.now() < until; await pause()) {\n' +
    "    try { await s.state(); } catch (err) { if (err.key === 'run.ended') break; throw err; }\n" +
    '  }\n' +
    '  const r = await s.end();\n' +
    '  console.log(r.target_exit_code, r.exit_code);\n' +
    '})().catch((err) => { console.error(err); process.exitCode = 1; });\n';
  const output = await new Promise((resolve, reject) => {
    execFile(process.execPath, ['-e', script], { cwd: modules, timeout: 30000 }, (err, stdout, stderr) =>
      (err ? reject(new Error(`${err.message}\n${stderr}`)) : resolve(stdout)));
  });
  const [code, exitCode] = output.trim().split(' ');
  assert.equal(code, '3', output);
  assert.ok(VERDICTS.includes(Number(exitCode)), output);
});

// A Node process that started a session and never ended it exits as if the session were not there,
// and the session ends with it: the core runs one session at a time, so a new one starts only once it
// has ended.
test('a session nobody ended ends with the Node process that started it', onWindows, async (t) => {
  const { args } = waiter(t);
  const script = `const { session } = require(${JSON.stringify(path.join(__dirname, '..', 'index.js'))});\n` +
    `session(process.execPath, ${JSON.stringify({ args, program: programFile(), at: '2030-01-01T00:00:00', mode: 'frozen' })})` +
    ".then(() => console.log('started'));\n";
  const started = Date.now();
  const output = await new Promise((resolve, reject) => {
    execFile(process.execPath, ['-e', script], { timeout: 30000 }, (err, stdout) => (err ? reject(err) : resolve(stdout)));
  });
  assert.equal(output.trim(), 'started');
  assert.ok(Date.now() - started < 20000, 'the Node process waited on the session it left');
  let next = null;
  for (const until = Date.now() + 15000; next === null && Date.now() < until;) {
    try {
      next = await session(process.execPath, { args: '-e "0"', program: programFile() });
    } catch (err) {
      if (err.key !== 'session.already_active') {
        throw err;
      }
      await new Promise((done) => setTimeout(done, 250));
    }
  }
  assert.ok(next !== null, 'the session left behind never ended');
  await next.end();
});
