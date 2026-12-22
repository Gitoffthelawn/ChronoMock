# This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
# MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

"""What the package is made of: Python and its own files alone, the library's licence, and exactly the
fields the library reads."""

from __future__ import annotations

import ast
import inspect
import re
import unittest

from helpers import PACKAGE, REPO

import chronomock
from chronomock._questions import Questions

SOURCE = PACKAGE / "src" / "chronomock"

# What the package takes from Python. A list and not any module of the standard library, because the network
# clients are there too (http.client, ftplib, smtplib, asyncio), and the package never opens a connection.
FROM_PYTHON = {"__future__", "ctypes", "dataclasses", "datetime", "importlib", "json", "os", "pathlib", "re",
               "subprocess", "sys", "threading", "time", "typing", "weakref"}


def imported(code: str) -> list[str]:
    """The top module of everything `code` imports, "." for a module of the package itself."""
    names: list[str] = []
    for node in ast.walk(ast.parse(code)):
        if isinstance(node, ast.Import):
            names += [a.name.split(".")[0] for a in node.names]
        elif isinstance(node, ast.ImportFrom):
            names.append("." if node.level > 0 else str(node.module).split(".")[0])
    return names


class Package(unittest.TestCase):
    def test_the_package_needs_nothing_but_python_and_reads_no_environment(self):
        read = 0
        for path in sorted(SOURCE.glob("*.py")):
            text = path.read_text(encoding="utf-8")
            names = imported(text)
            read += len(names)
            self.assertEqual([n for n in names if n not in FROM_PYTHON | {"."}], [], f"{path.name} imports")
            reach = re.search(r"os\.environ|getenv|urllib|socket|http\.client|os\.system|os\.startfile|os\.spawn|"
                              r"os\.exec|shell=True", text)
            self.assertIsNone(reach, f"{path.name} reaches past the package: {reach and reach.group()}")
        self.assertGreaterEqual(read, 20, f"only {read} imports were read")
        # What the reading is for: each of these opens a connection, and none is on the list.
        for other in ("import ftplib", "import http.client as h", "from asyncio import open_connection", "import json, smtplib"):
            self.assertNotEqual([n for n in imported(other) if n not in FROM_PYTHON], [], other)

    def test_only_a_session_starts_a_program_and_only_the_one_it_runs(self):
        # A session runs the Chrono Mock program, from the program package or the path it is given, and
        # nothing else in the package starts a process or imports a module by name.
        for path in sorted(SOURCE.glob("*.py")):
            text = path.read_text(encoding="utf-8")
            if path.name == "_session.py":
                self.assertEqual(self.starts(text), 1, "a session starts the program, once")
                self.assertEqual(re.findall(r"importlib\.import_module\(([^)]*)\)", text), ['"chronomock_win32_x64"'])
            else:
                self.assertNotRegex(text, r"subprocess|importlib", f"{path.name} starts a process or imports by name")
        # The count is read from the code, not its text, so a process started another way is counted too.
        for other in ("subprocess.run(['x'])", "from subprocess import Popen", "import subprocess as sp",
                      "subprocess.Popen(['x'])\nsubprocess.Popen(['y'])"):
            with self.assertRaises(AssertionError, msg=other):
                self.assertEqual(self.starts(f"import subprocess\nsubprocess.Popen(['p'])\n{other}\n"), 1)

    def starts(self, code: str) -> int:
        """How many processes the code starts: subprocess.Popen calls, after checking that subprocess is
        imported whole and that nothing else of it is used but the pipes and the timeout to wait with."""
        tree = ast.parse(code)
        imports = [n for n in ast.walk(tree) if isinstance(n, (ast.Import, ast.ImportFrom))
                   and any(a.name.split(".")[0] == "subprocess" for a in n.names) or
                   isinstance(n, ast.ImportFrom) and n.module == "subprocess"]
        self.assertTrue(all(isinstance(n, ast.Import) and [(a.name, a.asname) for a in n.names] == [("subprocess", None)]
                            for n in imports), "subprocess is imported whole, under its own name")
        used = {n.attr for n in ast.walk(tree)
                if isinstance(n, ast.Attribute) and isinstance(n.value, ast.Name) and n.value.id == "subprocess"}
        self.assertLessEqual(used, {"Popen", "PIPE", "TimeoutExpired"}, "subprocess is used only to start the program")
        return sum(1 for n in ast.walk(tree) if isinstance(n, ast.Call) and isinstance(n.func, ast.Attribute)
                   and n.func.attr == "Popen" and isinstance(n.func.value, ast.Name) and n.func.value.id == "subprocess")

    def test_the_package_carries_the_licence_of_the_library_it_is_built_from(self):
        self.assertEqual((PACKAGE / "LICENSE").read_bytes(), (REPO / "crates" / "dates" / "LICENSE").read_bytes())
        self.assertIn('license = "MPL-2.0"', (PACKAGE / "pyproject.toml").read_text(encoding="utf-8"))

    def test_each_question_takes_exactly_the_fields_the_library_reads(self):
        request = (REPO / "crates" / "dates" / "src" / "request.rs").read_text(encoding="utf-8")
        for question, dto in [(Questions.calc, "CalcDto"), (Questions.analyze, "AnalyzeDto")]:
            body = re.search(r"struct " + dto + r" \{(.*?)\n\}", request, re.S)
            self.assertIsNotNone(body, f"request.rs has no struct {dto}")
            fields = sorted(re.findall(r"^\s+(\w+): ", body.group(1), re.M))
            self.assertGreaterEqual(len(fields), 4, f"only {fields} were read from {dto}")
            parameters = sorted(p.name for p in inspect.signature(question).parameters.values()
                                if p.kind is inspect.Parameter.KEYWORD_ONLY)
            self.assertEqual(parameters, fields, question.__name__)

    def test_the_package_exports_the_four_questions_the_session_and_the_error(self):
        self.assertEqual(sorted(chronomock.__all__), ["ChronomockError", "Session", "SessionResult", "analyze", "calc",
                                                      "calendars", "presets", "session"])
        for name in chronomock.__all__:
            self.assertTrue(hasattr(chronomock, name), name)


if __name__ == "__main__":
    unittest.main()
