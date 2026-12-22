# Chrono Mock

Run a Windows application as if it were a different date - without touching the system
clock - and calculate test dates. This copy was installed by the Windows installer, for
every account on this machine. Licence: GPL-3.0 (see LICENSE). Third-party notices:
THIRD-PARTY-NOTICES.md.

## Getting started

1. Start **Chrono Mock** from the Start menu. Running it needs no administrator rights.
2. **Choose…** the application you want to test (a `.exe`).
3. Set the date under **At**, pick a **Zone** and a **Mode** (flowing at real speed, frozen,
   or a speed-up), then press **Start**. The application launches with its clock shifted -
   the panel shows the fake clock and the real clock side by side, each with its zone.
4. Read the **verdict**: works / partial / does not work. It tells you whether the
   substitution actually took effect - that is the point of the tool, not just that the app
   launched. The covered and uncovered time channels are listed below it.
5. **Copy summary** puts a paste-ready report on the clipboard for a ticket. A session that
   is anything other than a clean "works" is marked as unreliable evidence there.

The **Calculator** tab (top of the window) computes test dates - trial ends, month-end,
business days, and more - and can send a date straight into a session.

## The command line

The installer puts the 64-bit `chrono` on the machine's PATH, so a new terminal and a build
agent find it by name: `chrono --help`. It runs a 32-bit application too: `chrono run` reads
from the application's file whether it is 32-bit and then runs the session from the 32-bit tool,
`core\x86\chrono.exe` in this folder, by itself.

## Where your files are

The window keeps its session history, settings and diagnostics logs in `%LOCALAPPDATA%\ChronoMock`,
never in this folder. Uninstalling (Settings, Apps) removes the program, the Start menu entry
and the PATH entry, and leaves that folder alone. The environment variable `CHRONOMOCK_DATA_DIR`,
set to a full path, moves all of them to that folder.

## Antivirus / Microsoft Defender

Time substitution injects a small library into the target process. That is a legitimate,
documented Windows technique, and it is also one that malware uses, so antivirus software -
Microsoft Defender included - may flag the injected library or block the injection. This is
a false positive triggered by the technique, not by anything the tool does to your machine.

If a session fails to start and Defender reports a threat, add a **File** exclusion for the
injected library (Windows Security, Virus and threat protection, Manage settings, Exclusions):
`core\x64\chrono_hook.dll` in this folder, plus `core\x86\chrono_hook.dll` if you test 32-bit
applications. Every exclusion is a gap in protection, and a folder exclusion would leave
unscanned the very folder the tool injects from - exclude the whole folder only if the file
exclusion is not enough. Or run it on a machine where you are permitted to do so. The
Chromium / Electron mode does not inject and is not affected.

## ⚠️ Before you run an application in a future date

An application running in the future writes future dates into its own data - its database,
configuration, cache, and licence file - and those values stay there after you return to
real time. For licence-protected applications this can be permanent ("clock rollback
detected" is a standard protection pattern).

**Back up the application's data directory before your first future-dated session.** Chrono
Mock cannot clean up after the application you tested.
