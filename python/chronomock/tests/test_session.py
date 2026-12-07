# This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
# MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

"""Sessions: the flags they become, where the program comes from, how the program's output is read, and
real sessions on Windows - commands answered, a refusal raised with its key, the end and its result, a
session that does not start, and a session nobody ended."""

from __future__ import annotations

import gc
import inspect
import json
import re
import subprocess
import sys
import tempfile
import time
import types
import unittest
from pathlib import Path

from helpers import REPO, program_path

import chronomock
from chronomock._session import (SWITCHES, VALUE_FLAGS, Stream, find_program, jump_target, not_started, program_said,
                                 run_flags, runs)

# What the program writes to its standard error when it refuses a value: its sentence, then its usage, whose
# lines after the first are indented.
REFUSAL = ("chrono: mode must be flow, frozen, or xN\n"
           "usage: chrono run <target> [--at <local-moment>] [--mode <flow|frozen|xN>]\n"
           "       --dry-run prints what the session would be and starts nothing\n")

# The exit codes of a session that reached its verdict (docs/08 section 8 of the program): not 3, a core
# lost, nor 6, a session the program cut short.
VERDICTS = (0, 4, 10, 11)

# The flags of `chrono run` that do not go with commands, or start no session.
NOT_SESSION_FLAGS = {"ticks", "set-after", "jump-after", "dry-run", "json", "commands"}


def lines(*events: dict) -> list[bytes]:
    return [json.dumps(event).encode() + b"\n" for event in events]


def state(wall: str) -> dict:
    return {"type": "state", "v": 1, "fake": {"wall": wall, "zone_bias_min": 0}, "multiplier": 0}


class Flags(unittest.TestCase):
    def test_each_parameter_is_a_flag_of_chrono_run(self):
        cli = (REPO / "crates" / "cli" / "src" / "cli.rs").read_text(encoding="utf-8")
        usage = next(line for line in cli.splitlines() if "usage: chrono run <target>" in line)
        flags = set(re.findall(r"--([a-z][a-z-]*)", usage))
        self.assertGreaterEqual(len(flags), 20, f"only {sorted(flags)} were read from the usage of chrono run")
        expected = sorted("params" if f == "param" else f.replace("-", "_") for f in flags - NOT_SESSION_FLAGS)
        parameters = inspect.signature(chronomock.session).parameters
        taken = sorted(name for name, p in parameters.items() if p.kind is inspect.Parameter.KEYWORD_ONLY and name != "program")
        self.assertEqual(taken, expected)
        switches = sorted(name for name, p in parameters.items() if p.default is False)
        values = sorted(name for name, p in parameters.items() if p.default is None and name not in ("params", "program"))
        self.assertEqual((switches, values), (sorted(SWITCHES), sorted(VALUE_FLAGS)))

    def test_values_and_switches_become_the_flags_of_the_same_names(self):
        given = {"at": "2038-01-19T03:14:07", "preset": None, "params": {"start_date": "2026-01-01", "days": "14"},
                 "zone": "+02:00", "mode": "x60", "scale_duration": True, "scale_qpc": False, "timeout": 90,
                 "args": '"a b" c', "cwd": Path("C:/work"), "no_embedded": True, "force": False}
        self.assertEqual(run_flags(given), [
            "--at", "2038-01-19T03:14:07", "--param", "start_date=2026-01-01", "--param", "days=14",
            "--zone", "+02:00", "--mode", "x60", "--scale-duration", "--timeout", "90", "--args", '"a b" c',
            "--cwd", str(Path("C:/work")), "--no-embedded",
        ])

    def test_a_value_of_the_wrong_kind_is_refused_in_words(self):
        for given, said in [({"force": "yes"}, "force is True or False"), ({"timeout": "90"}, "timeout is a whole number"),
                            ({"timeout": True}, "timeout is a whole number"), ({"at": 2038}, "at is a text"),
                            ({"params": ["a=b"]}, "params is a dict"), ({"params": {"days": 14}}, "the parameter days is a text")]:
            with self.assertRaises(TypeError, msg=given) as caught:
                run_flags(given)
            self.assertIn(said, str(caught.exception))

    def test_a_jump_is_a_step_when_it_starts_with_a_sign_and_a_moment_otherwise(self):
        self.assertEqual(jump_target("+1d"), {"kind": "relative", "delta": "+1d"})
        self.assertEqual(jump_target("-2h"), {"kind": "relative", "delta": "-2h"})
        self.assertEqual(jump_target("2031-06-15T12:00:00"), {"kind": "absolute", "local": "2031-06-15T12:00:00"})
        self.assertEqual(jump_target(""), {"kind": "absolute", "local": ""})


class Program(unittest.TestCase):
    def setUp(self):
        self.held = sys.modules.pop("chronomock_win32_x64", None)
        self.addCleanup(self.restore)

    def restore(self):
        sys.modules.pop("chronomock_win32_x64", None)
        if self.held is not None:
            sys.modules["chronomock_win32_x64"] = self.held

    def test_sessions_are_refused_outside_windows_with_their_key(self):
        for platform in ("linux", "darwin"):
            with self.assertRaises(chronomock.ChronomockError) as caught:
                find_program(None, platform)
            self.assertEqual(caught.exception.key, "run.unsupported_system")
            self.assertIn(platform, str(caught.exception))
        if sys.platform != "win32":
            with self.assertRaises(chronomock.ChronomockError) as caught:
                chronomock.session("app.exe")
            self.assertEqual(caught.exception.key, "run.unsupported_system")

    def test_the_program_comes_from_the_parameter_or_from_the_program_package(self):
        with tempfile.TemporaryDirectory() as folder:
            program = Path(folder) / "chrono.exe"
            program.write_bytes(b"MZ")
            self.assertEqual(find_program(program, "win32"), program)
            with self.assertRaises(chronomock.ChronomockError) as caught:
                find_program(Path(folder) / "missing.exe", "win32")
            self.assertEqual(caught.exception.key, "run.program_missing")

            sys.modules["chronomock_win32_x64"] = None  # import refused, as when it is not installed
            with self.assertRaises(chronomock.ChronomockError) as caught:
                find_program(None, "win32")
            self.assertEqual(caught.exception.key, "run.program_missing")
            self.assertIn("chronomock-win32-x64", str(caught.exception))

            sys.modules["chronomock_win32_x64"] = types.SimpleNamespace(PROGRAM=program)
            self.assertEqual(find_program(None, "win32"), program)
            sys.modules["chronomock_win32_x64"] = types.SimpleNamespace(PROGRAM=Path(folder) / "gone.exe")
            with self.assertRaises(chronomock.ChronomockError) as caught:
                find_program(None, "win32")
            self.assertEqual(caught.exception.key, "run.program_missing")


class Output(unittest.TestCase):
    """The program's output read without the program: the order its one thread writes in, given line by line."""

    def read(self, *events: dict, extra: list[bytes] = ()) -> Stream:
        stream = Stream()
        stream.read_events(iter([*lines(*events), *extra]))
        return stream

    def test_each_answer_comes_with_the_clock_reported_last_before_it(self):
        # A jump answers with its ack and then the clock, a query with the clock and then its ack, so with
        # both in flight the query's clock is the one just before its ack, not the jump's after the jump's.
        stream = self.read(state("2030-01-01T00:00:00"), {"type": "ack", "id": 5}, state("2031-01-01T00:00:00"),
                           state("2031-01-01T00:00:01"), {"type": "ack", "id": 6}, state("2031-01-01T00:00:02"))
        answer, clock = stream.answer(6)
        self.assertEqual((answer["id"], clock["fake"]["wall"]), (6, "2031-01-01T00:00:01"))
        answer, clock = stream.answer(5)
        self.assertEqual((answer["id"], clock["fake"]["wall"]), (5, "2030-01-01T00:00:00"))
        self.assertEqual(stream.answer(7), (None, None), "an answer that never came is no answer")

    def test_the_start_is_answered_by_the_verdict_or_the_error_with_its_id(self):
        verdict = {"type": "verdict", "id": 1, "verdict": "works", "refuse_start": False}
        refused = {"type": "error", "id": 1, "key": "target.launch_failed"}
        self.assertEqual(self.read({"type": "ready"}, verdict, {"type": "ack", "id": 1}).opening(), verdict)
        self.assertEqual(self.read(refused).opening(), refused)
        self.assertIsNone(self.read({"type": "ready"}).opening(), "output that ended with no answer")
        # A refusal of a command is not the answer to the start.
        self.assertEqual(self.read({"type": "error", "id": 2}, verdict).opening(), verdict)

    def test_only_an_opening_verdict_that_keeps_the_application_opens_the_session(self):
        works = {"type": "verdict", "id": 1, "verdict": "works", "refuse_start": False, "reason_key": "coverage.ok"}
        fails = {"type": "verdict", "id": 1, "verdict": "fails", "refuse_start": True, "reason_key": "coverage.none"}
        refused = {"type": "error", "id": 1, "key": "session.already_active"}
        self.assertEqual([runs(o) for o in (works, fails, refused, None, {"type": "verdict", "id": 1})],
                         [True, False, False, False, True])
        result = Stream().result(11)
        for opening, key, said in [(fails, "coverage.none", "force=True"), (refused, "session.already_active", "exit code 11"),
                                   (None, "run.not_started", "chrono did not start the session")]:
            error = not_started(opening, result)
            self.assertEqual((error.key, error.result), (key, result))
            self.assertIn(said, str(error))
        self.assertEqual(program_said(REFUSAL), "chrono: mode must be flow, frozen, or xN")

    def test_the_result_is_read_from_the_events_and_says_what_was_not_an_event(self):
        stream = self.read(
            {"type": "coverage", "pid": 7}, {"type": "verdict", "id": 1, "verdict": "works"}, {"type": "coverage", "pid": 7},
            {"type": "session_verdict", "verdict": "partial", "reason_key": "session.family_partial",
             "warning_keys": ["session.left_running"]},
            {"type": "ended", "target_exit_code": 3},
            extra=[b"not json\n", b'["an array"]\n', b"\xff\xfe\n"],
        )
        result = stream.result(10)
        self.assertEqual((result.exit_code, result.verdict, result.reason_key, result.warning_keys, result.target_exit_code),
                         (10, "partial", "session.family_partial", ["session.left_running"], 3))
        self.assertEqual([e["type"] for e in result.coverage], ["coverage", "coverage"])
        self.assertEqual(len(result.events), 5)
        self.assertEqual(result.stderr.count("a line of standard output that is not an event"), 3, result.stderr)
        empty = self.read().result(6)
        self.assertEqual((empty.verdict, empty.reason_key, empty.warning_keys, empty.target_exit_code), (None, None, [], None))


@unittest.skipUnless(sys.platform == "win32", "sessions run on Windows - Program tests the refusal elsewhere")
class RealSessions(unittest.TestCase):
    """Sessions of the program's debug build on Python itself, which waits reading the clock until the
    test writes a file, so the session stays open while the commands go in."""

    def setUp(self):
        self.program = program_path()
        folder = Path(tempfile.mkdtemp(prefix="chronomock-session-"))
        self.stop = folder / "stop"
        self.waiter = folder / "waiter.py"
        self.waiter.write_text("import os, sys, time\nend = time.monotonic() + 60\n"
                               "while not os.path.exists(sys.argv[1]) and time.monotonic() < end:\n"
                               "    time.time()\n    time.sleep(0.05)\n", encoding="utf-8")
        self.addCleanup(self.stop.write_text, "")

    def waiting(self, **parameters) -> chronomock.Session:
        return chronomock.session(sys.executable, args=f'"{self.waiter}" "{self.stop}"', program=self.program,
                                  at="2030-01-01T00:00:00", zone="+00:00", mode="frozen", **parameters)

    def test_a_session_answers_its_commands_and_ends_with_its_result(self):
        with self.waiting() as session:
            self.assertEqual(session.state()["fake"]["wall"], "2030-01-01T00:00:00")
            session.jump("2031-06-15T12:00:00")
            self.assertEqual(session.state()["fake"]["wall"], "2031-06-15T12:00:00")
            session.jump("+1d")
            self.assertEqual(session.state()["fake"]["wall"], "2031-06-16T12:00:00")
            session.set_speed(1440)
            self.assertEqual(session.state()["multiplier"], 1440)
            for refused, key in [(lambda: session.set_speed(-5), "time.bad_multiplier"), (lambda: session.jump("soon"), "moment.invalid")]:
                with self.assertRaises(chronomock.ChronomockError) as caught:
                    refused()
                self.assertEqual((caught.exception.key, caught.exception.result), (key, None))
            self.assertEqual(session.state()["multiplier"], 1440, "a refused command cost the session nothing")
            self.assertIsNone(session.result)
        result = session.result
        self.assertIn(result.exit_code, VERDICTS, result)
        self.assertIn(result.verdict, ("works", "partial"))
        self.assertIn("session.left_running", result.warning_keys, "the session ended with the application running")
        self.assertIsNone(result.target_exit_code)
        self.assertEqual(result.events[-1]["type"], "ended")
        self.assertTrue(result.coverage)
        self.assertIs(session.end(), result, "end gives the same result again")
        with self.assertRaises(chronomock.ChronomockError) as caught:
            session.jump("+1d")
        self.assertEqual(caught.exception.key, "run.ended")

    def test_a_session_that_does_not_start_raises_its_key_with_the_words_of_the_program(self):
        for parameters, key, code, said in [
            ({"mode": "fast"}, "run.not_started", 1, "mode must be flow, frozen, or xN"),
            ({"target": REPO / "no-such-folder" / "app.exe"}, "target.launch_failed", 2, "CreateProcessW failed"),
        ]:
            target = parameters.pop("target", sys.executable)
            with self.assertRaises(chronomock.ChronomockError, msg=key) as caught:
                chronomock.session(target, program=self.program, **parameters)
            error = caught.exception
            self.assertEqual((error.key, error.result.exit_code), (key, code))
            self.assertIn(said, str(error))
            for usage in ("usage:", "--dry-run prints"):
                self.assertNotIn(usage, str(error), "the usage the program prints under a refusal")

    def test_an_application_that_ends_ends_the_session_and_its_exit_code_is_in_the_result(self):
        class Stopped(Exception):
            pass

        with self.assertRaises(Stopped):
            with chronomock.session(sys.executable, args='-c "raise SystemExit(3)"', program=self.program) as session:
                raise Stopped
        self.assertIsNotNone(session.result, "the block that raised still ended the session")
        result = chronomock.session(sys.executable, args='-c "raise SystemExit(3)"', program=self.program).end()
        self.assertEqual(result.target_exit_code, 3, result)
        self.assertIn(result.exit_code, VERDICTS, result)

    def test_a_session_nobody_ended_ends_when_python_lets_it_go(self):
        session = self.waiting()
        process = session._process
        del session
        gc.collect()
        deadline = time.monotonic() + 15
        while process.poll() is None and time.monotonic() < deadline:
            time.sleep(0.1)
        self.assertIn(process.poll(), VERDICTS, "the program did not end the session it was left with")


if __name__ == "__main__":
    unittest.main()
