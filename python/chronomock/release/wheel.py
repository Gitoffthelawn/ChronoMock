# This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
# MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

"""Writes the wheel of one system: the package's code and that system's build of the date library.

    python release/wheel.py <library> <out> [<version>]

<library> is the native build of crates/dates-ffi (chronomock_ffi.dll, libchronomock_ffi.so or
libchronomock_ffi.dylib), <out> the folder the wheel goes to, <version> the version of a release tag
without its v (the version in pyproject.toml without one). The path of the wheel is printed.

The wheel's platform tag is read from the library itself rather than from the machine that runs this,
so a library built elsewhere gets the tag of the system it runs on, and a Linux library gets the
oldest glibc it can load with - the version its own symbols ask for - or musllinux when it is built
for musl. A musl wheel also brings the unwinder of GCC the library loads, taken from beside it, with
that file's licence (release/build-musl.sh builds the library and puts the file there). Written with
zipfile rather than a build backend, because a backend for Python code does not place a native
library, and nothing else is needed (the same reason as the wheels of Testing Files Generator).
"""

from __future__ import annotations

import base64
import hashlib
import re
import stat
import struct
import sys
import tomllib
import zipfile
from pathlib import Path

PACKAGE = Path(__file__).resolve().parents[1]
SOURCE = PACKAGE / "src" / "chronomock"

# What the C interface is called on each system, as cargo names its build (and _library.FILE_NAMES).
LIBRARY_NAMES = {"pe": "chronomock_ffi.dll", "elf": "libchronomock_ffi.so", "macho": "libchronomock_ffi.dylib"}

# The libraries a build for glibc may load beside itself: those of glibc and the unwinder of GCC, which
# every Linux with glibc has (the manylinux policy, PEP 600). Any other one may be missing where the
# wheel is installed.
LINUX_LIBRARIES = {
    "libc.so.6", "libm.so.6", "libdl.so.2", "libpthread.so.0", "librt.so.1", "libgcc_s.so.1",
    "ld-linux-x86-64.so.2", "ld-linux-aarch64.so.1",
}

# glibc of every system the manylinux tags start from: 2.17 (manylinux2014, PEP 599). A library that
# asks for less is still tagged 2.17, the oldest any installer looks for on these processors.
GLIBC_FLOOR = 17

# The unwinder of GCC, which the Rust standard library loads in a build for musl (a cdylib is built
# without the static C runtime there). A musl system does not always have it - python:alpine images
# have none (measured 2026-12-08) - so a musl wheel brings it beside the library, which finds it there
# through its search path $ORIGIN.
RUNTIME = "libgcc_s.so.1"
RUNTIME_LICENCE = "GPL-3.0-or-later WITH GCC-exception-3.1"
# The texts of that licence, written beside the runtime's notice in the wheel. The GPL is the text the
# program's own LICENSE holds, the exception a copy of the one the Rust toolchain ships.
RUNTIME_TEXTS = {"GPL-3.0.txt": PACKAGE.parents[1] / "LICENSE",
                 "GCC-exception-3.1.txt": PACKAGE / "release" / "GCC-exception-3.1.txt"}

VERSION_SHAPE = re.compile(r"^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$")
PRERELEASE = {"alpha": "a", "a": "a", "beta": "b", "b": "b", "rc": "rc"}

# Every entry of the wheel carries this date, so the same library and code give the same bytes. The
# zip format starts in 1980.
STAMP = (1980, 1, 1, 0, 0, 0)


def fail(message: str) -> None:
    raise SystemExit(f"wheel: {message}")


# --- The platform tag, read from the library -------------------------------------------------------


def platform_tag(data: bytes) -> tuple[str, str]:
    """The format of a native library ("pe", "elf" or "macho") and the wheel tag of the system it runs
    on. Only the five systems the package is published for are tagged: Windows on x64, Linux on x64 and
    arm64, macOS on arm64 and x64."""
    if data[:2] == b"MZ":
        return "pe", pe_tag(data)
    if data[:4] == b"\x7fELF":
        return "elf", elf_tag(data)
    if data[:4] == b"\xcf\xfa\xed\xfe":
        return "macho", macho_tag(data)
    fail("the library is neither a Windows DLL, a Linux ELF library nor a 64-bit macOS library")
    raise AssertionError


def pe_tag(data: bytes) -> str:
    (at,) = struct.unpack_from("<I", data, 0x3C)
    if data[at:at + 4] != b"PE\0\0":
        fail("the Windows library has no PE header")
    machine, = struct.unpack_from("<H", data, at + 4)
    characteristics, = struct.unpack_from("<H", data, at + 22)
    if not characteristics & 0x2000:
        fail("the Windows file is a program, not a DLL")
    if machine != 0x8664:
        fail(f"the Windows library is built for machine 0x{machine:04x}, and the package is published for x64 alone")
    return "win_amd64"


def elf_tag(data: bytes) -> str:
    """manylinux_2_N_<arch> for a build on glibc, where 2.N is the newest glibc version the library's
    symbols ask for, and musllinux_1_2_<arch> for a build on musl."""
    arch = elf_arch(data, "the Linux library")
    needed, versions, paths = elf_needs(data, "the Linux library")
    outside = [path for path in paths if path != "$ORIGIN"]
    if outside:
        # An empty entry is the current folder of the program that loads the library.
        places = ", ".join(path or "the current folder" for path in outside)
        fail(f"the Linux library looks for the libraries it loads in {places}, where any file of that name would be "
             "loaded. Its only search path may be $ORIGIN, the package's own folder.")
    if f"libc.musl-{arch}.so.1" in needed:
        return musl_tag(arch, needed, versions, paths)
    foreign = sorted(set(needed) - LINUX_LIBRARIES)
    if foreign:
        fail(f"the Linux library loads {', '.join(foreign)}, which a Linux system may not have. It may load only "
             f"{', '.join(sorted(LINUX_LIBRARIES))}.")
    glibc = []
    for _, version in versions:
        found = re.fullmatch(r"GLIBC_2\.(\d+)(?:\.\d+)?", version)
        if found:
            glibc.append(int(found.group(1)))
        # The unwinder of libgcc_s: Rust asks it for GCC_3.0 to GCC_4.2.0 (measured 2026-12-02), older than
        # every glibc a manylinux tag names, so these do not move the tag.
        elif not re.fullmatch(r"GCC_\d+(\.\d+)*", version):
            fail(f"the Linux library asks for the symbol version {version}, which no manylinux tag allows")
    return f"manylinux_2_{max([GLIBC_FLOOR, *glibc])}_{arch}"


def musl_tag(arch: str, needed: list[str], versions: list[tuple[str, str]], paths: list[str]) -> str:
    """musllinux_1_2_<arch>. musl has no symbol versions to read the oldest musl from, so the tag is the
    musl series the library is built on, which release/build-musl.sh checks before it builds."""
    allowed = {f"libc.musl-{arch}.so.1", RUNTIME}
    foreign = sorted(set(needed) - allowed)
    if foreign:
        fail(f"the musl library loads {', '.join(foreign)}, which a musl system may not have and the wheel does "
             f"not bring. It may load only {', '.join(sorted(allowed))}.")
    # Every version is asked of the file that defines it, and musl defines none, so only the unwinder the
    # wheel brings is asked. By name alone a version says nothing: on arm64 the unwinder of Alpine defines
    # GLIBC_2.0 for __register_frame_info, which crtbeginS.o asks for (measured 2026-12-08).
    for file, version in versions:
        if file != RUNTIME:
            fail(f"the musl library asks {file} for the symbol version {version}, and musl has no symbol versions, "
                 "so it was linked against another C library")
    if RUNTIME in needed and "$ORIGIN" not in paths:
        fail(f"the musl library loads {RUNTIME} without looking in its own folder, where the wheel puts it. Build "
             "it with release/build-musl.sh, which gives it the search path $ORIGIN.")
    return f"musllinux_1_2_{arch}"


def elf_arch(data: bytes, what: str) -> str:
    """The processor of a 64-bit ELF file as wheel tags name it, for the two the package is published for."""
    if data[:4] != b"\x7fELF" or data[4] != 2 or data[5] != 1:
        fail(f"{what} is not a 64-bit little-endian ELF file")
    machine, = struct.unpack_from("<H", data, 18)
    arch = {0x3E: "x86_64", 0xB7: "aarch64"}.get(machine)
    if arch is None:
        fail(f"{what} is built for ELF machine {machine}, and the package is published for x64 and arm64 alone")
    return arch


def elf_needs(data: bytes, what: str) -> tuple[list[str], list[tuple[str, str]], list[str]]:
    """The libraries an ELF library loads (DT_NEEDED), the symbol versions it asks of them
    (.gnu.version_r), each with the file it asks, and the folders it looks for them in (DT_RUNPATH and
    the older DT_RPATH)."""
    shoff, = struct.unpack_from("<Q", data, 0x28)
    shentsize, shnum = struct.unpack_from("<HH", data, 0x3A)
    sections = [struct.unpack_from("<IIQQQQIIQQ", data, shoff + i * shentsize) for i in range(shnum)]

    def text(section: int, at: int) -> str:
        start = sections[section][4] + at
        return data[start:data.index(b"\0", start)].decode("ascii")

    needed, versions, paths = [], [], []
    for _, kind, _, _, offset, size, link, info, _, _ in sections:
        if kind == 6:  # SHT_DYNAMIC: (tag, value) pairs, DT_NEEDED 1, DT_RPATH 15, DT_RUNPATH 29, DT_NULL 0 ends them
            for at in range(offset, offset + size, 16):
                tag, value = struct.unpack_from("<qQ", data, at)
                if tag == 0:
                    break
                if tag == 1:
                    needed.append(text(link, value))
                elif tag in (15, 29):
                    paths += text(link, value).split(":")
        elif kind == 0x6FFFFFFE:  # SHT_GNU_verneed: `info` files, each with its versions
            versions += [(text(link, file), text(link, name))
                         for file, name in verneed_names(data, offset, size, info)]
    if not needed:
        fail(f"{what} names no library it loads, so its ELF file was not read right")
    return needed, versions, paths


def verneed_names(data: bytes, offset: int, size: int, files: int) -> list[tuple[int, int]]:
    """Where the name of each symbol version, and of the file it is asked of, start in the string table,
    read from a .gnu.version_r section of `size` bytes at `offset` that lists `files` files
    (Elf64_Verneed), each with a chain of versions (Elf64_Vernaux). Both records are 16 bytes. Every
    record is read inside the section, no more of them than the section holds, and a chain that does not
    move on before its last record is refused - a damaged file fails here rather than giving a tag read
    from elsewhere in it."""
    end, read, names = offset + size, 0, []

    def record(at: int, form: str) -> tuple:
        nonlocal read
        read += 1
        if read > size // 16:
            fail("the Linux library's list of symbol versions has more entries than its section has room for, so "
                 "its ELF file was not read right")
        if not offset <= at <= end - 16:
            fail("the Linux library's list of symbol versions runs past its section, so its ELF file was not "
                 "read right")
        return struct.unpack_from(form, data, at)

    def moves_on(step: int, number: int, last: int) -> None:
        if step == 0 and number < last:
            fail("the Linux library's list of symbol versions stops before its last entry, so its ELF file was "
                 "not read right")

    at = offset
    for file in range(files):
        _, count, asked, aux, following = record(at, "<HHIII")
        moves_on(aux, 0, count)
        entry = at + aux
        for number in range(count):
            _, _, _, name, after = record(entry, "<IHHII")
            names.append((asked, name))
            moves_on(after, number, count - 1)
            entry += after
        moves_on(following, file, files - 1)
        at += following
    return names


def macho_tag(data: bytes) -> str:
    """macosx_<major>_<minor>_<arch> of the oldest macOS the library runs on (LC_BUILD_VERSION, or
    LC_VERSION_MIN_MACOSX from older linkers). From macOS 11 on, installers look for a tag of a major
    version alone, so 11.3 is tagged 12.0 rather than given a tag no installer takes."""
    cputype, = struct.unpack_from("<I", data, 4)
    arch = {0x01000007: "x86_64", 0x0100000C: "arm64"}.get(cputype)
    if arch is None:
        fail(f"the macOS library is built for CPU type 0x{cputype:08x}, and the package is published for arm64 and x64 alone")
    commands, = struct.unpack_from("<I", data, 16)
    at = 32
    minimum = None
    for _ in range(commands):
        command, size = struct.unpack_from("<II", data, at)
        if command == 0x32:
            target, minimum = struct.unpack_from("<II", data, at + 8)
            # PLATFORM_MACOS. A library built for iOS, Mac Catalyst or a simulator names the oldest version
            # of that system here, which is no macOS version at all.
            if target != 1:
                fail(f"the macOS library is built for Apple platform {target}, not for macOS")
        elif command == 0x24:
            minimum, = struct.unpack_from("<I", data, at + 8)
        at += size
    if minimum is None:
        fail("the macOS library says nothing of the oldest macOS it runs on")
    major, minor = minimum >> 16, (minimum >> 8) & 0xFF
    if major >= 11 and minor > 0:
        major, minor = major + 1, 0
    return f"macosx_{major}_{minor}_{arch}"


# --- The wheel -------------------------------------------------------------------------------------


def pep440(version: str) -> str:
    """The version as PyPI takes it: 0.6.0-rc.1 is 0.6.0rc1, which pip installs only when asked with --pre."""
    if not VERSION_SHAPE.match(version):
        fail(f"{version!r} is not a release version. Give the version of a release tag without its v, for "
             "example 0.6.0 or 0.6.0-rc.1.")
    core, _, pre = version.partition("-")
    if not pre:
        return core
    found = re.fullmatch(r"([a-z]+)\.?(\d+)", pre)
    if not found or found.group(1) not in PRERELEASE:
        fail(f"the prerelease {pre} of {version} has no form PyPI takes. Tag it -alpha.N, -beta.N or -rc.N.")
    return f"{core}{PRERELEASE[found.group(1)]}{int(found.group(2))}"


def requirement(dependency: str, version: str) -> str:
    """A dependency of pyproject.toml as the wheel requires it. The only dependencies are packages of the same
    release, such as `chronomock-win32-x64; sys_platform == "win32"`, so each is required at this release's
    version: the program a session runs is the one released with the code that runs it."""
    name, _, marker = (part.strip() for part in dependency.partition(";"))
    if not re.fullmatch(r"chronomock-[a-z0-9-]+", name):
        fail(f"the dependency {dependency!r} is not a package of this release. A dependency is written as its name "
             "and, after a semicolon, where it is needed, and gets the version of the release.")
    return f"{name}=={version}; {marker}" if marker else f"{name}=={version}"


def metadata(project: dict, version: str, package: Path = PACKAGE) -> bytes:
    lines = [
        "Metadata-Version: 2.4",
        f"Name: {project['name']}",
        f"Version: {version}",
        f"Summary: {project['description']}",
        f"Author: {', '.join(author['name'] for author in project['authors'])}",
        f"License-Expression: {project['license']}",
        *(f"License-File: {name}" for name in project["license-files"]),
        f"Keywords: {','.join(project['keywords'])}",
        *(f"Classifier: {classifier}" for classifier in project["classifiers"]),
        *(f"Project-URL: {label}, {url}" for label, url in project["urls"].items()),
        f"Requires-Python: {project['requires-python']}",
        *(f"Requires-Dist: {requirement(dependency, version)}" for dependency in project.get("dependencies", [])),
    ]
    readme = ""
    if "readme" in project:
        lines.append("Description-Content-Type: text/markdown")
        readme = "\n" + (package / project["readme"]).read_text(encoding="utf-8")
    for line in lines:
        if "\n" in line or "\r" in line:
            fail(f"a metadata field holds a line break: {line!r}")
    return ("\n".join(lines) + "\n" + readme).encode("utf-8")


def record_hash(data: bytes) -> str:
    return "sha256=" + base64.urlsafe_b64encode(hashlib.sha256(data).digest()).rstrip(b"=").decode()


def code() -> list[tuple[str, bytes]]:
    files = [(f"chronomock/{path.name}", path.read_bytes()) for path in sorted(SOURCE.iterdir())
             if path.is_file() and (path.suffix == ".py" or path.name == "py.typed")]
    if "chronomock/__init__.py" not in dict(files):
        fail(f"{SOURCE} holds no __init__.py")
    return files


def runtime_beside(library: Path, arch: str) -> tuple[bytes, list[str]]:
    """The unwinder of GCC beside a musl build of `library`, which the wheel brings, and the compilers that
    built it as its .comment section names them (`GCC: (Alpine 15.2.0) 15.2.0`), which its notice gives."""
    path = library.with_name(RUNTIME)
    if not path.is_file():
        fail(f"the musl library loads {RUNTIME}, which the wheel brings from beside it, and {path.parent} has none. "
             "Build the library with release/build-musl.sh, which puts the file there.")
    data = path.read_bytes()
    what = f"the {RUNTIME} beside the library"
    if elf_arch(data, what) != arch:
        fail(f"{what} is built for another processor than the library")
    needed = elf_needs(data, what)[0]
    if needed != [f"libc.musl-{arch}.so.1"]:
        fail(f"{what} loads {', '.join(needed)}, and the one built for musl loads libc.musl-{arch}.so.1 alone")
    built = list(dict.fromkeys(f"GCC: ({found.group(1).decode()}) {found.group(2).decode()}"
                               for found in re.finditer(rb"GCC: \(([ -~]{1,80}?)\) ([0-9][0-9.]{0,20})", data)))
    if not built:
        fail(f"{what} does not name the GCC that built it, so its notice could not say where its source is")
    # The notice sends the reader to the source of Alpine's GCC, which is true of no other build.
    if not all(name.startswith("GCC: (Alpine ") for name in built):
        fail(f"{what} was built by {', '.join(built)}, and its notice points to the source of the GCC of Alpine")
    return data, built


def runtime_licences(built: list[str]) -> list[tuple[str, bytes]]:
    """The notice of the unwinder of GCC a musl wheel brings, and the texts of its licence."""
    texts = " and ".join(RUNTIME_TEXTS)
    notice = "\n".join([
        f"{RUNTIME} in this wheel",
        "",
        "The date library in this wheel is built for musl (Alpine Linux and other musl systems) and loads the",
        f"unwinder of GCC, {RUNTIME}, which not every musl system has. The wheel brings that file beside the",
        "library, unchanged.",
        "",
        f"Built by: {', '.join(built)}",
        f"Licence: {RUNTIME_LICENCE}. The texts are beside this notice: {texts}.",
        "Source: the GCC release named above, https://gcc.gnu.org/, with the patches of the Alpine Linux package",
        "gcc, https://gitlab.alpinelinux.org/alpine/aports/-/tree/master/main/gcc (the history of that folder holds",
        "every version).",
        "",
    ])
    return [("libgcc/NOTICE.txt", notice.encode()),
            *((f"libgcc/{name}", path.read_bytes()) for name, path in RUNTIME_TEXTS.items())]


def build(library: Path, out: Path, release: str | None = None) -> Path:
    """Writes the wheel of the system `library` is built for into `out` and gives its path."""
    with open(PACKAGE / "pyproject.toml", "rb") as f:
        project = tomllib.load(f)["project"]
    version = pep440(release) if release else project["version"]
    data = library.read_bytes()
    form, tag = platform_tag(data)
    if library.name != LIBRARY_NAMES[form]:
        fail(f"{library.name} is not the name the package loads the library by on that system ({LIBRARY_NAMES[form]})")
    files = [(f"chronomock/{library.name}", data)]
    licences = [(name, (PACKAGE / name).read_bytes()) for name in project["license-files"]]
    if tag.startswith("musllinux_") and RUNTIME in elf_needs(data, "the Linux library")[0]:
        runtime, built = runtime_beside(library, elf_arch(data, "the Linux library"))
        files.append((f"chronomock/{RUNTIME}", runtime))
        licences += runtime_licences(built)
        project = {**project, "license": f"{project['license']} AND {RUNTIME_LICENCE}",
                   "license-files": [name for name, _ in licences]}
    stem = f"{project['name']}-{version}"
    info = f"{stem}.dist-info"
    entries = [*code(), *files, (f"{info}/METADATA", metadata(project, version)),
               *((f"{info}/licenses/{name}", body) for name, body in licences)]
    return write(out / f"{stem}-py3-none-{tag}.whl", info, tag, entries, {name for name, _ in files})


def write(path: Path, info: str, tag: str, entries: list[tuple[str, bytes]], executables: set[str]) -> Path:
    """Writes a wheel to `path` and gives `path`: `entries` - the code, the files beside it and the dist-info
    folder `info` without its WHEEL and RECORD, which this adds - for the platform `tag`, with the files of
    `executables` marked as programs."""
    wheel = f"Wheel-Version: 1.0\nGenerator: chronomock release/wheel.py\nRoot-Is-Purelib: false\nTag: py3-none-{tag}\n"
    entries = [*entries, (f"{info}/WHEEL", wheel.encode())]
    names = [name for name, _ in entries]
    if len(set(names)) != len(names):
        fail(f"the wheel would hold a file twice: {sorted({n for n in names if names.count(n) > 1})}")
    record = "".join(f"{name},{record_hash(body)},{len(body)}\n" for name, body in entries) + f"{info}/RECORD,,\n"
    entries.append((f"{info}/RECORD", record.encode()))
    path.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as archive:
        for name, body in entries:
            entry = zipfile.ZipInfo(name, date_time=STAMP)
            entry.compress_type = zipfile.ZIP_DEFLATED
            # Marked as made on Unix whatever system writes it, with the libraries and programs executable as
            # cargo leaves them: an entry marked as made on MS-DOS is installed by uv without its mode
            # (measured on the wheels of Testing Files Generator, 2026-11-09).
            entry.create_system = 3
            entry.external_attr = ((0o755 if name in executables else 0o644) | stat.S_IFREG) << 16
            archive.writestr(entry, body)
    return path


def main(argv: list[str]) -> None:
    if len(argv) not in (2, 3):
        fail("usage: wheel.py <library> <out> [<version>]")
    library = Path(argv[0])
    if not library.is_file():
        fail(f"{library} is not a file. Build the library first: cargo build --release -p chronomock-ffi")
    print(build(library.resolve(), Path(argv[1]).resolve(), argv[2] if len(argv) == 3 else None))


if __name__ == "__main__":
    main(sys.argv[1:])
