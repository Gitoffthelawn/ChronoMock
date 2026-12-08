# This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
# MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

"""The wheel release/wheel.py writes: the tag it reads from the library, what it holds, and the package
installed from it answering."""

from __future__ import annotations

import base64
import hashlib
import importlib.util
import platform
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import unittest
import zipfile
from pathlib import Path

from helpers import PACKAGE, library_path

SPEC = importlib.util.spec_from_file_location("wheel", PACKAGE / "release" / "wheel.py")
wheel = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(wheel)


def elf(needs: dict[str, list[str]], machine: int = 0x3E, elf_class: int = 2, damage=None, runpath: str | None = None,
        comment: bytes = b"") -> bytes:
    """A small ELF library that loads the files of `needs`, asking each for its symbol versions, and looks
    for them in `runpath`. `damage` is given the list of symbol versions to change before it is written in,
    and `comment` ends the file as the strings of a .comment section would."""
    strings = bytearray(b"\0")

    def string(text: str) -> int:
        at = len(strings)
        strings.extend(text.encode() + b"\0")
        return at

    dynamic = b"".join(struct.pack("<qQ", 1, string(name)) for name in needs)
    if runpath is not None:
        dynamic += struct.pack("<qQ", 29, string(runpath))
    dynamic += struct.pack("<qQ", 0, 0)
    verneed = bytearray()
    files = [(name, versions) for name, versions in needs.items() if versions]
    for index, (name, versions) in enumerate(files):
        following = 0 if index == len(files) - 1 else 16 + 16 * len(versions)
        verneed += struct.pack("<HHIII", 1, len(versions), string(name), 16, following)
        for number, version in enumerate(versions):
            after = 0 if number == len(versions) - 1 else 16
            verneed += struct.pack("<IHHII", 0, 0, 2 + number, string(version), after)
    if damage:
        damage(verneed)
    data_at = 64
    bodies = [bytes(strings), dynamic, bytes(verneed)]
    offsets = []
    at = data_at
    for body in bodies:
        offsets.append(at)
        at += len(body)
    shoff = at
    sections = [bytes(64),
                struct.pack("<IIQQQQIIQQ", 0, 3, 0, 0, offsets[0], len(bodies[0]), 0, 0, 1, 0),
                struct.pack("<IIQQQQIIQQ", 0, 6, 0, 0, offsets[1], len(bodies[1]), 1, 0, 8, 16),
                struct.pack("<IIQQQQIIQQ", 0, 0x6FFFFFFE, 0, 0, offsets[2], len(bodies[2]), 1, len(files), 8, 0)]
    header = struct.pack("<4sBBBB8xHHIQQQIHHHHHH", b"\x7fELF", elf_class, 1, 1, 0, 3, machine, 1, 0, 0, shoff, 0, 64,
                         0, 0, 64, len(sections), 0)
    return header + b"".join(bodies) + b"".join(sections) + comment


MUSL_X64 = {"libc.musl-x86_64.so.1": [], "libgcc_s.so.1": ["GCC_3.0", "GCC_4.2.0"]}
ALPINE_GCC = b"GCC: (Alpine 15.2.0) 15.2.0\0"


def macho(cputype: int, commands: list[bytes]) -> bytes:
    body = b"".join(commands)
    return struct.pack("<IIIIIIII", 0xFEEDFACF, cputype, 0, 6, len(commands), len(body), 0, 0) + body


def build_version(major: int, minor: int, target: int = 1) -> bytes:
    """LC_BUILD_VERSION for the Apple platform `target`, 1 being macOS."""
    return struct.pack("<IIIIII", 0x32, 24, target, (major << 16) | (minor << 8), 0, 0)


def pe(machine: int, characteristics: int = 0x2022) -> bytes:
    stub = bytearray(0x40)
    stub[:2] = b"MZ"
    struct.pack_into("<I", stub, 0x3C, 0x40)
    return bytes(stub) + b"PE\0\0" + struct.pack("<HHIIIHH", machine, 0, 0, 0, 0, 0xF0, characteristics)


class Tags(unittest.TestCase):
    def refused(self, data: bytes, words: str):
        with self.assertRaises(SystemExit) as caught:
            wheel.platform_tag(data)
        self.assertIn(words, str(caught.exception))

    def test_a_linux_library_is_tagged_with_the_newest_glibc_its_symbols_ask_for(self):
        libc = ["GLIBC_2.2.5", "GLIBC_2.34", "GLIBC_2.18"]
        self.assertEqual(wheel.platform_tag(elf({"libc.so.6": libc, "libgcc_s.so.1": ["GCC_3.0", "GCC_4.2.0"]})),
                         ("elf", "manylinux_2_34_x86_64"))
        self.assertEqual(wheel.platform_tag(elf({"libc.so.6": ["GLIBC_2.17"], "libm.so.6": []}, machine=0xB7)),
                         ("elf", "manylinux_2_17_aarch64"))
        # Older than every system a manylinux tag starts from: still 2.17.
        self.assertEqual(wheel.platform_tag(elf({"libc.so.6": ["GLIBC_2.3"]}))[1], "manylinux_2_17_x86_64")

    def test_a_linux_library_a_system_may_lack_or_for_another_processor_is_refused(self):
        self.refused(elf({"libc.so.6": ["GLIBC_2.17"], "libstdc++.so.6": ["GLIBCXX_3.4"]}), "libstdc++.so.6")
        self.refused(elf({"libc.so.6": ["GLIBC_PRIVATE"]}), "GLIBC_PRIVATE")
        self.refused(elf({"libc.so.6": ["GLIBC_2.17"]}, machine=0x28), "ELF machine 40")
        self.refused(elf({"libc.so.6": ["GLIBC_2.17"]}, elf_class=1), "64-bit")
        self.refused(elf({}), "names no library")

    def test_a_musl_library_is_tagged_musllinux_and_looks_for_its_unwinder_in_its_own_folder(self):
        self.assertEqual(wheel.platform_tag(elf(MUSL_X64, runpath="$ORIGIN")), ("elf", "musllinux_1_2_x86_64"))
        # As built on Alpine for arm64: its crtbeginS.o asks the unwinder for GLIBC_2.0, a version the
        # unwinder defines itself, so the name of a version says nothing of the C library.
        arm = {"libc.musl-aarch64.so.1": [], "libgcc_s.so.1": ["GCC_3.0", "GLIBC_2.0"]}
        self.assertEqual(wheel.platform_tag(elf(arm, machine=0xB7, runpath="$ORIGIN"))[1], "musllinux_1_2_aarch64")
        # A build that needs no unwinder needs no search path either.
        self.assertEqual(wheel.platform_tag(elf({"libc.musl-x86_64.so.1": []}))[1], "musllinux_1_2_x86_64")
        # The wheel puts libgcc_s.so.1 beside the library, where a library without $ORIGIN does not look.
        self.refused(elf(MUSL_X64), "without looking in its own folder")
        self.refused(elf({**MUSL_X64, "libstdc++.so.6": []}, runpath="$ORIGIN"), "libstdc++.so.6")
        self.refused(elf({"libc.musl-x86_64.so.1": ["GLIBC_2.17"]}), "linked against another C library")
        # musl of the other processor is no musl of this one: a library a system may lack.
        self.refused(elf({"libc.musl-aarch64.so.1": []}), "libc.musl-aarch64.so.1")

    def test_a_linux_library_that_looks_for_libraries_outside_the_package_is_refused(self):
        self.assertEqual(wheel.platform_tag(elf({"libc.so.6": ["GLIBC_2.17"]}, runpath="$ORIGIN"))[1],
                         "manylinux_2_17_x86_64")
        for runpath in ["/home/runner/work/target", "$ORIGIN:/usr/local/lib", "$ORIGIN/../lib", ""]:
            with self.subTest(runpath=runpath):
                self.refused(elf({"libc.so.6": ["GLIBC_2.17"]}, runpath=runpath), "where any file of that name")
                self.refused(elf(MUSL_X64, runpath=runpath), "where any file of that name")

    def test_a_damaged_list_of_symbol_versions_is_refused_rather_than_read_past(self):
        two = {"libc.so.6": ["GLIBC_2.17", "GLIBC_2.34"], "libgcc_s.so.1": ["GCC_3.0"]}
        # The records of the list: libc at 0, its versions at 16 and 32, libgcc_s at 48, its version at 64.
        self.assertEqual(wheel.platform_tag(elf(two))[1], "manylinux_2_34_x86_64")

        def field(at: int, value: int):
            return lambda verneed: struct.pack_into("<I", verneed, at, value)

        self.refused(elf(two, damage=field(12, 0x1000)), "runs past its section")  # the next file, far away
        self.refused(elf(two, damage=field(8, 0x1000)), "runs past its section")  # the first version, far away
        self.refused(elf(two, damage=field(12, 0)), "stops before its last entry")  # a file that does not move on
        self.refused(elf(two, damage=field(16 + 12, 0)), "stops before its last entry")  # nor a version
        self.refused(elf(two, damage=field(8, 0)), "stops before its last entry")  # versions on the file itself

        def overlapping(verneed: bytearray):
            """Ten versions 8 bytes apart, each record overlapping the next, all inside the section."""
            file_name, = struct.unpack_from("<I", verneed, 4)
            version, = struct.unpack_from("<I", verneed, 16 + 8)
            records = struct.pack("<HHIII", 1, 10, file_name, 16, 0) + bytes(8)
            records += b"".join(struct.pack("<II", version, 8 if k < 9 else 0) for k in range(10)) + bytes(8)
            verneed[:] = records

        self.refused(elf({"libc.so.6": ["GLIBC_2.17"]}, damage=overlapping), "more entries than its section")

    def test_a_macos_library_is_tagged_with_the_oldest_macos_an_installer_takes_for_it(self):
        self.assertEqual(wheel.platform_tag(macho(0x0100000C, [build_version(11, 0)])), ("macho", "macosx_11_0_arm64"))
        self.assertEqual(wheel.platform_tag(macho(0x0100000C, [build_version(11, 3)]))[1], "macosx_12_0_arm64")
        self.assertEqual(wheel.platform_tag(macho(0x01000007, [build_version(10, 12)]))[1], "macosx_10_12_x86_64")
        older = struct.pack("<IIII", 0x24, 16, (10 << 16) | (9 << 8), 0)
        self.assertEqual(wheel.platform_tag(macho(0x01000007, [older]))[1], "macosx_10_9_x86_64")
        self.refused(macho(0x01000007, []), "oldest macOS")
        self.refused(macho(0x12, [build_version(11, 0)]), "CPU type")
        # iOS 17 and Mac Catalyst 17 are no macOS 17.
        self.refused(macho(0x0100000C, [build_version(17, 0, target=2)]), "Apple platform 2")
        self.refused(macho(0x0100000C, [build_version(17, 0, target=6)]), "Apple platform 6")

    def test_a_windows_library_is_tagged_only_as_a_dll_for_x64(self):
        self.assertEqual(wheel.platform_tag(pe(0x8664)), ("pe", "win_amd64"))
        self.refused(pe(0x014C), "machine 0x014c")
        self.refused(pe(0xAA64), "machine 0xaa64")
        self.refused(pe(0x8664, characteristics=0x0022), "not a DLL")
        self.refused(b"#!/bin/sh\n", "neither")

    def test_the_library_under_test_is_tagged_for_the_system_and_processor_it_runs_on(self):
        form, tag = wheel.platform_tag(library_path().read_bytes())
        machine = platform.machine().lower()
        arch = {"amd64": "x86_64", "x86_64": "x86_64", "arm64": "arm64", "aarch64": "aarch64"}[machine]
        if sys.platform == "win32":
            self.assertEqual((form, tag), ("pe", "win_amd64"))
        elif sys.platform == "darwin":
            self.assertEqual(form, "macho")
            self.assertRegex(tag, rf"^macosx_\d+_\d+_{arch}$")
        elif platform.libc_ver()[0] != "glibc":
            self.assertEqual((form, tag), ("elf", f"musllinux_1_2_{arch}"))
        else:
            self.assertEqual(form, "elf")
            self.assertRegex(tag, rf"^manylinux_2_\d+_{arch}$")
            self.assertEqual(tag, f"manylinux_2_{max(17, newest_glibc_by_readelf())}_{arch}")


def newest_glibc_by_readelf() -> int:
    """The newest glibc version the library under test asks for, as binutils reads it - a reader that
    is not the one under test."""
    readelf = shutil.which("readelf")
    if readelf is None:
        raise unittest.SkipTest("no readelf here to read the library a second way - install binutils")
    out = subprocess.run([readelf, "--version-info", str(library_path())], capture_output=True, text=True, check=True).stdout
    versions = [int(m) for m in re.findall(r"Name: GLIBC_2\.(\d+)", out)]
    if not versions:
        raise AssertionError(f"readelf read no glibc version:\n{out}")
    return max(versions)


def run(command: list[str], cwd: Path | None = None) -> str:
    """The output of a command, which fails with what the command wrote, so a failure says its reason."""
    done = subprocess.run(command, cwd=cwd, capture_output=True, text=True)
    if done.returncode != 0:
        raise AssertionError(f"{command} ended with {done.returncode}:\n{done.stdout}\n{done.stderr}")
    return done.stdout


class Wheel(unittest.TestCase):
    def setUp(self):
        self.dir = Path(tempfile.mkdtemp(prefix="chronomock-wheel-test-"))
        self.addCleanup(shutil.rmtree, self.dir, ignore_errors=True)

    def test_the_wheel_holds_the_code_the_library_and_the_licence_each_with_its_hash(self):
        path = wheel.build(library_path(), self.dir / "one", "0.6.0-rc.1")
        tag = wheel.platform_tag(library_path().read_bytes())[1]
        self.assertEqual(path.name, f"chronomock-0.6.0rc1-py3-none-{tag}.whl")
        info = "chronomock-0.6.0rc1.dist-info"
        code = sorted(f"chronomock/{p.name}" for p in (PACKAGE / "src" / "chronomock").iterdir()
                      if p.suffix == ".py" or p.name == "py.typed")
        # A build for musl that loads the unwinder of GCC brings it and its licence, on the condition
        # wheel.py brings them on (release/build-musl.sh puts the file beside the library).
        brings = tag.startswith("musllinux_") and wheel.RUNTIME in wheel.elf_needs(library_path().read_bytes(), "")[0]
        runtime = [f"chronomock/{wheel.RUNTIME}", *(f"{info}/licenses/libgcc/{name}" for name in
                                                    ["NOTICE.txt", "GPL-3.0.txt", "GCC-exception-3.1.txt"])]
        licence = "MPL-2.0 AND GPL-3.0-or-later WITH GCC-exception-3.1" if brings else "MPL-2.0"
        with zipfile.ZipFile(path) as archive:
            names = archive.namelist()
            self.assertEqual(sorted(names), sorted([*code, f"chronomock/{library_path().name}", f"{info}/METADATA",
                                                    f"{info}/WHEEL", f"{info}/licenses/LICENSE", f"{info}/RECORD",
                                                    *(runtime if brings else [])]))
            self.assertEqual(archive.read(f"chronomock/{library_path().name}"), library_path().read_bytes())
            self.assertEqual(archive.getinfo(f"chronomock/{library_path().name}").external_attr >> 16 & 0o777, 0o755)
            self.assertEqual(archive.read(f"{info}/licenses/LICENSE"), (PACKAGE / "LICENSE").read_bytes())
            self.assertIn(f"Tag: py3-none-{tag}\n", archive.read(f"{info}/WHEEL").decode())
            metadata = archive.read(f"{info}/METADATA").decode()
            for line in ["Name: chronomock", "Version: 0.6.0rc1", f"License-Expression: {licence}",
                         "License-File: LICENSE", "Requires-Python: >=3.11"]:
                self.assertIn(line + "\n", metadata)
            # The program sessions run, released with this package, and needed on Windows alone.
            self.assertEqual(re.findall(r"^Requires-Dist: .*$", metadata, re.M),
                             ['Requires-Dist: chronomock-win32-x64==0.6.0rc1; sys_platform == "win32"'])
            for line in archive.read(f"{info}/RECORD").decode().splitlines():
                name, digest, size = line.split(",")
                if name == f"{info}/RECORD":
                    self.assertEqual((digest, size), ("", ""))
                    continue
                body = archive.read(name)
                expected = base64.urlsafe_b64encode(hashlib.sha256(body).digest()).rstrip(b"=").decode()
                self.assertEqual((digest, int(size)), (f"sha256={expected}", len(body)), name)
            self.assertEqual(len(archive.read(f"{info}/RECORD").decode().splitlines()), len(names))
        # The same library and code give the same bytes.
        again = wheel.build(library_path(), self.dir / "two", "0.6.0-rc.1")
        self.assertEqual(again.read_bytes(), path.read_bytes())

    def test_a_musl_wheel_brings_the_unwinder_of_gcc_with_its_licence(self):
        folder = self.dir / "musl"
        folder.mkdir()
        library = folder / "libchronomock_ffi.so"
        library.write_bytes(elf(MUSL_X64, runpath="$ORIGIN"))
        runtime = folder / "libgcc_s.so.1"
        runtime.write_bytes(elf({"libc.musl-x86_64.so.1": []}, comment=ALPINE_GCC + ALPINE_GCC))
        path = wheel.build(library, self.dir / "out", "0.6.0")
        self.assertEqual(path.name, "chronomock-0.6.0-py3-none-musllinux_1_2_x86_64.whl")
        info = "chronomock-0.6.0.dist-info"
        texts = ["libgcc/NOTICE.txt", "libgcc/GPL-3.0.txt", "libgcc/GCC-exception-3.1.txt"]
        with zipfile.ZipFile(path) as archive:
            names = set(archive.namelist())
            for name in ["chronomock/libchronomock_ffi.so", "chronomock/libgcc_s.so.1",
                         *(f"{info}/licenses/{text}" for text in ["LICENSE", *texts])]:
                self.assertIn(name, names)
            self.assertEqual(archive.read("chronomock/libgcc_s.so.1"), runtime.read_bytes())
            self.assertEqual(archive.getinfo("chronomock/libgcc_s.so.1").external_attr >> 16 & 0o777, 0o755)
            self.assertEqual(archive.read(f"{info}/licenses/libgcc/GPL-3.0.txt"), (PACKAGE.parents[1] / "LICENSE").read_bytes())
            self.assertEqual(archive.read(f"{info}/licenses/libgcc/GCC-exception-3.1.txt"),
                             (PACKAGE / "release" / "GCC-exception-3.1.txt").read_bytes())
            notice = archive.read(f"{info}/licenses/libgcc/NOTICE.txt").decode()
            # Named once, though a .comment section may hold the same compiler more than once.
            self.assertEqual(notice.count("GCC: (Alpine 15.2.0) 15.2.0"), 1)
            self.assertIn("GPL-3.0-or-later WITH GCC-exception-3.1", notice)
            metadata = archive.read(f"{info}/METADATA").decode()
            self.assertIn("License-Expression: MPL-2.0 AND GPL-3.0-or-later WITH GCC-exception-3.1\n", metadata)
            self.assertEqual(re.findall(r"^License-File: (.*)$", metadata, re.M), ["LICENSE", *texts])
        # A wheel for glibc brings nothing of the kind: every system with glibc has the unwinder.
        glibc = self.dir / "glibc" / "libchronomock_ffi.so"
        glibc.parent.mkdir()
        glibc.write_bytes(elf({"libc.so.6": ["GLIBC_2.34"], "libgcc_s.so.1": ["GCC_3.0"]}))
        shutil.copyfile(runtime, glibc.with_name("libgcc_s.so.1"))
        with zipfile.ZipFile(wheel.build(glibc, self.dir / "out", "0.6.0")) as archive:
            self.assertNotIn("chronomock/libgcc_s.so.1", archive.namelist())
            self.assertIn("License-Expression: MPL-2.0\n", archive.read(f"{info}/METADATA").decode())

        def refused(body: bytes | None, words: str):
            if body is None:
                runtime.unlink(missing_ok=True)
            else:
                runtime.write_bytes(body)
            with self.subTest(words=words), self.assertRaises(SystemExit) as caught:
                wheel.build(library, self.dir / "refused", "0.6.0")
            self.assertIn(words, str(caught.exception))

        refused(elf({"libc.musl-x86_64.so.1": []}, comment=b"GCC: (GNU) 15.2.0\0"), "points to the source of the GCC of Alpine")
        refused(elf({"libc.musl-x86_64.so.1": []}), "does not name the GCC that built it")
        refused(elf({"libc.musl-aarch64.so.1": []}, machine=0xB7, comment=ALPINE_GCC), "another processor")
        refused(elf({"libc.so.6": []}, comment=ALPINE_GCC), "loads libc.musl-x86_64.so.1 alone")
        refused(b"not a library", "is not a 64-bit little-endian ELF file")
        refused(None, "has none")
        self.assertFalse((self.dir / "refused").exists())

    def test_a_dependency_is_a_package_of_the_release_at_its_version(self):
        self.assertEqual(wheel.requirement('chronomock-win32-x64; sys_platform == "win32"', "0.6.0"),
                         'chronomock-win32-x64==0.6.0; sys_platform == "win32"')
        self.assertEqual(wheel.requirement("chronomock-win32-x64", "0.6.0"), "chronomock-win32-x64==0.6.0")
        # A package of another project, or one with a version of its own, would not move with the release.
        for dependency in ["requests", "chronomock-win32-x64>=0.5", "chronomock-win32-x64==0.5.0; sys_platform == 'win32'"]:
            with self.subTest(dependency=dependency), self.assertRaises(SystemExit):
                wheel.requirement(dependency, "0.6.0")

    def test_a_version_pypi_cannot_take_and_a_library_under_another_name_are_refused(self):
        for version in ["v0.6.0", "0.6", "0.6.0-preview.1"]:
            with self.subTest(version=version), self.assertRaises(SystemExit):
                wheel.build(library_path(), self.dir, version)
        renamed = self.dir / ("chronomock.dll" if sys.platform == "win32" else "chronomock.so")
        shutil.copyfile(library_path(), renamed)
        with self.assertRaises(SystemExit) as caught:
            wheel.build(renamed, self.dir)
        self.assertIn("is not the name the package loads the library by", str(caught.exception))

    def test_the_package_installed_from_the_wheel_answers(self):
        built = wheel.build(library_path(), self.dir / "dist", "0.6.0")
        venv = self.dir / "venv"
        run([sys.executable, "-m", "venv", str(venv)])
        python = venv / ("Scripts/python.exe" if sys.platform == "win32" else "bin/python")
        run([str(python), "-m", "pip", "install", "--no-index", "--no-deps", "--disable-pip-version-check", "--quiet",
             str(built)])
        question = ("import chronomock, importlib.metadata as m; "
                    "a = chronomock.calc(now='2026-12-01T09:30:00Z', zone='+01:00', base='2026-12-23T00:00:00', "
                    "steps=[{'shift': '+2bd'}], calendar='pl'); "
                    "print(a['moment']['iso'], m.version('chronomock'), chronomock.__file__)")
        # Isolated and run from an empty folder, so the package comes from the environment and not from
        # this repository.
        iso, version, file = run([str(python), "-I", "-c", question], cwd=self.dir).split(" ", 2)
        self.assertEqual((iso, version), ("2026-12-29T00:00:00", "0.6.0"))
        self.assertTrue(Path(file.strip()).resolve().is_relative_to(venv.resolve()), file)


if __name__ == "__main__":
    unittest.main()
