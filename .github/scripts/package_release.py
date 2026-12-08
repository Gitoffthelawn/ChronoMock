#!/usr/bin/env python3
"""Which release the package workflows make packages of, and whether a registry gets them.

    python .github/scripts/package_release.py <registry> <event> [<tag>]

<registry> is pypi, npm or crates. <event> is the event that started the workflow: release (a release was
published, and <tag> is its tag), workflow_dispatch (a run by hand, with a tag) or pull_request (no tag).
Writes `tag`, `version` and `publish` to $GITHUB_OUTPUT when it is set, and prints them with the reason.

The rule, the same for pypi.yml, npm.yml and crates.yml:

* A pull request makes and tries the packages of its own tree, at the version its Cargo.toml says, and
  publishes nothing.
* A release goes to a registry only when it is published on GitHub and stable. A release candidate is made
  and tried the way a pull request's tree is, and goes nowhere: the registries get stable releases alone.
* npm gets a release only while it is the latest one. npm points `latest` at whatever was published last,
  so an older release published after a newer one would send every `npm install chronomock` back to it.
  pip and cargo install the highest version whatever order the versions came in, so PyPI and crates.io
  take an older release too (a run by hand, after one that failed).
* The tree of the tag carries the tag's version, read from its Cargo.toml: the packages are made of that
  tree, and crates.io takes the version from that file.
* On a published release, the packages wait for "Verify the published release", which starts with them,
  to check the release the way a user does, and go on only when it ended well. A run by hand is the
  owner's own word that the release is sound, so it does not wait.

The release is asked of the API rather than taken from the event, because a run by hand has no event to
read, and a draft must never reach a registry.
"""
from __future__ import annotations

import json
import os
import re
import subprocess
import sys
import time
import tomllib
from collections.abc import Callable
from dataclasses import dataclass
from pathlib import Path

REGISTRIES = {"pypi": "PyPI", "npm": "npm", "crates": "crates.io"}
TAG_SHAPE = re.compile(r"^v\d+\.\d+\.\d+(-[0-9A-Za-z.]+)?$")
# The first release with packages: the trees of the ones before hold none to make.
FIRST = (0, 6, 0)
ROOT = Path(__file__).resolve().parents[2]
# Phase D takes under a minute (measured on v0.3.0 to v0.6.0-rc.1, 34 to 44 s), and a queue for runners
# can add some. Past this the packages stop and say so rather than wait for a run that never came.
VERIFICATION_MINUTES = 30
POLL_SECONDS = 20


class Refused(Exception):
    """A run that cannot go on, with what to do instead."""


@dataclass(frozen=True)
class Decision:
    tag: str
    version: str
    publish: bool
    reason: str


def decide(registry: str, event: str, tag: str, tree_version: str, release: dict | None, latest: str | None) -> Decision:
    """The decision for a run of `event`: `tag` is the release tag (empty for a pull request), `tree_version`
    the version in the Cargo.toml of the tree the packages are made of, `release` the release of the tag as
    the API gives it (`isDraft`, `isPrerelease`), or None when there is none, and `latest` the tag of the
    latest release, or None when there is none."""
    where = REGISTRIES[registry]
    if event == "pull_request":
        return Decision("", tree_version, False,
                        f"a pull request makes and tries the packages of its tree at {tree_version}, and {where} gets nothing")
    version = release_version(event, tag)
    if tree_version != version:
        raise Refused(f"the tree of {tag} says {tree_version} in its Cargo.toml, so its packages would not carry the "
                      "version of the release. Tag the commit that sets the version.")
    if release is None:
        raise Refused(f"{tag} has no release on GitHub, and a registry only ever gets what people can download")
    if release["isDraft"]:
        raise Refused(f"{tag} is not published yet, and a registry only ever gets what people can download. Publish "
                      "the release, and the packages follow once it is verified.")
    if "-" in version or release["isPrerelease"]:
        return Decision(tag, version, False,
                        f"{tag} is a release candidate, so its packages are made and tried and {where} gets nothing. "
                        "The registries get stable releases alone.")
    if registry == "npm" and latest != tag:
        return Decision(tag, version, False,
                        f"{tag} is not the latest release ({latest}), and npm points latest at whatever it gets last, so "
                        "publishing it would send every install back to it. Its packages are made and tried only.")
    return Decision(tag, version, True, f"{tag} goes to {where} once the owner approves the run")


def release_version(event: str, tag: str) -> str:
    """The version of the release tag of a run that is not a pull request's. Checked before the tag goes
    into any question to the API."""
    if event not in ("release", "workflow_dispatch"):
        raise Refused(f"the packages are made of a published release, by hand or for a pull request, not on {event}")
    if not TAG_SHAPE.match(tag):
        raise Refused(f'"{tag}" is not a release tag. Run this workflow with the tag of a published release, such as v0.6.0.')
    if tuple(int(part) for part in tag[1:].split("-")[0].split(".")) < FIRST:
        raise Refused(f"{tag} came before the packages, which start with v{'.'.join(map(str, FIRST))}")
    return tag[1:]


def verified(runs: Callable[[], list[dict]], tag: str, sleep: Callable[[float], None] = time.sleep,
             clock: Callable[[], float] = time.monotonic) -> str:
    """Waits for the newest run of "Verify the published release" on the release of `tag`, as `runs` lists
    them (newest first, each with `status`, `conclusion` and `url`), and gives its address once it ended well.
    A run that ended otherwise, or none that ended in time, is refused."""
    until = clock() + VERIFICATION_MINUTES * 60
    while True:
        listed = runs()
        if listed and listed[0]["status"] == "completed":
            newest = listed[0]
            if newest["conclusion"] != "success":
                raise Refused(f"Verify the published release ended with {newest['conclusion']} on {tag} ({newest['url']}), "
                              "so its packages are not made. Fix the release, run that verification again, and then "
                              "run this workflow by hand with the tag.")
            return newest["url"]
        if clock() >= until:
            state = f"its run is {listed[0]['status']}" if listed else "no run of it started"
            raise Refused(f"Verify the published release did not end on {tag} within {VERIFICATION_MINUTES} minutes "
                          f"({state}). Once it ends well, run this workflow by hand with the tag.")
        sleep(POLL_SECONDS)


# --- What the decision is made of --------------------------------------------------------------------


def gh(*args: str) -> subprocess.CompletedProcess:
    return subprocess.run(["gh", *args], capture_output=True, text=True, encoding="utf-8")


def release_of(repo: str, tag: str) -> dict | None:
    done = gh("release", "view", tag, "--repo", repo, "--json", "isDraft,isPrerelease")
    if done.returncode != 0:
        if "not found" in done.stderr.lower():
            return None
        raise Refused(f"GitHub did not say what the release {tag} is ({done.stderr.strip()}). Once GitHub answers "
                      "again, run this workflow by hand with the tag.")
    return json.loads(done.stdout)


def latest_of(repo: str) -> str | None:
    done = gh("api", f"repos/{repo}/releases/latest", "--jq", ".tag_name")
    if done.returncode != 0:
        if "not found" in done.stderr.lower():
            return None
        raise Refused(f"GitHub did not say which release is the latest ({done.stderr.strip()}). Once GitHub answers "
                      "again, run this workflow by hand with the tag.")
    return done.stdout.strip()


def verification_runs(repo: str, tag: str) -> list[dict]:
    """The runs of phase D a published release of `tag` started, newest first."""
    done = gh("run", "list", "--repo", repo, "--workflow", "verify-release.yml", "--event", "release", "--branch", tag,
              "--limit", "5", "--json", "status,conclusion,url")
    if done.returncode != 0:
        raise Refused(f"GitHub did not list the runs of Verify the published release on {tag} "
                      f"({done.stderr.strip()}). Once GitHub answers again, run this workflow by hand with the tag.")
    return json.loads(done.stdout)


def version_in(manifest: str) -> str:
    try:
        return tomllib.loads(manifest)["workspace"]["package"]["version"]
    except (tomllib.TOMLDecodeError, KeyError) as err:
        raise Refused(f"Cargo.toml has no version under [workspace.package] ({err}), and the packages take their "
                      "version from there. Set it there in the commit the release is tagged on.") from err


def tree_version(repo: str, tag: str) -> str:
    """The version in the Cargo.toml of the tag's tree, asked of the API: a run by hand runs the code of the
    branch it was started on, which is not the tag's tree."""
    if not tag:
        return version_in((ROOT / "Cargo.toml").read_text(encoding="utf-8"))
    done = gh("api", "-H", "Accept: application/vnd.github.raw", f"repos/{repo}/contents/Cargo.toml?ref={tag}")
    if done.returncode != 0:
        raise Refused(f"GitHub did not give the Cargo.toml of {tag} ({done.stderr.strip()}). Check that the tag is "
                      "pushed, then run this workflow by hand with it.")
    return version_in(done.stdout)


def main(argv: list[str]) -> int:
    if len(argv) not in (2, 3) or argv[0] not in REGISTRIES:
        print("usage: package_release.py pypi|npm|crates <event> [<tag>]", file=sys.stderr)
        return 2
    registry, event, tag = argv[0], argv[1], argv[2] if len(argv) == 3 else ""
    repo = os.environ.get("GITHUB_REPOSITORY", "donislawdev/ChronoMock")
    try:
        if event == "pull_request":
            decision = decide(registry, event, "", tree_version(repo, ""), None, None)
        else:
            release_version(event, tag)
            if event == "release":
                print(f"verified by {verified(lambda: verification_runs(repo, tag), tag)}")
            decision = decide(registry, event, tag, tree_version(repo, tag), release_of(repo, tag),
                              latest_of(repo) if registry == "npm" else None)
    except Refused as err:
        print(f"::error::{err}")
        return 1
    lines = [f"tag={decision.tag}", f"version={decision.version}", f"publish={str(decision.publish).lower()}"]
    output = os.environ.get("GITHUB_OUTPUT")
    if output:
        with open(output, "a", encoding="utf-8") as f:
            f.write("".join(line + "\n" for line in lines))
    print(*lines, sep="\n")
    print(f"::notice::{decision.reason}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
