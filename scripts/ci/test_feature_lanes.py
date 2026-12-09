#!/usr/bin/env python3
"""The feature lane contract: every declared feature has to be in a lane.

The gate ran with the default features. The code behind a feature that is not
default lives behind a `cfg`, so the three steps of `scripts/test-gate.sh` did
not compile it and did not run its tests: that code could break with the gate
in green.

This contract is what stops that from being true again. The declaration of the
lanes lives in ONE file, `scripts/feature-lanes.sh`, which the gate loads to
turn the features on and which this contract reads to know which features
exist. The two questions it asks are:

  1. Does every feature a `Cargo.toml` declares appear in the lane?
  2. Does the gate run the lane the declaration names?

The first one is the one that fails closed: a feature that is declared and
absent from the inventory is a feature nobody looks at, and the contract names
it.

The contract does not run cargo: it reads the manifests with `tomllib` and the
declaration file with a regular expression. The reading is the part that
decides, and cargo is the part that measures.

Run:
    python3 scripts/ci/test_feature_lanes.py
"""

from __future__ import annotations

import re
import sys
import tempfile
import tomllib
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
DECLARATION = REPO_ROOT / "scripts" / "feature-lanes.sh"
GATE = REPO_ROOT / "scripts" / "test-gate.sh"

PACKAGES_VARIABLE = "FEATURE_LANE_PACKAGES"
FEATURES_VARIABLE = "FEATURE_LANE_FEATURES"

failures: list[str] = []


def check(condition: bool, message: str) -> None:
    if not condition:
        failures.append(message)


# --------------------------------------------------------------------------
# The reading: what each manifest declares, and what the lane file declares
# --------------------------------------------------------------------------
def _manifest(path: Path) -> dict:
    return tomllib.loads(path.read_text(encoding="utf-8"))


def _optional_dependencies(data: dict) -> set[str]:
    """The optional dependencies of a package, from every dependency table."""
    optional: set[str] = set()
    for section, body in data.items():
        if not section.endswith("dependencies") or not isinstance(body, dict):
            continue
        for dependency, spec in body.items():
            if isinstance(spec, dict) and spec.get("optional"):
                optional.add(dependency)
    return optional


def _implicit_features(data: dict) -> set[str]:
    """The features cargo creates for the optional dependencies that have none.

    An optional dependency is a feature of the same name, UNLESS every mention
    of it in `[features]` uses the `dep:` syntax: `dep:` says "this is a
    dependency, not a feature of mine", and cargo does not create the implicit
    one for it. A mention without `dep:` keeps it: an optional dependency
    `foo` becomes an implicit feature named `foo` unless every mention of it
    in `[features]` says `dep:foo`. `cognicode-graph-algos` is the `dep:`
    case: its `petgraph-adapter` feature is `dep:petgraph`, so cargo creates
    no feature named `petgraph` there.
    """
    optional = _optional_dependencies(data)
    mentions: dict[str, set[str]] = {}
    for values in data.get("features", {}).values():
        for value in values:
            if value.startswith("dep:"):
                mentions.setdefault(value[4:], set()).add("dep")
            elif value in optional:
                mentions.setdefault(value, set()).add("plain")
    return {
        dependency
        for dependency in optional
        if "plain" in mentions.get(dependency, set()) or dependency not in mentions
    }


def package_features(manifest: Path) -> tuple[str, set[str], set[str]]:
    """The name of a package, every feature it declares, and the default ones.

    The default ones are the features the default build already turns on: they
    are in the default lane, and they are not the business of this contract.
    """
    data = _manifest(manifest)
    name = data["package"]["name"]
    table = data.get("features", {})
    defaults = set(table.get("default", []))
    declared = (set(table) - {"default"}) | _implicit_features(data)
    return name, declared, defaults


def workspace_packages(root: Path) -> dict[str, tuple[set[str], set[str]]]:
    """Every member of the workspace: its name, its features and its defaults."""
    manifest = _manifest(root / "Cargo.toml")
    workspace = manifest.get("workspace", {})
    excluded = {str(entry) for entry in workspace.get("exclude", [])}
    packages: dict[str, tuple[set[str], set[str]]] = {}
    for entry in workspace.get("members", []):
        relative = str(entry)
        if relative in excluded:
            continue
        member = root / relative / "Cargo.toml"
        if not member.is_file():
            raise FileNotFoundError(f"the workspace member {relative} has no manifest")
        name, declared, defaults = package_features(member)
        packages[name] = (declared, defaults)
    return packages


def required_features(packages: dict[str, tuple[set[str], set[str]]]) -> dict[str, set[str]]:
    """The features no default build turns on: the ones that need a lane."""
    return {
        name: declared - defaults
        for name, (declared, defaults) in packages.items()
        if declared - defaults
    }


def declaration(path: Path) -> dict[str, list[str]]:
    """The two variables of the declaration file, as lists of words."""
    if not path.is_file():
        return {PACKAGES_VARIABLE: [], FEATURES_VARIABLE: []}
    text = path.read_text(encoding="utf-8")
    declared: dict[str, list[str]] = {}
    for name in (PACKAGES_VARIABLE, FEATURES_VARIABLE):
        match = re.search(rf'^{name}="([^"]*)"', text, re.M)
        declared[name] = match.group(1).split() if match else []
    return declared


def inventory(declared: dict[str, list[str]]) -> set[tuple[str, str]]:
    """The inventory of the declaration: the (package, feature) pairs it names."""
    entries: set[tuple[str, str]] = set()
    for entry in declared.get(FEATURES_VARIABLE, []):
        package, _, feature = entry.partition(":")
        if package and feature:
            entries.add((package, feature))
    return entries


def orphan_features(
    required: dict[str, set[str]], covered: set[tuple[str, str]]
) -> list[tuple[str, str]]:
    """The features that are declared in a manifest and that no lane turns on."""
    orphans: list[tuple[str, str]] = []
    for package, features in sorted(required.items()):
        for feature in sorted(features):
            if (package, feature) not in covered:
                orphans.append((package, feature))
    return orphans


# --------------------------------------------------------------------------
# Part 1: every declared feature has to be in a lane
# --------------------------------------------------------------------------
def test_every_declared_feature_is_in_a_lane() -> None:
    """A feature that no lane turns on is a feature nobody looks at.

    This is the check that fails closed: the inventory of
    `scripts/feature-lanes.sh` has to name every feature that the default
    build leaves off. A feature added to a `Cargo.toml` without an entry in the
    inventory is named here, and the contract is red.
    """
    declared = declaration(DECLARATION)
    required = required_features(workspace_packages(REPO_ROOT))
    covered = inventory(declared)
    orphans = orphan_features(required, covered)
    check(
        not orphans,
        "a Cargo.toml declares these features and no lane turns them on: "
        f"{orphans}",
    )
    check(
        bool(covered),
        "the inventory of the feature lane is empty: the lane would measure "
        "nothing",
    )


def test_the_inventory_names_features_that_exist() -> None:
    """The inventory may not name a feature that is not there.

    A stale entry (the feature was renamed) or a typo (the feature never
    existed) is a hole in the other direction: the declaration would claim a
    lane for a feature that nobody can turn on.
    """
    declared = declaration(DECLARATION)
    packages = workspace_packages(REPO_ROOT)
    unknown: list[str] = []
    for package, feature in sorted(inventory(declared)):
        if package not in packages:
            unknown.append(f"{package}:{feature} (the package does not exist)")
            continue
        features, _defaults = packages[package]
        if feature not in features:
            unknown.append(f"{package}:{feature} (the feature does not exist)")
    check(
        not unknown,
        "the inventory names features that do not exist: " f"{unknown}",
    )


def test_the_lane_packages_are_the_packages_of_the_inventory() -> None:
    """The lane selects the packages of its inventory, and no others.

    A package that declares features and is not selected is a package whose
    features the lane never turns on; a selected package with no feature in
    the inventory is a selection that measures the same thing twice.
    """
    declared = declaration(DECLARATION)
    selected = set(declared.get(PACKAGES_VARIABLE, []))
    named = {package for package, _feature in inventory(declared)}
    check(
        selected == named,
        "the packages of the lane and the packages of the inventory are not the "
        f"same: selected={sorted(selected)}, in the inventory={sorted(named)}",
    )
    packages = workspace_packages(REPO_ROOT)
    missing = sorted(package for package in named if package not in packages)
    check(
        not missing,
        f"the lane selects packages that are not members of the workspace: {missing}",
    )


# --------------------------------------------------------------------------
# Part 2: the gate runs the lane the declaration names
# --------------------------------------------------------------------------
def test_the_gate_runs_the_lane_it_declares() -> None:
    """The gate loads the declaration and turns on the features it names.

    The declaration is the single owner of the lane. A gate that carries its
    own list of features would be a second owner, and the contract would be
    watching a list nobody runs.
    """
    if not GATE.is_file():
        check(False, "scripts/test-gate.sh does not exist")
        return
    source = GATE.read_text(encoding="utf-8")
    check(
        "scripts/feature-lanes.sh" in source,
        "scripts/test-gate.sh does not load scripts/feature-lanes.sh: the lane "
        "has no single owner",
    )
    check(
        PACKAGES_VARIABLE in source and FEATURES_VARIABLE in source,
        "scripts/test-gate.sh does not use the variables of the lane: the gate "
        "measures a list that is not the declared one",
    )
    check(
        "--features" in source,
        "scripts/test-gate.sh does not turn features on in the test step",
    )
    check(
        re.search(r'--features\s+"\$\{FEATURE_LANE_FEATURE_ARGS\}"', source) is not None,
        "the test step of the lane does not turn on the inventory of features: "
        "the declaration and the run may not be talking about the same lane",
    )
    check(
        re.search(r'"\$\{FEATURE_LANE_PKG_ARGS\[@\]\}"', source) is not None,
        "the test step of the lane does not select the declared packages",
    )
    check(
        re.search(r"for entry in \$\{FEATURE_LANE_FEATURES\}", source) is not None,
        "scripts/test-gate.sh does not build the `--features` out of the "
        "declared inventory",
    )


def test_the_gate_compiles_every_feature_in_its_verdict() -> None:
    """The compile with every feature is a step of the gate, not a comment.

    `cargo check --workspace --all-features --all-targets` has to be a step
    whose failure is the gate's failure: a step that is not in the verdict is
    a step that can fail without anyone finding out.
    """
    if not GATE.is_file():
        check(False, "scripts/test-gate.sh does not exist")
        return
    source = GATE.read_text(encoding="utf-8")
    pattern = re.compile(
        r'run_step\s+"[^"]*"\s+cargo check --workspace --all-features --all-targets'
    )
    check(
        bool(pattern.search(source)),
        "scripts/test-gate.sh does not run "
        "`cargo check --workspace --all-features --all-targets` as a step "
        "that counts in the verdict",
    )


# --------------------------------------------------------------------------
# Part 3: the contract fails closed
# --------------------------------------------------------------------------
def test_the_contract_fails_closed_with_an_orphan_feature() -> None:
    """A feature declared and in no lane has to be reported.

    The check above is worth nothing if it cannot fail, so the contract is
    exercised against a fixture with an orphan feature: a package that
    declares a feature the inventory does not name. The orphan has to be
    reported, and the same check over this repository has to find none.
    """
    with tempfile.TemporaryDirectory(prefix="feature-lanes-") as tmp:
        root = Path(tmp)
        (root / "crates" / "alpha").mkdir(parents=True)
        (root / "Cargo.toml").write_text(
            '[workspace]\nmembers = ["crates/alpha"]\n', encoding="utf-8"
        )
        (root / "crates" / "alpha" / "Cargo.toml").write_text(
            '[package]\nname = "alpha"\nversion = "0.1.0"\n'
            '[features]\ndefault = []\norphan = []\n',
            encoding="utf-8",
        )
        required = required_features(workspace_packages(root))
        orphans = orphan_features(required, {("alpha", "another")})
        check(
            orphans == [("alpha", "orphan")],
            "an orphan feature is not reported: the contract does not fail closed",
        )
        check(
            orphan_features(required, {("alpha", "orphan")}) == [],
            "a covered feature is reported as an orphan: the contract does not "
            "know what it covers",
        )

    declared = declaration(DECLARATION)
    orphans = orphan_features(
        required_features(workspace_packages(REPO_ROOT)), inventory(declared)
    )
    check(
        not orphans,
        f"the repository has orphan features: {orphans}",
    )


def main() -> int:
    for name, fn in sorted(globals().items()):
        if name.startswith("test_") and callable(fn):
            fn()
    if failures:
        print(f"FAIL — {len(failures)} problem(s):")
        for failure in failures:
            print(f"  - {failure}")
        return 1
    print(
        "PASS — every feature declared by a manifest is in the lane, the "
        "inventory names no feature that does not exist, and the gate runs the "
        "lane the declaration names"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
