# This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
# MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

"""Date arithmetic, a date calculator and holiday calendars for testing software that depends on dates.

    import chronomock

    moment = chronomock.calc(base="2026-12-23T00:00:00", steps=[{"shift": "+2bd"}], calendar="pl")
    moment["moment"]["iso"]   # '2026-12-29T00:00:00'

Each question takes the fields of the library's JSON request as keyword arguments and gives the
library's document as a dict. A refused request raises `ChronomockError` with the key of the refusal.

On Windows, a session starts an application on another clock and steers it, through the Chrono Mock
program that the package chronomock-win32-x64 carries:

    with chronomock.session("C:/app/app.exe", at="2038-01-19T03:14:07", zone="+02:00", mode="frozen") as s:
        s.jump("+1d")
        s.state()["fake"]["wall"]   # '2038-01-20T03:14:07'
        s.set_speed(60)             # from now on a minute passes every second
    s.result.verdict                # 'works'
"""

from __future__ import annotations

from pathlib import Path

from ._error import ChronomockError
from ._library import Library, file_name
from ._questions import Questions
from ._session import Session, SessionResult, session

# The date library, built natively from crates/dates-ffi, which the wheel places beside this file. It
# is loaded on the first question, not when the package is imported.
_ask = Questions(Library(Path(__file__).with_name(file_name())))

calc = _ask.calc
analyze = _ask.analyze
presets = _ask.presets
calendars = _ask.calendars

__all__ = ["ChronomockError", "Session", "SessionResult", "analyze", "calc", "calendars", "presets", "session"]
