"""The Chrono Mock program for Windows on x64, which the sessions of the chronomock package run.

PROGRAM is the path of its chrono.exe. chronomock runs it when a session is given no program of its own.
"""

from pathlib import Path

PROGRAM = Path(__file__).with_name("program") / "chrono.exe"
