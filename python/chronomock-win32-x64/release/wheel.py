"""Writes the wheel of chronomock-win32-x64: the Chrono Mock program for Windows on x64, which the sessions of
the chronomock package run.

    python release/wheel.py <cli-zip> <out> [<version>]
    python release/wheel.py --tree <cli-zip> <folder>

<cli-zip> is ChronoMock-cli-win.zip of a release, whose programs are signed, <out> the folder the wheel goes
to, <version> the version of a release tag without its v (the version in pyproject.toml without one). The path
of the wheel is printed. With --tree the program's files are written into <folder>/program instead, for the
npm package @chronomock/win32-x64, so both packages carry the same files by one rule.

The program is the zip's folder as it is, so a session started from a package runs the same files as one
started from the download: chrono.exe and its hook, the 32-bit pair in x86, the calendars and presets beside
each, the licence and the third-party notices. Two files of the folder stay out. Its README is about the
download, and the date library's chronomock_ffi.dll goes into the wheel of chronomock. The wheel is written by
the code of chronomock's release/wheel.py, so the two wheels are made the same way.
"""

from __future__ import annotations

import importlib.util
import re
import struct
import sys
import tomllib
import zipfile
from pathlib import Path, PurePosixPath

PACKAGE = Path(__file__).resolve().parents[1]
SOURCE = PACKAGE / "src" / "chronomock_win32_x64"

SPEC = importlib.util.spec_from_file_location("chronomock_wheel", PACKAGE.parent / "chronomock" / "release" / "wheel.py")
shared = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(shared)
fail = shared.fail

# The folder the zip holds the program in, as packaging/build-dist.ps1 names it.
ZIP_FOLDER = "chrono-cli"

# The files of that folder that are not the program's.
NOT_THE_PROGRAM = {"README.md", "chronomock_ffi.dll"}

# What a session cannot run without, so a zip that lacks one is refused rather than packaged. The calendars
# and presets each need a file in their folder.
REQUIRED = ("chrono.exe", "chrono_hook.dll", "x86/chrono.exe", "x86/chrono_hook.dll", "LICENSE",
            "THIRD-PARTY-NOTICES.md")
CATALOGUES = ("calendars", "presets")

# The machine chrono.exe must be built for (IMAGE_FILE_MACHINE_AMD64), and the wheel tag of the systems it
# runs on.
AMD64 = 0x8664
TAG = "win_amd64"

# How much a zip may hold before its files are read into memory, by the sizes its entries declare, which
# zipfile reads no further than. The command line of v0.5.0 holds 41 entries and 6.7 MB (2026-12-07), so
# these are far above a release and far below a zip made to fill the memory.
MAX_ENTRIES = 1000
MAX_BYTES = 256 * 1024 * 1024

# A name Windows does not keep as it is written: it drops a space or a period at the end, so "chrono.exe."
# would become chrono.exe beside chrono.exe, it opens a device for CON, NUL and the others with any
# extension, and it refuses these characters.
WINDOWS_DEVICE = re.compile(r"(con|prn|aux|nul|conin\$|conout\$|com\d|lpt\d)(\..*)?", re.IGNORECASE)
WINDOWS_REFUSES = re.compile(r'[<>"|?*\x00-\x1f]')


def program_files(cli_zip: Path) -> list[tuple[str, bytes]]:
    """The program's files in `cli_zip`, by their paths in its folder, in order."""
    files: dict[str, bytes] = {}
    seen: set[str] = set()
    with zipfile.ZipFile(cli_zip) as archive:
        entries = archive.infolist()
        declared = sum(entry.file_size for entry in entries)
        if len(entries) > MAX_ENTRIES or declared > MAX_BYTES:
            fail(f"the zip holds {len(entries)} entries of {declared} bytes, more than the program of a release "
                 f"({MAX_ENTRIES} entries and {MAX_BYTES} bytes at most). Give ChronoMock-cli-win.zip of a release.")
        for entry in entries:
            if entry.is_dir():
                continue
            inner = inner_name(entry.filename)
            if inner.casefold() in seen:
                fail(f"the zip holds {inner} twice, and Windows keeps one file under one name")
            seen.add(inner.casefold())
            if inner not in NOT_THE_PROGRAM:
                files[inner] = archive.read(entry)
    missing = [name for name in REQUIRED if name not in files]
    missing += [f"{folder}/*.json" for folder in CATALOGUES
                if not any(name.startswith(f"{folder}/") and name.endswith(".json") for name in files)]
    if missing:
        fail(f"the zip has no {', '.join(missing)} in {ZIP_FOLDER}/, which a session needs")
    machine = pe_machine(files["chrono.exe"])
    if machine != AMD64:
        found = "no Windows program" if machine is None else f"a program for machine 0x{machine:04x}"
        fail(f"{ZIP_FOLDER}/chrono.exe is {found}, and the package is the program for Windows on x64")
    return sorted(files.items())


def inner_name(name: str) -> str:
    """The path of a zip entry inside the zip's folder. The entry must be a file of that folder, with a plain
    path of names Windows keeps as written, as the files are written to disk by --tree and by every installer.
    A \\ separates folders, as the zip tools of Windows write it and as zipfile reads it on Windows alone, so a
    zip gives the same files on every system."""
    path = name.replace("\\", "/")
    parts = PurePosixPath(path).parts
    if ":" in path or path.startswith("/") or ".." in parts or len(parts) < 2 or parts[0] != ZIP_FOLDER:
        fail(f"the zip holds {name!r}, which is not a file of its folder {ZIP_FOLDER}/. Give ChronoMock-cli-win.zip "
             "of a release.")
    for part in parts[1:]:
        if part != part.strip() or part.endswith(".") or WINDOWS_REFUSES.search(part) or WINDOWS_DEVICE.fullmatch(part):
            fail(f"the zip holds {name!r}, a name Windows does not keep as it is written. Give ChronoMock-cli-win.zip "
                 "of a release.")
    return "/".join(parts[1:])


def pe_machine(data: bytes) -> int | None:
    """The machine a Windows program is built for, or None when `data` is no Windows program."""
    if len(data) < 0x40 or data[:2] != b"MZ":
        return None
    (at,) = struct.unpack_from("<I", data, 0x3C)
    if len(data) < at + 6 or data[at:at + 4] != b"PE\0\0":
        return None
    (machine,) = struct.unpack_from("<H", data, at + 4)
    return machine


def code() -> list[tuple[str, bytes]]:
    files = [(f"chronomock_win32_x64/{path.name}", path.read_bytes()) for path in sorted(SOURCE.iterdir())
             if path.is_file() and path.suffix == ".py"]
    if "chronomock_win32_x64/__init__.py" not in dict(files):
        fail(f"{SOURCE} holds no __init__.py")
    return files


def build(cli_zip: Path, out: Path, release: str | None = None) -> Path:
    """Writes the wheel of the program in `cli_zip` into `out` and gives its path."""
    with open(PACKAGE / "pyproject.toml", "rb") as f:
        project = tomllib.load(f)["project"]
    version = shared.pep440(release) if release else project["version"]
    program = program_files(cli_zip)
    found = dict(program)
    # The file name and the dist-info folder name the project with its - and . as _ (the binary distribution
    # format of PyPA). METADATA keeps the name as it is.
    stem = f"{re.sub(r'[-_.]+', '_', project['name']).lower()}-{version}"
    info = f"{stem}.dist-info"
    inside = [(f"chronomock_win32_x64/program/{name}", body) for name, body in program]
    entries = [*code(), *inside, (f"{info}/METADATA", shared.metadata(project, version, PACKAGE)),
               *((f"{info}/licenses/{name}", found[name]) for name in project["license-files"])]
    executables = {name for name, _ in inside if name.endswith((".exe", ".dll"))}
    return shared.write(out / f"{stem}-py3-none-{TAG}.whl", info, TAG, entries, executables)


def tree(cli_zip: Path, folder: Path) -> Path:
    """Writes the program's files in `cli_zip` into folder/program and gives that folder. A folder there already
    is refused rather than written over, so no file of another release stays among these."""
    program = program_files(cli_zip)
    target = folder / "program"
    if target.exists():
        fail(f"{target} is there already. Remove it first, so no file of another release stays among these.")
    for name, body in program:
        path = target.joinpath(*name.split("/"))
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(body)
    return target


def existing(path: str) -> Path:
    if not Path(path).is_file():
        fail(f"{path} is not a file. Give ChronoMock-cli-win.zip of a release, or the one packaging/build-dist.ps1 "
             "writes into dist.")
    return Path(path).resolve()


def main(argv: list[str]) -> None:
    if len(argv) == 3 and argv[0] == "--tree":
        print(tree(existing(argv[1]), Path(argv[2]).resolve()))
    elif len(argv) in (2, 3) and not argv[0].startswith("--"):
        print(build(existing(argv[0]), Path(argv[1]).resolve(), argv[2] if len(argv) == 3 else None))
    else:
        fail("usage: wheel.py <cli-zip> <out> [<version>], or wheel.py --tree <cli-zip> <folder>")


if __name__ == "__main__":
    main(sys.argv[1:])
