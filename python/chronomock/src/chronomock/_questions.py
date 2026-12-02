# This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
# MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

"""The four questions the library answers.

A question takes the fields of the library's JSON request as keyword arguments, named as the library
names them, and gives the library's document. The library has no clock and no zone, so a question that
computes fills `now` and `zone` from this machine unless it is given them.
"""

from __future__ import annotations

import json
import re
import time
from datetime import datetime, timezone
from typing import Any, Callable

from ._error import ChronomockError
from ._library import Library

# The shape of a refusal (chronomock.error/1 in crates/dates/src/request.rs).
ERROR_SCHEMA = "chronomock.error/1"

# The text the library reads as now (read_now in crates/dates/src/request.rs): a UTC time whose year
# may be signed and of any length, whose fields may be one digit, with a T or a space before the time
# and a fraction of a second the library drops. Digits are ASCII only, as the library reads them.
NOW_TEXT = re.compile(r"(-?[0-9]+)-([0-9]+)-([0-9]+)[T ]([0-9]+):([0-9]+):([0-9]+)(?:\.[0-9]+)?Z")

# A field of now longer than this is far past every band the library reads, so it refuses now, and
# Python refuses to read a number of thousands of digits.
FIELD_DIGITS = 18

# 400 years of the Gregorian calendar: the same dates fall on the same weekdays after it, so the rules
# of a zone that name a weekday ("the last Sunday of March") fall on the same dates as well.
CYCLE_SECONDS = 146097 * 86400

# The moments every system reports local time at, from 1970 to the end of 2999. Python on Windows
# reports none before 1970 up to 3.14 and none after the year 3000 up to 3.14 (3.15 reports 1601 to
# 30828), measured 2026-12-02 on Windows 11.
REPORTED_FROM = 0
REPORTED_UNTIL = 32503680000


def utc_now() -> datetime:
    """The machine's clock."""
    return datetime.now(timezone.utc)


class Questions:
    """The four questions, asked of `library`. `clock` is the machine's clock, a parameter so the tests
    can stop it."""

    def __init__(self, library: Library, clock: Callable[[], datetime] = utc_now) -> None:
        self._library = library
        self._clock = clock

    def calc(
        self,
        *,
        now: datetime | str | None = None,
        zone: str | None = None,
        base: str | None = None,
        base_utc: str | None = None,
        steps: list[dict[str, str]] | None = None,
        preset: str | None = None,
        params: dict[str, str] | None = None,
        calendar: str | None = None,
        format: str | None = None,
    ) -> dict[str, Any]:
        """A moment: from `base` (local, in `zone`) or `base_utc`, or today without either, moved by
        `steps`, or from `preset` with `params`. Gives the `chronomock.calc/1` document."""
        return self._ask(self._with_present("calc", now, zone, base=base, base_utc=base_utc, steps=steps,
                                            preset=preset, params=params, calendar=calendar, format=format))

    def analyze(
        self,
        *,
        date: str,
        now: datetime | str | None = None,
        zone: str | None = None,
        calendar: str | None = None,
    ) -> dict[str, Any]:
        """What a written date means: every way it reads, and what is special about it. Gives the
        `chronomock.calc/1` document."""
        return self._ask(self._with_present("analyze", now, zone, date=date, calendar=calendar))

    def presets(self) -> dict[str, Any]:
        """The ready test dates built into the library, as the `chronomock.presets/1` document."""
        return self._ask({"op": "presets"})

    def calendars(self) -> dict[str, Any]:
        """The holiday calendars built into the library, as the `chronomock.calendars/1` document."""
        return self._ask({"op": "calendars"})

    def _ask(self, request: dict[str, Any]) -> dict[str, Any]:
        # json.dumps writes everything outside ASCII as an escape, so no text reaches the library in
        # bytes it cannot read, a lone surrogate included - the library refuses that escape in words.
        document = json.loads(self._library.call(json.dumps(request)))
        if document.get("schema") == ERROR_SCHEMA:
            raise ChronomockError(document["key"], document["message"])
        return document

    def _with_present(self, op: str, now: Any, zone: Any, **fields: Any) -> dict[str, Any]:
        """The library's request for `op`: the fields given, and the present moment and zone. A field
        left as None is left out, which is how the library reads a field not given."""
        present = self._clock() if now is None else now
        request = {"op": op, "now": now_text(present), "zone": zone_at(present, self._clock) if zone is None else zone}
        request.update((name, value) for name, value in fields.items() if value is not None)
        return request


def now_text(now: Any) -> str:
    """A datetime as the UTC text the library reads, and a text as given, for the library to read or
    refuse."""
    if isinstance(now, str):
        return now
    if not isinstance(now, datetime):
        raise TypeError(f"now is a datetime or a UTC text like 2026-12-01T09:30:00Z, and was given a {type(now).__name__}")
    micros = utc_micros(now)
    seconds, micro = divmod(micros, 1_000_000)
    days, second = divmod(seconds, 86400)
    year, month, day = civil_from_days(days)
    hour, rest = divmod(second, 3600)
    return f"{year:04d}-{month:02d}-{day:02d}T{hour:02d}:{rest // 60:02d}:{rest % 60:02d}.{micro:06d}Z"


def utc_micros(at: datetime) -> int:
    """The microseconds from 1970 to an aware datetime, in whole numbers. Counted here rather than by
    `astimezone`, which fails for a moment whose UTC date is outside the years 1 to 9999 - 0001-01-01
    00:30 at +01:00 is in the year 0 in UTC, and the library reads that year."""
    offset = at.utcoffset()
    if offset is None:
        raise TypeError(
            "now is a datetime without a zone, so it names no one moment - give an aware datetime, such as "
            "datetime.now(timezone.utc), or a UTC text"
        )
    local = (days_from_civil(at.year, at.month, at.day) * 86400 + at.hour * 3600 + at.minute * 60 + at.second)
    return local * 1_000_000 + at.microsecond - (offset.days * 86400 + offset.seconds) * 1_000_000 - offset.microseconds


def zone_at(now: Any, clock: Callable[[], datetime]) -> str:
    """This machine's offset from UTC at the moment now names, as +HH:MM: the zone the machine was in
    then, so a request for a summer moment is read in summer time. When now names no moment the library
    can read, the offset at the clock's moment is taken, and the library refuses now. Before time zones
    were standard an offset can hold seconds (a local mean time), which +HH:MM cannot say, so it is
    rounded to the minute, a half minute towards the west, as the npm package rounds it."""
    at = instant_of(now)
    if at is None:
        at = utc_micros(clock()) // 1_000_000
    east = -((30 - offset_at(at)) // 60)
    minutes = abs(east)
    return f"{'-' if east < 0 else '+'}{minutes // 60:02d}:{minutes % 60:02d}"


def instant_of(now: Any) -> int | None:
    """The seconds from 1970 to the moment now names, read field by field the way the library reads it,
    or None for text of another shape, which the library refuses. Python's own parsers are not asked:
    they read no year outside 1 to 9999, which the library reads."""
    if isinstance(now, datetime):
        return utc_micros(now) // 1_000_000
    found = NOW_TEXT.fullmatch(now) if isinstance(now, str) else None
    if found is None or any(len(field) > FIELD_DIGITS for field in found.groups()):
        return None
    year, month, day, hour, minute, second = (int(field) for field in found.groups())
    return days_from_civil(year, month, day) * 86400 + hour * 3600 + minute * 60 + second


def offset_at(seconds: int) -> int:
    """The seconds east of UTC this machine's zone is at a moment. A moment the system cannot report is
    moved by whole 400-year cycles into the years it reports, where the same rules fall on the same
    dates - the machine's zone as far as it knows it."""
    try:
        return local_offset(seconds)
    except (OverflowError, OSError, ValueError):
        if REPORTED_FROM <= seconds < REPORTED_UNTIL:
            raise
    if seconds < REPORTED_FROM:
        seconds += ((REPORTED_FROM - seconds) // CYCLE_SECONDS + 1) * CYCLE_SECONDS
    else:
        seconds -= ((seconds - REPORTED_UNTIL) // CYCLE_SECONDS + 1) * CYCLE_SECONDS
    return local_offset(seconds)


def local_offset(seconds: int) -> int:
    """The seconds east of UTC the local time at a moment is: its fields read as UTC, less the moment.
    The system's own `tm_gmtoff` is not asked - Python on Windows gives a wrong one from 2038-01-19 on
    (3600 - 2^32 for +01:00 in 2100), while the fields beside it are right (3.14 and 3.15, measured
    2026-12-02). Nor is `calendar.timegm`, which reads no year outside 1 to 9999, where Linux and macOS
    still report local time."""
    local = time.localtime(seconds)
    days = days_from_civil(local.tm_year, local.tm_mon, local.tm_mday)
    return days * 86400 + local.tm_hour * 3600 + local.tm_min * 60 + local.tm_sec - seconds


def days_from_civil(year: int, month: int, day: int) -> int:
    """The days from 1970-01-01 to a date of the proleptic Gregorian calendar, any year
    (days_from_civil in crates/dates)."""
    year -= month <= 2
    era = year // 400
    of_era = year - era * 400
    of_year = (153 * (month + (-3 if month > 2 else 9)) + 2) // 5 + day - 1
    of_cycle = of_era * 365 + of_era // 4 - of_era // 100 + of_year
    return era * 146097 + of_cycle - 719468


def civil_from_days(days: int) -> tuple[int, int, int]:
    """The date `days` after 1970-01-01, any year (civil_from_days in crates/dates)."""
    days += 719468
    era = days // 146097
    of_cycle = days - era * 146097
    of_era = (of_cycle - of_cycle // 1460 + of_cycle // 36524 - of_cycle // 146096) // 365
    of_year = of_cycle - (365 * of_era + of_era // 4 - of_era // 100)
    shifted = (5 * of_year + 2) // 153
    day = of_year - (153 * shifted + 2) // 5 + 1
    month = shifted + (3 if shifted < 10 else -9)
    return of_era + era * 400 + (month <= 2), month, day
