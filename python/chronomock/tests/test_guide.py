# This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
# MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

"""The Python examples of the library guide (site/pages/library/en.html) and of this package's README, run.

Every block the guide marks `data-example="python"` runs here on the library under test. The first is the
lines the guide says every later block starts from, so it runs before each of them. The README's blocks
run on their own. A block that fails is an example that does not do what its page says. The examples of
sessions need an application of the reader's and are left out: the guide marks them `python-session`,
and in the README they are the blocks that start a session.
"""

from __future__ import annotations

import html
import re
import unittest
from unittest import mock

from helpers import PACKAGE, REPO, ask

import chronomock

GUIDE = REPO / "site" / "pages" / "library" / "en.html"
README = PACKAGE / "README.md"

GUIDE_BLOCK = re.compile(r'<pre class="term" data-example="python">(.*?)</pre>', re.S)
TAG = re.compile(r"<[^>]+>")
README_BLOCK = re.compile(r"^```python\n(.*?)^```", re.S | re.M)

QUESTIONS = ask()


def guide_blocks(page: str) -> list[str]:
    """The text of each Python block of the guide: tags out, entities back to their characters."""
    return [html.unescape(TAG.sub("", block)) for block in GUIDE_BLOCK.findall(page)]


def readme_blocks(text: str) -> list[str]:
    """The Python blocks of a README that run without an application."""
    return [block for block in README_BLOCK.findall(text) if "session(" not in block]


def run(source: str, name: str) -> None:
    """Runs an example as a reader would, with `import chronomock` giving the package whose questions are
    asked of the library under test rather than of a wheel's."""
    with mock.patch.multiple(chronomock, calc=QUESTIONS.calc, analyze=QUESTIONS.analyze,
                             presets=QUESTIONS.presets, calendars=QUESTIONS.calendars):
        exec(compile(source, name, "exec"), {"__name__": name})


class Guide(unittest.TestCase):
    def test_every_example_of_the_guide_runs_and_its_asserts_hold(self):
        blocks = guide_blocks(GUIDE.read_text(encoding="utf-8"))
        # Counted, because a page that lost its marks would pass by running nothing.
        self.assertGreaterEqual(len(blocks), 25, "the guide has lost its Python examples")
        start, *examples = blocks
        self.assertIn("PRESENT =", start, "the first block is the one the others start from")
        for number, block in enumerate(examples, start=2):
            with self.subTest(block=number, first_line=block.strip().splitlines()[0]):
                run(f"{start}\n{block}", f"guide block {number}")

    def test_every_example_of_the_readme_runs_and_its_asserts_hold(self):
        blocks = readme_blocks(README.read_text(encoding="utf-8"))
        self.assertGreaterEqual(len(blocks), 1, "the README has lost its example")
        for number, block in enumerate(blocks, start=1):
            with self.subTest(block=number):
                run(block, f"README block {number}")


class Canaries(unittest.TestCase):
    """The checks above, on examples that are wrong on purpose."""

    def test_an_example_whose_result_is_wrong_fails(self):
        start = 'import chronomock\nPRESENT = {"now": "2026-12-01T09:30:00Z", "zone": "+01:00"}\n'
        with self.assertRaises(AssertionError):
            run(start + 'assert chronomock.calc(**PRESENT)["moment"]["iso"] == "2026-12-02T00:00:00"', "canary")
        run(start + 'assert chronomock.calc(**PRESENT)["moment"]["iso"] == "2026-12-01T00:00:00"', "canary")

    def test_a_block_is_read_as_its_text_and_only_python_is_read(self):
        page = ('<pre class="term" data-example="python">x = 1 <span class="c"># a &lt;b&gt; &amp; "c"</span></pre>\n'
                '<pre class="term" data-example="python-session">s = 1</pre>\n'
                '<pre class="term" data-example="node">y = 1</pre>')
        self.assertEqual(guide_blocks(page), ['x = 1 # a <b> & "c"'])
        readme = "```python\na = 1\n```\n\n```python\nwith chronomock.session('x') as s:\n    pass\n```\n"
        self.assertEqual(readme_blocks(readme), ["a = 1\n"])


if __name__ == "__main__":
    unittest.main()
