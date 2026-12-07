# Chrono Mock - CLI (`chrono`)

`chrono` runs a Windows application as if it were a different date - without touching the
system clock - and calculates test dates. This is the command-line tool on its own: no
installer, no .NET, no administrator rights. Licence: GPL-3.0 (see LICENSE). Third-party
notices: THIRD-PARTY-NOTICES.md.

## What is here

- `chrono.exe` - the tool. Use it for every command, for 64-bit and 32-bit applications alike.
- `x86\chrono.exe` - the 32-bit copy of the tool, which `run` uses for a 32-bit application. Keep
  it in this folder, with the calendars and presets beside it.
- `calendars\`, `presets\` - data, read from beside `chrono.exe` or from the current directory.
- `chronomock_ffi.dll` - the date calculator as a library, which the `chronomock` package for
  Python loads. `chrono.exe` does not need it.

Bitness matters only for `run` on a native application, into which it injects a library of the
application's own bitness. `chrono run` reads from the application's file whether it starts as a
32-bit or a 64-bit program and runs the session from the matching copy itself. A Chromium or
Electron application, which `run` reaches over its debugging protocol rather than by injecting,
and a batch script run from the copy you started. `calc` is pure computation, so either copy
gives the same answer.

## Examples

Calculate a date:

    chrono calc --base 2026-07-01T00:00:00 --shift +5bd --calendar us-banking
    chrono calc --preset month-end
    chrono calc --analyze 04/08/2008

Run an application in a fake date:

    chrono run "C:\path\to\app.exe" --at 2038-01-01T00:00:00 --mode x60
    chrono run "C:\path\to\app32.exe" --at 2027-01-01T00:00:00

Add `--json` for machine-readable output. Run `chrono` with no arguments for the full usage.

## Antivirus / Microsoft Defender

Time substitution injects a small library into the target process. Antivirus software,
Microsoft Defender included, may flag this legitimate technique. If `run` is blocked, add a
**File** exclusion for the injected library (Windows Security, Virus and threat protection,
Manage settings, Exclusions): `chrono_hook.dll` in this folder, plus `x86\chrono_hook.dll` if
you test 32-bit applications. A folder exclusion would leave unscanned the very folder the tool
injects from - exclude the whole folder only if the file exclusion is not enough. The
Chromium / Electron mode does not inject.
