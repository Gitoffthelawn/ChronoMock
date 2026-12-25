# This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
# MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

"""The four questions, the present moment and zone the package fills in, and the refusals."""

from __future__ import annotations

import json
import os
import time
import unittest
from datetime import date, datetime, timedelta, timezone
from unittest import mock

from helpers import NOW, REPO, ask, raw

from chronomock import ChronomockError
from chronomock import _questions
from chronomock._questions import zone_at

QUESTIONS = ask()


class Answers(unittest.TestCase):
    def test_calc_answers_with_the_library_s_own_document_untouched(self):
        fields = {**NOW, "base": "2026-12-23T00:00:00", "steps": [{"shift": "+3bd"}], "calendar": "pl",
                  "format": "dd.MM.yyyy"}
        moment = QUESTIONS.calc(**fields)
        # 24, 25 and 26 December are holidays in Poland and the 27th is a Sunday.
        self.assertEqual(moment["moment"]["iso"], "2026-12-30T00:00:00")
        self.assertEqual(moment["moment"]["custom_format"], "30.12.2026")
        self.assertEqual(moment, json.loads(raw({"op": "calc", **fields})))

    def test_analyze_answers_with_every_reading_of_the_date(self):
        read = QUESTIONS.analyze(**NOW, date="04/08/2008", calendar="us-federal")
        self.assertEqual(read["schema"], "chronomock.calc/1")
        self.assertTrue(read["analysis"]["ambiguous"])
        self.assertEqual([(r["reading"], r["iso"]) for r in read["analysis"]["readings"]],
                         [("us_month_day", "2008-04-08T00:00:00"), ("pl_day_month", "2008-08-04T00:00:00")])
        self.assertEqual(read, json.loads(raw({"op": "analyze", **NOW, "date": "04/08/2008", "calendar": "us-federal"})))

    def test_the_catalogues_are_the_built_in_ones_and_a_preset_from_them_computes(self):
        calendars = QUESTIONS.calendars()
        self.assertIsNone(calendars["dir"])
        self.assertEqual(calendars["refused"], [])
        files = sorted(file.name for file in (REPO / "crates/dates/catalogue/calendars").iterdir())
        self.assertGreaterEqual(len(files), 25)
        self.assertEqual(sorted(c["file"] for c in calendars["calendars"]), files)
        self.assertTrue(all(c["law_as_of"] < c["fresh_until"] for c in calendars["calendars"]))
        presets = QUESTIONS.presets()
        self.assertEqual(presets["schema"], "chronomock.presets/1")
        self.assertIsNone(presets["dir"])
        due = next((p for p in presets["presets"] if p["id"] == "payment-due-business-days"), None)
        self.assertIsNotNone(due, "the catalogue has lost the preset this test computes")
        moment = QUESTIONS.calc(**NOW, preset=due["id"], params={"days": "30bd"}, calendar="pl")
        self.assertEqual(moment["moment"]["preset"]["id"], due["id"])
        self.assertEqual(moment["moment"]["iso"], "2027-01-18T00:00:00")

    def test_a_filetime_is_an_exact_whole_number_at_the_end_of_the_calendar(self):
        # 2650467743990000000 is past 2^53, where a JavaScript number rounds it. A Python int does not.
        moment = QUESTIONS.calc(now="2026-12-01T09:30:00Z", zone="+00:00", base="9999-12-31T23:59:59")
        self.assertEqual(moment["moment"]["formats"]["filetime"], 2650467743990000000)


class Refusals(unittest.TestCase):
    def test_a_refusal_is_raised_with_its_key_and_the_library_s_sentence(self):
        with self.assertRaises(ChronomockError) as caught:
            QUESTIONS.calc(**NOW, steps=[{"shift": "+1d"}, {"shift": "+3bd"}])
        self.assertIsInstance(caught.exception, Exception)
        self.assertEqual(caught.exception.key, "calc.needs_calendar")
        self.assertEqual(str(caught.exception), 'step 2 needs a calendar - name one in "calendar"')
        self.assertEqual(caught.exception.message, str(caught.exception))
        for question, key in [
            (lambda: QUESTIONS.calc(**NOW, steps=[{"fly": "+1d"}]), "request.invalid"),
            (lambda: QUESTIONS.calc(**NOW, calendar="mars"), "calc.calendar_not_found"),
            (lambda: QUESTIONS.calc(**NOW, base="tomorrow"), "calc.bad_argument"),
            (lambda: QUESTIONS.analyze(**NOW, date="not a date"), "calc.analyze_unrecognized"),
        ]:
            with self.subTest(key=key), self.assertRaises(ChronomockError) as caught:
                question()
            self.assertEqual(caught.exception.key, key)

    def test_text_the_library_cannot_read_is_refused_not_replaced(self):
        # A lone surrogate is no character at all. json.dumps writes it as an escape and the library
        # refuses it - an encoder would have refused it with an error of its own, or replaced it.
        with self.assertRaises(ChronomockError) as caught:
            QUESTIONS.analyze(**NOW, date="2026-12-" + chr(0xD800))
        self.assertEqual(caught.exception.key, "request.invalid")
        # Text outside ASCII goes through as written.
        with self.assertRaises(ChronomockError) as caught:
            QUESTIONS.calc(**NOW, calendar="żółw")
        self.assertIn("'żółw'", str(caught.exception))

    def test_a_field_is_named_or_python_refuses_it_before_the_library_sees_it(self):
        with self.assertRaisesRegex(TypeError, "stepz"):
            QUESTIONS.calc(**NOW, stepz=[])
        with self.assertRaisesRegex(TypeError, "date"):
            QUESTIONS.analyze(**NOW)
        with self.assertRaises(TypeError):
            QUESTIONS.calc({"base": "now"})
        with self.assertRaisesRegex(TypeError, "op"):
            QUESTIONS.calc(op="presets")


class Present(unittest.TestCase):
    def test_now_is_an_aware_datetime_or_utc_text_with_the_fraction_of_a_second_dropped(self):
        at = datetime(2026, 12, 1, 10, 30, 0, 987000, tzinfo=timezone(timedelta(hours=1)))
        from_datetime = QUESTIONS.calc(now=at, zone="+00:00", base="now")
        from_text = QUESTIONS.calc(now="2026-12-01T09:30:00Z", zone="+00:00", base="now")
        self.assertEqual(from_datetime["moment"]["iso"], "2026-12-01T09:30:00")
        self.assertEqual(from_datetime, from_text)
        with self.assertRaisesRegex(TypeError, "without a zone"):
            QUESTIONS.calc(now=datetime(2026, 12, 1, 9, 30), zone="+00:00")
        with self.assertRaisesRegex(TypeError, "was given a date"):
            QUESTIONS.calc(now=date(2026, 12, 1), zone="+00:00")
        with self.assertRaises(ChronomockError) as caught:
            QUESTIONS.calc(now="2026-12-01T09:30:00", zone="+00:00")
        self.assertEqual(caught.exception.key, "calc.bad_argument")
        self.assertIn("UTC", str(caught.exception))

    def test_a_datetime_whose_utc_date_is_outside_python_s_years_is_still_written(self):
        # 0001-01-01 00:30 at +01:00 is 0000-12-31 23:30 in UTC, a year datetime cannot hold.
        early = datetime(1, 1, 1, 0, 30, tzinfo=timezone(timedelta(hours=1)))
        self.assertEqual(QUESTIONS.calc(now=early, zone="+00:00", base="now")["moment"]["iso"], "0000-12-31T23:30:00")
        late = datetime(9999, 12, 31, 23, 30, tzinfo=timezone(timedelta(hours=-1)))
        self.assertEqual(QUESTIONS.calc(now=late, zone="+00:00", base="now")["moment"]["iso"], "10000-01-01T00:30:00")

    def test_without_now_the_machine_s_clock_is_read_once_for_each_question(self):
        reads = []

        def clock():
            reads.append(1)
            return datetime(2031, 3, 4, 5, 6, 7, tzinfo=timezone.utc)

        stopped = ask(clock)
        self.assertEqual(stopped.calc(zone="+00:00", base="now")["moment"]["iso"], "2031-03-04T05:06:07")
        self.assertEqual(len(reads), 1)
        # The real clock, through the default the package uses.
        before = int(time.time())
        epoch = QUESTIONS.calc(zone="+00:00", base="now")["moment"]["formats"]["epoch_seconds"]
        self.assertTrue(before <= epoch <= int(time.time()) + 1, f"{epoch} is not now")


@unittest.skipUnless(hasattr(time, "tzset"), "the zone of a running Python changes through time.tzset, which "
                     "Windows has not - the Linux and macOS runs ask these")
class MachineZone(unittest.TestCase):
    def setUp(self):
        kept = os.environ.get("TZ")

        def restore():
            if kept is None:
                os.environ.pop("TZ", None)
            else:
                os.environ["TZ"] = kept
            time.tzset()

        self.addCleanup(restore)

    def in_zone(self, name):
        os.environ["TZ"] = name
        time.tzset()

    def test_without_zone_the_machine_s_offset_at_now_is_taken_in_summer_time_for_a_summer_moment(self):
        for name, now, bias, iso in [
            ("Europe/Warsaw", "2026-12-01T09:30:00Z", -60, "2026-12-01T10:30:00"),
            ("Europe/Warsaw", "2026-07-01T09:30:00Z", -120, "2026-07-01T11:30:00"),
            ("Asia/Kathmandu", "2026-12-01T09:30:00Z", -345, "2026-12-01T15:15:00"),
            ("America/St_Johns", "2026-12-01T09:30:00Z", 210, "2026-12-01T06:00:00"),
            ("UTC", "2026-12-01T09:30:00Z", 0, "2026-12-01T09:30:00"),
        ]:
            self.in_zone(name)
            moment = QUESTIONS.calc(now=now, base="now")["moment"]
            self.assertEqual((moment["zone_bias_min"], moment["iso"]), (bias, iso), f"{name} at {now}")

    def test_without_zone_the_offset_is_taken_at_the_moment_the_library_reads_however_now_is_written(self):
        self.in_zone("Europe/Warsaw")
        # The clock stands in winter, so an offset taken at the clock's moment instead of at now's shows.
        winter = datetime(2026, 12, 1, tzinfo=timezone.utc)
        stopped = ask(lambda: winter)
        winter_bias = stopped.calc(base="now")["moment"]["zone_bias_min"]

        def epoch(fields):
            return stopped.calc(**fields, zone="+00:00")["moment"]["formats"]["epoch_seconds"]

        # Text the library reads and Python's parsers do not: one-digit fields, a year of five digits, a
        # signed year of four. And a space before the time, which both read.
        for now in ["2026-7-1T9:30:0Z", "02026-07-01T09:30:00Z", "10000-07-01T00:00:00Z", "-0009-07-01T00:00:00Z",
                    "2026-07-01 09:30:00Z"]:
            # The oracle: the moment the library reads, its local fields as this machine reports them,
            # and those fields read back by the library as UTC.
            at = epoch({"now": now, "base": "now"})
            local = time.localtime(at)
            year = f"{local.tm_year:04d}" if local.tm_year >= 0 else f"-{-local.tm_year:04d}"
            fields = f"{year}-{local.tm_mon:02d}-{local.tm_mday:02d}T{local.tm_hour:02d}:{local.tm_min:02d}:{local.tm_sec:02d}"
            east = epoch({"now": "2026-12-01T00:00:00Z", "base": fields}) - at
            bias = (30 - east) // 60
            self.assertNotEqual(bias, winter_bias, f"{now} cannot tell its own moment from the clock's")
            self.assertEqual(stopped.calc(now=now, base="now")["moment"]["zone_bias_min"], bias, now)


def fixed_zone(east_seconds, gmtoff=None):
    """A stand-in for time.localtime in a zone `east_seconds` east of UTC, whose tm_gmtoff says `gmtoff`."""
    def localtime(seconds):
        t = time.gmtime(seconds + east_seconds)
        return time.struct_time((*t[:9], "LOCAL", east_seconds if gmtoff is None else gmtoff))
    return localtime


class ZoneArithmetic(unittest.TestCase):
    """The offset as this package computes it, with the system's local time stood in for, so every system
    asks it."""

    CLOCK = staticmethod(lambda: datetime(2026, 12, 1, tzinfo=timezone.utc))

    def zone(self, now, localtime):
        with mock.patch.object(_questions.time, "localtime", localtime):
            return zone_at(now, self.CLOCK)

    def test_an_offset_with_seconds_is_rounded_to_the_minute_as_the_npm_package_rounds_it(self):
        for east, written in [(19 * 60 + 32, "+00:20"), (-75 * 60, "-01:15"), (84 * 60, "+01:24"),
                              (30, "+00:00"), (-30, "-00:01"), (0, "+00:00")]:
            self.assertEqual(self.zone("2026-12-01T09:30:00Z", fixed_zone(east)), written, east)

    def test_the_offset_comes_from_the_fields_of_local_time_not_from_its_tm_gmtoff(self):
        # Python on Windows gives 3600 - 2^32 as tm_gmtoff of +01:00 in 2100 (measured 2026-12-02).
        self.assertEqual(self.zone("2100-07-01T00:00:00Z", fixed_zone(3600, gmtoff=3600 - 2**32)), "+01:00")

    def test_a_moment_the_system_does_not_report_is_moved_by_400_years_into_the_years_it_does(self):
        asked = []

        def windows(seconds):
            asked.append(seconds)
            if not _questions.REPORTED_FROM <= seconds < _questions.REPORTED_UNTIL:
                raise OSError(22, "Invalid argument")
            return fixed_zone(3600)(seconds)

        for now in ["-0009-07-01T00:00:00Z", "1969-12-31T23:59:59Z", "99999-01-01T00:00:00Z", "262143-12-31T23:59:59Z",
                    "-262144-01-01T00:00:00Z"]:
            asked.clear()
            self.assertEqual(self.zone(now, windows), "+01:00", now)
            moved = asked[-1]
            self.assertTrue(_questions.REPORTED_FROM <= moved < _questions.REPORTED_UNTIL, f"{now} moved to {moved}")
            self.assertEqual((moved - _questions.instant_of(now)) % _questions.CYCLE_SECONDS, 0, f"{now} moved by a part of a cycle")
        # A moment inside the years every system reports that still fails is not hidden.
        def broken(seconds):
            raise OSError(22, "Invalid argument")

        with self.assertRaises(OSError):
            self.zone("2026-12-01T09:30:00Z", broken)

    def test_text_that_names_no_moment_takes_the_offset_at_the_clock_s_moment(self):
        def summer_only(seconds):
            # +05:30 at the clock's moment, +01:00 at every other.
            return fixed_zone(330 * 60 if seconds == int(self.CLOCK().timestamp()) else 3600)(seconds)

        # A year of 5000 digits, which int() refuses to read (Python 3.11 and newer read at most 4300).
        for now in ["yesterday", "2026-12-01T09:30:00", "1" * 5000 + "-01-01T00:00:00Z", 5]:
            self.assertEqual(self.zone(now, summer_only), "+05:30", now)


if __name__ == "__main__":
    unittest.main()
