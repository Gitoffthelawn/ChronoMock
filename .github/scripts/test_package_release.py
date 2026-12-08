#!/usr/bin/env python3
"""The rule of which release the package workflows publish, checked before any of them uses it.

    python -m unittest discover -s .github/scripts -p test_package_release.py

pypi.yml, npm.yml and crates.yml run this first, so a rule that started publishing a draft, a release
candidate or an older release to npm fails as itself rather than as a package on a registry.
"""
import io
import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from unittest import mock

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import package_release  # noqa: E402  (the module under test sits beside this file)
from package_release import Refused, decide  # noqa: E402

PUBLISHED = {"isDraft": False, "isPrerelease": False}


class Decide(unittest.TestCase):
    def test_a_pull_request_makes_the_packages_of_its_tree_and_publishes_nothing(self):
        for registry in package_release.REGISTRIES:
            decision = decide(registry, "pull_request", "", "0.6.0-rc.1", None, None)
            self.assertEqual((decision.tag, decision.version, decision.publish), ("", "0.6.0-rc.1", False))

    def test_the_latest_stable_published_release_goes_to_every_registry(self):
        for event in ("release", "workflow_dispatch"):
            for registry in package_release.REGISTRIES:
                decision = decide(registry, event, "v0.6.0", "0.6.0", PUBLISHED, "v0.6.0")
                self.assertEqual((decision.tag, decision.version, decision.publish), ("v0.6.0", "0.6.0", True))

    def test_an_older_release_goes_to_pypi_and_crates_io_but_not_to_npm(self):
        for registry in ("pypi", "crates"):
            self.assertTrue(decide(registry, "workflow_dispatch", "v0.6.0", "0.6.0", PUBLISHED, "v0.7.0").publish)
        decision = decide("npm", "workflow_dispatch", "v0.6.0", "0.6.0", PUBLISHED, "v0.7.0")
        self.assertFalse(decision.publish)
        self.assertIn("not the latest release (v0.7.0)", decision.reason)
        # No release is the latest yet: nothing to fall back to, so npm waits too.
        self.assertFalse(decide("npm", "release", "v0.6.0", "0.6.0", PUBLISHED, None).publish)

    def test_a_release_candidate_is_made_and_tried_and_goes_nowhere(self):
        for registry in package_release.REGISTRIES:
            candidate = decide(registry, "release", "v0.6.0-rc.1", "0.6.0-rc.1",
                               {"isDraft": False, "isPrerelease": True}, "v0.6.0-rc.1")
            self.assertEqual((candidate.version, candidate.publish), ("0.6.0-rc.1", False))
            self.assertIn("release candidate", candidate.reason)
            # A stable version the owner marked as a prerelease on GitHub is held back the same way.
            marked = decide(registry, "release", "v0.6.0", "0.6.0", {"isDraft": False, "isPrerelease": True}, "v0.6.0")
            self.assertFalse(marked.publish)

    def test_a_draft_a_missing_release_or_a_tree_of_another_version_is_refused(self):
        cases = [
            ("v0.6.0", "0.6.0", {"isDraft": True, "isPrerelease": False}, "not published yet"),
            ("v0.6.0", "0.6.0", None, "has no release on GitHub"),
            ("v0.6.0", "0.6.0-rc.1", PUBLISHED, "says 0.6.0-rc.1 in its Cargo.toml"),
        ]
        for tag, tree, release, words in cases:
            for registry in package_release.REGISTRIES:
                with self.subTest(words=words, registry=registry), self.assertRaises(Refused) as caught:
                    decide(registry, "release", tag, tree, release, tag)
                self.assertIn(words, str(caught.exception))

    def test_a_tag_of_another_shape_or_another_event_is_refused(self):
        for tag in ["main", "v0.6", "0.6.0", "v0.6.0 ", "refs/tags/v0.6.0", "v0.6.0;x", "v0.6.0/../x", ""]:
            with self.subTest(tag=tag), self.assertRaises(Refused) as caught:
                decide("pypi", "workflow_dispatch", tag, "0.6.0", PUBLISHED, "v0.6.0")
            self.assertIn("is not a release tag", str(caught.exception))
        with self.assertRaises(Refused) as caught:
            decide("pypi", "push", "v0.6.0", "0.6.0", PUBLISHED, "v0.6.0")
        self.assertIn("not on push", str(caught.exception))

    def test_a_release_before_the_packages_is_refused(self):
        for tag in ["v0.5.0", "v0.5.9-rc.1", "v0.0.1"]:
            with self.subTest(tag=tag), self.assertRaises(Refused) as caught:
                decide("pypi", "workflow_dispatch", tag, tag[1:], PUBLISHED, tag)
            self.assertIn("came before the packages", str(caught.exception))
        # The candidates of the first one are tried like any other.
        self.assertFalse(decide("pypi", "release", "v0.6.0-rc.2", "0.6.0-rc.2", PUBLISHED, "v0.5.0").publish)
        self.assertTrue(decide("pypi", "release", "v1.0.0", "1.0.0", PUBLISHED, "v1.0.0").publish)


class Verified(unittest.TestCase):
    """The wait for phase D, on a clock and a sleep of the test's own."""

    def wait(self, answers):
        now, slept, asked = [0.0], [], iter(answers)

        def sleep(seconds):
            slept.append(seconds)
            now[0] += seconds

        return package_release.verified(lambda: next(asked), "v0.6.0", sleep=sleep, clock=lambda: now[0]), slept

    def test_the_wait_ends_when_the_newest_run_ended_well(self):
        running = [{"status": "in_progress", "conclusion": "", "url": "https://run/2"}]
        done = [{"status": "completed", "conclusion": "success", "url": "https://run/2"},
                {"status": "completed", "conclusion": "failure", "url": "https://run/1"}]
        url, slept = self.wait([[], running, done])
        self.assertEqual((url, len(slept)), ("https://run/2", 2))

    def test_a_run_that_ended_otherwise_or_never_ended_is_refused(self):
        # An earlier attempt that ended well does not stand for the newest one.
        for conclusion in ["failure", "cancelled", "timed_out"]:
            with self.subTest(conclusion=conclusion), self.assertRaises(Refused) as caught:
                self.wait([[{"status": "completed", "conclusion": conclusion, "url": "u"},
                            {"status": "completed", "conclusion": "success", "url": "v"}]])
            self.assertIn(f"ended with {conclusion}", str(caught.exception))
        forever = [[{"status": "queued", "conclusion": "", "url": "u"}]] * 1000
        with self.assertRaises(Refused) as caught:
            self.wait(forever)
        self.assertIn("did not end on v0.6.0 within 30 minutes (its run is queued)", str(caught.exception))
        with self.assertRaises(Refused) as caught:
            self.wait([[]] * 1000)
        self.assertIn("no run of it started", str(caught.exception))


class Main(unittest.TestCase):
    """The script as a workflow runs it, with the API answered here."""

    def run_main(self, argv, answers):
        asked = []

        def fake_gh(*args):
            asked.append(args)
            for start, (code, out, err) in answers.items():
                if args[:len(start)] == start:
                    return subprocess.CompletedProcess(args, code, out, err)
            raise AssertionError(f"asked the API something unexpected: {args}")

        folder = Path(tempfile.mkdtemp(prefix="package-release-test-"))
        self.addCleanup(shutil.rmtree, folder, ignore_errors=True)
        output = folder / "output"
        printed = io.StringIO()
        with mock.patch.object(package_release, "gh", fake_gh), \
                mock.patch.dict(os.environ, {"GITHUB_OUTPUT": str(output), "GITHUB_REPOSITORY": "owner/repo"}), \
                redirect_stdout(printed):
            code = package_release.main(argv)
        written = output.read_text(encoding="utf-8") if output.exists() else ""
        return code, written, printed.getvalue(), asked

    def answers(self, release=PUBLISHED, latest="v0.6.0", manifest='[workspace.package]\nversion = "0.6.0"\n',
                verification="success"):
        return {
            ("release", "view"): (0, json.dumps(release), "") if release else (1, "", "release not found"),
            ("api", "repos/owner/repo/releases/latest"): (0, latest + "\n", ""),
            ("api", "-H"): (0, manifest, ""),
            ("run", "list"): (0, json.dumps([{"status": "completed", "conclusion": verification, "url": "https://run/1"}]), ""),
        }

    def test_a_release_writes_its_tag_version_and_whether_it_is_published(self):
        code, written, printed, asked = self.run_main(["npm", "release", "v0.6.0"], self.answers())
        self.assertEqual(code, 0, printed)
        self.assertEqual(written, "tag=v0.6.0\nversion=0.6.0\npublish=true\n")
        # The tree's version is read at the tag, not from the branch the workflow runs on.
        self.assertIn(("api", "-H", "Accept: application/vnd.github.raw", "repos/owner/repo/contents/Cargo.toml?ref=v0.6.0"), asked)
        # The verification of this release, the one the release started.
        self.assertIn(("run", "list", "--repo", "owner/repo", "--workflow", "verify-release.yml", "--event", "release",
                       "--branch", "v0.6.0", "--limit", "5", "--json", "status,conclusion,url"), asked)
        code, written, _, _ = self.run_main(["npm", "release", "v0.6.0"], self.answers(latest="v0.7.0"))
        self.assertEqual((code, written), (0, "tag=v0.6.0\nversion=0.6.0\npublish=false\n"))

    def test_a_release_its_verification_failed_on_is_refused_and_a_run_by_hand_does_not_wait(self):
        code, written, printed, _ = self.run_main(["pypi", "release", "v0.6.0"], self.answers(verification="failure"))
        self.assertEqual((code, written), (1, ""))
        self.assertIn("ended with failure on v0.6.0 (https://run/1)", printed)
        code, written, printed, asked = self.run_main(["pypi", "workflow_dispatch", "v0.6.0"], self.answers(verification="failure"))
        self.assertEqual((code, written), (0, "tag=v0.6.0\nversion=0.6.0\npublish=true\n"), printed)
        self.assertFalse([args for args in asked if args[:2] == ("run", "list")])

    def test_a_refused_run_writes_nothing_and_a_tag_of_another_shape_asks_the_api_nothing(self):
        code, written, printed, asked = self.run_main(["pypi", "workflow_dispatch", "v0.6.0;x"], self.answers())
        self.assertEqual((code, written, asked), (1, "", []))
        self.assertIn("::error::", printed)
        code, written, printed, _ = self.run_main(["pypi", "workflow_dispatch", "v0.6.0"], self.answers(release=None))
        self.assertEqual((code, written), (1, ""))
        self.assertIn("has no release on GitHub", printed)

    def test_a_pull_request_reads_the_version_of_its_own_tree(self):
        code, written, printed, asked = self.run_main(["crates", "pull_request", ""], {})
        self.assertEqual((code, asked), (0, []), printed)
        version = package_release.version_in((package_release.ROOT / "Cargo.toml").read_text(encoding="utf-8"))
        self.assertEqual(written, f"tag=\nversion={version}\npublish=false\n")
        self.assertRegex(version, r"^\d+\.\d+\.\d+(-[0-9A-Za-z.]+)?$")

    def test_a_registry_this_script_does_not_know_is_refused(self):
        self.assertEqual(self.run_main(["docker", "release", "v0.6.0"], {})[0], 2)


if __name__ == "__main__":
    unittest.main()
