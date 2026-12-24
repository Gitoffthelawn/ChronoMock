# This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
# MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

"""Sessions: an application started on another clock, steered from Python. Windows only.

A session is the Chrono Mock program's `chrono run <target> --json --commands`: the program starts the
application, puts it on the session's clock and reads the session's commands from its standard input,
one JSON line each, answering them among the events it writes to its standard output. Everything a
session decides - the moment, the zone, the presets, the limits, the verdict and the exit code - is the
program's, so this module only writes commands and reads events.
"""

from __future__ import annotations

import importlib
import json
import os
import subprocess
import sys
import threading
import weakref
from dataclasses import dataclass
from pathlib import Path
from typing import IO, Any

from ._error import ChronomockError

# The version of the protocol the commands are written in (docs/08 of the program).
PROTOCOL = 1

# The id of the program's own `start`. Its answers - the opening verdict, or the error that refused the
# start - carry it, so the ids of this module's commands start above it.
START_ID = 1
FIRST_ID = 2

# The flags of `chrono run` a session takes, named by their parameters: a value flag carries the text
# given, and a switch is written when its parameter is True. `params` is the repeated `--param`.
# `--ticks`, `--set-after` and `--jump-after` steer the clock in the program's own way and do not go
# with commands, and `--dry-run` starts no session.
VALUE_FLAGS = ("at", "preset", "zone", "mode", "timeout", "args", "cwd", "report", "powershell")
SWITCHES = ("scale_duration", "scale_qpc", "scale_waits", "report_args", "force", "no_embedded",
            "elevated_embedded", "keep_background_timers", "no_gecko_sandbox", "allow_script")

# The most of the program's standard error a result keeps. A console application writes its own output
# there, and an application that writes without end must not fill the memory of the test that runs it.
STDERR_KEPT = 1024 * 1024

# The lines of standard output that are not events a result keeps, and the characters it keeps of each.
# A working program writes none.
NOT_EVENTS_KEPT = 100
NOT_EVENT_CHARS = 1000

# The longest line the program reads as one command, its newline included (MAX_PROTOCOL_LINE in the
# program's crates/cli/src/wire.rs). The program refuses a longer line without its id, as it cannot read
# the id, so a command past it would wait for an answer that never comes. It is refused here.
MAX_LINE = 1024 * 1024

# How long the reading threads get, after the program has exited, to take what it wrote before it did -
# the window the program gives its own core's output (docs/08 section 7). All of it is in the pipes by
# then. The application may hold standard error open long after, and is not waited for.
TAIL_SECONDS = 0.2

# How often a wait wakes up, so Ctrl+C reaches a test that waits on a session.
WAKE_SECONDS = 0.5

# The program's console gets no window: a session started from a test with no console of its own would
# open one, and a console application in the session reads no keys from a window nobody sees.
NO_WINDOW = 0x08000000


@dataclass(frozen=True)
class SessionResult:
    """What a session ended with.

    `exit_code` is the program's exit code, which is the session's verdict (0 works, 10 partial, 11 fails,
    4 undetermined, 12 the application left before the session covered it) or why there is none (1 a
    value the program refused, 2 the application did not start, 3 the core stopped, 5 a preset this
    release cannot work out, 6 a limit ran out, 7 another session runs). 8 is a session that reached its
    verdict but could not write the `report` file. `verdict`, `reason_key` and `warning_keys` are the
    session's verdict, None and empty when it reached none. `target_exit_code` is the application's own
    exit code, None while it still runs. `coverage` holds every coverage event in order, so the last one
    of each process is its final word, and `events` every event of the session but `state`: the program
    reports the clock once a second while the session runs, and `state()` gives the latest. `stderr` is
    what the program wrote to its standard error by the end - its messages and a console application's
    output - with a line for each line of its standard output that was not an event, which a working
    program never writes.
    """

    exit_code: int
    verdict: str | None
    reason_key: str | None
    warning_keys: list[str]
    target_exit_code: int | None
    coverage: list[dict[str, Any]]
    events: list[dict[str, Any]]
    stderr: str


def session(
    target: str | os.PathLike[str],
    *,
    at: str | None = None,
    preset: str | None = None,
    params: dict[str, str] | None = None,
    zone: str | None = None,
    mode: str | None = None,
    scale_duration: bool = False,
    scale_qpc: bool = False,
    scale_waits: bool = False,
    timeout: int | None = None,
    args: str | None = None,
    cwd: str | os.PathLike[str] | None = None,
    report: str | os.PathLike[str] | None = None,
    report_args: bool = False,
    force: bool = False,
    no_embedded: bool = False,
    elevated_embedded: bool = False,
    keep_background_timers: bool = False,
    no_gecko_sandbox: bool = False,
    powershell: str | None = None,
    allow_script: bool = False,
    program: str | os.PathLike[str] | None = None,
) -> Session:
    """Starts `target` on another clock and gives the running session.

    Each parameter is the flag of `chrono run` of the same name, with the value it takes there: `at`
    "2038-01-19T03:14:07", `zone` "+02:00", `mode` "flow", "frozen" or "x60", `params` {"id": "value"}
    for each `--param`, `args` the application's arguments in one text as `--args` takes them. `target`
    is a program or a script (.bat, .cmd, .ps1), and `powershell` "5" or "7" says which PowerShell runs a
    .ps1. `program` is the chrono.exe to run, by default the one the package chronomock-win32-x64 carries.

    The session is running when this returns. One that does not start raises `ChronomockError` with the
    key of the refusal and what the program said, and its `result`.
    """
    values = {"at": at, "preset": preset, "params": params, "zone": zone, "mode": mode,
              "scale_duration": scale_duration, "scale_qpc": scale_qpc, "scale_waits": scale_waits,
              "timeout": timeout, "args": args, "cwd": cwd, "report": report, "report_args": report_args,
              "force": force,
              "no_embedded": no_embedded, "elevated_embedded": elevated_embedded,
              "keep_background_timers": keep_background_timers, "no_gecko_sandbox": no_gecko_sandbox,
              "powershell": powershell, "allow_script": allow_script}
    words = ["run", text("target", target), *run_flags(values), "--json", "--commands"]
    path = find_program(program)
    command = [os.fspath(path), *words]
    try:
        process = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                   creationflags=NO_WINDOW)
    except OSError as err:
        raise ChronomockError("run.not_started", f"{path} could not be started ({err.strerror or err}). Check that it is "
                              "chrono.exe from a Chrono Mock download and that nothing blocks it, such as antivirus "
                              "software.") from err
    running = Session(process)
    running._open()
    return running


class Session:
    """A running session. `jump`, `set_speed` and `state` steer and read its clock, and `end` ends it
    and gives its `result`. As a context manager it ends when the block does, and a session nobody
    ended ends when Python lets it go: the program ends a session when its input closes, so a test that
    stopped part-way never leaves the application on the session's clock.

    Commands may come from several threads. Each waits for its own answer.
    """

    def __init__(self, process: subprocess.Popen[bytes]) -> None:
        self._process = process
        self._stream = Stream()
        self._sending = threading.Lock()
        self._ending = threading.Lock()
        self._next_id = FIRST_ID
        self._result: SessionResult | None = None
        # The threads hold the stream and the pipes, never this object, so a session nobody keeps is
        # let go, and the finaliser closes its input.
        self._events = threading.Thread(target=self._stream.read_events, args=(process.stdout,),
                                        name="chronomock session events", daemon=True)
        self._stderr = threading.Thread(target=self._stream.read_stderr, args=(process.stderr,),
                                        name="chronomock session stderr", daemon=True)
        self._events.start()
        self._stderr.start()
        self._input_closer = weakref.finalize(self, close_quietly, process.stdin)

    def __enter__(self) -> Session:
        return self

    def __exit__(self, *_: object) -> None:
        self.end()

    @property
    def result(self) -> SessionResult | None:
        """What the session ended with, once `end` has given it, and None before."""
        return self._result

    def jump(self, to: str) -> None:
        """Moves the session's clock: `to` is a step from where the clock is, such as "+1d", "-2h" or
        "+1mo", or a moment in the session's zone, such as "2031-06-15T12:00:00"."""
        if not isinstance(to, str):
            raise TypeError("jump takes a step like '+1d' or a moment like '2031-06-15T12:00:00', and was given a "
                            f"{type(to).__name__}")
        self._ask({"type": "jump", "to": jump_target(to)}, f"the jump to {to!r}")

    def set_speed(self, multiplier: int) -> None:
        """Makes the session's clock run `multiplier` times as fast as real time from now on."""
        if isinstance(multiplier, bool) or not isinstance(multiplier, int):
            raise TypeError(f"set_speed takes a whole number like 60, and was given {multiplier!r}")
        self._ask({"type": "set_multiplier", "multiplier": multiplier}, f"set_speed({multiplier})")

    def state(self) -> dict[str, Any]:
        """The session's clock now, as the program's `state` event: `fake` and `real` with the `wall`
        time and the `zone_bias_min` of each, the `multiplier`, and `elapsed_fake_ms` and
        `elapsed_real_ms` since the session started."""
        _, state = self._ask({"type": "query", "what": "state"}, "state()")
        if state is None:
            raise ChronomockError("run.ended", "the session answered state() without its clock - this is a bug in chronomock")
        return state

    def end(self) -> SessionResult:
        """Ends the session, if the application has not ended it first, and gives its result. The
        application is not closed: it goes on, on the real clock. Calling it again gives the same result.

        A console application that outlives the session goes on writing to the program's standard error,
        which it shares. That is read and let go, so the application never waits on a full pipe, and it
        is not in the result."""
        with self._ending:
            if self._result is None:
                with self._sending:
                    close_quietly(self._process.stdin)
                self._input_closer.detach()
                code = wait_for_exit(self._process)
                self._events.join(TAIL_SECONDS)
                self._stderr.join(TAIL_SECONDS)
                self._result = self._stream.result(code)
            return self._result

    def _open(self) -> None:
        """Waits for the program's answer to its own start, and raises with the session's result when
        the session did not start."""
        opening = self._stream.opening()
        if runs(opening):
            return
        result = self.end()
        raise not_started(opening, result)

    def _ask(self, command: dict[str, Any], what: str) -> tuple[dict[str, Any], dict[str, Any] | None]:
        """Sends one command and gives its answer with the clock the session reported last before it,
        raising when the session refused it or ended first."""
        with self._sending:
            if self._result is not None:
                raise ended(what)
            ident = self._next_id
            line = command_line({"v": PROTOCOL, "type": command["type"], "id": ident,
                                 **{k: v for k, v in command.items() if k != "type"}})
            self._next_id += 1
            try:
                self._process.stdin.write(line)
                self._process.stdin.flush()
            except (OSError, ValueError):
                raise ended(what) from None
        answer, state = self._stream.answer(ident)
        if answer is None:
            raise ended(what)
        if answer.get("type") == "error":
            key = str(answer.get("key"))
            raise ChronomockError(key, f"the session refused {what} ({key}) and goes on - check the value, then send "
                                  "the command again")
        return answer, state


class Stream:
    """The program's output as the threads read it: every event, the answer to each command with the
    clock reported last before it, the answer to the program's own start, and its standard error."""

    def __init__(self) -> None:
        self._changed = threading.Condition()
        self._events: list[dict[str, Any]] = []
        self._answers: dict[int, tuple[dict[str, Any], dict[str, Any] | None]] = {}
        self._last_state: dict[str, Any] | None = None
        self._opening: dict[str, Any] | None = None
        self._done = False
        self._stderr = bytearray()
        self._stderr_dropped = 0
        self._not_events: list[str] = []
        self._not_events_dropped = 0

    def read_events(self, stdout: IO[bytes]) -> None:
        """Reads the program's standard output to its end and closes it. The thread is its only reader,
        so it closes it when nothing more can come."""
        try:
            for raw in stdout:
                self.take(raw)
        except (OSError, ValueError):
            pass
        finally:
            close_quietly(stdout)
            with self._changed:
                self._done = True
                self._changed.notify_all()

    def read_stderr(self, stderr: IO[bytes]) -> None:
        """Keeps the first STDERR_KEPT bytes and counts the rest. Reads to the end in any case, so the
        program and the application never wait on a full pipe, and closes it there. A console application
        that outlives the session holds that end for as long as it runs."""
        try:
            for chunk in iter(lambda: stderr.read1(65536), b""):
                with self._changed:
                    room = max(0, STDERR_KEPT - len(self._stderr))
                    self._stderr += chunk[:room]
                    self._stderr_dropped += len(chunk) - min(room, len(chunk))
        except (OSError, ValueError):
            pass
        finally:
            close_quietly(stderr)

    def take(self, raw: bytes) -> None:
        """One line of the program's standard output. The query's clock comes just before its `ack`, and
        a jump's or a speed's just after, all from one thread of the program, so the clock reported last
        when an answer comes is the one a query asked for."""
        event = read_event(raw)
        with self._changed:
            if event is None:
                if len(self._not_events) < NOT_EVENTS_KEPT:
                    self._not_events.append(raw.decode("utf-8", "replace").rstrip("\r\n")[:NOT_EVENT_CHARS])
                else:
                    self._not_events_dropped += 1
                return
            kind, ident = event.get("type"), event.get("id")
            if kind == "state":
                # The program reports the clock once a second for as long as the session runs, so the
                # latest is kept rather than each one.
                self._last_state = event
                return
            self._events.append(event)
            if ident == START_ID and kind in ("verdict", "error"):
                self._opening = self._opening or event
            elif kind in ("ack", "error") and isinstance(ident, int):
                self._answers[ident] = (event, self._last_state)
            self._changed.notify_all()

    def opening(self) -> dict[str, Any] | None:
        """The answer to the program's start, or None when its output ended without one."""
        with self._changed:
            while self._opening is None and not self._done:
                self._changed.wait(WAKE_SECONDS)
            return self._opening

    def answer(self, ident: int) -> tuple[dict[str, Any] | None, dict[str, Any] | None]:
        """The answer to the command `ident` and the clock before it, or None when the output ended first."""
        with self._changed:
            while ident not in self._answers and not self._done:
                self._changed.wait(WAKE_SECONDS)
            return self._answers.pop(ident, (None, None))

    def result(self, exit_code: int) -> SessionResult:
        with self._changed:
            events = list(self._events)
            stderr = self._stderr.decode("utf-8", "replace")
            if self._stderr_dropped:
                stderr += f"\n[chronomock kept the first {STDERR_KEPT} bytes of standard error and left {self._stderr_dropped} more]"
            for line in self._not_events:
                stderr += f"\n[a line of standard output that is not an event: {line}]"
            if self._not_events_dropped:
                stderr += (f"\n[chronomock kept the first {NOT_EVENTS_KEPT} lines of standard output that are not "
                           f"events and left {self._not_events_dropped} more]")
        verdict = last_of(events, "session_verdict")
        end = last_of(events, "ended")
        return SessionResult(
            exit_code=exit_code,
            verdict=verdict.get("verdict"),
            reason_key=verdict.get("reason_key"),
            warning_keys=list(verdict.get("warning_keys") or []),
            target_exit_code=end.get("target_exit_code"),
            coverage=[event for event in events if event.get("type") == "coverage"],
            events=events,
            stderr=stderr,
        )


def find_program(program: str | os.PathLike[str] | None, platform: str = sys.platform) -> Path:
    """The chrono.exe a session runs: `program`, or the one the package chronomock-win32-x64 carries."""
    if platform != "win32":
        raise ChronomockError(
            "run.unsupported_system",
            f"sessions run on Windows, and this is {platform} - the date questions (calc, analyze, presets, "
            "calendars) work here",
        )
    if program is not None:
        path = Path(program)
        if not path.is_file():
            raise ChronomockError("run.program_missing", f"{path} is not a file. program is the path of chrono.exe "
                                  "from a Chrono Mock download or installation.")
        return path
    try:
        bundled = importlib.import_module("chronomock_win32_x64")
    except ImportError as err:
        raise ChronomockError(
            "run.program_missing",
            "sessions run the Chrono Mock program, which comes in the package chronomock-win32-x64, and it is "
            "not installed. pip installs it with chronomock on Windows on x64 - install chronomock again, or "
            "pass program= the path of chrono.exe from a Chrono Mock download.",
        ) from err
    path = Path(bundled.PROGRAM)
    if not path.is_file():
        raise ChronomockError("run.program_missing", f"{path}, the Chrono Mock program of chronomock-win32-x64, is "
                              "missing. Install chronomock-win32-x64 again.")
    return path


def run_flags(values: dict[str, Any]) -> list[str]:
    """The flags of `chrono run` for the parameters given. A parameter left as None or False is left out."""
    words: list[str] = []
    for name, value in values.items():
        if value is None or value is False:
            continue
        flag = "--" + name.replace("_", "-")
        if name in SWITCHES:
            if value is not True:
                raise TypeError(f"{name} is True or False, and was given {value!r}")
            words.append(flag)
        elif name == "params":
            if not isinstance(value, dict):
                raise TypeError(f"params is a dict of parameter ids and values, and was given a {type(value).__name__}")
            for key, given in value.items():
                words += ["--param", f"{text('a parameter id', key)}={text(f'the parameter {key}', given)}"]
        elif name == "timeout":
            if isinstance(value, bool) or not isinstance(value, int):
                raise TypeError(f"timeout is a whole number of seconds, and was given {value!r}")
            words += [flag, str(value)]
        else:
            words += [flag, text(name, value)]
    return words


def text(name: str, value: Any) -> str:
    """A value as the program takes it: text, or a path."""
    if isinstance(value, str):
        return value
    if isinstance(value, os.PathLike):
        return os.fspath(value)
    raise TypeError(f"{name} is a text, and was given a {type(value).__name__}")


def command_line(command: dict[str, Any]) -> bytes:
    """A command as the line the program reads, or a refusal when the program could not read it. The refusal
    names the command's type and not its value, which is as long as the line."""
    line = (json.dumps(command) + "\n").encode("utf-8")
    if len(line) > MAX_LINE:
        raise ChronomockError("protocol.line_too_long", f"a {command['type']} command of {len(line)} bytes is longer than "
                              f"the {MAX_LINE} the program reads, so it was not sent and the session goes on")
    return line


def jump_target(to: str) -> dict[str, str]:
    """Where a jump goes, as the program writes it for `--jump-after` (send_jump in its run/mod.rs): a
    step when it starts with + or -, a moment in the session's zone otherwise."""
    if to[:1] in ("+", "-"):
        return {"kind": "relative", "delta": to}
    return {"kind": "absolute", "local": to}


def read_event(raw: bytes) -> dict[str, Any] | None:
    """A line of the program's standard output as an event, or None when it is not one."""
    try:
        event = json.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, ValueError):
        return None
    return event if isinstance(event, dict) and isinstance(event.get("type"), str) else None


def last_of(events: list[dict[str, Any]], kind: str) -> dict[str, Any]:
    for event in reversed(events):
        if event.get("type") == kind:
            return event
    return {}


def wait_for_exit(process: subprocess.Popen[bytes]) -> int:
    """The program's exit code. Bounded by the program itself, which ends a session once its input is
    closed, and stops a core that goes silent."""
    while True:
        try:
            return process.wait(WAKE_SECONDS)
        except subprocess.TimeoutExpired:
            continue


def close_quietly(stream: IO[bytes] | None) -> None:
    """Closes one of the program's pipes. Closing its input ends the session, and a program already gone
    has closed that end."""
    try:
        if stream is not None:
            stream.close()
    except OSError:
        pass


def ended(what: str) -> ChronomockError:
    return ChronomockError("run.ended", f"the session ended before it answered {what} - its result is in .result "
                           "after end()")


def runs(opening: dict[str, Any] | None) -> bool:
    """Whether the answer to the program's start opened the session: its opening verdict, unless the
    verdict refused the start (the substitution did not take, and `force` was not given). An absent
    `refuse_start` is false, as the protocol reads every absent flag."""
    return opening is not None and opening.get("type") == "verdict" and not opening.get("refuse_start", False)


def not_started(opening: dict[str, Any] | None, result: SessionResult) -> ChronomockError:
    """The error of a session that did not start: the key the session gave, with what the program said."""
    said = program_said(result.stderr)
    if opening is None:
        key = "run.not_started"
        message = f"chrono did not start the session (exit code {result.exit_code})"
    elif opening.get("type") == "error":
        key = str(opening.get("key"))
        message = f"the session did not start ({key}, exit code {result.exit_code})"
    else:
        key = str(opening.get("reason_key"))
        message = (f"the session did not start: its opening verdict is {opening.get('verdict')} ({key}), so the "
                   "application was stopped - force=True keeps it running")
    return ChronomockError(key, f"{message}: {said}" if said else message, result)


def program_said(stderr: str) -> str:
    """The program's own words from its standard error, without the usage it prints under a refusal."""
    lines = []
    for line in stderr.splitlines():
        if line.startswith("usage:"):
            break
        if line.strip():
            lines.append(line.strip())
    return " ".join(lines[:20])
