#!/usr/bin/env python3
"""Regenerates or checks the native resolution of the native fixture.

The native fixture is the workspace with a Git source, a feature the
resolution enables and edges between two packages that are not workspace
members: a lockfile records none of the three. This script is the only
place that runs the package manager on it, and it runs outside the test
suite: the tests read the files it writes and never launch anything.

    python3 -I native_golden.py            # rewrite the files
    python3 -I native_golden.py --check    # fail if they are stale

Two files are written:

* `native-workspace.metadata.json` — what `cargo metadata` published, with
  the absolute paths of the machine replaced by `<workspace>` and
  `<cargo-home>`. The paths carry no resolution: the names, the versions,
  the sources, the features and the kinds of the edges are the ones the
  tool published, and the reader of the file never looks at a path.
* `native-workspace.metadata.golden.json` — the facts the resolution
  states, normalised: every package with its resolved features and its
  source, and every edge with the kind and the target of each one.

The resolution runs with `--locked --offline`: the lockfile is not changed
and nothing is downloaded. The build script of the fixture leaves a marker
behind, and the script refuses a resolution that left one: resolving
compiles nothing, so no build script runs.
"""

from __future__ import annotations

import json
import shutil
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
FIXTURE = HERE / "native-workspace"
METADATA = HERE / "native-workspace.metadata.json"
GOLDEN = HERE / "native-workspace.metadata.golden.json"
MARKER = FIXTURE / "app" / "build-script-ran"
DEADLINE_SECONDS = 300
COMMAND = ["cargo", "metadata", "--locked", "--offline", "--format-version", "1"]


def run(argv: list[str]) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        argv,
        cwd=FIXTURE,
        capture_output=True,
        text=True,
        timeout=DEADLINE_SECONDS,
        check=False,
    )

def metadata() -> dict:
    """The publication of the tool, resolved offline.

    The cache of the machine may be cold: the first resolution of the
    fixture needs the Git source and the registry crates it pins, and
    nothing else is downloaded afterwards. The lockfile is never changed:
    `--locked` refuses a change.
    """
    shutil.rmtree(MARKER, ignore_errors=True)
    resolved = run(COMMAND)
    if resolved.returncode != 0:
        fetched = run(["cargo", "fetch", "--locked"])
        if fetched.returncode != 0:
            sys.exit(f"cargo fetch failed:\n{fetched.stderr}")
        resolved = run(COMMAND)
        if resolved.returncode != 0:
            sys.exit(f"cargo metadata failed:\n{resolved.stderr}")
    if MARKER.exists():
        sys.exit(
            f"{MARKER} exists: the resolution ran a build script, and it must not"
        )
    return json.loads(resolved.stdout)


def normalise_paths(raw: dict) -> dict:
    """The absolute paths of the machine become placeholders.

    The workspace is named first, because it lies inside the home of the
    user: the rest of the paths —the registry cache and the Git checkout of
    the machine— are replaced by the home that holds them. No path of the
    publication carries a resolution: the names, the versions, the sources,
    the features and the kinds of the edges are the ones the tool published.
    """
    text = json.dumps(raw, indent=2, sort_keys=True)
    for path, placeholder in (
        (str(FIXTURE), "<workspace>"),
        (str(Path.home()), "<home>"),
    ):
        text = text.replace(path, placeholder)
    return json.loads(text)


def source_of(raw: dict) -> str:
    return raw["source"] if raw.get("source") else "path"


def normalise(raw: dict) -> dict:
    ids: dict[str, str] = {}
    packages = []
    for package in raw["packages"]:
        ids[package["id"]] = f"{package['name']}@{package['version']}"
        packages.append(
            {
                "id": ids[package["id"]],
                "name": package["name"],
                "version": package["version"],
                "source": source_of(package),
            }
        )
    features: dict[str, list[str]] = {}
    edges = []
    for node in raw["resolve"]["nodes"]:
        features[ids[node["id"]]] = sorted(node.get("features", []))
        for dep in node["deps"]:
            edges.append(
                {
                    "from": ids[node["id"]],
                    "to": ids[dep["pkg"]],
                    "kinds": sorted(
                        (
                            {"kind": k["kind"] or "normal", "target": k["target"]}
                            for k in dep["dep_kinds"]
                        ),
                        key=lambda k: json.dumps(k, sort_keys=True),
                    ),
                }
            )
    for package in packages:
        package["features"] = features.get(package["id"], [])
    return {
        "command": "cargo metadata --locked --offline --format-version 1",
        "workspace_members": sorted(ids[member] for member in raw["workspace_members"]),
        "packages": sorted(packages, key=lambda package: package["id"]),
        "edges": sorted(edges, key=lambda edge: (edge["from"], edge["to"])),
    }


def render(document: dict) -> str:
    return json.dumps(document, indent=2, sort_keys=True) + "\n"


def main() -> int:
    raw = metadata()
    documents = {
        METADATA: render(normalise_paths(raw)),
        GOLDEN: render(normalise(raw)),
    }
    if "--check" in sys.argv[1:]:
        stale = [
            path.name
            for path, text in documents.items()
            if not path.exists() or path.read_text() != text
        ]
        if stale:
            print(f"{', '.join(stale)} is stale: rerun without --check", file=sys.stderr)
            return 1
        print(f"{', '.join(path.name for path in documents)} are current")
        return 0
    for path, text in documents.items():
        path.write_text(text)
        print(f"wrote {path.name}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
