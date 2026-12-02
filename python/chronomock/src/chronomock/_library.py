# This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
# MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

"""The date library: the native build of its C interface (crates/dates-ffi), loaded through ctypes."""

from __future__ import annotations

import ctypes
import sys
import threading
from pathlib import Path

from ._error import unanswered

# The file name each system gives the library cargo builds from the crate chronomock-ffi.
FILE_NAMES = {"win32": "chronomock_ffi.dll", "darwin": "libchronomock_ffi.dylib"}

# The functions of the C interface this package calls.
FUNCTIONS = ("chronomock_call", "chronomock_free")


def file_name(platform: str = sys.platform) -> str:
    """The name of the library's file on a system, as `sys.platform` names the system."""
    return FILE_NAMES.get(platform, "libchronomock_ffi.so")


class Library:
    """The library in one file, loaded on the first call, so importing the package costs nothing until
    it is used. The library keeps no state between calls, so threads may call it at once."""

    def __init__(self, path: Path) -> None:
        self._path = Path(path)
        self._lock = threading.Lock()
        self._library: ctypes.CDLL | None = None

    def call(self, request: str) -> str:
        """The library's answer to `request`, a JSON text, as a JSON text. A refusal of the request
        comes back as its document, and a failure of the library raises `ChronomockError`."""
        library = self._library or self._load()
        data = request.encode("utf-8")
        answer = library.chronomock_call(data, len(data))
        if answer is None:
            raise unanswered("gave no answer to this request")
        try:
            # The answer ends at its one zero byte - JSON never holds a raw one.
            text = ctypes.string_at(answer)
        finally:
            library.chronomock_free(answer)
        try:
            return text.decode("utf-8")
        except UnicodeDecodeError as err:
            raise unanswered("answered in bytes that are not UTF-8") from err

    def _load(self) -> ctypes.CDLL:
        with self._lock:
            if self._library is None:
                self._library = bind(self._path)
            return self._library


def bind(path: Path) -> ctypes.CDLL:
    """The library in the file at `path`, with the C types of the functions this package calls. A file
    that is missing, damaged or another library is said in words with the way out, and the error of the
    system is kept as the cause, which Python prints with the error.

    The answer is read as `c_void_p`, not `c_char_p`: ctypes would copy a `c_char_p` into bytes and drop
    the pointer, and the pointer is what goes back to `chronomock_free`.
    """
    if not path.is_file():
        raise RuntimeError(
            f"chronomock cannot find {path}, the date library that comes with the package. "
            "Install the package again."
        )
    try:
        library = ctypes.CDLL(str(path))
    except OSError as err:
        raise RuntimeError(
            f"{path}, the date library that comes with chronomock, cannot be loaded - it is damaged or "
            "built for another system. Install the package again with this Python."
        ) from err
    missing = [name for name in FUNCTIONS if not hasattr(library, name)]
    if missing:
        raise RuntimeError(
            f"{path} is not the date library this version of chronomock was built with - it has no "
            f"{', '.join(missing)}. Install the package again."
        )
    library.chronomock_call.argtypes = [ctypes.c_char_p, ctypes.c_size_t]
    library.chronomock_call.restype = ctypes.c_void_p
    library.chronomock_free.argtypes = [ctypes.c_void_p]
    library.chronomock_free.restype = None
    return library
