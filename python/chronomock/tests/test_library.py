# This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
# MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

"""The date library as the package loads it: on the first call, and named in words when it cannot be."""

from __future__ import annotations

import _ctypes
import ctypes
import json
import shutil
import tempfile
import threading
import unittest
from pathlib import Path

from helpers import NOW, library_path

from chronomock import ChronomockError
from chronomock._library import FUNCTIONS, Library, file_name


class Loading(unittest.TestCase):
    def setUp(self):
        self.dir = Path(tempfile.mkdtemp(prefix="chronomock-python-test-"))
        self.addCleanup(shutil.rmtree, self.dir, ignore_errors=True)

    def test_the_library_is_loaded_on_the_first_call_and_a_missing_one_is_named_with_the_way_out(self):
        missing = self.dir / file_name()
        library = Library(missing)  # nothing is read yet
        with self.assertRaises(RuntimeError) as caught:
            library.call('{"op": "presets"}')
        self.assertEqual(str(caught.exception), f"chronomock cannot find {missing}, the date library that comes "
                                                "with the package. Install the package again.")

    def test_a_damaged_library_and_a_library_of_something_else_are_each_named(self):
        damaged = self.dir / file_name()
        damaged.write_bytes(b"not a library at all")
        with self.assertRaises(RuntimeError) as caught:
            Library(damaged).call('{"op": "presets"}')
        self.assertEqual(str(caught.exception), f"{damaged}, the date library that comes with chronomock, cannot be "
                                                "loaded - it is damaged or built for another system. Install the "
                                                "package again with this Python.")
        self.assertIsInstance(caught.exception.__cause__, OSError)
        # A real native library that is another one: the module ctypes itself is built as.
        other = Path(_ctypes.__file__)
        with self.assertRaises(RuntimeError) as caught:
            Library(other).call('{"op": "presets"}')
        self.assertEqual(str(caught.exception), f"{other} is not the date library this version of chronomock was "
                                                "built with - it has no chronomock_call, chronomock_free. Install "
                                                "the package again.")

    def test_the_library_under_test_exports_the_functions_the_package_calls(self):
        library = ctypes.CDLL(str(library_path()))
        for name in FUNCTIONS:
            self.assertTrue(hasattr(library, name), name)


class Calls(unittest.TestCase):
    def test_no_answer_is_a_bug_to_report(self):
        class Silent:
            def chronomock_call(self, data, length):
                return None

        library = Library(library_path())
        library._library = Silent()
        with self.assertRaises(ChronomockError) as caught:
            library.call('{"op": "presets"}')
        self.assertEqual(caught.exception.key, "request.unanswered")
        self.assertRegex(str(caught.exception), r"^chronomock gave no answer to this request - this is a bug in "
                                                 r"chronomock, please report it at https://github\.com/")

    def test_threads_may_ask_at_once_and_each_gets_its_own_answer(self):
        library = Library(library_path())
        answers = {}

        def ask(day):
            request = {"op": "calc", **NOW, "base": f"2026-03-{day:02d}T00:00:00"}
            answers[day] = [json.loads(library.call(json.dumps(request)))["moment"]["iso"] for _ in range(50)]

        threads = [threading.Thread(target=ask, args=(day,)) for day in range(1, 21)]
        for thread in threads:
            thread.start()
        for thread in threads:
            thread.join()
        self.assertEqual(len(answers), 20)
        for day, isos in answers.items():
            self.assertEqual(set(isos), {f"2026-03-{day:02d}T00:00:00"}, day)


if __name__ == "__main__":
    unittest.main()
