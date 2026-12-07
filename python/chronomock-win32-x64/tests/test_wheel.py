"""The wheel and the program folder release/wheel.py writes from the zip of the command line, and the two
packages installed from their wheels running a session.

    python -m unittest discover -s python/chronomock-win32-x64/tests -t python/chronomock-win32-x64/tests

The session runs on Windows on the program's debug builds of both bitnesses (cargo build --workspace, then
cargo build --target i686-pc-windows-msvc -p chrono-cli -p chrono-hook) with the date library's debug build
(cargo build -p chronomock-ffi). A missing build is a failure, not a skip.
"""

from __future__ import annotations

import importlib.util
import shutil
import struct
import subprocess
import sys
import tempfile
import tomllib
import unittest
import zipfile
from pathlib import Path
from unittest import mock

PACKAGE = Path(__file__).resolve().parents[1]
REPO = PACKAGE.parents[1]


def load(name: str, path: Path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


wheel = load("program_wheel", PACKAGE / "release" / "wheel.py")
library_wheel = load("chronomock_wheel", REPO / "python" / "chronomock" / "release" / "wheel.py")

# The exit codes of a session that reached its verdict (docs/08 section 8 of the program).
VERDICTS = (0, 4, 10, 11)


def windows_program(machine: int = 0x8664) -> bytes:
    """The start of a Windows program for `machine`: as much of it as tells what it is built for."""
    stub = bytearray(0x40)
    stub[:2] = b"MZ"
    struct.pack_into("<I", stub, 0x3C, 0x40)
    return bytes(stub) + b"PE\0\0" + struct.pack("<H", machine) + bytes(18)


def folder() -> dict[str, bytes]:
    """The files of the zip's folder, as packaging/build-dist.ps1 lays them out, with stand-ins for the
    programs."""
    return {
        "chrono.exe": windows_program(), "chrono_hook.dll": b"hook", "chronomock_ffi.dll": b"library",
        "x86/chrono.exe": windows_program(0x14C), "x86/chrono_hook.dll": b"hook x86",
        "calendars/pl.json": b"{}", "presets/month-end.json": b"{}",
        "x86/calendars/pl.json": b"{}", "x86/presets/month-end.json": b"{}",
        "LICENSE": b"GNU GENERAL PUBLIC LICENSE", "THIRD-PARTY-NOTICES.md": b"# Notices", "README.md": b"# The download",
    }


def write_zip(path: Path, files: dict[str, bytes], root: str = "chrono-cli/") -> Path:
    with zipfile.ZipFile(path, "w") as archive:
        for name, body in files.items():
            archive.writestr(root + name, body)
    return path


def run(command: list[str], cwd: Path | None = None) -> str:
    """The output of a command, which fails with what the command wrote, so a failure says its reason."""
    done = subprocess.run(command, cwd=cwd, capture_output=True, text=True)
    if done.returncode != 0:
        raise AssertionError(f"{command} ended with {done.returncode}:\n{done.stdout}\n{done.stderr}")
    return done.stdout


class Wheel(unittest.TestCase):
    def setUp(self):
        self.dir = Path(tempfile.mkdtemp(prefix="chronomock-program-test-"))
        self.addCleanup(shutil.rmtree, self.dir, ignore_errors=True)

    def test_the_wheel_holds_the_program_of_the_zip_without_its_readme_and_the_date_library(self):
        files = folder()
        path = wheel.build(write_zip(self.dir / "cli.zip", files), self.dir / "one", "0.6.0-rc.1")
        self.assertEqual(path.name, "chronomock_win32_x64-0.6.0rc1-py3-none-win_amd64.whl")
        info = "chronomock_win32_x64-0.6.0rc1.dist-info"
        program = {f"chronomock_win32_x64/program/{name}": body for name, body in files.items()
                   if name not in ("README.md", "chronomock_ffi.dll")}
        with zipfile.ZipFile(path) as archive:
            self.assertEqual(sorted(archive.namelist()), sorted([
                *program, "chronomock_win32_x64/__init__.py", f"{info}/METADATA", f"{info}/WHEEL",
                f"{info}/licenses/LICENSE", f"{info}/licenses/THIRD-PARTY-NOTICES.md", f"{info}/RECORD"]))
            for name, body in program.items():
                self.assertEqual(archive.read(name), body, name)
                mode = archive.getinfo(name).external_attr >> 16 & 0o777
                self.assertEqual(mode, 0o755 if name.endswith((".exe", ".dll")) else 0o644, name)
            self.assertEqual(archive.read(f"{info}/licenses/LICENSE"), files["LICENSE"])
            self.assertIn("Tag: py3-none-win_amd64\n", archive.read(f"{info}/WHEEL").decode())
            metadata = archive.read(f"{info}/METADATA").decode()
            for line in ["Name: chronomock-win32-x64", "Version: 0.6.0rc1", "License-Expression: GPL-3.0-only",
                         "License-File: LICENSE", "License-File: THIRD-PARTY-NOTICES.md"]:
                self.assertIn(line + "\n", metadata)
            self.assertNotIn("Requires-Dist", metadata)
        again = wheel.build(write_zip(self.dir / "cli-again.zip", files), self.dir / "two", "0.6.0-rc.1")
        self.assertEqual(again.read_bytes(), path.read_bytes(), "the same zip gives the same bytes")

    def test_a_zip_that_is_not_the_program_of_a_release_is_refused(self):
        def without(name):
            files = folder()
            del files[name]
            return files

        cases = [
            ("no 32-bit hook", without("x86/chrono_hook.dll"), "chrono-cli/", "x86/chrono_hook.dll"),
            ("no presets", without("presets/month-end.json"), "chrono-cli/", "presets/*.json"),
            ("another folder", folder(), "ChronoMock/", "not a file of its folder"),
            ("a path out of the folder", {**folder(), "../escape.txt": b""}, "chrono-cli/", "not a file of its folder"),
            ("a path out with Windows separators", {**folder(), "x86\\..\\..\\escape.txt": b""}, "chrono-cli/",
             "not a file of its folder"),
            ("a name twice", {**folder(), "Chrono.exe": b""}, "chrono-cli/", "twice"),
            ("a name Windows trims to another", {**folder(), "chrono.exe.": b""}, "chrono-cli/", "Windows does not keep"),
            ("a name ending in a space", {**folder(), "x86 /chrono.exe": b""}, "chrono-cli/", "Windows does not keep"),
            ("a device name", {**folder(), "presets/nul.json": b"{}"}, "chrono-cli/", "Windows does not keep"),
            ("a character Windows refuses", {**folder(), "presets/a?.json": b"{}"}, "chrono-cli/",
             "Windows does not keep"),
            ("more entries than a release", {**folder(), **{f"presets/{n}.json": b"{}" for n in range(1000)}},
             "chrono-cli/", "1012 entries"),
            ("a 32-bit program", {**folder(), "chrono.exe": windows_program(0x14C)}, "chrono-cli/", "machine 0x014c"),
            ("no program", {**folder(), "chrono.exe": b"#!/bin/sh"}, "chrono-cli/", "no Windows program"),
        ]
        for case, files, root, said in cases:
            with self.subTest(case), self.assertRaises(SystemExit) as caught:
                wheel.build(write_zip(self.dir / f"{case}.zip", files, root), self.dir / "out")
            self.assertIn(said, str(caught.exception))
        # A Windows separator is a folder, on every system. zipfile reads it so on Windows alone, so the rule
        # is asked here and not through a zip.
        self.assertEqual(wheel.inner_name("chrono-cli\\x86\\chrono_hook.dll"), "x86/chrono_hook.dll")
        self.assertEqual(wheel.inner_name("chrono-cli/presets/month-end.json"), "presets/month-end.json")
        # A name that only starts like a device is a file.
        self.assertEqual(wheel.inner_name("chrono-cli/presets/console.json"), "presets/console.json")

    def test_a_zip_is_read_only_up_to_the_size_its_entries_declare_together(self):
        files = folder()
        cli = write_zip(self.dir / "cli.zip", files)
        declared = sum(len(body) for body in files.values())
        with mock.patch.object(wheel, "MAX_BYTES", declared):
            wheel.build(cli, self.dir / "fits")
        with mock.patch.object(wheel, "MAX_BYTES", declared - 1), self.assertRaises(SystemExit) as caught:
            wheel.build(cli, self.dir / "over")
        self.assertIn(f"{len(files)} entries of {declared} bytes", str(caught.exception))

    def test_the_folder_for_npm_holds_the_program_of_the_wheel(self):
        cli = write_zip(self.dir / "cli.zip", folder())
        built = wheel.build(cli, self.dir / "dist")
        target = wheel.tree(cli, self.dir / "npm")
        written = {path.relative_to(target).as_posix(): path.read_bytes() for path in target.rglob("*") if path.is_file()}
        prefix = "chronomock_win32_x64/program/"
        with zipfile.ZipFile(built) as archive:
            carried = {name[len(prefix):]: archive.read(name) for name in archive.namelist() if name.startswith(prefix)}
        self.assertEqual(written, carried)
        self.assertEqual(len(written), 10)
        with self.assertRaises(SystemExit) as caught:
            wheel.tree(cli, self.dir / "npm")
        self.assertIn("is there already", str(caught.exception))

    def test_the_package_is_the_programs_licence_and_moves_with_chronomock(self):
        def project(name):
            with open(REPO / "python" / name / "pyproject.toml", "rb") as f:
                return tomllib.load(f)["project"]

        program, library = project("chronomock-win32-x64"), project("chronomock")
        self.assertEqual(program["license"], "GPL-3.0-only")
        self.assertEqual(program["version"], library["version"])
        self.assertEqual(library["dependencies"], [f'{program["name"]}; sys_platform == "win32"'])
        self.assertEqual(program["requires-python"], library["requires-python"])


@unittest.skipUnless(sys.platform == "win32", "the program runs on Windows")
class Installed(unittest.TestCase):
    def setUp(self):
        self.dir = Path(tempfile.mkdtemp(prefix="chronomock-program-test-"))
        self.addCleanup(shutil.rmtree, self.dir, ignore_errors=True)

    def release_zip(self) -> Path:
        """A zip laid out as the release lays out its command line, from the debug builds."""
        debug, debug_x86 = REPO / "target" / "debug", REPO / "target" / "i686-pc-windows-msvc" / "debug"
        catalogue = REPO / "crates" / "dates" / "catalogue"
        files = {
            "chrono.exe": debug / "chrono.exe", "chrono_hook.dll": debug / "chrono_hook.dll",
            "chronomock_ffi.dll": debug / "chronomock_ffi.dll",
            "x86/chrono.exe": debug_x86 / "chrono.exe", "x86/chrono_hook.dll": debug_x86 / "chrono_hook.dll",
            "LICENSE": REPO / "LICENSE", "THIRD-PARTY-NOTICES.md": REPO / "THIRD-PARTY-NOTICES.md",
            "README.md": REPO / "packaging" / "cli-readme.md",
        }
        for kind in ("calendars", "presets"):
            for path in sorted((catalogue / kind).glob("*.json")):
                files[f"{kind}/{path.name}"] = path
                files[f"x86/{kind}/{path.name}"] = path
        missing = [str(path) for path in files.values() if not path.is_file()]
        if missing:
            raise RuntimeError(f"No {', '.join(missing)}. Build them as the docstring of this file says.")
        return write_zip(self.dir / "ChronoMock-cli-win.zip", {name: path.read_bytes() for name, path in files.items()})

    def test_the_packages_installed_from_their_wheels_run_a_session_with_the_program_of_this_one(self):
        cli = self.release_zip()
        dist = self.dir / "dist"
        wheel.build(cli, dist, "0.6.0")
        library_wheel.build(REPO / "target" / "debug" / "chronomock_ffi.dll", dist, "0.6.0")
        venv = self.dir / "venv"
        run([sys.executable, "-m", "venv", str(venv)])
        python = venv / "Scripts" / "python.exe"
        # chronomock alone: pip takes the program package from its requirement, as it would from PyPI.
        run([str(python), "-m", "pip", "install", "--no-index", "--find-links", str(dist), "--disable-pip-version-check",
             "--quiet", "chronomock==0.6.0"])
        # The application is this interpreter, not the environment's python.exe, which starts another one. The
        # session is ended once the application has ended it, so its exit code is there to read.
        script = ("import sys, time, importlib.metadata as m, chronomock, chronomock_win32_x64 as p\n"
                  f"s = chronomock.session({str(Path(sys.executable))!r}, args='-c \"raise SystemExit(3)\"')\n"
                  "until = time.monotonic() + 30\n"
                  "while time.monotonic() < until:\n"
                  "    try:\n"
                  "        s.state()\n"
                  "    except chronomock.ChronomockError as err:\n"
                  "        if err.key != 'run.ended':\n"
                  "            raise\n"
                  "        break\n"
                  "    time.sleep(0.1)\n"
                  "s.end()\n"
                  "print(s.result.target_exit_code, s.result.exit_code, m.version('chronomock-win32-x64'), p.PROGRAM)\n")
        # Isolated and run from an empty folder, so both packages come from the environment.
        code, exit_code, version, program = run([str(python), "-I", "-c", script], cwd=self.dir).strip().split(" ", 3)
        self.assertEqual((code, version), ("3", "0.6.0"))
        self.assertIn(int(exit_code), VERDICTS)
        self.assertTrue(Path(program).resolve().is_relative_to(venv.resolve()), program)


if __name__ == "__main__":
    unittest.main()
