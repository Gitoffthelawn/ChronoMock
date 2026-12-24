// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
// MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

'use strict';

// Sessions: an application started on another clock, steered from Node. Windows only.
//
// A session is the Chrono Mock program's `chrono run <target> --json --commands`: the program starts
// the application, puts it on the session's clock and reads the session's commands from its standard
// input, one JSON line each, answering them among the events it writes to its standard output.
// Everything a session decides - the moment, the zone, the presets, the limits, the verdict and the
// exit code - is the program's, so this module only writes commands and reads events.

const { spawn } = require('node:child_process');
const fs = require('node:fs');

const { ChronomockError } = require('./error.js');

// The version of the protocol the commands are written in (docs/08 of the program).
const PROTOCOL = 1;

// The id of the program's own `start`. Its answers - the opening verdict, or the error that refused
// the start - carry it, so the ids of this module's commands start above it.
const START_ID = 1;
const FIRST_ID = 2;

// The flags of `chrono run` a session takes, named by their options: a value flag carries the text
// given, and a switch is written when its option is true. `params` is the repeated `--param`.
// `--ticks`, `--set-after` and `--jump-after` steer the clock in the program's own way and do not go
// with commands, and `--dry-run` starts no session.
const VALUE_FLAGS = ['at', 'preset', 'zone', 'mode', 'timeout', 'args', 'cwd', 'report', 'powershell'];
const SWITCHES = ['scale_duration', 'scale_qpc', 'scale_waits', 'report_args', 'force', 'no_embedded',
  'elevated_embedded', 'keep_background_timers', 'no_gecko_sandbox', 'allow_script'];
const OPTIONS = [...VALUE_FLAGS, 'params', ...SWITCHES, 'program'];

// The most of the program's standard error a result keeps. A console application writes its own
// output there, and an application that writes without end must not fill the memory of the test.
const STDERR_KEPT = 1024 * 1024;

// The lines of standard output that are not events a result keeps, and the characters it keeps of each.
// A working program writes none.
const NOT_EVENTS_KEPT = 100;
const NOT_EVENT_CHARS = 1000;

// The longest line the program reads as one command, its newline included (MAX_PROTOCOL_LINE in the
// program's crates/cli/src/wire.rs). The program refuses a longer line without its id, as it cannot
// read the id, so a command past it would wait for an answer that never comes. It is refused here.
const MAX_LINE = 1024 * 1024;

// How long the readers get, after the program has exited, to take what it wrote before it did - the
// window the program gives its own core's output (docs/08 section 7). All of it is in the pipes by
// then. The application may hold standard error open long after, and is not waited for.
const TAIL_MS = 200;

const strict = new TextDecoder('utf-8', { fatal: true });

// OPEN is the step session() takes on a new Session, kept off the object's public face.
const OPEN = Symbol('open');

// session starts target on another clock and gives the running session. Each option is the flag of
// `chrono run` of the same name, with the value it takes there. program is the chrono.exe to run, by
// default the one the package @chronomock/win32-x64 carries. A session that does not start rejects
// with a ChronomockError holding the key of the refusal, what the program said, and its result.
async function session(target, options = {}) {
  if (options === null || typeof options !== 'object') {
    throw new TypeError('the options of a session are an object, such as { at: \'2038-01-19T03:14:07\' }');
  }
  const command = ['run', text('target', target), ...runFlags(options), '--json', '--commands'];
  const program = findProgram(options.program ?? null, process.platform);
  // windowsHide: the program's console gets no window. A session started where there is no console
  // would open one, and a console application in the session reads no keys from a window nobody sees.
  const child = spawn(program, command, { stdio: ['pipe', 'pipe', 'pipe'], windowsHide: true });
  const running = new Session(child, program);
  await running[OPEN]();
  return running;
}

// Session is a running session. jump, setSpeed and state steer and read its clock, and end ends it
// and gives its result. A session nobody ended ends with the Node process: the program ends a session
// when its input closes, so a test that stopped part-way never leaves the application on the
// session's clock. That is also why the session keeps Node running only while something waits on it.
class Session {
  #child;
  #program;
  #events = [];
  #waiting = new Map();
  #lastState = null;
  #opening = null;
  #openingSeen;
  #output;
  #stderrDone;
  #exited;
  #done = false;
  #stderr = [];
  #stderrKept = 0;
  #stderrDropped = 0;
  #notEvents = [];
  #notEventsDropped = 0;
  #nextId = FIRST_ID;
  #result = null;
  #ending = null;
  #holds = 0;
  #spawnError = null;

  constructor(child, program) {
    this.#child = child;
    this.#program = program;
    this.#openingSeen = settled();
    this.#output = settled();
    this.#stderrDone = settled();
    this.#exited = new Promise((resolve) => {
      child.on('exit', (code) => resolve(code));
      child.on('error', (err) => {
        this.#spawnError = err;
        resolve(null);
      });
    });
    lines(child.stdout, (bytes) => this.#take(bytes), () => {
      this.#done = true;
      this.#openingSeen.resolve();
      for (const answer of this.#waiting.values()) {
        answer(null);
      }
      this.#waiting.clear();
      this.#output.resolve();
    });
    child.stderr.on('data', (chunk) => this.#keep(chunk));
    child.stderr.on('close', () => this.#stderrDone.resolve());
    // A write to a program that has gone fails here. The command it carried is answered as ended,
    // because the program's output has ended too.
    child.stdin.on('error', () => {});
  }

  // result is what the session ended with, once end has given it, and null before.
  get result() {
    return this.#result;
  }

  // jump moves the session's clock: to is a step from where the clock is, such as '+1d', '-2h' or
  // '+1mo', or a moment in the session's zone, such as '2031-06-15T12:00:00'.
  async jump(to) {
    if (typeof to !== 'string') {
      throw new TypeError(`jump takes a step like '+1d' or a moment like '2031-06-15T12:00:00', and was given ${describe(to)}`);
    }
    await this.#ask({ type: 'jump', to: jumpTarget(to) }, `the jump to '${to}'`);
  }

  // setSpeed makes the session's clock run multiplier times as fast as real time from now on.
  async setSpeed(multiplier) {
    if (!Number.isSafeInteger(multiplier)) {
      throw new TypeError(`setSpeed takes a whole number like 60, and was given ${describe(multiplier)}`);
    }
    await this.#ask({ type: 'set_multiplier', multiplier }, `setSpeed(${multiplier})`);
  }

  // state is the session's clock now, as the program's `state` event: fake and real with the wall time
  // and the zone_bias_min of each, the multiplier, and elapsed_fake_ms and elapsed_real_ms since the
  // session started.
  async state() {
    const { state } = await this.#ask({ type: 'query', what: 'state' }, 'state()');
    if (state === null) {
      throw new ChronomockError('run.ended', 'the session answered state() without its clock - this is a bug in chronomock');
    }
    return state;
  }

  // end ends the session, if the application has not ended it first, and gives its result. The
  // application is not closed: it goes on, on the real clock. Calling it again gives the same result.
  end() {
    this.#ending ??= this.#finish();
    return this.#ending;
  }

  async [Symbol.asyncDispose ?? Symbol('asyncDispose')]() {
    await this.end();
  }

  // OPEN waits for the program's answer to its own start, and rejects with the session's result when
  // the session did not start.
  async [OPEN]() {
    this.#hold(true);
    try {
      await this.#openingSeen.promise;
    } finally {
      this.#hold(false);
    }
    if (runs(this.#opening)) {
      return;
    }
    const result = await this.end();
    throw notStarted(this.#opening, result, this.#spawnError, this.#program);
  }

  async #finish() {
    this.#hold(true);
    try {
      this.#child.stdin.end();
      const code = await this.#exited;
      await within(this.#output.promise, TAIL_MS);
      await within(this.#stderrDone.promise, TAIL_MS);
      this.#result = this.#read(code);
      return this.#result;
    } finally {
      this.#hold(false);
    }
  }

  // ask sends one command and gives its answer with the clock the session reported last before it,
  // rejecting when the session refused it or ended first.
  async #ask(command, what) {
    if (this.#ending !== null || this.#done) {
      throw ended(what);
    }
    const id = this.#nextId;
    const { type, ...fields } = command;
    const line = commandLine({ v: PROTOCOL, type, id, ...fields });
    this.#nextId++;
    const answered = new Promise((resolve) => this.#waiting.set(id, resolve));
    this.#hold(true);
    let answer;
    try {
      this.#child.stdin.write(line);
      answer = await answered;
    } finally {
      this.#hold(false);
    }
    if (answer === null) {
      throw ended(what);
    }
    if (answer.event.type === 'error') {
      const key = String(answer.event.key);
      throw new ChronomockError(key, `the session refused ${what} (${key}) and goes on - check the value, then send the command again`);
    }
    return answer;
  }

  // take reads one line of the program's standard output. A query's clock comes just before its
  // ack, and a jump's or a speed's just after, all from one thread of the program, so the clock
  // reported last when an answer comes is the one a query asked for.
  #take(bytes) {
    const event = readEvent(bytes);
    if (event === null) {
      if (this.#notEvents.length < NOT_EVENTS_KEPT) {
        this.#notEvents.push(bytes.toString('utf8').replace(/\r$/, '').slice(0, NOT_EVENT_CHARS));
      } else {
        this.#notEventsDropped++;
      }
      return;
    }
    const { type, id } = event;
    if (type === 'state') {
      // The program reports the clock once a second for as long as the session runs, so the latest is
      // kept rather than each one.
      this.#lastState = event;
      return;
    }
    this.#events.push(event);
    if (id === START_ID && (type === 'verdict' || type === 'error')) {
      this.#opening ??= event;
      this.#openingSeen.resolve();
    } else if ((type === 'ack' || type === 'error') && Number.isInteger(id)) {
      const answer = this.#waiting.get(id);
      this.#waiting.delete(id);
      answer?.({ event, state: this.#lastState });
    }
  }

  // keep holds the first STDERR_KEPT bytes of standard error and counts the rest. The stream is read
  // to its end in any case, so the program and the application never wait on a full pipe.
  #keep(chunk) {
    const room = Math.max(0, STDERR_KEPT - this.#stderrKept);
    if (room > 0) {
      const kept = chunk.subarray(0, room);
      this.#stderr.push(kept);
      this.#stderrKept += kept.length;
    }
    this.#stderrDropped += chunk.length - Math.min(room, chunk.length);
  }

  #read(code) {
    const events = [...this.#events];
    let stderr = Buffer.concat(this.#stderr).toString('utf8');
    if (this.#stderrDropped > 0) {
      stderr += `\n[chronomock kept the first ${STDERR_KEPT} bytes of standard error and left ${this.#stderrDropped} more]`;
    }
    for (const line of this.#notEvents) {
      stderr += `\n[a line of standard output that is not an event: ${line}]`;
    }
    if (this.#notEventsDropped > 0) {
      stderr += `\n[chronomock kept the first ${NOT_EVENTS_KEPT} lines of standard output that are not events and left ${this.#notEventsDropped} more]`;
    }
    const verdict = lastOf(events, 'session_verdict');
    const end = lastOf(events, 'ended');
    return {
      exit_code: code,
      verdict: verdict.verdict ?? null,
      reason_key: verdict.reason_key ?? null,
      warning_keys: [...(verdict.warning_keys ?? [])],
      target_exit_code: end.target_exit_code ?? null,
      coverage: events.filter((event) => event.type === 'coverage'),
      events,
      stderr,
    };
  }

  // hold keeps Node running while something waits on the session (on), and lets it end otherwise (off).
  #hold(on) {
    this.#holds = Math.max(0, this.#holds + (on ? 1 : -1));
    const keep = this.#holds > 0;
    for (const handle of [this.#child, this.#child.stdin, this.#child.stdout, this.#child.stderr]) {
      if (keep) {
        handle?.ref?.();
      } else {
        handle?.unref?.();
      }
    }
  }
}

// findProgram is the chrono.exe a session runs: program, or the one @chronomock/win32-x64 carries.
// load is how that package is reached, a parameter so the tests can stand in for it.
function findProgram(program, platform, load = () => require('@chronomock/win32-x64')) {
  if (platform !== 'win32') {
    throw new ChronomockError('run.unsupported_system',
      `sessions run on Windows, and this is ${platform} - the date questions (calc, analyze, presets, calendars) work here`);
  }
  if (program !== null) {
    const file = text('program', program);
    if (!isFile(file)) {
      throw new ChronomockError('run.program_missing',
        `${file} is not a file. program is the path of chrono.exe from a Chrono Mock download or installation.`);
    }
    return file;
  }
  let bundled;
  try {
    bundled = load();
  } catch (err) {
    throw new ChronomockError('run.program_missing',
      'sessions run the Chrono Mock program, which comes in the package @chronomock/win32-x64, and it is not ' +
      'installed. npm installs it with chronomock on Windows on x64 - install chronomock again without ' +
      '--omit=optional, or pass program the path of chrono.exe from a Chrono Mock download.', { cause: err });
  }
  const file = bundled?.program;
  if (typeof file !== 'string' || !isFile(file)) {
    throw new ChronomockError('run.program_missing',
      `${file}, the Chrono Mock program of @chronomock/win32-x64, is missing. Install @chronomock/win32-x64 again.`);
  }
  return file;
}

// runFlags is the flags of `chrono run` for the options given. An option left out, undefined, null or
// false is left out, and an option that is no flag of a session is refused, so a misspelt one is not
// lost in silence.
function runFlags(options) {
  const words = [];
  for (const [name, value] of Object.entries(options)) {
    if (!OPTIONS.includes(name)) {
      throw new TypeError(`${name} is not an option of a session. The options are ${OPTIONS.join(', ')}.`);
    }
    if (name === 'program' || value === undefined || value === null || value === false) {
      continue;
    }
    const flag = `--${name.replaceAll('_', '-')}`;
    if (SWITCHES.includes(name)) {
      if (value !== true) {
        throw new TypeError(`${name} is true or false, and was given ${describe(value)}`);
      }
      words.push(flag);
    } else if (name === 'params') {
      if (typeof value !== 'object' || Array.isArray(value)) {
        throw new TypeError(`params is an object of parameter ids and values, and was given ${describe(value)}`);
      }
      for (const [id, given] of Object.entries(value)) {
        const written = text(`the parameter ${id}`, given);
        words.push('--param', `${id}=${written}`);
      }
    } else if (name === 'timeout') {
      if (!Number.isSafeInteger(value)) {
        throw new TypeError(`timeout is a whole number of seconds, and was given ${describe(value)}`);
      }
      words.push(flag, String(value));
    } else {
      words.push(flag, text(name, value));
    }
  }
  return words;
}

function text(name, value) {
  if (typeof value !== 'string') {
    throw new TypeError(`${name} is a string, and was given ${describe(value)}`);
  }
  return value;
}

// describe names a value in a refusal without serialising it, which a BigInt or a Symbol would refuse.
function describe(value) {
  if (typeof value === 'string') {
    return `the string ${JSON.stringify(value)}`;
  }
  if (value === null || value === undefined) {
    return String(value);
  }
  if (typeof value === 'object') {
    return Array.isArray(value) ? 'an array' : 'an object';
  }
  return `${typeof value} ${String(value)}`;
}

// jumpTarget is where a jump goes, as the program writes it for --jump-after (send_jump in its
// run/mod.rs): a step when it starts with + or -, a moment in the session's zone otherwise.
function jumpTarget(to) {
  return to.startsWith('+') || to.startsWith('-') ? { kind: 'relative', delta: to } : { kind: 'absolute', local: to };
}

// runs is whether the answer to the program's start opened the session: its opening verdict, unless
// the verdict refused the start (the substitution did not take, and force was not given). An absent
// refuse_start is false, as the protocol reads every absent flag.
function runs(opening) {
  return opening !== null && opening.type === 'verdict' && !opening.refuse_start;
}

// notStarted is the error of a session that did not start: the key the session gave, with what the
// program said.
function notStarted(opening, result, spawnError, program) {
  if (spawnError !== null) {
    return new ChronomockError('run.not_started', `${program} could not be started (${spawnError.code ?? spawnError.message}). ` +
      'Check that it is chrono.exe from a Chrono Mock download and that nothing blocks it, such as antivirus software.',
    { cause: spawnError, result });
  }
  const said = programSaid(result.stderr);
  let key;
  let message;
  if (opening === null) {
    key = 'run.not_started';
    message = `chrono did not start the session (exit code ${result.exit_code})`;
  } else if (opening.type === 'error') {
    key = String(opening.key);
    message = `the session did not start (${key}, exit code ${result.exit_code})`;
  } else {
    key = String(opening.reason_key);
    message = `the session did not start: its opening verdict is ${opening.verdict} (${key}), so the application ` +
      'was stopped - force: true keeps it running';
  }
  return new ChronomockError(key, said ? `${message}: ${said}` : message, { result });
}

// programSaid is the program's own words from its standard error, without the usage it prints under
// a refusal.
function programSaid(stderr) {
  const said = [];
  for (const line of stderr.split(/\r?\n/)) {
    if (line.startsWith('usage:')) {
      break;
    }
    if (line.trim()) {
      said.push(line.trim());
    }
  }
  return said.slice(0, 20).join(' ');
}

function ended(what) {
  return new ChronomockError('run.ended', `the session ended before it answered ${what} - its result is in .result after end()`);
}

// commandLine is a command as the line the program reads, or a refusal when the program could not read
// it. The refusal names the command's type and not its value, which is as long as the line.
function commandLine(command) {
  const line = `${JSON.stringify(command)}\n`;
  const bytes = Buffer.byteLength(line, 'utf8');
  if (bytes > MAX_LINE) {
    throw new ChronomockError('protocol.line_too_long', `a ${command.type} command of ${bytes} bytes is longer than ` +
      `the ${MAX_LINE} the program reads, so it was not sent and the session goes on`);
  }
  return line;
}

// readEvent is a line of the program's standard output as an event, or null when it is not one.
function readEvent(bytes) {
  let event;
  try {
    event = JSON.parse(strict.decode(bytes));
  } catch {
    return null;
  }
  return event !== null && typeof event === 'object' && !Array.isArray(event) && typeof event.type === 'string' ? event : null;
}

function lastOf(events, type) {
  return events.findLast((event) => event.type === type) ?? {};
}

// lines calls each with every line of stream as bytes, split at \n as the program writes them, and
// done once the stream has closed.
function lines(stream, each, done) {
  let pending = Buffer.alloc(0);
  stream.on('data', (chunk) => {
    pending = pending.length > 0 ? Buffer.concat([pending, chunk]) : chunk;
    let start = 0;
    for (let end = pending.indexOf(0x0a); end !== -1; end = pending.indexOf(0x0a, start)) {
      each(pending.subarray(start, end > start && pending[end - 1] === 0x0d ? end - 1 : end));
      start = end + 1;
    }
    pending = pending.subarray(start);
  });
  stream.on('close', () => {
    if (pending.length > 0) {
      each(pending);
    }
    done();
  });
}

function isFile(file) {
  try {
    return fs.statSync(file).isFile();
  } catch {
    return false;
  }
}

// settled is a promise with its resolve beside it.
function settled() {
  let resolve;
  const promise = new Promise((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

// within waits for promise, or for ms, whichever is first, and leaves no timer behind.
async function within(promise, ms) {
  let timer;
  try {
    await Promise.race([promise, new Promise((done) => {
      timer = setTimeout(done, ms);
    })]);
  } finally {
    clearTimeout(timer);
  }
}

module.exports = {
  MAX_LINE, NOT_EVENTS_KEPT, OPTIONS, SWITCHES, VALUE_FLAGS, Session, commandLine, findProgram, jumpTarget, lines, notStarted,
  runFlags, runs, session,
};
