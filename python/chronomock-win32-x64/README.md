# chronomock-win32-x64

The [Chrono Mock](https://chronomock.donislawdev.com/) program for Windows on x64. The sessions of the
[chronomock](https://pypi.org/project/chronomock/) package run it: a session starts an application as
if it were another date and time, without changing the clock of the computer.

**Windows on x64 only. This package does not work on Linux or macOS.** pip does not install it there,
so `chronomock` on Linux and macOS answers date questions but cannot run a session.

There is no need to install it on its own. On Windows, `pip install chronomock` adds it with the same
version number as `chronomock`.

```python
import chronomock

with chronomock.session("C:/app/app.exe", at="2038-01-19T03:14:07", zone="+02:00") as s:
    s.jump("+1d")
```

## What it holds

The command-line program of a Chrono Mock release, the same files as in `ChronoMock-cli-win.zip` on the
[releases page](https://github.com/donislawdev/ChronoMock/releases): `chrono.exe`, its 32-bit
twin for 32-bit applications, the holiday calendars and the ready test dates, the licence and the
third-party notices. Every program in it carries the project's signature.
[Checking what you downloaded](https://chronomock.donislawdev.com/docs/verify-download/) says how to
check that signature.

The package also gives the path of the program, for a test that runs it directly:

```python
from chronomock_win32_x64 import PROGRAM
```

## Learn more

- [Documentation](https://chronomock.donislawdev.com/docs/) - how Chrono Mock works.
- [Running an application](https://chronomock.donislawdev.com/docs/run-an-app/) - what a session does
  and what its report says.
- [Command-line reference](https://chronomock.donislawdev.com/cli-reference/) - every option of
  `chrono run`.

## Licence

GPL-3.0-only, with the notices of the third-party code it carries in `THIRD-PARTY-NOTICES.md`. The
date library the program is built on is MPL-2.0. Source code and issues:
[github.com/donislawdev/ChronoMock](https://github.com/donislawdev/ChronoMock).
