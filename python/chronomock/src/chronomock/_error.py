# This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
# MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

"""The error a refused request raises."""

from __future__ import annotations

# Where a failure of the library itself is reported.
ISSUES = "https://github.com/donislawdev/ChronoMock/issues"


class ChronomockError(Exception):
    """A request the library refused, with the key a program can match on and the library's own sentence
    as the message.

    The keys are the ones the Chrono Mock command line ends its refusals with: `request.invalid` for a
    request that cannot be read, a `calc.*` key for a value the calculator cannot use, and
    `request.unanswered` for a failure of the library, which is a bug.
    """

    def __init__(self, key: str, message: str) -> None:
        super().__init__(message)
        self.key = key
        self.message = message


def unanswered(what: str) -> ChronomockError:
    """The library failing to answer at all - never something a request can cause, so the sentence says
    where to report it."""
    return ChronomockError(
        "request.unanswered", f"chronomock {what} - this is a bug in chronomock, please report it at {ISSUES}"
    )
