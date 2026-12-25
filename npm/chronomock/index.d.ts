// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
// MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The requests, documents and sessions of chronomock. Field names are the library's own, the same in
// every package and in the documents the Chrono Mock command line prints with --json:
// https://chronomock.donislawdev.com/docs/json/

// A session is an AsyncDisposable, for `await using`.
/// <reference lib="esnext.disposable" />

/** The holiday calendars built into chronomock, by the id a request names them with. */
export type CalendarId =
  | 'at'
  | 'be'
  | 'br'
  | 'ca'
  | 'cz'
  | 'de'
  | 'dk'
  | 'es'
  | 'eu-target'
  | 'fi'
  | 'fr'
  | 'gb-england-wales'
  | 'gb-northern-ireland'
  | 'gb-scotland'
  | 'ie'
  | 'it'
  | 'mx'
  | 'nl'
  | 'no'
  | 'pl'
  | 'pt'
  | 'se'
  | 'sk'
  | 'us-banking'
  | 'us-federal';

/** A day of the week, in English. */
export type Weekday = 'Monday' | 'Tuesday' | 'Wednesday' | 'Thursday' | 'Friday' | 'Saturday' | 'Sunday';

/** A landmark a date hits, such as the end of a month or a public holiday. */
export type Significance =
  | 'start_of_month'
  | 'end_of_month'
  | 'start_of_quarter'
  | 'end_of_quarter'
  | 'start_of_year'
  | 'end_of_year'
  | 'leap_day'
  | 'last_day_of_february_common_year'
  | 'unix_epoch'
  | 'year_2038_boundary'
  | 'weekend'
  | 'public_holiday'
  | 'observed_holiday'
  | 'before_calendar'
  | 'calendar_outdated';

/** One way a pasted date can be read. */
export type ReadingKind = 'iso' | 'iso_offset' | 'us_month_day' | 'pl_day_month' | 'epoch_seconds' | 'epoch_millis';

/**
 * What a refusal is about. `request.invalid` is a request that cannot be read, a `calc.*` key is a value
 * the calculator cannot use, and `request.unanswered` is a failure of chronomock itself - a bug to report.
 */
export type ErrorKey =
  | 'request.invalid'
  | 'request.unanswered'
  | 'calc.analyze_unrecognized'
  | 'calc.bad_argument'
  | 'calc.bad_set_time'
  | 'calc.base_not_a_date'
  | 'calc.base_overflow'
  | 'calc.before_calendar'
  | 'calc.business_days_limit'
  | 'calc.calendar_invalid'
  | 'calc.calendar_not_found'
  | 'calc.degenerate_calendar'
  | 'calc.market_calendar_unavailable'
  | 'calc.needs_calendar'
  | 'calc.overflow'
  | 'calc.preset_invalid'
  | 'calc.preset_not_built'
  | 'calc.preset_not_for_calculator'
  | 'calc.preset_not_found'
  | 'calc.preset_parameter'
  | 'calc.step_unsupported'
  | 'calc.year_out_of_range';

/** A unit of a shift, as a preset in the catalogue writes it: `bd` is business days. */
export type Unit = 's' | 'm' | 'h' | 'd' | 'w' | 'mo' | 'q' | 'y' | 'bd';

/** Where a snap step moves, as a preset in the catalogue writes it: `eom` is the end of the month. */
export type SnapCode = 'som' | 'eom' | 'soq' | 'eoq' | 'soy' | 'eoy';

/** Where a nearest step moves, as a preset in the catalogue writes it: `nbd` is the next business day. */
export type NearestCode = 'nbd' | 'pbd' | 'next-leap-day';

// ---- Requests ---------------------------------------------------------------------------------

/** The moment and the zone a calculation starts from. */
export interface Present {
  /**
   * The present moment: a Date, or UTC text like `2026-12-01T09:30:00Z`. A fraction of a second is
   * dropped. This machine's clock when left out - give it, and the answer is the same on every day.
   */
  now?: Date | string;
  /**
   * The offset from UTC the calculation starts in, like `+01:00` or `-05:00`. The base is read in it,
   * and so is the result, unless a `to_zone` step moves the moment to another zone - every step after
   * it, and the result, are then read there. This machine's offset at `now` when left out.
   */
  zone?: string;
}

type StepKind = 'shift' | 'set_time' | 'snap' | 'nearest' | 'to_zone';
type OneStep<K extends StepKind> = { [P in K]: string } & { [P in Exclude<StepKind, K>]?: never };

/**
 * One step on the moment: an object with one key, written the way the Chrono Mock command line writes
 * the flag of that name, so `{ shift: '+1month' }` is `--shift +1month`.
 *
 * - `shift`: `+1month`, `-3bd`, `+18years`, `+90d`. Units `s`, `m`, `h`, `d`, `w`, `mo`, `q`, `y` and
 *   `bd` (business days, which need a calendar), or their full names.
 * - `snap`: `start-of-month`, `end-of-month`, `start-of-quarter`, `end-of-quarter`, `start-of-year`,
 *   `end-of-year`.
 * - `nearest`: `next-business-day`, `prev-business-day`, `next-leap-day`.
 * - `set_time`: `23:59:59`.
 * - `to_zone`: `+05:45` - the same instant, read in another zone.
 */
export type Step = OneStep<'shift'> | OneStep<'set_time'> | OneStep<'snap'> | OneStep<'nearest'> | OneStep<'to_zone'>;

/** What a calculation can add to any moment. */
interface Extras extends Present {
  /** The holiday calendar business days and holidays are counted in. */
  calendar?: CalendarId;
  /** A .NET or Java style mask for one more rendering of the result, like `dd.MM.yyyy HH:mm`. */
  format?: string;
}

/** A moment from a base read in `zone`, and steps. */
export interface MomentFromBase extends Extras {
  /** `today`, `now`, or a date and time like `2026-01-31T00:00:00`. Today when left out. */
  base?: string;
  base_utc?: never;
  /** The steps, in order. */
  steps?: Step[];
  preset?: never;
  params?: never;
}

/** A moment from a base in UTC, and steps. */
export interface MomentFromUtcBase extends Extras {
  base?: never;
  /** A date and time in UTC, like `1970-01-01T00:00:00Z` - the same instant everywhere. */
  base_utc: string;
  /** The steps, in order. */
  steps?: Step[];
  preset?: never;
  params?: never;
}

/** A moment from a ready test date of the catalogue (a preset). */
export interface MomentFromPreset extends Extras {
  /** The preset's id, like `payment-due-business-days`. `presets()` lists them with their parameters. */
  preset: string;
  /** The values of the preset's parameters by id, like `{ days: '30bd' }`. */
  params?: Record<string, string>;
  base?: never;
  base_utc?: never;
  steps?: never;
}

/** What `calc` takes: a base and steps, a base in UTC and steps, or a preset. */
export type CalcRequest = MomentFromBase | MomentFromUtcBase | MomentFromPreset;

/** What `analyze` takes: a date as someone wrote it. */
export interface AnalyzeRequest extends Present {
  /** The date as written, like `04/08/2008`, `2026-03-08T14:30:00+02:00` or `1700000000`. */
  date: string;
  /** The holiday calendar the readings are judged in. */
  calendar?: CalendarId;
}

// ---- Documents --------------------------------------------------------------------------------

/** The answer of `calc`: a moment. */
export interface MomentDocument {
  schema: 'chronomock.calc/1';
  moment: Moment;
}

/** A moment and everything known about it. */
export interface Moment {
  /** The result as a date and time in its zone, like `2026-02-28T00:00:00`. */
  iso: string;
  /** The result's offset in minutes, west of UTC positive: UTC = local time + `zone_bias_min`, so `+01:00` is `-60`. */
  zone_bias_min: number;
  /** The base the steps started from, as a date and time. */
  base: string;
  /** The moment after each step, in order. */
  steps: string[];
  formats: Formats;
  metadata: Metadata;
  /** The landmarks the result hits, empty when it hits none. */
  significance: Significance[];
  /** The result in the mask of `format`, present when a format was given. */
  custom_format?: string;
  /** Letters in the mask that are not part of any format, present only when there are some. */
  custom_format_unknown?: string[];
  /** Steps whose day was moved to the end of a shorter month, present only when there are some. */
  clamped_steps?: ClampedStep[];
  /** The preset the moment came from, present when it came from one. */
  preset?: PresetUsed;
}

/** A step whose day did not exist in the month it reached, like 31 January plus a month. */
export interface ClampedStep {
  /** The step, counted from 1. */
  step: number;
  requested_day: number;
  clamped_to: number;
}

/** The preset a moment came from, named as the catalogue names it. */
export interface PresetUsed {
  id: string;
  name: string;
  explains: string;
}

/** The moment in common forms. */
export interface Formats {
  iso_date: string;
  /** Date, time and offset, like `2026-02-28T00:00:00+01:00`. */
  iso_datetime: string;
  /** Month first: `02/28/2026`. */
  us: string;
  /** Day first: `28.02.2026`. */
  pl: string;
  /** Seconds since 1970-01-01 00:00 UTC, negative before it. Null only for a moment with no instant to count. */
  epoch_seconds: number | null;
  /** Milliseconds since 1970-01-01 00:00 UTC, negative before it. Null only for a moment with no instant to count. */
  epoch_millis: number | null;
  /**
   * A Windows FILETIME: 100-nanosecond steps since 1601-01-01 00:00 UTC, or null outside the years
   * Windows can hold, 1601 to 30828. A BigInt, because it is past what a number holds exactly.
   */
  filetime: bigint | null;
  /** The form HTTP headers use, in GMT: `Fri, 27 Feb 2026 22:00:00 GMT`, or null for a year in UTC before 0 or after 9999. */
  rfc1123: string | null;
}

/** Facts about a date, and what a calendar says of it. */
export interface Metadata {
  weekday: Weekday;
  /** The year the ISO week belongs to, which differs from the date's year around New Year. */
  iso_week_year: number;
  iso_week: number;
  /** The week of the year counted the US way, from the week holding 1 January. */
  us_week: number;
  day_of_year: number;
  quarter: number;
  is_leap_year: boolean;
  /** Days from today in the zone of the result, negative in the past. */
  days_from_today: number;
  /** Whether the date is a business day, or null without a calendar or before the years it covers. */
  business_day: boolean | null;
  /** The holiday's English name, or null (no calendar, a year it does not cover, or not a holiday). */
  holiday: string | null;
  /** The same holiday's name in English, in the country's language and in Polish, or null as above. */
  holiday_names: Names | null;
  /** The calendar that judged the two fields above, or null without one. */
  calendar: CalendarId | null;
  /** The first year that calendar covers, or null without one. */
  calendar_valid_from: number | null;
  /** The day that calendar was last checked against the law (`YYYY-MM-DD`), or null without one. */
  calendar_law_as_of: string | null;
}

/** The answer of `analyze`: every way the date can be read. */
export interface AnalysisDocument {
  schema: 'chronomock.calc/1';
  analysis: Analysis;
}

export interface Analysis {
  /** The date as given. */
  input: string;
  /** Whether it reads as more than one date, like `04/08/2008` - 8 April in the USA and 4 August in Poland. */
  ambiguous: boolean;
  /** The zone instants were read in, as in `Moment.zone_bias_min`. */
  zone_bias_min: number;
  readings: Reading[];
}

/** One way a date can be read. */
export interface Reading {
  reading: ReadingKind;
  /** The date and time it reads as, like `2008-04-08T00:00:00`. */
  iso: string;
  /** Whether it is an instant (seconds or milliseconds since 1970, or a time with its own offset), shown in the analysis zone. */
  instant: boolean;
  /** The time of day worth showing, `HH:MM:SS`, or null for a plain date. */
  time: string | null;
  significance: Significance[];
  metadata: Metadata;
}

/** The answer of `calendars`: the calendars built into chronomock. */
export interface CalendarsDocument {
  schema: 'chronomock.calendars/1';
  /** Null: the catalogue is built in and has no folder. */
  dir: null;
  calendars: CalendarEntry[];
  /** Empty: the built-in catalogue has no file to leave out. */
  refused: [];
}

/** A name in English, in the country's own language (`local`), and in Polish or null. */
export interface Names {
  en: string;
  local: string;
  pl: string | null;
}

export interface CalendarEntry {
  file: string;
  id: CalendarId;
  /** The country, like `PL` or `US`, and `EU` for the euro area. */
  country: string;
  /** The calendar's name, or null when it has none. */
  name: Names | null;
  /** What to know before counting in it, such as days off it does not hold, or null. */
  note: { en: string; pl: string | null } | null;
  /** The first year it covers. A date before it is not judged. */
  valid_from: number;
  /** The day its holidays were last checked against the law, `YYYY-MM-DD`. */
  law_as_of: string;
  /** The last day that check counts as fresh, a year after it. Later a holiday made since may be missing. */
  fresh_until: string;
}

/** The answer of `presets`: the ready test dates built into chronomock. */
export interface PresetsDocument {
  schema: 'chronomock.presets/1';
  /** Null: the catalogue is built in and has no folder. */
  dir: null;
  presets: PresetEntry[];
  /** Empty: the built-in catalogue has no file to leave out. */
  refused: [];
}

export interface PresetEntry {
  file: string;
  /** The id `calc({ preset })` takes. */
  id: string;
  /** Where the preset is used: `calculator` and `both` work with `calc`, `substitution` only in the Chrono Mock program. */
  applies_to: 'calculator' | 'substitution' | 'both';
  /** The market the preset is about, like `us`, or null. */
  market: string | null;
  /** The calendar business days count in when a request names none, or null. */
  calendar: CalendarId | null;
  /** The name, by language code (`en`, `pl`). */
  name: Record<string, string>;
  /** The question the preset answers, by language code. */
  explains: Record<string, string>;
  /** How fast time runs in the Chrono Mock program for this preset. */
  time_mode: { multiplier: number; scale_duration_clock: boolean };
  parameters: PresetParameter[];
  moment: PresetMoment;
}

/** A value the preset asks for. */
export type PresetParameter = DateParameter | DurationParameter | VariantParameter;

interface ParameterBase {
  id: string;
  /** What a reader calls it, by language code - empty when the preset names none. */
  label: Record<string, string>;
  /** Where a program could take the default from, like `target_file_creation`, or null. */
  default_hint: string | null;
}

export interface DateParameter extends ParameterBase {
  type: 'date';
  /** The default date, or null when the preset has none. */
  default: string | null;
}

export interface DurationParameter extends ParameterBase {
  type: 'duration';
  /** The default length, or null when the preset has none. */
  default: { amount: number; unit: Unit } | null;
}

export interface VariantParameter extends ParameterBase {
  type: 'variant';
  /** The label of the default choice, or null when the preset has none. */
  default: string | null;
  /** The choices, each with the days it moves the date by. */
  choices: { label: string; days: number }[];
}

/** How a preset builds its moment. */
export interface PresetMoment {
  base:
    | { kind: 'today' }
    | { kind: 'now' }
    | { kind: 'absolute'; at: string }
    | { kind: 'absolute_utc'; at: string }
    | { kind: 'parameter'; parameter: string };
  steps: PresetStep[];
}

/** One step of a preset: a shift is written out, or filled from a parameter. */
export type PresetStep =
  | { kind: 'shift'; sign?: '+' | '-'; amount?: number; unit?: Unit; parameter?: string }
  | { kind: 'snap'; target: SnapCode }
  | { kind: 'nearest'; target: NearestCode }
  | { kind: 'set_time'; time: string }
  | { kind: 'zone'; offset: string };

// ---- Questions --------------------------------------------------------------------------------

/**
 * A moment from a base and steps, or from a preset: `calc({ base: '2026-12-23T00:00:00', steps: [{ shift:
 * '+3bd' }], calendar: 'pl' }).moment.iso` is `'2026-12-30T00:00:00'`. Without a base, the base is today.
 * Throws a ChronomockError when the request is refused.
 */
export function calc(request?: CalcRequest): MomentDocument;

/**
 * Every way a pasted date can be read: `analyze({ date: '04/08/2008' }).analysis.ambiguous` is `true`.
 * Throws a ChronomockError when the request is refused.
 */
export function analyze(request: AnalyzeRequest): AnalysisDocument;

/** The ready test dates built into chronomock, with their parameters. */
export function presets(): PresetsDocument;

/** The holiday calendars built into chronomock. */
export function calendars(): CalendarsDocument;

// ---- Sessions ---------------------------------------------------------------------------------

/**
 * The options of `session`, each the flag of `chrono run` of the same name with the value it takes
 * there: `{ at: '2038-01-19T03:14:07', zone: '+02:00', mode: 'x60' }` is
 * `--at 2038-01-19T03:14:07 --zone +02:00 --mode x60`, and a switch is written when it is true.
 */
export interface SessionOptions {
  /** The moment the clock starts at, in the session's zone, like `2038-01-19T03:14:07`. The real present when left out. */
  at?: string;
  /** A ready test date the session starts at, like `month-end`. It sets the moment and the speed, so it goes without `at`, `mode` and `scale_duration`. */
  preset?: string;
  /** The values of the preset's parameters by id, like `{ days: '30bd' }`. */
  params?: Record<string, string>;
  /** The offset from UTC the application sees, like `+02:00`. This machine's zone when left out. */
  zone?: string;
  /** How the clock runs: `flow` at real speed, `frozen` standing still, `x60` sixty times as fast. */
  mode?: 'flow' | 'frozen' | `x${number}`;
  /** The application's sleeps and timers run at the session's speed too, so at `x60` a timer set for an hour fires after a minute. Multimedia timers keep their real length, and so do waits on objects without `scale_waits`. */
  scale_duration?: boolean;
  /** The high-resolution counter runs at the session's speed too - where .NET Stopwatch, Java nanoTime and Python 3.13+ monotonic read elapsed time, and a Unity game reads how far to move in each frame. */
  scale_qpc?: boolean;
  /** Waits with a time limit run out at the session's speed too, which is what speeds up many timers of .NET, Python, Java and Node.js. The application may then give up on a slow server or disk too early. Works only with `scale_duration`, and in Node.js only with `scale_qpc` as well. */
  scale_waits?: boolean;
  /** Seconds after which the session gives up and ends with exit code 6. */
  timeout?: number;
  /** The application's arguments, in one text as a command line writes them, like `--profile "C:/test profile"`. */
  args?: string;
  /** The folder the application starts in. The folder Node runs in when left out. */
  cwd?: string;
  /** A file the session's human report is written to, as evidence to keep. */
  report?: string;
  /** The report names the application's arguments word for word. Without it, it only counts them, as an argument may carry a password. */
  report_args?: boolean;
  /** The application keeps running even when the opening verdict says its clock was not replaced. */
  force?: boolean;
  /** The web pages inside the application stay on the real clock, and no debugging port is opened for them. */
  no_embedded?: boolean;
  /** Reaches the pages inside an application that runs as administrator, by writing one registry value for the session. The help of `chrono run` says what that opens. */
  elevated_embedded?: boolean;
  /** The web engine keeps its timers at full pace in hidden and minimised windows. */
  keep_background_timers?: boolean;
  /** A Gecko application runs with its sandbox switched off, so its pages follow the session's clock. Open only pages you trust in it. */
  no_gecko_sandbox?: boolean;
  /** Which PowerShell runs a `.ps1` script: `'5'` for Windows PowerShell 5.1, `'7'` for PowerShell 7. Left out, the script runs in PowerShell 7 when its `#requires` line asks for that, and in Windows PowerShell 5.1 otherwise. */
  powershell?: '5' | '7';
  /** Starts a `.ps1` script that the execution policy of Windows would stop, for this session only and without changing any setting of the computer. A policy set by Group Policy still applies. */
  allow_script?: boolean;
  /** The chrono.exe to run, by default the one the package @chronomock/win32-x64 carries. */
  program?: string;
}

/** One event of a session, as the Chrono Mock program writes it with `--json`: `type` names it, and the rest of its fields are that event's. */
export interface SessionEvent {
  v: number;
  type: string;
  [field: string]: unknown;
}

/** A clock: the date and time on it, and its offset in minutes, west of UTC positive, so `+02:00` is `-120`. */
export interface SessionClock {
  wall: string;
  zone_bias_min: number;
}

/** The session's clock at the moment it was asked for. */
export interface SessionState extends SessionEvent {
  type: 'state';
  /** The clock the application sees. */
  fake: SessionClock;
  /** This machine's own clock. */
  real: SessionClock;
  /** How many times as fast as real time the application's clock runs: 0 while it stands still. */
  multiplier: number;
  /** Milliseconds on the application's clock since the session started. */
  elapsed_fake_ms: number;
  /** Milliseconds of real time since the session started. */
  elapsed_real_ms: number;
}

/** A session's verdict: whether the application took the session's clock. */
export type Verdict = 'works' | 'partial' | 'fails' | 'undetermined';

/** What a session ended with. */
export interface SessionResult {
  /**
   * The program's exit code, which is the session's verdict (0 works, 10 partial, 11 fails,
   * 4 undetermined, 12 the application left before the session covered it) or the reason there is none
   * (1 a value the program refused, 2 the application did not start, 3 the core stopped, 5 a preset
   * this release cannot work out, 6 a limit ran out, 7 another session runs). 8 is a session that
   * reached its verdict but could not write the `report` file. Null when the program itself could not
   * be started.
   */
  exit_code: number | null;
  /** The session's verdict, or null when it reached none. */
  verdict: Verdict | null;
  /** Why the verdict is what it is, like `session.family_covered`, or null. */
  reason_key: string | null;
  /** What the verdict warns of, like `inheritance.children_uncovered`. */
  warning_keys: string[];
  /** The application's own exit code, or null while it still runs. */
  target_exit_code: number | null;
  /** Every coverage event in order, so the last one of each process is its final word. */
  coverage: SessionEvent[];
  /** Every event of the session in order, but `state`: the program reports the clock once a second while the session runs, and `state()` gives the latest. */
  events: SessionEvent[];
  /** What the program wrote to its standard error by the end: its messages, and the output of a console application. A console application that outlives the session goes on writing there, and that is read and let go, so it never waits on a full pipe. */
  stderr: string;
}

/**
 * A running session. Each method waits for the program's answer. A command the session refused
 * rejects with a ChronomockError holding the session's key, a command longer than the program reads
 * (a line of 1 MiB) with `protocol.line_too_long` before it is sent, and a command after the end with
 * `run.ended`. A session nobody ended ends with the Node process that started it.
 */
export interface Session extends AsyncDisposable {
  /** Moves the clock: a step from where it is, like `+1d`, `-2h` or `+1mo`, or a moment in the session's zone, like `2031-06-15T12:00:00`. */
  jump(to: string): Promise<void>;
  /** Makes the clock run `multiplier` times as fast as real time from now on, like 60 or 1440. */
  setSpeed(multiplier: number): Promise<void>;
  /** The session's clock now. */
  state(): Promise<SessionState>;
  /**
   * Ends the session, unless the application ended it first, and gives its result. The application
   * is not closed: it goes on, on the real clock. Calling it again gives the same result.
   */
  end(): Promise<SessionResult>;
  /** What the session ended with, once `end` has given it, and null before. */
  readonly result: SessionResult | null;
}

/**
 * Starts `target` on another clock and gives the running session. Windows only. The options are the
 * flags of `chrono run`. A session that does not start rejects with a ChronomockError holding the key
 * of the refusal, what the program said, and the session's `result`.
 *
 * ```ts
 * await using s = await session('C:/app/app.exe', { at: '2038-01-19T03:14:07', zone: '+02:00', mode: 'frozen' })
 * await s.jump('+1d')
 * const wall = (await s.state()).fake.wall // '2038-01-20T03:14:07'
 * ```
 */
export function session(target: string, options?: SessionOptions): Promise<Session>;

/**
 * The keys a session rejects with: one of the package's own, or a key of the session's JSON output,
 * like `target.launch_failed` or `session.already_active`.
 */
export type SessionErrorKey =
  | 'run.unsupported_system'
  | 'run.program_missing'
  | 'run.not_started'
  | 'run.ended'
  | (string & {});

/** A request chronomock refused, or a session that refused a command or did not start, with the key a program can match on. */
export class ChronomockError extends Error {
  readonly name: 'ChronomockError';
  readonly key: ErrorKey | SessionErrorKey;
  /** What a session that did not start ended with, and null for every other refusal. */
  readonly result: SessionResult | null;
  constructor(key: ErrorKey | SessionErrorKey, message: string, options?: { cause?: unknown; result?: SessionResult | null });
}
