// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
// MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Uses of the package as a test would write them. Every request the library takes compiles, and every
// line marked @ts-expect-error is one the library refuses, which the types refuse first. Nothing here
// runs - the compiler only reads it.

import { analyze, calc, calendars, ChronomockError, presets, session } from '../../index.js';
import type { CalendarId, ErrorKey, Reading, SessionErrorKey, SessionResult, SessionState, Significance, Step, Verdict } from '../../index.js';

const moment = calc({ base: '2026-12-23T00:00:00', steps: [{ shift: '+3bd' }], calendar: 'pl' }).moment;
const iso: string = moment.iso;
const filetime: bigint | null = moment.formats.filetime;
const holiday: string | null = moment.metadata.holiday;
const marks: Significance[] = moment.significance;
calc();
calc({ now: new Date(), zone: '+05:45', base: 'today' });
calc({ now: '2026-12-01T09:30:00Z', base_utc: '1970-01-01T00:00:00Z', steps: [{ to_zone: '-03:30' }] });
calc({ preset: 'payment-due-business-days', params: { days: '30bd' }, format: 'dd.MM.yyyy' });
const steps: Step[] = [{ shift: '+1month' }, { snap: 'end-of-month' }, { nearest: 'next-business-day' }, { set_time: '23:59:59' }];
calc({ steps });

const first: Reading | undefined = analyze({ date: '04/08/2008', calendar: 'us-federal' }).analysis.readings[0];
const ids: CalendarId[] = calendars().calendars.map((c) => c.id);
const kinds: string[] = presets().presets.flatMap((p) => p.parameters.map((q) => (q.type === 'variant' ? q.choices[0]?.label ?? '' : q.type)));

try {
  calc({ steps: [{ shift: '+3bd' }] });
} catch (err) {
  if (err instanceof ChronomockError) {
    const key: ErrorKey | SessionErrorKey = err.key;
    const message: string = err.message;
    const ended: SessionResult | null = err.result;
  }
}

async function steer(): Promise<Verdict | null> {
  await using s = await session('C:/app/app.exe', { at: '2038-01-19T03:14:07', zone: '+02:00', mode: 'frozen' });
  await s.jump('+1d');
  await s.jump('2031-06-15T12:00:00');
  await s.setSpeed(1440);
  const state: SessionState = await s.state();
  const wall: string = state.fake.wall;
  const bias: number = state.real.zone_bias_min;
  const result = await s.end();
  const exit: number | null = result.exit_code;
  const app: number | null = result.target_exit_code;
  const kept: SessionResult | null = s.result;
  return result.verdict;
}

async function options(): Promise<void> {
  await session('C:/app/app.exe', { preset: 'month-end', params: { day: '31' }, mode: 'x60', scale_duration: true, timeout: 30 });
  await session('C:/app/app.exe', { args: '--profile "C:/test profile"', cwd: 'C:/app', report: 'evidence.txt', report_args: true });
  await session('C:/app/app.exe', { force: true, no_embedded: true, keep_background_timers: true, program: 'C:/chrono/chrono.exe' });
  // @ts-expect-error a mode the program does not have
  await session('C:/app/app.exe', { mode: 'fast' });
  // @ts-expect-error an option that is no flag of chrono run
  await session('C:/app/app.exe', { atx: '2038-01-19T03:14:07' });
  // @ts-expect-error a timeout is a number of seconds
  await session('C:/app/app.exe', { timeout: '30' });
  // @ts-expect-error a switch is true or false
  await session('C:/app/app.exe', { force: 'yes' });
  const s = await session('C:/app/app.exe');
  // @ts-expect-error a speed is a number
  await s.setSpeed('60');
  // @ts-expect-error a jump is text
  await s.jump(86400);
  // @ts-expect-error the result is the session's to give
  s.result = null;
}

// @ts-expect-error a step has one key
calc({ steps: [{ shift: '+1d', snap: 'eom' }] });
// @ts-expect-error a preset builds its own moment, so it takes no steps
calc({ preset: 'month-end', steps: [] });
// @ts-expect-error base and base_utc both set the base
calc({ base: 'now', base_utc: '1970-01-01T00:00:00Z' });
// @ts-expect-error params fill a preset's parameters
calc({ params: { days: '1' } });
// @ts-expect-error a calendar chronomock does not have
calc({ calendar: 'mars' });
// @ts-expect-error the question is the function's own
calc({ op: 'presets' });
// @ts-expect-error a field the library does not know
calc({ stepz: [] });
// @ts-expect-error analyze reads a date
analyze({ calendar: 'pl' });
// @ts-expect-error a FILETIME is a BigInt
const rounded: number | null = moment.formats.filetime;
