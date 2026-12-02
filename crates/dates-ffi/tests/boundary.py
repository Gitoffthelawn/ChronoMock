# This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
# MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

"""The C interface of crates/dates-ffi seen from Python, the way the PyPI package loads it: the native
build of the crate, through ctypes. The Rust tests of the crate call the same functions from inside, and
this file asks what only the other side can see - the symbols the library exports, the types ctypes
passes, and the bytes as Python writes and reads them.

    cargo build -p chronomock-ffi
    python crates/dates-ffi/tests/boundary.py

CHRONOMOCK_LIB_DIR names another folder holding the build (target/debug by default).
"""

import ctypes
import json
import os
import sys
import unittest
from pathlib import Path

# The file name each system gives a library cargo builds from a crate named chronomock_ffi.
FILE_NAMES = {"win32": "chronomock_ffi.dll", "darwin": "libchronomock_ffi.dylib"}


def library_path():
    """The native build of the crate under test."""
    default = Path(__file__).resolve().parents[3] / "target" / "debug"
    # Resolved, so a folder named relative to the current one is loaded from there and not looked up
    # elsewhere by the system's library search.
    folder = Path(os.environ.get("CHRONOMOCK_LIB_DIR") or default).resolve()
    return folder / FILE_NAMES.get(sys.platform, "libchronomock_ffi.so")


def load():
    """The library, with the C types of its four functions.

    The answer is read as `c_void_p`, not `c_char_p`: ctypes would copy a `c_char_p` into bytes and drop
    the pointer, and the pointer is what goes back to `chronomock_free`.
    """
    library = ctypes.CDLL(str(library_path()))
    library.chronomock_call.argtypes = [ctypes.c_char_p, ctypes.c_size_t]
    library.chronomock_call.restype = ctypes.c_void_p
    library.chronomock_free.argtypes = [ctypes.c_void_p]
    library.chronomock_free.restype = None
    library.chronomock_alloc.argtypes = [ctypes.c_size_t]
    library.chronomock_alloc.restype = ctypes.c_void_p
    library.chronomock_dealloc.argtypes = [ctypes.c_void_p, ctypes.c_size_t]
    library.chronomock_dealloc.restype = None
    return library


LIBRARY = load()
NOW = {"now": "2026-12-01T09:30:00Z", "zone": "+01:00"}


def call(data, length=None):
    """The answer to `data` (bytes, or None for a null pointer), or None when the library gave none."""
    answer = LIBRARY.chronomock_call(data, len(data) if length is None else length)
    if answer is None:
        return None
    try:
        return ctypes.string_at(answer).decode("utf-8")
    finally:
        LIBRARY.chronomock_free(answer)


def ask(request):
    """A request as Python writes it - `json.dumps` escapes everything outside ASCII - and its answer."""
    return json.loads(call(json.dumps(request).encode("utf-8")))


class Boundary(unittest.TestCase):
    def test_a_question_gets_its_document(self):
        moment = ask({"op": "calc", **NOW, "base": "2026-01-31T00:00:00", "steps": [{"shift": "+1month"}]})
        self.assertEqual(moment["schema"], "chronomock.calc/1")
        self.assertEqual(moment["moment"]["iso"], "2026-02-28T00:00:00")
        calendars = ask({"op": "calendars"})
        self.assertEqual(calendars["schema"], "chronomock.calendars/1")
        self.assertIsNone(calendars["dir"])

    def test_a_refusal_is_a_document_with_its_key(self):
        self.assertEqual(ask({"op": "calc", **NOW, "steps": [{"shift": "+3bd"}]})["key"], "calc.needs_calendar")
        self.assertEqual(ask({"op": "fly"})["key"], "request.invalid")

    def test_text_outside_ascii_goes_in_raw_and_comes_back_as_written(self):
        request = json.dumps({"op": "calc", **NOW, "calendar": "żółw"}, ensure_ascii=False).encode("utf-8")
        self.assertIn("'żółw'", json.loads(call(request))["message"])

    def test_the_length_ends_the_request_not_a_zero_byte(self):
        refusal = json.loads(call(b'{"op": "calendars"}\x00 and more'))
        self.assertEqual(refusal["schema"], "chronomock.error/1", "the request ended at the zero byte")
        self.assertEqual(refusal["key"], "request.invalid")

    def test_a_zero_the_request_writes_comes_back_escaped(self):
        moment = ask({"op": "calc", **NOW, "base": "2026-01-31T00:00:00", "format": "dd\x00MM"})
        self.assertEqual(moment["schema"], "chronomock.calc/1")
        self.assertIn("31\\u000001", json.dumps(moment))

    def test_a_request_over_the_bound_is_refused(self):
        refusal = ask({"op": "presets", "pad": "x" * (1024 * 1024)})
        self.assertEqual(refusal["key"], "request.invalid")
        self.assertIn("bytes", refusal["message"])

    def test_bytes_that_are_not_utf8_get_no_answer(self):
        self.assertIsNone(call(b"{\xff}"))

    def test_a_null_request_is_empty_only_when_it_has_no_length(self):
        self.assertEqual(json.loads(call(None, 0))["key"], "request.invalid")
        self.assertIsNone(call(None, 5))
        LIBRARY.chronomock_free(None)

    def test_room_is_given_zeroed_and_taken_back(self):
        request = json.dumps({"op": "calendars"}).encode("utf-8")
        room = LIBRARY.chronomock_alloc(len(request))
        self.assertIsNotNone(room)
        self.assertEqual(ctypes.string_at(room, len(request)), bytes(len(request)))
        ctypes.memmove(room, request, len(request))
        answer = LIBRARY.chronomock_call(ctypes.cast(room, ctypes.c_char_p), len(request))
        try:
            self.assertEqual(json.loads(ctypes.string_at(answer))["schema"], "chronomock.calendars/1")
        finally:
            LIBRARY.chronomock_free(answer)
            LIBRARY.chronomock_dealloc(room, len(request))
        nothing = LIBRARY.chronomock_alloc(0)
        self.assertIsNotNone(nothing, "zero bytes came back as null, which means no memory")
        LIBRARY.chronomock_dealloc(nothing, 0)


if __name__ == "__main__":
    unittest.main()
