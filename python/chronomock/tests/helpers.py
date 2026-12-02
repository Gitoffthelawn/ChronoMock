# This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
# MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

"""What the tests of the package share: the package from its sources, and the date library they run on.

    cargo build -p chronomock-ffi
    python -m unittest discover -s python/chronomock/tests -t python/chronomock/tests

CHRONOMOCK_LIB_DIR names another folder holding the build (target/debug by default), as it does for
crates/dates-ffi/tests/boundary.py.
"""

from __future__ import annotations

import json
import os
import sys
from pathlib import Path

PACKAGE = Path(__file__).resolve().parents[1]
REPO = PACKAGE.parents[1]
sys.path.insert(0, str(PACKAGE / "src"))

from chronomock._library import Library, file_name  # noqa: E402
from chronomock._questions import Questions  # noqa: E402

# A present moment and zone given in full, so an answer is the same on every day and every machine.
NOW = {"now": "2026-12-01T09:30:00Z", "zone": "+01:00"}


def library_path() -> Path:
    """The native build of the date library the tests run on. Its absence is a failure, not a skip - a
    suite that skips without a library is green while testing nothing."""
    folder = Path(os.environ.get("CHRONOMOCK_LIB_DIR") or REPO / "target" / "debug").resolve()
    path = folder / file_name()
    if not path.is_file():
        raise RuntimeError(f"No date library at {path}. Build one from the repository root with "
                           "cargo build -p chronomock-ffi, or set CHRONOMOCK_LIB_DIR.")
    return path


def ask(clock=None) -> Questions:
    """The four questions, asked of a fresh library, with the machine's clock or `clock`."""
    library = Library(library_path())
    return Questions(library) if clock is None else Questions(library, clock)


def raw(request: dict) -> str:
    """The library's own answer to a request, as text, for comparing with what the package makes of it."""
    return Library(library_path()).call(json.dumps(request))
