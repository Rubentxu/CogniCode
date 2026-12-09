#!/usr/bin/env python3
"""Regenerates or checks the `npm ls` golden of the npm fixture.

The inventory tests compare the offline npm reader against this golden, which
is the normalised output of `npm ls --all --json --package-lock-only` on the
fixture workspace. The tests never launch npm; this script is the only place
that does, and it runs outside the test suite.

    python3 -I npm_golden.py            # rewrite the golden
    python3 -I npm_golden.py --check    # fail if it is stale

The command answers from the committed `package-lock.json` alone: it runs
offline and against a registry that cannot be reached, so the golden is the
same on every machine. Paths and absolute locations are removed: packages are
`name@version`, a package installed from the registry keeps the URL the
lockfile records and a package of the tree has the source `path`.
"""

from __future__ import annotations

import json
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
FIXTURE = HERE / "npm-workspace"
GOLDEN = HERE / "npm-workspace.metadata.golden.json"
DEADLINE_SECONDS = 180
COMMAND = [
    "npm",
    "ls",
    "--all",
    "--json",
    "--package-lock-only",
    "--offline",
    "--registry=http://127.0.0.1:1/",
]


def tree() -> dict:
    result = subprocess.run(
        COMMAND,
        cwd=FIXTURE,
        capture_output=True,
        text=True,
        timeout=DEADLINE_SECONDS,
        check=False,
    )
    if result.returncode not in (0, 1):
        sys.exit(f"npm ls failed:\n{result.stderr}")
    try:
        return json.loads(result.stdout)
    except json.JSONDecodeError as error:
        sys.exit(f"npm ls did not answer with a tree:\n{error}\n{result.stderr}")


def source_of(resolved: str | None) -> str:
    """The source of a package: the URL the lockfile records, or `path`."""
    if not resolved or resolved.startswith("file:"):
        return "path"
    return resolved


def collect(raw: dict) -> tuple[list[dict], list[dict], list[str]]:
    """The nodes, the edges and the workspace members of the tree."""
    nodes: list[dict] = []
    edges: list[dict] = []

    def walk(name: str, node: dict, parent: str | None) -> None:
        version = node.get("version")
        identifier = f"{name}@{version}"
        nodes.append(
            {
                "id": identifier,
                "name": name,
                "version": version,
                "resolved": node.get("resolved"),
            }
        )
        if parent is not None:
            edges.append({"from": parent, "to": identifier})
        for child, child_node in (node.get("dependencies") or {}).items():
            walk(child, child_node, identifier)

    root_name = raw.get("name")
    root_version = raw.get("version")
    root_id = f"{root_name}@{root_version}"
    nodes.append(
        {
            "id": root_id,
            "name": root_name,
            "version": root_version,
            "resolved": None,
        }
    )
    for child, child_node in (raw.get("dependencies") or {}).items():
        walk(child, child_node, root_id)

    # A package npm lists twice keeps the source of the first occurrence.
    sources: dict[tuple[str, str], str] = {}
    for node in nodes:
        key = (node["name"], node["version"])
        if node["resolved"] and key not in sources:
            sources[key] = source_of(node["resolved"])

    # One package per installation: npm lists an installation again wherever
    # another package reaches it.
    installations: list[dict] = []
    seen: set[tuple[str, str, str]] = set()
    for node in nodes:
        source = sources.get((node["name"], node["version"]), "path")
        key = (node["name"], node["version"], source)
        if key in seen:
            continue
        seen.add(key)
        installations.append(
            {
                "name": node["name"],
                "version": node["version"],
                "source": source,
            }
        )

    # The identity of a package: `name@version`, and the source only when two
    # installations share it.
    counts: dict[tuple[str, str], int] = {}
    for package in installations:
        key = (package["name"], package["version"])
        counts[key] = counts.get(key, 0) + 1
    packages = []
    for package in installations:
        key = (package["name"], package["version"])
        identifier = f"{package['name']}@{package['version']}"
        if counts[key] > 1:
            identifier = f"{identifier}#{package['source']}"
        packages.append({"id": identifier, **package})

    members = [f"{root_name}@{root_version}"]
    for node in packages:
        if node["id"] == root_id:
            continue
        if node["source"] == "path" and node["id"] not in members:
            members.append(node["id"])

    return packages, edges, sorted(members)


def normalise(raw: dict) -> dict:
    packages, edges, members = collect(raw)
    return {
        "command": "npm ls --all --json --package-lock-only",
        "workspace_members": members,
        "packages": sorted(packages, key=lambda package: package["id"]),
        "edges": sorted(edges, key=lambda edge: (edge["from"], edge["to"])),
    }


def render() -> str:
    return json.dumps(normalise(tree()), indent=2, sort_keys=True) + "\n"


def main() -> int:
    text = render()
    if "--check" in sys.argv[1:]:
        if not GOLDEN.exists() or GOLDEN.read_text() != text:
            print(f"{GOLDEN.name} is stale: rerun without --check", file=sys.stderr)
            return 1
        print(f"{GOLDEN.name} is current")
        return 0
    GOLDEN.write_text(text)
    print(f"wrote {GOLDEN.name}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
