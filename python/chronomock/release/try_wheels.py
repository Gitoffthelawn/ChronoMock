# This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
# MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

"""Installs chronomock from the wheels of a release, as pip installs it from PyPI, and uses it.

    python release/try_wheels.py <dist> <version> [--session]

<dist> is a folder holding the wheels (in it or in its folders), <version> the version of the release tag
without its v. A fresh environment installs `chronomock==<version>` with no index, so pip picks the wheel of
this system by its tag, and takes the program package from its requirement on Windows. The package then
answers a question from an empty folder, so it is the installed one that answers, and with --session runs a
session of this Python, which ends with the code it is given. Ends with 1 and the reason when anything
differs, and prints the wheel pip chose.
"""

from __future__ import annotations

import importlib.util
import subprocess
import sys
import tempfile
from pathlib import Path

SPEC = importlib.util.spec_from_file_location("chronomock_wheel", Path(__file__).with_name("wheel.py"))
wheel = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(wheel)

QUESTION = """
import importlib.metadata as m, chronomock
answer = chronomock.calc(now="2026-12-01T09:30:00Z", zone="+01:00", base="2026-12-23T00:00:00",
                         steps=[{"shift": "+2bd"}], calendar="pl")
tag = [line for line in m.distribution("chronomock").read_text("WHEEL").splitlines() if line.startswith("Tag: ")]
print(answer["moment"]["iso"], m.version("chronomock"), chronomock.__file__, *tag, sep="\\n")
"""

# The application is the Python that runs this script, given as the first argument: the python.exe of an
# environment on Windows only starts another one. The session ends once the application has ended, so its
# exit code is there to read.
SESSION = """
import sys, time, importlib.metadata as m, chronomock, chronomock_win32_x64 as program
session = chronomock.session(sys.argv[1], args='-c "raise SystemExit(3)"')
until = time.monotonic() + 60
while time.monotonic() < until:
    try:
        session.state()
    except chronomock.ChronomockError as err:
        if err.key != "run.ended":
            raise
        break
    time.sleep(0.1)
session.end()
print(session.result.target_exit_code, m.version("chronomock-win32-x64"), program.PROGRAM, sep="\\n")
"""


def run(command: list[str], cwd: Path | None = None) -> str:
    done = subprocess.run(command, cwd=cwd, capture_output=True, text=True, encoding="utf-8")
    if done.returncode != 0:
        raise SystemExit(f"try_wheels: {' '.join(command[:3])}... ended with {done.returncode}:\n{done.stdout}\n{done.stderr}")
    return done.stdout


def expect(what: str, found: str, wanted: str) -> None:
    if found != wanted:
        raise SystemExit(f"try_wheels: {what} is {found!r}, and it should be {wanted!r}")


def main(argv: list[str]) -> None:
    session = "--session" in argv
    rest = [arg for arg in argv if arg != "--session"]
    if len(rest) != 2:
        raise SystemExit("usage: try_wheels.py <dist> <version> [--session]")
    dist, version = Path(rest[0]).resolve(), wheel.pep440(rest[1])
    folders = sorted({path.parent for path in dist.rglob("*.whl")})
    if not folders:
        raise SystemExit(f"try_wheels: {dist} holds no wheel")
    with tempfile.TemporaryDirectory(prefix="chronomock-try-") as temporary:
        place = Path(temporary)
        venv = place / "venv"
        run([sys.executable, "-m", "venv", str(venv)])
        python = venv / ("Scripts/python.exe" if sys.platform == "win32" else "bin/python")
        links = [arg for folder in folders for arg in ("--find-links", str(folder))]
        run([str(python), "-m", "pip", "install", "--no-index", *links, "--disable-pip-version-check", "--quiet",
             f"chronomock=={version}"])
        empty = place / "empty"
        empty.mkdir()
        # -X utf8, because -I leaves out the environment's PYTHONUTF8 and a path is printed.
        iso, installed, file, tag = run([str(python), "-I", "-X", "utf8", "-c", QUESTION], cwd=empty).splitlines()
        print(f"installed the wheel of {tag[len('Tag: '):]}: chronomock {installed} from {file}")
        expect("the installed version", installed, version)
        expect("the answer to the question", iso, "2026-12-29T00:00:00")
        if not Path(file).resolve().is_relative_to(venv.resolve()):
            raise SystemExit(f"try_wheels: chronomock was imported from {file}, not from the environment")
        if session:
            code, program_version, program = run([str(python), "-I", "-X", "utf8", "-c", SESSION, sys.executable],
                                                 cwd=empty).splitlines()
            print(f"a session ran {sys.executable} with chronomock-win32-x64 {program_version} from {program}")
            expect("the exit code of the application the session ran", code, "3")
            expect("the installed version of the program", program_version, version)
            if not Path(program).resolve().is_relative_to(venv.resolve()):
                raise SystemExit(f"try_wheels: the session ran the program {program}, not the environment's")


if __name__ == "__main__":
    main(sys.argv[1:])
