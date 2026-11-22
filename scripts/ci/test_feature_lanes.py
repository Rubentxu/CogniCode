#!/usr/bin/env python3
"""Contrato del carril de features: toda feature declarada tiene que estar en un carril.

La puerta corría con las features por defecto. El código detrás de una feature
no default vive detrás de un `cfg`, así que los tres pasos de
`scripts/test-gate.sh` no lo compilaban ni corrían sus tests: ese código podía
romperse con la puerta en verde.

Este contrato es el que impide que eso vuelva a ser cierto. La declaración de
los carriles vive en UN fichero, `scripts/feature-lanes.sh`, que el gate carga
para encender las features y que este contrato lee para saber qué features
existen. Las dos preguntas que hace son:

  1. ¿toda feature que declara un `Cargo.toml` aparece en el carril?
  2. ¿el gate corre el carril que dice la declaración?

La primera es la que falla cerrado: una feature declarada y ausente del
inventario es una feature que nadie mira, y el contrato la nombra.

El contrato no lanza cargo: lee los manifiestos con `tomllib` y el fichero de
declaración con una expresión regular. La lectura es la parte que decide, y
cargo es la parte que mide.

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
# La lectura: qué declara cada manifiesto, y qué declara el fichero de carriles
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
    one for it. A mention without `dep:` keeps it, which is why
    `cognicode-cli` has a feature named `cognicode-ladybug` and
    `cognicode-graph-algos` does not have one named `petgraph`.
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
# Parte 1: toda feature declarada tiene que estar en un carril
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
        "estas features las declara un Cargo.toml y ningun carril las enciende: "
        f"{orphans}",
    )
    check(
        bool(covered),
        "el inventario del carril de features esta vacio: el carril no mediria nada",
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
            unknown.append(f"{package}:{feature} (el paquete no existe)")
            continue
        features, _defaults = packages[package]
        if feature not in features:
            unknown.append(f"{package}:{feature} (la feature no existe)")
    check(
        not unknown,
        "el inventario nombra features que no existen: " f"{unknown}",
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
        "los paquetes del carril y los paquetes del inventario no son los mismos: "
        f"seleccionados={sorted(selected)}, en el inventario={sorted(named)}",
    )
    packages = workspace_packages(REPO_ROOT)
    missing = sorted(package for package in named if package not in packages)
    check(
        not missing,
        f"el carril selecciona paquetes que no son miembros del workspace: {missing}",
    )


# --------------------------------------------------------------------------
# Parte 2: el gate corre el carril que dice la declaración
# --------------------------------------------------------------------------
def test_the_gate_runs_the_lane_it_declares() -> None:
    """The gate loads the declaration and turns on the features it names.

    The declaration is the single owner of the lane. A gate that carries its
    own list of features would be a second owner, and the contract would be
    watching a list nobody runs.
    """
    if not GATE.is_file():
        check(False, "scripts/test-gate.sh no existe")
        return
    source = GATE.read_text(encoding="utf-8")
    check(
        "scripts/feature-lanes.sh" in source,
        "scripts/test-gate.sh no carga scripts/feature-lanes.sh: el carril no "
        "tiene un solo dueno",
    )
    check(
        PACKAGES_VARIABLE in source and FEATURES_VARIABLE in source,
        "scripts/test-gate.sh no usa las variables del carril: el gate mide "
        "una lista que no es la declarada",
    )
    check(
        "--features" in source,
        "scripts/test-gate.sh no enciende features en el paso de tests",
    )
    check(
        re.search(r'--features\s+"\$\{FEATURE_LANE_FEATURE_ARGS\}"', source) is not None,
        "el paso de tests del carril no enciende el inventario de features: la "
        "declaracion y la corrida pueden no hablar del mismo carril",
    )
    check(
        re.search(r'"\$\{FEATURE_LANE_PKG_ARGS\[@\]\}"', source) is not None,
        "el paso de tests del carril no selecciona los paquetes declarados",
    )
    check(
        re.search(r"for entry in \$\{FEATURE_LANE_FEATURES\}", source) is not None,
        "scripts/test-gate.sh no construye el `--features` a partir del "
        "inventario declarado",
    )


def test_the_gate_compiles_every_feature_in_its_verdict() -> None:
    """The compile with every feature is a step of the gate, not a comment.

    `cargo check --workspace --all-features --all-targets` has to be a step
    whose failure is the gate's failure: a step that is not in the verdict is
    a step that can fail without anyone finding out.
    """
    if not GATE.is_file():
        check(False, "scripts/test-gate.sh no existe")
        return
    source = GATE.read_text(encoding="utf-8")
    pattern = re.compile(
        r'run_step\s+"[^"]*"\s+cargo check --workspace --all-features --all-targets'
    )
    check(
        bool(pattern.search(source)),
        "scripts/test-gate.sh no corre "
        "`cargo check --workspace --all-features --all-targets` como un paso "
        "que cuente en el veredicto",
    )


# --------------------------------------------------------------------------
# Parte 3: el contrato falla cerrado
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
            '[features]\ndefault = []\nhuerfana = []\n',
            encoding="utf-8",
        )
        required = required_features(workspace_packages(root))
        orphans = orphan_features(required, {("alpha", "otra")})
        check(
            orphans == [("alpha", "huerfana")],
            "una feature huerfana no se reporta: el contrato no falla cerrado",
        )
        check(
            orphan_features(required, {("alpha", "huerfana")}) == [],
            "una feature cubierta se reporta como huerfana: el contrato no sabe "
            "lo que cubre",
        )

    declared = declaration(DECLARATION)
    orphans = orphan_features(
        required_features(workspace_packages(REPO_ROOT)), inventory(declared)
    )
    check(
        not orphans,
        f"el repositorio tiene features huerfanas: {orphans}",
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
        "PASS — toda feature declarada por un manifiesto esta en el carril, el "
        "inventario no nombra features que no existen, y el gate corre el carril "
        "que dice la declaracion"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
