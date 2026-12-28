#!/usr/bin/env python3
"""Contrato del gate: el radio que mide y el paso de mutantes que corre.

Dos contratos que vigilan la misma cosa, `scripts/test-gate.sh`: que lo que
el gate dice haber medido sea lo que midió, y que las guardas que lo mantienen
honesto sobre la corrida sigan ahi.

## Parte 1: el radio del gate (`scripts/gate_scope.py`)


The gate of this repository decides how much it measures with the answer of
one script. That script is therefore part of the harness of the gate, and a
harness that reduces what it measures is measured itself: these checks are the
proof that the radius is the inverse dependency closure, that an undecidable
radius is the WHOLE gate, and that the calendar fires when it says it does.

The fixture is a real cargo workspace with two crates, `alpha` (a leaf) and
`beta` (which depends on `alpha`), because the closure cannot be tested
against a hand-written list of dependencies: the whole point is that cargo
decides who depends on whom.

## Parte 2: el paso de mutantes mide de uno en uno y cabe en la máquina


## Lo que está en juego

Dos cosas, y las dos son la misma clase de cosa: **que el veredicto del gate
sea atribuible al mutante que dice ser**.

### 1. El presupuesto de memoria

El paso de mutantes lanza los binarios de test bajo el techo que fija
`scripts/mem-capped-runner.sh`. El techo se paga por cada trabajo a la vez: si
el techo es de 6 GiB y hay ocho trabajos, son 48 GiB de espacio de direcciones,
más de los que la máquina tiene libres (medido 2026-11-05: 94 GiB totales,
unos 39 GiB libres).

Cuando la máquina se pasa de su presupuesto, el daño no lo paga el mutante que
se pasa: lo pagan sus vecinos. Un mutante que los tests matan en segundos se
queda sin presupuesto y se reporta como TIEMPO AGOTADO — un gate rojo que no
dice nada del código—. Medido el 2026-11-05 sobre los 574 mutantes del
alcance: con un techo de 6 GiB, 8 tiempos agotados; con un techo de 2 GiB,
ninguno, y los 574 atrapados.

Este contrato fija el producto de los dos números: techo x trabajos <= 16 GiB.

### 2. La atribución

`cargo-mutants` trabaja sobre UNA copia del árbol y sus trabajadores mutan
esa copia SIN cerrojo (`lab.rs`: apply -> build -> test -> revert). Con más de
un trabajo, escriben sobre el mismo fichero: uno aplica su mutación, otro la
sobrescribe, un tercero la revierte mientras el primero compila. El veredicto
de un mutante deja entonces de ser atribuible a ese mutante.

Medido el 2026-11-05 sobre el alcance del gate: una corrida con ocho
trabajos reportó SIETE supervivientes en `god_nodes.rs`, y los diez mutantes
de ese fichero salen ATRAPADOS medidos de uno en uno. La misma corrida
reportó además un número de mutantes inviables que cambió entre corridas
(1, 2, 4) sobre el mismo árbol.

Un gate que reporta un agujero que no existe es un gate en el que nadie cree,
y un gate que reporta una presa que vino de la mutación de otro es un gate
que no vigila nada. La certificación es POR MUTANTE: para que la certificación
sea atribuible, la medición es en serie.

Por eso este contrato fija el paralelismo por defecto en UN trabajo. La
memoria y la atribución son la misma pregunta — ¿puede este paso decir la
verdad? — y por eso viven en el mismo contrato.


Run:
    python3 scripts/ci/test_gate_contracts.py
"""
from __future__ import annotations

import contextlib
import importlib.util
import json
import os
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
SELECTOR = REPO / "scripts" / "gate_scope.py"
GATE = REPO / "scripts" / "test-gate.sh"
VERIFIER = REPO / "scripts" / "ci" / "require-publish-certification.sh"
RUNNER = REPO / "scripts/mem-capped-runner.sh"

# The owner of the budget: one file, so the numbers that decide how much
# memory the mutation step may ask for have one place to live.
BUDGET_OWNER = REPO / "scripts/mutants-budget.sh"

# The route a person takes when they want a look at one file: a focal
# mutation run. It is the shape of run that produced the OOM of
# 2026-11-05, because it had no ceiling at all.
FOCAL = REPO / "scripts/mutate-file.sh"

AGENTS_MD = REPO / "AGENTS.md"

# A file of the workspace, used by the plan: the plan does not mutate
# anything, so the path only has to be a plausible one.
A_FILE = "crates/cognicode-core/src/lib.rs"

# The budget the whole step may ask for at the same time. It is a quarter of
# the memory a machine of this class has free, with room for the rest of the
# workspace.
BUDGET_KIB = 16 * 1024 * 1024

failures: list[str] = []

# A git that does not carry the operator's rules: the fixture is a repository
# of its own, and the verdict must be the same on every machine.
#
# The HOME is part of that isolation. A git front-end that guards the
# commits of the operator reads its rules from `$HOME/.config`, and a
# repository it cannot classify refuses to sign its commits -- so a fixture
# that inherits the HOME inherits a verdict that has nothing to do with the
# radius. With a HOME of its own, the front-end finds no rules and the
# fixture measures the repository, on every machine.
FIXTURE_HOME = tempfile.mkdtemp(prefix="cognicode-fixture-home-")
ISOLATED_GIT = {
    **os.environ,
    "GIT_CONFIG_GLOBAL": "/dev/null",
    "GIT_CONFIG_SYSTEM": "/dev/null",
    "HOME": FIXTURE_HOME,
}

# The identity the fixture's commits carry. It is declared HERE, in the call,
# and not copied from the machine: the runner neutralises the machine's git
# configuration, so the copy was empty and the fixture could not commit at
# all -- on a machine whose git refuses to sign in a repository with no
# remote, and on a machine whose git simply has nobody to sign with.
FIXTURE_IDENTITY = ("-c", "user.name=fixture", "-c", "user.email=fixture@example.invalid")


def check(condition: bool, message: str) -> None:
    if not condition:
        failures.append(message)


# --- Parte 1: el radio del gate -----------------------------------------------


def _git(repo: Path, *args: str) -> str:
    proc = subprocess.run(
        ["git", *FIXTURE_IDENTITY, *args],
        cwd=repo,
        capture_output=True,
        text=True,
        timeout=120,
        env=ISOLATED_GIT,
    )
    if proc.returncode != 0:
        raise RuntimeError(f"git {' '.join(args)}: {proc.stderr.strip()}")
    return proc.stdout.strip()


def _commit(repo: Path, message: str) -> None:
    """A commit in the fixture.

    The identity is the one the fixture declares (see `FIXTURE_IDENTITY`) and
    the message is a conventional one: the policy that guards the commits of
    the operator is global, and a fixture that violated it would be measuring
    the policy instead of the selector.
    """
    _git(repo, "add", "-A")
    _git(repo, "commit", "-q", "-m", message)


def _write(path: Path, text: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")


def _fixture(root: Path) -> tuple[str, str]:
    """A cargo workspace of two crates, with two commits on top of the base.

    Returns (base commit, head commit).
    """
    _write(
        root / "Cargo.toml",
        '[workspace]\nmembers = ["alpha", "beta", "gamma"]\nresolver = "2"\n',
    )
    _write(
        root / "alpha" / "Cargo.toml",
        '[package]\nname = "alpha"\nversion = "0.1.0"\nedition = "2021"\n',
    )
    _write(root / "alpha" / "src" / "lib.rs", "pub fn value() -> u32 {\n    1\n}\n")
    _write(
        root / "beta" / "Cargo.toml",
        '[package]\nname = "beta"\nversion = "0.1.0"\nedition = "2021"\n\n'
        '[dependencies]\nalpha = { path = "../alpha" }\n',
    )
    _write(
        root / "beta" / "src" / "lib.rs",
        "pub fn doubled() -> u32 {\n    alpha::value() * 2\n}\n",
    )
    # A third crate, a leaf that nothing depends on and that depends on
    # nothing: it is OUTSIDE the closure of `alpha`, and it is what tells a
    # narrowed radius from a whole workspace.
    _write(
        root / "gamma" / "Cargo.toml",
        '[package]\nname = "gamma"\nversion = "0.1.0"\nedition = "2021"\n',
    )
    _write(root / "gamma" / "src" / "lib.rs", "pub fn other() -> u32 {\n    7\n}\n")

    _git(root, "init", "-q", "-b", "main")
    _git(root, "add", "-A")
    _commit(root, "chore: base")
    base = _git(root, "rev-parse", "HEAD")

    # The batch touches the LEAF. `beta` does not change, but it can break,
    # because it depends on what changed.
    _write(root / "alpha" / "src" / "lib.rs", "pub fn value() -> u32 {\n    2\n}\n")
    _git(root, "add", "-A")
    _commit(root, "chore: touch the leaf")
    # The second commit of the batch does not touch a package: the batch is
    # two commits long, and only the first one touches code.
    _write(root / "NOTES.md", "una nota que no es codigo\n")
    _commit(root, "chore: a note")
    return base, _git(root, "rev-parse", "HEAD")


def _radius(
    root: Path, *extra: str, env: dict[str, str] | None = None
) -> tuple[dict[str, str], int]:
    """Ask the selector about the fixture and read its answer."""
    proc = subprocess.run(
        [sys.executable, "-I", str(SELECTOR), "--repo-root", str(root), *extra],
        capture_output=True,
        text=True,
        timeout=120,
        env=env,
    )
    answer: dict[str, str] = {}
    for line in proc.stdout.splitlines():
        if "=" in line:
            key, _, value = line.partition("=")
            answer[key] = value
    return answer, proc.returncode


def test_the_radius_is_the_inverse_closure_of_what_the_batch_touched() -> None:
    """The batch touches the leaf; the dependent is in the radius, because it
    can break. A radius that stopped at the touched packages would run the
    tests of a crate that depends on the change, without running the tests of
    the crate that depends on it."""
    with tempfile.TemporaryDirectory(prefix="gate-scope-") as tmp:
        root = Path(tmp)
        base, _ = _fixture(root)
        answer, rc = _radius(
            root,
            "--base",
            base,
            "--affordable",
            "alpha",
            "--calendar-crate",
            "alpha",
            "--calendar-every",
            "50",
            "--calendar-marker",
            base,
        )
        check(rc == 0, f"el selector no pudo decidir el radio: {answer.get('reason')}")
        check(
            answer.get("touched") == "alpha",
            f"el lote toco `alpha` y el selector dijo {answer.get('touched')!r}",
        )
        check(
            answer.get("test-scope") == "alpha beta",
            "el radio de test no es el cierre inverso: un crate que depende del "
            f"que cambio quedo fuera ({answer.get('test-scope')!r})",
        )
        check(
            answer.get("test-scope-full") == "false",
            "el radio de test se declaro completo cuando no lo es",
        )


def test_a_change_in_the_dependent_does_not_pull_its_dependency_in() -> None:
    """The batch touches `beta`, the crate that DEPENDS on `alpha`. The radius
    is `beta` and nothing else: a change in a dependent cannot break its
    dependency, and `gamma` is outside the closure for the same reason the
    other probe proves it. This is the direction a selector that guesses by
    path or by name gets wrong — it would pull `alpha` in because the file
    sits next to the change — and it is what makes this validation a probe
    with a KNOWN expected scope, not a restatement of the implementation."""
    with tempfile.TemporaryDirectory(prefix="gate-scope-") as tmp:
        root = Path(tmp)
        base, _ = _fixture(root)
        # Discard the fixture's batch (it touches `alpha`): this probe's batch
        # must touch the dependent and only the dependent.
        _git(root, "reset", "-q", "--hard", base)
        _write(
            root / "beta" / "src" / "lib.rs",
            "pub fn doubled() -> u32 {\n    4\n}\n",
        )
        _commit(root, "chore: touch the dependent")
        answer, rc = _radius(
            root,
            "--base",
            base,
            "--affordable",
            "alpha",
            "--calendar-crate",
            "alpha",
            "--calendar-every",
            "50",
            "--calendar-marker",
            base,
        )
        check(rc == 0, f"el selector no pudo decidir el radio: {answer.get('reason')}")
        check(
            answer.get("touched") == "beta",
            f"el lote toco `beta` y el selector dijo {answer.get('touched')!r}",
        )
        check(
            answer.get("test-scope") == "beta",
            "el radio de test arrastro a la dependencia: un cambio en el "
            f"dependiente no puede romper a `alpha`, y el radio dijo "
            f"{answer.get('test-scope')!r}",
        )
        check(
            answer.get("test-scope-full") == "false",
            "el radio de test se declaro completo cuando no lo es",
        )


def test_a_global_change_combined_with_a_crate_keeps_every_package() -> None:
    """CGH-236: a root `Cargo.toml` change affects EVERY crate, so combined
    with a change in `alpha` the radius cannot stop at alpha's closure:
    `gamma` is in. Adding the global change to an alpha-only batch must
    never shrink the chosen set (monotonicity)."""
    with tempfile.TemporaryDirectory(prefix="gate-scope-") as tmp:
        root = Path(tmp)
        base, _ = _fixture(root)
        _git(root, "reset", "-q", "--hard", base)
        _write(root / "alpha" / "src" / "lib.rs", "pub fn value() -> u32 {\n    2\n}\n")
        _commit(root, "chore: touch the leaf")
        local, rc = _radius(root, "--base", base, "--affordable", "alpha")
        check(rc == 0, f"el selector no pudo decidir el radio: {local.get('reason')}")
        check(
            local.get("test-scope") == "alpha beta",
            f"el control local ya no es el cierre minimo: {local.get('test-scope')!r}",
        )
        _write(
            root / "Cargo.toml",
            '[workspace]\nmembers = ["alpha", "beta", "gamma"]\nresolver = "2"\n'
            "# CGH-236: cambio global de configuracion\n",
        )
        _commit(root, "chore: global config")
        answer, rc = _radius(root, "--base", base, "--affordable", "alpha")
        check(rc == 0, f"el selector no pudo decidir el radio: {answer.get('reason')}")
        check(
            answer.get("test-scope") == "alpha beta gamma",
            "el cambio global combinado con `alpha` descarto a `gamma`: "
            f"{answer.get('test-scope')!r}",
        )
        check(
            answer.get("test-scope-full") == "true",
            "un cambio global no se declaro de radio completo",
        )
        check(
            set(answer.get("test-scope", "").split())
            >= set(local.get("test-scope", "").split()),
            "anadir el cambio global REDUJO el conjunto elegido: "
            f"{local.get('test-scope')!r} -> {answer.get('test-scope')!r}",
        )


def test_an_untracked_file_participates_in_the_radius() -> None:
    """CGH-236: a file that is not tracked yet is still part of the batch the
    gate is about to certify. Names with a space and with a newline ride
    along: the git listings must not split them apart."""
    with tempfile.TemporaryDirectory(prefix="gate-scope-") as tmp:
        root = Path(tmp)
        base, _ = _fixture(root)
        _git(root, "reset", "-q", "--hard", base)
        _write(root / "alpha" / "src" / "lib.rs", "pub fn value() -> u32 {\n    3\n}\n")
        _commit(root, "chore: touch the leaf")
        _write(root / "gamma" / "src" / "con espacio.rs", "pub fn extra() {}\n")
        _write(root / "gamma" / "src" / "con\nsalto.rs", "pub fn extra2() {}\n")
        answer, rc = _radius(root, "--base", base, "--affordable", "alpha")
        check(rc == 0, f"el selector no pudo decidir el radio: {answer.get('reason')}")
        check(
            "gamma" in answer.get("touched", "").split(),
            "el fichero no seguido de `gamma` quedo fuera del lote: "
            f"tocado={answer.get('touched')!r}",
        )
        check(
            answer.get("test-scope") == "alpha beta gamma",
            "el radio no incluye al crate del fichero nuevo: "
            f"{answer.get('test-scope')!r}",
        )


def test_an_unknown_path_in_the_package_container_falls_back_to_everything() -> None:
    """CGH-236: a changed path inside the directory that holds the packages
    but owned by none of them has unknown impact. The conservative answer
    is the whole workspace, even combined with a known crate change."""
    with tempfile.TemporaryDirectory(prefix="gate-scope-") as tmp:
        root = Path(tmp)
        _write(
            root / "Cargo.toml",
            '[workspace]\nmembers = ["crates/alpha", "crates/beta", "crates/gamma"]\n'
            'resolver = "2"\n',
        )
        _write(
            root / "crates" / "alpha" / "Cargo.toml",
            '[package]\nname = "alpha"\nversion = "0.1.0"\nedition = "2021"\n',
        )
        _write(
            root / "crates" / "alpha" / "src" / "lib.rs",
            "pub fn value() -> u32 {\n    1\n}\n",
        )
        _write(
            root / "crates" / "beta" / "Cargo.toml",
            '[package]\nname = "beta"\nversion = "0.1.0"\nedition = "2021"\n\n'
            '[dependencies]\nalpha = { path = "../alpha" }\n',
        )
        _write(root / "crates" / "beta" / "src" / "lib.rs", "pub fn d() -> u32 {\n    2\n}\n")
        _write(
            root / "crates" / "gamma" / "Cargo.toml",
            '[package]\nname = "gamma"\nversion = "0.1.0"\nedition = "2021"\n',
        )
        _write(root / "crates" / "gamma" / "src" / "lib.rs", "pub fn o() -> u32 {\n    7\n}\n")
        _git(root, "init", "-q", "-b", "main")
        _git(root, "add", "-A")
        _commit(root, "chore: base")
        base = _git(root, "rev-parse", "HEAD")
        _write(
            root / "crates" / "alpha" / "src" / "lib.rs",
            "pub fn value() -> u32 {\n    2\n}\n",
        )
        _write(root / "crates" / "shared.rs", "pub fn shared() {}\n")
        _commit(root, "chore: leaf plus unknown")
        answer, rc = _radius(root, "--base", base, "--affordable", "alpha")
        check(rc == 0, f"el selector no pudo decidir el radio: {answer.get('reason')}")
        check(
            answer.get("test-scope") == "alpha beta gamma",
            "un camino de impacto desconocido en el contenedor no activo el "
            f"fallback conservador: {answer.get('test-scope')!r}",
        )
        check(
            answer.get("test-scope-full") == "true",
            "un camino de impacto desconocido no se declaro de radio completo",
        )


def test_a_shared_fixture_plus_a_local_change_keeps_every_consumer() -> None:
    """CGH-244 (CQS-01): a shared fixture (outside every package, like
    `sandbox/fixtures/`, which real crates read by relative path) changed
    on its own selects the whole workspace, because no package is touched.
    Adding a local change to `alpha` on top must never shrink that set:
    the fixture's impact is not recognized by the catalog, so no consumer
    can be proven safe, and `gamma` -- a consumer the package graph cannot
    see -- stays in. Before the fix the fixture-plus-local batch answered
    only `alpha beta` and dropped the consumer."""
    with tempfile.TemporaryDirectory(prefix="gate-scope-") as tmp:
        root = Path(tmp)
        base, _ = _fixture(root)
        _git(root, "reset", "-q", "--hard", base)
        _write(
            root / "sandbox" / "fixtures" / "shared" / "golden.txt",
            "golden-v1\n",
        )
        _commit(root, "chore: shared fixture")
        alone, rc = _radius(root, "--base", base, "--affordable", "alpha")
        check(rc == 0, f"el selector no pudo decidir el radio: {alone.get('reason')}")
        check(
            alone.get("test-scope") == "alpha beta gamma",
            "cambiar solo la fixture compartida no selecciono todo el "
            f"workspace: {alone.get('test-scope')!r}",
        )
        check(
            alone.get("test-scope-full") == "true",
            "la fixture compartida sola no se declaro de radio completo",
        )
        _write(root / "alpha" / "src" / "lib.rs", "pub fn value() -> u32 {\n    2\n}\n")
        _commit(root, "chore: touch the leaf")
        combined, rc = _radius(root, "--base", base, "--affordable", "alpha")
        check(
            rc == 0, f"el selector no pudo decidir el radio: {combined.get('reason')}"
        )
        check(
            combined.get("test-scope") == "alpha beta gamma",
            "la fixture compartida mas un cambio local descarto a un "
            f"consumidor (`gamma`): {combined.get('test-scope')!r}",
        )
        check(
            combined.get("test-scope-full") == "true",
            "la fixture compartida mas un cambio local no se declaro de "
            "radio completo",
        )
        check(
            set(combined.get("test-scope", "").split())
            >= set(alone.get("test-scope", "").split()),
            "anadir el cambio local REDUJO el conjunto elegido: "
            f"{alone.get('test-scope')!r} -> {combined.get('test-scope')!r}",
        )


def test_an_unrecognized_path_combined_with_a_crate_keeps_every_package() -> None:
    """CGH-244 (CQS-01): a path no package owns and no catalog class
    recognizes is never innocuous by default. Mixed with a change in
    `alpha` it activates the conservative fallback (whole workspace),
    wherever it lives: a shared-fixture tree, an assets tree, or a plain
    file at the root. The only proven innocuous unowned paths stay the
    catalog exclusions (`.md` documentation under `docs/` or at the root,
    and `.cargo/mutants.toml`), covered by their own contracts."""
    cases = (
        "sandbox/fixtures/shared/golden.txt",
        "assets/diagram.puml",
        "notes.txt",
    )
    for rel in cases:
        with tempfile.TemporaryDirectory(prefix="gate-scope-") as tmp:
            root = Path(tmp)
            base, _ = _fixture(root)
            _git(root, "reset", "-q", "--hard", base)
            _write(
                root / "alpha" / "src" / "lib.rs",
                "pub fn value() -> u32 {\n    2\n}\n",
            )
            _write(root / rel, "dato compartido\n")
            _commit(root, "chore: leaf plus unrecognized path")
            answer, rc = _radius(root, "--base", base, "--affordable", "alpha")
            check(
                rc == 0, f"[{rel}] el selector no pudo decidir: {answer.get('reason')}"
            )
            check(
                answer.get("test-scope") == "alpha beta gamma",
                f"[{rel}] el camino no reconocido mezclado con `alpha` "
                f"descarto a `gamma`: {answer.get('test-scope')!r}",
            )
            check(
                answer.get("test-scope-full") == "true",
                f"[{rel}] el camino no reconocido no se declaro de radio completo",
            )


def test_gate_machinery_combined_with_a_crate_keeps_every_package() -> None:
    """CGH-236 ronda 2: build/gate machinery paths live outside every
    package and outside `GLOBAL_PATHS` (`scripts/ci/target-dir.sh`,
    `scripts/gate_scope.py`, `justfile`, `.config/nextest.toml`, a root
    `*.toml` such as `deny.toml`, `.tool-versions`, `.clippy.toml`).
    Mixed with a change in `alpha` they must activate the conservative
    fallback too: whole workspace, affordable mutants whole and `full`
    mode, never the narrowed `alpha beta` closure."""
    cases = (
        "scripts/ci/target-dir.sh",
        "scripts/gate_scope.py",
        "scripts/test-gate.sh",
        "justfile",
        ".clippy.toml",
        "deny.toml",
        ".config/nextest.toml",
        ".tool-versions",
    )
    for rel in cases:
        with tempfile.TemporaryDirectory(prefix="gate-scope-") as tmp:
            root = Path(tmp)
            base, _ = _fixture(root)
            _git(root, "reset", "-q", "--hard", base)
            _write(root / "alpha" / "src" / "lib.rs", "pub fn value() -> u32 {\n    2\n}\n")
            _write(root / rel, "cambio de maquinaria\n")
            _commit(root, "chore: leaf plus machinery")
            answer, rc = _radius(root, "--base", base, "--affordable", "alpha,gamma")
            check(rc == 0, f"[{rel}] el selector no pudo decidir: {answer.get('reason')}")
            check(
                answer.get("test-scope") == "alpha beta gamma",
                f"[{rel}] la maquinaria mezclada con `alpha` descarto a "
                f"`gamma`: {answer.get('test-scope')!r}",
            )
            check(
                answer.get("test-scope-full") == "true",
                f"[{rel}] la maquinaria no se declaro de radio completo",
            )
            check(
                answer.get("mutant-scope") == "alpha gamma",
                f"[{rel}] la maquinaria no amplio los mutantes asequibles: "
                f"{answer.get('mutant-scope')!r}",
            )
            check(
                answer.get("mutant-mode") == "full",
                f"[{rel}] la maquinaria no forzo el modo completo: "
                f"{answer.get('mutant-mode')!r}",
            )


def test_a_document_combined_with_a_crate_keeps_the_minimal_closure() -> None:
    """CGH-236 ronda 2: documentation outside the package container keeps
    the established semantics when no test is proven to consume it. A
    `.md` path mixed with `alpha` does not widen the radius: unconsumed
    markdown decides no build or gate verdict. A consumed document is
    the CGH-249 case below, recognized before this exclusion."""
    with tempfile.TemporaryDirectory(prefix="gate-scope-") as tmp:
        root = Path(tmp)
        base, _ = _fixture(root)
        _git(root, "reset", "-q", "--hard", base)
        _write(root / "alpha" / "src" / "lib.rs", "pub fn value() -> u32 {\n    2\n}\n")
        _write(root / "docs" / "guide.md", "# guia\n")
        _commit(root, "chore: leaf plus a document")
        answer, rc = _radius(root, "--base", base, "--affordable", "alpha")
        check(rc == 0, f"el selector no pudo decidir el radio: {answer.get('reason')}")
        check(
            answer.get("test-scope") == "alpha beta",
            "un documento mezclado con `alpha` infló el radio: "
            f"{answer.get('test-scope')!r}",
        )


def test_a_contract_document_consumed_by_a_test_keeps_its_consumer() -> None:
    """CGH-249 (CQT-01): a root document that a real test reads and asserts
    on is not innocuous documentation. `AGENTS.md` is read by
    `crates/cognicode-cli/tests/it/test_taxonomy_contract.rs`, which
    verifies that it names the gate steps and states there are no other
    test classes; altering it can fail that consumer without touching any
    package the document is combined with. Changed alone it selects the
    whole workspace, and combined with the independent leaf `alpha` (the
    `cognicode-governed-improvement` shape: outside `gamma`'s closure) it
    must still keep `gamma`, the fixture's consumer. Before the fix the
    combined batch answered only `alpha beta` and dropped the consumer
    because the `.md` suffix excluded the document by extension alone."""
    with tempfile.TemporaryDirectory(prefix="gate-scope-") as tmp:
        root = Path(tmp)
        base, _ = _fixture(root)
        _git(root, "reset", "-q", "--hard", base)
        # The consumer is committed BEFORE the batch, as the real test is:
        # the batch itself changes only the document (and then `alpha`).
        _write(
            root / "gamma" / "tests" / "it" / "test_taxonomy_contract.rs",
            "fn the_governing_document_declares_the_two_classes() {\n"
            '    let agents = std::fs::read_to_string(repo_root().join("AGENTS.md"))\n'
            '        .expect("AGENTS.md is readable");\n'
            '    assert!(agents.contains("No existen otras clases"));\n'
            "}\n",
        )
        _commit(root, "test: a consumer of the governing document")
        base = _git(root, "rev-parse", "HEAD")
        _write(
            root / "AGENTS.md",
            "# AGENTS\n\nNo existen otras clases.\n",
        )
        _commit(root, "docs: the governing document")
        alone, rc = _radius(root, "--base", base, "--affordable", "alpha")
        check(rc == 0, f"el selector no pudo decidir el radio: {alone.get('reason')}")
        check(
            "gamma" in alone.get("test-scope", "").split(),
            "cambiar solo `AGENTS.md` excluyo a su consumidor (`gamma`): "
            f"{alone.get('test-scope')!r}",
        )
        _write(root / "alpha" / "src" / "lib.rs", "pub fn value() -> u32 {\n    2\n}\n")
        _commit(root, "chore: touch the independent leaf")
        combined, rc = _radius(root, "--base", base, "--affordable", "alpha")
        check(
            rc == 0, f"el selector no pudo decidir el radio: {combined.get('reason')}"
        )
        check(
            combined.get("test-scope") == "alpha beta gamma",
            "`AGENTS.md` mas el cambio local descarto a su consumidor "
            f"(`gamma`): {combined.get('test-scope')!r}",
        )
        check(
            combined.get("test-scope-full") == "true",
            "`AGENTS.md` mas el cambio local no se declaro de radio completo",
        )
        check(
            set(combined.get("test-scope", "").split())
            >= set(alone.get("test-scope", "").split()),
            "anadir el cambio local REDUJO el conjunto elegido: "
            f"{alone.get('test-scope')!r} -> {combined.get('test-scope')!r}",
        )


def _roadmap_consumer_fixture(root: Path) -> str:
    """A workspace shaped like the real one for CGH-256: `alpha`/`beta` are
    the local closure, `cognicode-core` is the consumer of the roadmap
    documents (outside that closure, as in the real repository) and
    `delta` is unrelated to everything. The consumer test is committed
    BEFORE the batch, as the real `roadmap_claims_contract.rs` is."""
    _write(
        root / "Cargo.toml",
        '[workspace]\nmembers = ["alpha", "beta", "crates/cognicode-core", "crates/delta"]\n'
        'resolver = "2"\n',
    )
    _write(
        root / "alpha" / "Cargo.toml",
        '[package]\nname = "alpha"\nversion = "0.1.0"\nedition = "2021"\n',
    )
    _write(root / "alpha" / "src" / "lib.rs", "pub fn value() -> u32 {\n    1\n}\n")
    _write(
        root / "beta" / "Cargo.toml",
        '[package]\nname = "beta"\nversion = "0.1.0"\nedition = "2021"\n\n'
        '[dependencies]\nalpha = { path = "../alpha" }\n',
    )
    _write(root / "beta" / "src" / "lib.rs", "pub fn doubled() -> u32 {\n    alpha::value() * 2\n}\n")
    _write(
        root / "crates" / "cognicode-core" / "Cargo.toml",
        '[package]\nname = "cognicode-core"\nversion = "0.1.0"\nedition = "2021"\n',
    )
    _write(
        root / "crates" / "cognicode-core" / "src" / "lib.rs",
        "pub fn other() -> u32 {\n    7\n}\n",
    )
    _write(
        root / "crates" / "delta" / "Cargo.toml",
        '[package]\nname = "delta"\nversion = "0.1.0"\nedition = "2021"\n',
    )
    _write(root / "crates" / "delta" / "src" / "lib.rs", "pub fn lone() -> u32 {\n    9\n}\n")
    _write(
        root / "crates" / "cognicode-core" / "tests" / "it" / "roadmap_claims_contract.rs",
        "//! See docs/roadmap/PROTOCOL.md for the protocol (a citation, not a read).\n"
        "fn reads_the_roadmap() {\n"
        '    let path = repo_root().join("docs/roadmap/ROADMAP.md");\n'
        "    let text = std::fs::read_to_string(&path).expect(\"ROADMAP\");\n"
        '    assert!(text.contains("unica autoridad"));\n'
        "}\n"
        "fn reads_current() {\n"
        '    let path = repo_root().join("docs/roadmap/CURRENT.md");\n'
        "    let text = std::fs::read_to_string(&path).expect(\"CURRENT\");\n"
        '    assert!(text.contains("Snapshot"));\n'
        "}\n",
    )
    _git(root, "init", "-q", "-b", "main")
    _git(root, "add", "-A")
    _commit(root, "chore: base")
    return _git(root, "rev-parse", "HEAD")


def test_a_consumed_roadmap_document_selects_its_consumer_showing_the_path() -> None:
    """CGH-256 (CGQ-03): a document a real test reads selects its consumer
    package and the explanation shows the change-consumption-test path.
    `docs/roadmap/ROADMAP.md` is read by
    `crates/cognicode-core/tests/it/roadmap_claims_contract.rs`
    (`repo_root().join("docs/roadmap/ROADMAP.md")` + `read_to_string` +
    assert), outside the closure of the unrelated leaf `alpha`. Before
    the fix the combined batch answered only `alpha beta`: the `.md`
    suffix excluded the document and dropped `cognicode-core`."""
    with tempfile.TemporaryDirectory(prefix="gate-scope-") as tmp:
        root = Path(tmp)
        base = _roadmap_consumer_fixture(root)
        _write(root / "docs" / "roadmap" / "ROADMAP.md", "# agenda\n\nunica autoridad\n")
        _commit(root, "docs: the roadmap")
        alone, rc = _radius(root, "--base", base, "--affordable", "alpha")
        check(rc == 0, f"el selector no pudo decidir el radio: {alone.get('reason')}")
        check(
            alone.get("test-scope") == "cognicode-core",
            "cambiar solo `ROADMAP.md` no selecciono exactamente a su "
            f"consumidor: {alone.get('test-scope')!r}",
        )
        check(
            "docs/roadmap/ROADMAP.md" in alone.get("consumption-paths", "")
            and "roadmap_claims_contract.rs" in alone.get("consumption-paths", "")
            and "cognicode-core" in alone.get("consumption-paths", ""),
            "la explicacion no muestra el camino cambio-consumo-prueba: "
            f"{alone.get('consumption-paths')!r}",
        )
        check(
            "termina en el consumidor probado"
            in alone.get("impact-coverage", ""),
            "la explicacion no declara donde termina la cobertura: "
            f"{alone.get('impact-coverage')!r}",
        )
        _write(root / "alpha" / "src" / "lib.rs", "pub fn value() -> u32 {\n    2\n}\n")
        _write(
            root / "docs" / "roadmap" / "CURRENT.md",
            "# snapshot\n\nSnapshot unica autoridad\n",
        )
        _commit(root, "chore: leaf plus the current snapshot")
        combined, rc = _radius(root, "--base", base, "--affordable", "alpha")
        check(
            rc == 0, f"el selector no pudo decidir el radio: {combined.get('reason')}"
        )
        check(
            combined.get("test-scope") == "alpha beta cognicode-core",
            "`ROADMAP.md`/`CURRENT.md` mas el cambio local descarto a su "
            f"consumidor (`cognicode-core`): {combined.get('test-scope')!r}",
        )
        check(
            "docs/roadmap/CURRENT.md" in combined.get("consumption-paths", ""),
            "el camino de `CURRENT.md` no aparece en la explicacion: "
            f"{combined.get('consumption-paths')!r}",
        )


def test_a_document_only_cited_stays_narrow_and_an_unpackaged_consumer_falls_back() -> None:
    """CGH-256 controls: (a) a document only CITED (mentioned in a test
    comment, never read) creates no selection dependency and stays
    narrow beside a local change; (b) a resource whose proven consumer
    is a Python contract with no cargo package (`README.md`, read by
    `scripts/ci/test_readme_contract.py`) cannot be narrowed to a
    package, so the conservative fallback (whole workspace) is kept and
    the explanation declares that the coverage ends there."""
    with tempfile.TemporaryDirectory(prefix="gate-scope-") as tmp:
        root = Path(tmp)
        base = _roadmap_consumer_fixture(root)
        _write(root / "alpha" / "src" / "lib.rs", "pub fn value() -> u32 {\n    2\n}\n")
        _write(root / "docs" / "roadmap" / "PROTOCOL.md", "# protocolo\n")
        _commit(root, "chore: leaf plus a merely cited document")
        cited, rc = _radius(root, "--base", base, "--affordable", "alpha")
        check(rc == 0, f"el selector no pudo decidir el radio: {cited.get('reason')}")
        check(
            cited.get("test-scope") == "alpha beta",
            "un documento solo citado creo una dependencia de seleccion "
            f"o inflo el radio: {cited.get('test-scope')!r}",
        )
        check(
            "PROTOCOL.md" not in cited.get("consumption-paths", ""),
            "la cita documental se explico como consumo: "
            f"{cited.get('consumption-paths')!r}",
        )
        _write(root / "README.md", "# CogniCode\n")
        _commit(root, "docs: the readme")
        fallback, rc = _radius(root, "--base", base, "--affordable", "alpha")
        check(
            rc == 0, f"el selector no pudo decidir el radio: {fallback.get('reason')}"
        )
        check(
            fallback.get("test-scope-full") == "true",
            "`README.md` (consumidor Python sin paquete) mas el cambio "
            f"local estrecho el radio: {fallback.get('test-scope')!r}",
        )
        check(
            "README.md" in fallback.get("consumption-paths", "")
            and "test_readme_contract.py" in fallback.get("consumption-paths", ""),
            "el camino del consumidor Python no aparece: "
            f"{fallback.get('consumption-paths')!r}",
        )
        check(
            "fallback" in fallback.get("impact-coverage", ""),
            "la explicacion no declara el fallback ni donde termina la "
            f"cobertura: {fallback.get('impact-coverage')!r}",
        )


def test_a_document_in_the_package_container_combined_with_a_crate_widens() -> None:
    """CGH-244 ronda 2: a `.md` inside the package container but owned by
    no package is not innocuous by suffix. On the CGH-236 base the
    container rule widened for it; excluding every `.md` before that rule
    narrowed `crates/shared.md` plus a local change to the minimal
    closure. Mixed with `alpha` it must keep the conservative fallback."""
    with tempfile.TemporaryDirectory(prefix="gate-scope-") as tmp:
        root = Path(tmp)
        _write(
            root / "Cargo.toml",
            '[workspace]\nmembers = ["crates/alpha", "crates/beta", "crates/gamma"]\n'
            'resolver = "2"\n',
        )
        _write(
            root / "crates" / "alpha" / "Cargo.toml",
            '[package]\nname = "alpha"\nversion = "0.1.0"\nedition = "2021"\n',
        )
        _write(
            root / "crates" / "alpha" / "src" / "lib.rs",
            "pub fn value() -> u32 {\n    1\n}\n",
        )
        _write(
            root / "crates" / "beta" / "Cargo.toml",
            '[package]\nname = "beta"\nversion = "0.1.0"\nedition = "2021"\n\n'
            '[dependencies]\nalpha = { path = "../alpha" }\n',
        )
        _write(root / "crates" / "beta" / "src" / "lib.rs", "pub fn d() -> u32 {\n    2\n}\n")
        _write(
            root / "crates" / "gamma" / "Cargo.toml",
            '[package]\nname = "gamma"\nversion = "0.1.0"\nedition = "2021"\n',
        )
        _write(root / "crates" / "gamma" / "src" / "lib.rs", "pub fn o() -> u32 {\n    7\n}\n")
        _git(root, "init", "-q", "-b", "main")
        _git(root, "add", "-A")
        _commit(root, "chore: base")
        base = _git(root, "rev-parse", "HEAD")
        _write(
            root / "crates" / "alpha" / "src" / "lib.rs",
            "pub fn value() -> u32 {\n    2\n}\n",
        )
        _write(root / "crates" / "shared.md", "# compartido\n")
        _commit(root, "chore: leaf plus a document in the container")
        answer, rc = _radius(root, "--base", base, "--affordable", "alpha")
        check(rc == 0, f"el selector no pudo decidir el radio: {answer.get('reason')}")
        check(
            answer.get("test-scope") == "alpha beta gamma",
            "un `.md` en el contenedor de paquetes estrecho el radio: "
            f"{answer.get('test-scope')!r}",
        )
        check(
            answer.get("test-scope-full") == "true",
            "un `.md` en el contenedor no se declaro de radio completo",
        )


def test_a_markdown_shared_fixture_combined_with_a_local_change_keeps_every_consumer() -> None:
    """CGH-244 ronda 2: a `.md` shared fixture outside every package is
    content, not documentation: a crate can read it by relative path and
    fail on it without any package-graph edge (`gamma`). Excluding it by
    suffix dropped that consumer when a local `alpha` change joined the
    batch; it must widen like every other unrecognized shared resource."""
    with tempfile.TemporaryDirectory(prefix="gate-scope-") as tmp:
        root = Path(tmp)
        base, _ = _fixture(root)
        _git(root, "reset", "-q", "--hard", base)
        _write(root / "alpha" / "src" / "lib.rs", "pub fn value() -> u32 {\n    2\n}\n")
        _write(
            root / "sandbox" / "fixtures" / "shared" / "golden.md",
            "# golden compartido\n",
        )
        _commit(root, "chore: leaf plus a markdown shared fixture")
        answer, rc = _radius(root, "--base", base, "--affordable", "alpha")
        check(rc == 0, f"el selector no pudo decidir el radio: {answer.get('reason')}")
        check(
            answer.get("test-scope") == "alpha beta gamma",
            "la fixture `.md` compartida mas un cambio local descarto a "
            f"`gamma`: {answer.get('test-scope')!r}",
        )
        check(
            answer.get("test-scope-full") == "true",
            "la fixture `.md` compartida no se declaro de radio completo",
        )


def test_an_undetermined_radius_is_the_whole_gate() -> None:
    """A base that cannot be resolved is not an empty radius: it is every
    package. An empty radius would mean "nothing to check", and a gate that
    checks nothing and says green is worse than a slow gate."""
    with tempfile.TemporaryDirectory(prefix="gate-scope-") as tmp:
        root = Path(tmp)
        _fixture(root)
        answer, rc = _radius(
            root,
            "--base",
            "no-existe-este-commit",
            "--affordable",
            "alpha",
            "--calendar-crate",
            "alpha",
            "--calendar-every",
            "50",
            "--calendar-marker",
            "no-existe-este-commit",
        )
        check(rc != 0, "un radio que no se puede determinar no puede salir con rc=0")
        check(
            answer.get("status") == "undetermined",
            f"un radio indeciso se declaro {answer.get('status')!r}",
        )
        check(
            answer.get("test-scope") == "alpha beta gamma",
            "un radio indeciso no es el gate entero: "
            f"{answer.get('test-scope')!r}",
        )
        check(
            answer.get("test-scope-full") == "true",
            "un radio indeciso no se declara completo",
        )
        check(
            bool(answer.get("reason")),
            "un radio indeciso no dice POR QUE es indeciso",
        )
        check(
            answer.get("mutant-scope") == "alpha",
            "un radio indeciso no midio los mutantes: "
            f"{answer.get('mutant-scope')!r}",
        )


def test_the_calendar_fires_when_the_batch_crosses_its_period() -> None:
    """The turn is a crossing, not a remainder. A batch of two commits with a
    period of two crosses the multiple and fires; the same batch with a
    period of three does not."""
    with tempfile.TemporaryDirectory(prefix="gate-scope-") as tmp:
        root = Path(tmp)
        base, _ = _fixture(root)
        fires, rc = _radius(
            root,
            "--base",
            base,
            "--affordable",
            "alpha",
            "--calendar-crate",
            "alpha",
            "--calendar-every",
            "2",
            "--calendar-marker",
            base,
        )
        check(rc == 0, "el calendario no pudo decidir: {}".format(fires.get("reason")))
        check(
            fires.get("calendar") == "fires",
            f"un lote que cruza el multiple del calendario no lo dispara: "
            f"{fires.get('calendar')!r}",
        )
        check(
            fires.get("mutant-scope") == "alpha",
            "el crate del calendario no esta en el radio de mutantes cuando "
            f"su turno toca: {fires.get('mutant-scope')!r}",
        )

        waits, rc = _radius(
            root,
            "--base",
            base,
            "--affordable",
            "alpha",
            "--calendar-crate",
            "alpha",
            "--calendar-every",
            "3",
            "--calendar-marker",
            base,
        )
        check(rc == 0, "el calendario no pudo decidir: {}".format(waits.get("reason")))
        check(
            waits.get("calendar") == "waits",
            f"un lote que NO cruza el multiple dispara el calendario: "
            f"{waits.get('calendar')!r}",
        )


def test_a_waiting_calendar_says_how_far_its_next_turn_is() -> None:
    """`waits` con una cuenta mayor que el periodo no es un turno vencido: el
    ultimo cruce ya paso y el siguiente esta por delante. El radio lo dice, para
    que el log no deje leer «85 fusiones, cada 50» como un hueco sin acotar."""
    with tempfile.TemporaryDirectory(prefix="gate-scope-") as tmp:
        root = Path(tmp)
        base, _ = _fixture(root)
        for every, expected in (("3", "1"), ("50", "48")):
            answer, rc = _radius(
                root,
                "--base",
                base,
                "--affordable",
                "alpha",
                "--calendar-crate",
                "alpha",
                "--calendar-every",
                every,
                "--calendar-marker",
                base,
            )
            check(rc == 0, "el calendario no pudo decidir: {}".format(answer.get("reason")))
            check(
                answer.get("calendar") == "waits",
                f"con periodo {every} el lote no deberia disparar: {answer.get('calendar')!r}",
            )
            check(
                answer.get("calendar-next") == expected,
                f"con periodo {every} faltan {expected} fusiones para el proximo turno, "
                f"el radio dice {answer.get('calendar-next')!r}",
            )


def test_an_uncertain_calendar_measures_the_crate_now() -> None:
    """The calendar failing to count is not a calendar that never fires: the
    crate is measured now. An uncertain measurement must never mean less
    measurement."""
    with tempfile.TemporaryDirectory(prefix="gate-scope-") as tmp:
        root = Path(tmp)
        base, head = _fixture(root)
        answer, rc = _radius(
            root,
            "--base",
            base,
            "--affordable",
            "alpha",
            "--calendar-crate",
            "alpha",
            "--calendar-every",
            "50",
            "--calendar-marker",
            head,
        )
        check(rc == 0, "el selector no pudo decidir el radio: {}".format(answer.get("reason")))
        check(
            answer.get("calendar") == "unknown",
            f"un calendario que no se puede contar no se declara "
            f"{answer.get('calendar')!r}",
        )
        check(
            answer.get("mutant-scope") == "alpha",
            "un calendario indeciso dejo de medir el crate: "
            f"{answer.get('mutant-scope')!r}",
        )
        check(
            bool(answer.get("reason")),
            "un calendario indeciso no dice POR QUE es indeciso",
        )


# --- Parte 1b: el turno del calendario que no se repite -----------------------
#
# The crate of the calendar is measured whole in its turn (about 39 minutes). If
# the crate, its mutation configuration and the tools are byte for byte those of
# the last green whole-crate measurement, a second measurement repeats the same
# verdicts, so the turn is skipped. The decision is the selector's, and it is
# taken only on proof: every doubt measures the crate.

JOURNAL_REL = Path("docs") / "roadmap" / "JOURNAL.md"
GOOD_RUSTC = "1.96.0 (ac68faa20 2026-05-25)"
# The root manifest the fixture is created with; the doubts append to it.
WORKSPACE_ROOT = '[workspace]\nmembers = ["alpha", "beta", "gamma"]\nresolver = "2"\n'


def _real_tool(tool: str) -> str:
    """The tool of this machine as a binary, not as a front-end that shadows it.

    A front-end (a script that guards the operator) looks for the real tool in
    the PATH, skipping only its own directory. A shim that hands the turn to
    the front-end therefore makes the two point at each other: the front-end
    finds the shim, the shim finds the front-end, and the call never answers.
    The real tool is the first one of the PATH that is not a script; when every
    candidate is a script, the one of the PATH is used, because on such a
    machine the shim is the only way to reach the tool.
    """
    for directory in os.environ.get("PATH", "").split(os.pathsep):
        candidate = Path(directory) / tool
        if not candidate.is_file() or not os.access(candidate, os.X_OK):
            continue
        try:
            head = candidate.read_bytes()[:2]
        except OSError:
            continue
        if head != b"#!":
            return str(candidate)
    found = shutil.which(tool)
    assert found, f"{tool} is not on the PATH of this machine"
    return found


def _tools(
    where: Path,
    *,
    mutants: str | None = "27.1.0",
    rustc: str | None = GOOD_RUSTC,
    diff: bool = True,
) -> dict[str, str]:
    """An environment whose PATH starts with shims for what the skip reads.

    A shim answers the one invocation the selector makes to read a version (or,
    for git, to compare the crate with the anchor) and hands every other
    invocation to the real tool, so cargo and git still read the fixture. `None`
    (or `diff=False`) makes the tool fail exactly where the selector asks.
    """
    bodies = {
        "cargo": 'if [ "$1" = mutants ]; then '
        + (f'echo "cargo-mutants {mutants}"; exit 0; ' if mutants else "exit 101; ")
        + "fi",
        "rustc": 'if [ "$1" = --version ]; then '
        + (f'echo "rustc {rustc}"; exit 0; ' if rustc else "exit 1; ")
        + "fi",
        "git": ""
        if diff
        else 'if [ "$1" = diff ]; then case " $* " in *" --quiet "*) exit 128;; esac; fi',
    }
    where.mkdir(parents=True, exist_ok=True)
    for tool, body in bodies.items():
        real = _real_tool(tool)
        shim = where / tool
        shim.write_text(f'#!/bin/bash\n{body}\nexec "{real}" "$@"\n', encoding="utf-8")
        shim.chmod(0o755)
    env = dict(os.environ)
    env["PATH"] = f"{where}{os.pathsep}{env['PATH']}"
    return env


def _receipt(
    sha: str,
    *,
    crate: str = "gamma",
    mutants: str = "27.1.0",
    rustc: str = "1.96.0/ac68faa20",
    result: str = "PASS",
) -> str:
    return (
        f"Medición del calendario: crate={crate} sha={sha} "
        f"cargo-mutants={mutants} rustc={rustc} resultado={result}\n"
    )


def _record(root: Path, *lines: str) -> None:
    """Write the receipts of the journal and commit them, as a block close does."""
    _write(root / JOURNAL_REL, "## Recibo de bloque 9\n\n" + "".join(lines))
    _commit(root, "docs: a receipt")


def _skip_fixture(root: Path) -> tuple[str, str]:
    """The batch that could skip the turn of the calendar.

    `gamma` is the crate of the calendar and the batch does not touch it; its
    mutation configuration is committed at the anchor, and the journal holds the
    receipt of a green whole-crate measurement made at that commit.
    Returns (base of the batch, anchor).
    """
    base, _ = _fixture(root)
    _write(root / ".cargo" / "mutants.toml", 'exclude_globs = ["**/tests/**"]\n')
    _commit(root, "chore: mutation config")
    anchor = _git(root, "rev-parse", "HEAD")
    _record(root, _receipt(anchor))
    return base, anchor


@contextlib.contextmanager
def _skip_world():
    """A fixture workspace and, apart from it, the directory of the tool shims."""
    with tempfile.TemporaryDirectory(prefix="gate-skip-") as tmp, tempfile.TemporaryDirectory(
        prefix="gate-tools-"
    ) as tools:
        root = Path(tmp)
        base, anchor = _skip_fixture(root)
        yield root, base, anchor, Path(tools)


def _ask_calendar(root: Path, base: str, tools: Path, *, marker: str | None = None, **tool_kwargs):
    """The radius of the batch, with `gamma` as the crate of the calendar."""
    return _radius(
        root,
        "--base",
        base,
        "--affordable",
        "alpha,gamma",
        "--calendar-crate",
        "gamma",
        "--calendar-every",
        "2",
        "--calendar-marker",
        marker or base,
        env=_tools(tools, **tool_kwargs),
    )


def test_a_calendar_crate_unchanged_since_its_last_green_measurement_skips_its_turn() -> None:
    """The anchor is the commit of the last green whole-crate measurement. The
    batch crosses a multiple of the period, so the turn is due; the crate, its
    configuration and the tools are those of the anchor, so the turn is not
    paid. The answer says which commit it compared with, and the batch still
    measures the diff of what IT touched."""
    with _skip_world() as (root, base, anchor, tools):
        answer, rc = _ask_calendar(root, base, tools)
        check(rc == 0, "el selector no pudo decidir: {}".format(answer.get("reason")))
        check(
            answer.get("calendar") == "skipped",
            f"un crate sin cambios desde su ultima medicion no omite el turno: "
            f"{answer.get('calendar')!r} ({answer.get('calendar-skip-refused')!r})",
        )
        check(
            answer.get("calendar-anchor") == anchor,
            f"el radio no dice con que SHA comparo: {answer.get('calendar-anchor')!r}",
        )
        check(
            answer.get("mutant-scope") == "alpha",
            "el turno omitido sigue midiendo el crate del calendario: "
            f"{answer.get('mutant-scope')!r}",
        )
        check(
            answer.get("mutant-mode") == "diff",
            "sin turno que medir entero, el lote mide su diff: "
            f"{answer.get('mutant-mode')!r}",
        )
        check(
            answer.get("calendar-skip-refused") == "",
            "un turno omitido no tiene motivo de rechazo: "
            f"{answer.get('calendar-skip-refused')!r}",
        )


def test_the_last_measurement_of_the_crate_is_the_one_that_counts() -> None:
    """A red measurement after a green one withdraws the anchor; a green one
    after a red one restores it. The receipts of another crate say nothing."""
    with _skip_world() as (root, base, anchor, tools):
        _record(
            root,
            _receipt(anchor, result="FAIL"),
            _receipt(anchor),
            _receipt("0" * 40, crate="alpha", result="FAIL"),
        )
        answer, _ = _ask_calendar(root, base, tools)
        check(
            answer.get("calendar") == "skipped",
            "una medicion roja ANTERIOR a la verde, o de otro crate, retiro el ancla: "
            f"{answer.get('calendar')!r} ({answer.get('calendar-skip-refused')!r})",
        )
        _record(root, _receipt(anchor), _receipt(anchor, result="FAIL"))
        answer, _ = _ask_calendar(root, base, tools)
        check(
            answer.get("calendar") == "fires",
            "una medicion roja POSTERIOR a la verde no retiro el ancla: "
            f"{answer.get('calendar')!r}",
        )


def _doubt_no_journal(root: Path, anchor: str) -> dict:
    (root / JOURNAL_REL).unlink()
    _commit(root, "docs: no journal")
    return {}


def _doubt_no_line_for_the_crate(root: Path, anchor: str) -> dict:
    _record(root, _receipt(anchor, crate="alpha"))
    return {}


def _doubt_the_last_measurement_failed(root: Path, anchor: str) -> dict:
    _record(root, _receipt(anchor), _receipt(anchor, result="FAIL"))
    return {}


def _doubt_the_sha_is_short(root: Path, anchor: str) -> dict:
    _record(root, _receipt(anchor[:12]))
    return {}


def _doubt_the_sha_is_not_in_the_history(root: Path, anchor: str) -> dict:
    _record(root, _receipt("0" * 40))
    return {}


def _doubt_the_sha_is_on_another_branch(root: Path, anchor: str) -> dict:
    _git(root, "checkout", "-q", "-b", "side", anchor)
    _write(root / "SIDE.md", "una rama lateral\n")
    _commit(root, "chore: side")
    side = _git(root, "rev-parse", "HEAD")
    _git(root, "checkout", "-q", "main")
    _record(root, _receipt(side))
    return {}


def _doubt_cargo_mutants_differs(root: Path, anchor: str) -> dict:
    return {"mutants": "28.0.0"}


def _doubt_cargo_mutants_cannot_be_read(root: Path, anchor: str) -> dict:
    return {"mutants": None}


def _doubt_rustc_differs(root: Path, anchor: str) -> dict:
    return {"rustc": "1.97.0 (ac68faa20 2026-05-25)"}


def _doubt_rustc_hash_differs(root: Path, anchor: str) -> dict:
    return {"rustc": "1.96.0 (deadbeef0 2026-05-25)"}


def _doubt_rustc_cannot_be_read(root: Path, anchor: str) -> dict:
    return {"rustc": None}


def _doubt_the_crate_changed(root: Path, anchor: str) -> dict:
    _write(root / "gamma" / "src" / "lib.rs", "pub fn other() -> u32 {\n    8\n}\n")
    _commit(root, "fix: the crate changed")
    return {}


def _doubt_the_mutants_config_changed(root: Path, anchor: str) -> dict:
    _write(root / ".cargo" / "mutants.toml", 'exclude_globs = ["**/benches/**"]\n')
    _commit(root, "chore: the config changed")
    return {}


def _doubt_the_crate_has_an_uncommitted_edit(root: Path, anchor: str) -> dict:
    _write(root / "gamma" / "src" / "lib.rs", "pub fn other() -> u32 {\n    9\n}\n")
    return {}


def _doubt_the_crate_has_an_untracked_file(root: Path, anchor: str) -> dict:
    _write(root / "gamma" / "src" / "extra.rs", "pub fn extra() {}\n")
    return {}


def _doubt_git_cannot_compare(root: Path, anchor: str) -> dict:
    return {"diff": False}


def _doubt_the_cargo_config_changed(root: Path, anchor: str) -> dict:
    _write(root / ".cargo" / "config.toml", '[build]\nrustflags = ["-C", "opt-level=0"]\n')
    _commit(root, "chore: the cargo config changed")
    return {}


def _doubt_the_toolchain_changed(root: Path, anchor: str) -> dict:
    _write(root / "rust-toolchain.toml", '[toolchain]\nchannel = "1.97.0"\n')
    _commit(root, "chore: the toolchain changed")
    return {}


def _doubt_the_memory_budget_changed(root: Path, anchor: str) -> dict:
    _write(root / "scripts" / "mutants-budget.sh", "MUTANT_CEILING_GIB=1\n")
    _commit(root, "chore: the budget changed")
    return {}


def _doubt_the_test_runner_changed(root: Path, anchor: str) -> dict:
    _write(root / "scripts" / "mem-capped-runner.sh", "#!/bin/sh\nexec \"$@\"\n")
    _commit(root, "chore: the runner changed")
    return {}


def _doubt_the_workspace_edition_changed(root: Path, anchor: str) -> dict:
    _write(root / "Cargo.toml", WORKSPACE_ROOT + '\n[workspace.package]\nedition = "2024"\n')
    _commit(root, "chore: the workspace edition changed")
    return {}


def _doubt_a_third_party_version_changed(root: Path, anchor: str) -> dict:
    _write(root / "Cargo.toml", WORKSPACE_ROOT + '\n[workspace.dependencies]\nserde = "1.0.200"\n')
    _commit(root, "chore: a third party version changed")
    return {}


def _doubt_the_journal_has_an_uncommitted_edit(root: Path, anchor: str) -> dict:
    path = root / JOURNAL_REL
    path.write_text(path.read_text(encoding="utf-8") + "una nota sin confirmar\n", encoding="utf-8")
    return {}


def _malformed(anchor: str, **change: str | None) -> str:
    """A receipt line for `gamma` with one thing wrong in it."""
    fields = {
        "crate": "gamma",
        "sha": anchor,
        "cargo-mutants": "27.1.0",
        "rustc": "1.96.0/ac68faa20",
        "resultado": "FAIL",
    }
    for key, value in change.items():
        fields.pop(key.replace("_", "-"), None)
        if value is not None:
            fields[key.replace("_", "-")] = value
    return "Medición del calendario: " + " ".join(f"{k}={v}" for k, v in fields.items()) + "\n"


def _doubt_a_red_receipt_has_a_typo_in_a_key(root: Path, anchor: str) -> dict:
    line = _malformed(anchor, resultado=None).rstrip("\n") + " resultad=FAIL\n"
    _record(root, _receipt(anchor), line)
    return {}


def _doubt_a_red_receipt_is_spaced_out(root: Path, anchor: str) -> dict:
    line = "Medición del calendario: crate = gamma sha = " + anchor + " resultado = FAIL\n"
    _record(root, _receipt(anchor), line)
    return {}


def _doubt_a_red_receipt_repeats_a_key(root: Path, anchor: str) -> dict:
    line = _malformed(anchor).rstrip("\n") + " resultado=PASS\n"
    _record(root, _receipt(anchor), line)
    return {}


def _doubt_a_red_receipt_has_a_stray_token(root: Path, anchor: str) -> dict:
    line = _malformed(anchor).rstrip("\n") + " (a mano)\n"
    _record(root, _receipt(anchor), line)
    return {}


def _doubt_a_red_receipt_has_an_empty_value(root: Path, anchor: str) -> dict:
    _record(root, _receipt(anchor), _malformed(anchor, rustc=""))
    return {}


# (what is in doubt, how the world is changed, a fragment of the reason it gives)
DOUBTS = [
    ("the journal is missing", _doubt_no_journal, "JOURNAL"),
    ("the journal has no line for the crate", _doubt_no_line_for_the_crate, "ninguna linea"),
    ("the last measurement was not PASS", _doubt_the_last_measurement_failed, "no fue PASS"),
    ("the sha of the receipt is short", _doubt_the_sha_is_short, "40 hex"),
    ("the sha is not in the history", _doubt_the_sha_is_not_in_the_history, "ancestro"),
    ("the sha is on another branch", _doubt_the_sha_is_on_another_branch, "ancestro"),
    ("cargo-mutants has another version", _doubt_cargo_mutants_differs, "cargo-mutants"),
    ("cargo-mutants cannot be read", _doubt_cargo_mutants_cannot_be_read, "cargo-mutants"),
    ("rustc has another version", _doubt_rustc_differs, "rustc"),
    ("rustc has another commit", _doubt_rustc_hash_differs, "rustc"),
    ("rustc cannot be read", _doubt_rustc_cannot_be_read, "rustc"),
    ("the crate changed", _doubt_the_crate_changed, "cambios desde"),
    ("the mutation config changed", _doubt_the_mutants_config_changed, "cambios desde"),
    ("git cannot compare", _doubt_git_cannot_compare, "git diff"),
    ("the crate has an uncommitted edit", _doubt_the_crate_has_an_uncommitted_edit, "sin confirmar"),
    ("the crate has an untracked file", _doubt_the_crate_has_an_untracked_file, "sin confirmar"),
    ("the cargo config changed", _doubt_the_cargo_config_changed, "cambios desde"),
    ("the pinned toolchain changed", _doubt_the_toolchain_changed, "cambios desde"),
    ("the memory budget changed", _doubt_the_memory_budget_changed, "cambios desde"),
    ("the test runner changed", _doubt_the_test_runner_changed, "cambios desde"),
    ("the workspace edition changed", _doubt_the_workspace_edition_changed, "Cargo.toml"),
    ("a third party version changed", _doubt_a_third_party_version_changed, "Cargo.toml"),
    ("the journal has an uncommitted edit", _doubt_the_journal_has_an_uncommitted_edit, "sin confirmar"),
    ("a red receipt has a typo in a key", _doubt_a_red_receipt_has_a_typo_in_a_key, "no es un recibo"),
    ("a red receipt is spaced out", _doubt_a_red_receipt_is_spaced_out, "no es un recibo"),
    ("a red receipt repeats a key", _doubt_a_red_receipt_repeats_a_key, "no es un recibo"),
    ("a red receipt has a stray token", _doubt_a_red_receipt_has_a_stray_token, "no es un recibo"),
    ("a red receipt has an empty value", _doubt_a_red_receipt_has_an_empty_value, "no es un recibo"),
]


def test_every_doubt_about_the_anchor_measures_the_whole_crate() -> None:
    """Skipping is an act of trust, and the trust is earned on proof. Each doubt
    is its own world: the turn is due, the crate is in the radius, there is no
    anchor, and the answer says WHY it measures. An uncertain skip is less
    measurement, so it never happens."""
    for label, change, fragment in DOUBTS:
        with _skip_world() as (root, base, anchor, tools):
            tool_kwargs = change(root, anchor)
            answer, rc = _ask_calendar(root, base, tools, **tool_kwargs)
            check(rc == 0, f"[{label}] el selector no pudo decidir: {answer.get('reason')}")
            check(
                answer.get("calendar") == "fires",
                f"[{label}] la duda no vuelve a medir el crate: {answer.get('calendar')!r}",
            )
            scope = answer.get("mutant-scope", "").split()
            check(
                "gamma" in scope,
                f"[{label}] el crate del calendario no esta en el radio de mutantes: {scope!r}",
            )
            check(
                answer.get("calendar-anchor") == "",
                f"[{label}] una duda publica un ancla: {answer.get('calendar-anchor')!r}",
            )
            check(
                fragment in answer.get("calendar-skip-refused", ""),
                f"[{label}] el rechazo no dice el motivo ({fragment!r}): "
                f"{answer.get('calendar-skip-refused')!r}",
            )


def _selector():
    spec = importlib.util.spec_from_file_location("gate_scope_for_manifest", SELECTOR)
    assert spec and spec.loader
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


RELEASE_MANIFEST = """[workspace]
members = ["alpha", "beta", "gamma"]
resolver = "2"

[workspace.package]
version = "{version}"
edition = "2021"
rust-version = "1.96.0"

[workspace.dependencies]
alpha = {{ path = "alpha", version = "{version}" }}
serde = "1"
"""


def test_a_release_bump_of_the_workspace_leaves_the_anchor_standing() -> None:
    """The root manifest changes in 11 of 200 merges, almost always a version
    bump. Comparing it byte for byte would cancel the skip nearly every period,
    so it is compared by meaning: the workspace version, the `version` next to
    an internal `path` and the list of members are what a release changes, and
    nothing a mutant's verdict reads. The same world with a different edition
    is refused (a doubt of the table above), so the skip is the meaning and not
    the file."""
    with _skip_world() as (root, base, anchor, tools):
        _write(root / "Cargo.toml", RELEASE_MANIFEST.format(version="0.1.0"))
        _commit(root, "chore: a workspace manifest with inherited fields")
        measured = _git(root, "rev-parse", "HEAD")
        _record(root, _receipt(measured))

        bumped = RELEASE_MANIFEST.format(version="0.2.0").replace(
            'members = ["alpha", "beta", "gamma"]', 'members = ["gamma", "beta", "alpha"]'
        )
        _write(root / "Cargo.toml", bumped)
        _commit(root, "chore: release 0.2.0")
        answer, rc = _ask_calendar(root, base, tools)
        check(rc == 0, "el selector no pudo decidir: {}".format(answer.get("reason")))
        check(
            answer.get("calendar") == "skipped",
            "una subida de version del workspace anulo el salto: "
            f"{answer.get('calendar')!r} ({answer.get('calendar-skip-refused')!r})",
        )
        check(
            answer.get("calendar-anchor") == measured,
            f"el ancla no es la medicion: {answer.get('calendar-anchor')!r}",
        )

        _write(root / "Cargo.toml", bumped.replace('serde = "1"', 'serde = "2"'))
        _commit(root, "chore: a third party major")
        answer, _ = _ask_calendar(root, base, tools)
        check(
            answer.get("calendar") == "fires"
            and "Cargo.toml" in answer.get("calendar-skip-refused", ""),
            "un cambio de dependencia de terceros en la raiz no vuelve a medir: "
            f"{answer.get('calendar')!r} ({answer.get('calendar-skip-refused')!r})",
        )


def test_the_workspace_manifest_is_compared_by_what_the_crates_inherit() -> None:
    """The meaning of the root manifest is everything but the three things a
    release changes. Checked on the function itself, so each inherited section
    that a crate reads is named once and a section added later is compared by
    default (a refusal, which is the safe direction)."""
    meaning = _selector()._manifest_meaning
    base = RELEASE_MANIFEST.format(version="0.1.0")
    release = RELEASE_MANIFEST.format(version="0.2.0").replace(
        'members = ["alpha", "beta", "gamma"]', 'members = ["alpha", "gamma"]'
    )
    check(meaning(base) == meaning(release), "una subida de version cambia el significado")
    for label, edited in (
        ("edition", base.replace('edition = "2021"', 'edition = "2024"')),
        ("rust-version", base.replace('rust-version = "1.96.0"', 'rust-version = "1.97.0"')),
        ("third party", base.replace('serde = "1"', 'serde = "2"')),
        ("a new section", base + "\n[workspace.lints.rust]\nunsafe_code = \"forbid\"\n"),
        ("a profile", base + "\n[profile.test]\nopt-level = 3\n"),
        ("an internal path", base.replace('path = "alpha"', 'path = "elsewhere"')),
    ):
        check(meaning(base) != meaning(edited), f"un cambio de {label} no cambia el significado")


def test_a_malformed_line_of_another_crate_or_a_later_good_one_does_not_block_the_skip() -> None:
    """The strict reading must not turn the journal into a trap. A malformed
    line counts only when it names THIS crate, and only until a later
    well-formed line of the crate replaces it; prose that starts with the label
    but names no crate is not a receipt."""
    with _skip_world() as (root, base, anchor, tools):
        _record(
            root,
            _receipt(anchor),
            "Medición del calendario: crate=alpha resultad=FAIL\n",
            "Medición del calendario: no se midio (turno omitido)\n",
            "- `Medición del calendario: crate=gamma-extra sha=zz resultado=FAIL`\n",
        )
        answer, _ = _ask_calendar(root, base, tools)
        check(
            answer.get("calendar") == "skipped",
            "una linea mal formada de otro crate o de prosa retiro el ancla: "
            f"{answer.get('calendar')!r} ({answer.get('calendar-skip-refused')!r})",
        )

        _record(root, _receipt(anchor), _malformed(anchor, sha=None), _receipt(anchor))
        answer, _ = _ask_calendar(root, base, tools)
        check(
            answer.get("calendar") == "skipped",
            "una linea bien formada POSTERIOR a la mal formada no restauro el ancla: "
            f"{answer.get('calendar')!r} ({answer.get('calendar-skip-refused')!r})",
        )


def test_a_change_in_what_the_calendar_crate_depends_on_measures_the_crate() -> None:
    """`beta` is built from `alpha`: the verdicts of its mutants depend on what
    `alpha` does, so a change in `alpha` since the anchor is a change in `beta`
    even when no byte of `beta` moved. And the same world without that change
    is the one that skips, so the refusal is the dependency and not the shape."""

    def ask(root: Path, base: str, tools: Path) -> dict[str, str]:
        answer, rc = _radius(
            root,
            "--base",
            base,
            "--affordable",
            "alpha,beta",
            "--calendar-crate",
            "beta",
            "--calendar-every",
            "2",
            "--calendar-marker",
            base,
            env=_tools(tools),
        )
        check(rc == 0, f"el selector no pudo decidir: {answer.get('reason')}")
        return answer

    with _skip_world() as (root, base, anchor, tools):
        _record(root, _receipt(anchor, crate="beta"))
        answer = ask(root, base, tools)
        check(
            answer.get("calendar") == "skipped",
            "sin cambios en beta ni en alpha el turno no se omite: "
            f"{answer.get('calendar')!r} ({answer.get('calendar-skip-refused')!r})",
        )

        _write(root / "alpha" / "src" / "lib.rs", "pub fn value() -> u32 {\n    3\n}\n")
        _commit(root, "fix: the dependency changed")
        answer = ask(root, base, tools)
        check(
            answer.get("calendar") == "fires",
            "un cambio en alpha, del que beta depende, no vuelve a medir beta: "
            f"{answer.get('calendar')!r}",
        )
        check(
            "beta" in answer.get("mutant-scope", "").split(),
            f"beta no esta en el radio de mutantes: {answer.get('mutant-scope')!r}",
        )
        check(
            "cambios desde" in answer.get("calendar-skip-refused", "")
            and "alpha" in answer.get("calendar-skip-refused", ""),
            "el rechazo no nombra lo que cambio: "
            f"{answer.get('calendar-skip-refused')!r}",
        )


def test_an_unresolved_base_or_calendar_is_never_skipped() -> None:
    """The skip applies to a turn that is DUE. A calendar that cannot be counted
    and a base that cannot be resolved are not a due turn: they are the cases in
    which the crate is measured without asking anything else."""
    with _skip_world() as (root, base, anchor, tools):
        head = _git(root, "rev-parse", "HEAD")
        answer, _ = _ask_calendar(root, base, tools, marker=head)
        check(
            answer.get("calendar") == "unknown",
            f"un calendario que no se puede contar se omite: {answer.get('calendar')!r}",
        )
        check(
            "gamma" in answer.get("mutant-scope", "").split(),
            "un calendario indeciso dejo de medir el crate: "
            f"{answer.get('mutant-scope')!r}",
        )
        check(
            answer.get("calendar-anchor") == "",
            f"un calendario indeciso publica un ancla: {answer.get('calendar-anchor')!r}",
        )

        answer, _ = _ask_calendar(root, "0" * 40, tools)
        check(
            answer.get("status") == "undetermined",
            f"una base sin resolver no deja el radio indeciso: {answer.get('status')!r}",
        )
        check(
            answer.get("calendar") != "skipped" and answer.get("calendar-anchor") == "",
            "una base sin resolver omitio el turno: "
            f"{answer.get('calendar')!r} / {answer.get('calendar-anchor')!r}",
        )
        check(
            "gamma" in answer.get("mutant-scope", "").split(),
            "una base sin resolver dejo de medir el crate: "
            f"{answer.get('mutant-scope')!r}",
        )


def test_the_gate_logs_the_skip_and_does_not_decide_it() -> None:
    """The decision lives in the selector, like the rest of the radius: a second
    copy of it in the shell is a second truth that goes stale. The gate asks,
    prints which commit the turn was compared with, and executes."""
    text = GATE.read_text(encoding="utf-8")
    for needed in ("calendar-anchor", "calendar-skip-refused", "turno omitido", "turno medido"):
        check(needed in text, f"el gate no lee ni dice «{needed}»")
    for decision in ("Medición del calendario", "--is-ancestor", "rustc --version", "--quiet"):
        check(
            decision not in text,
            f"el gate decide por su cuenta el turno omitido («{decision}»): la decision "
            "es de scripts/gate_scope.py",
        )


def test_the_receipt_template_names_the_fields_the_selector_reads() -> None:
    """The template and the parser are one promise in two places. A block close
    writes the line from AGENTS.md; if its fields drift from the ones the
    selector reads, every anchor is unreadable and the crate is measured every
    time, which is the safe failure and also the one nobody notices."""
    spec = importlib.util.spec_from_file_location("gate_scope_for_contract", SELECTOR)
    assert spec and spec.loader
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    agents = AGENTS_MD.read_text(encoding="utf-8")
    check(
        "Medición del calendario:" in agents,
        "AGENTS.md no documenta la linea «Medición del calendario:» del recibo",
    )
    line = next((l for l in agents.splitlines() if "Medición del calendario:" in l and "crate=" in l), "")
    keys = tuple(getattr(module, "RECEIPT_KEYS", ()))
    check(bool(keys), "el selector no declara los campos del recibo que lee (RECEIPT_KEYS)")
    for key in keys:
        check(
            f"{key}=" in line,
            f"la plantilla del recibo de AGENTS.md no lleva el campo «{key}=» que el selector lee",
        )


def test_a_batch_that_touched_no_package_leaves_the_whole_workspace_standing() -> None:
    """A test that reads a file outside its crate has no dependency edge to be
    selected by, so a batch that touched no package cannot narrow the radius."""
    with tempfile.TemporaryDirectory(prefix="gate-scope-") as tmp:
        root = Path(tmp)
        base, _ = _fixture(root)
        head = _git(root, "rev-parse", "HEAD")
        _git(root, "checkout", "-q", base)
        _write(root / "NOTES.md", "una nota que no es codigo\n")
        _git(root, "add", "-A")
        _commit(root, "chore: solo notas")
        answer, rc = _radius(root, "--base", base, "--affordable", "alpha")
        check(rc == 0, "el selector no pudo decidir el radio: {}".format(answer.get("reason")))
        check(
            answer.get("touched") == "",
            f"un lote que no toco ningun paquete dijo {answer.get('touched')!r}",
        )
        check(
            answer.get("test-scope-full") == "true",
            "un lote sin paquetes tocados acoto el radio: "
            f"{answer.get('test-scope')!r}",
        )
        _git(root, "checkout", "-q", head)


def test_the_gate_script_declares_the_calendar_it_runs() -> None:
    """The gate and this contract are the same promise in two places. The
    numbers that decide when the crate of the graph logic is measured have to
    be written in the gate, with the period as a number and the marker as a
    commit."""
    text = GATE.read_text(encoding="utf-8")

    every = re.search(r"MUTANT_CALENDAR_EVERY_N=(\d+)", text)
    check(
        every is not None,
        "scripts/test-gate.sh no declara MUTANT_CALENDAR_EVERY_N: el periodo "
        "del calendario no esta escrito, y un calendario sin periodo no acota "
        "la edad de un hueco",
    )
    marker = re.search(r"MUTANT_CALENDAR_MARKER=\"?([0-9a-f]{7,40})\"?", text)
    check(
        marker is not None,
        "scripts/test-gate.sh no declara MUTANT_CALENDAR_MARKER: el calendario "
        "no tiene punto de partida, y una cuenta sin origen no se audita",
    )
    package = re.search(r"MUTANT_CALENDAR_PACKAGE=\"?([A-Za-z0-9_-]+)\"?", text)
    check(
        package is not None,
        "scripts/test-gate.sh no declara MUTANT_CALENDAR_PACKAGE: el calendario "
        "no dice que crate se mide en su turno",
    )
    check(
        "gate_scope.py" in text,
        "scripts/test-gate.sh no pregunta a scripts/gate_scope.py: el gate "
        "decide su radio en vez de leerlo, y dos decisiones son dos "
        "fuentes de verdad",
    )
    check(
        "MUTANTS_JOBS=1" in text,
        "scripts/test-gate.sh no declara MUTANTS_JOBS=1: el veredicto por "
        "mutante deja de ser atribuible",
    )
    check(
        "MUTANTS_GATE_VMEM_KIB" in text,
        "scripts/test-gate.sh no carga el techo del dueño: el valor del paso de "
        "mutantes del gate vive en dos sitios",
    )


def test_the_gate_does_not_hardcode_the_package_it_mutates() -> None:
    """The scope of the mutation step is the answer of the selector. A literal
    package in the command line would be a second decision about the radius,
    and the second one is the one that rots."""
    text = GATE.read_text(encoding="utf-8")
    mutants_line = [
        line
        for line in text.splitlines()
        if "cargo mutants" in line and not line.strip().startswith("#")
    ]
    check(
        bool(mutants_line),
        "scripts/test-gate.sh no tiene una linea de comando de `cargo mutants`",
    )
    for line in mutants_line:
        check(
            "-p cognicode-" not in line,
            "scripts/test-gate.sh fija el paquete que muta en la linea de "
            f"comando ({line.strip()}): el radio es la respuesta del selector, "
            "no una constante del script",
        )


def _mutant_mode(root: Path, base: str, every: str, marker: str, calendar: bool = True) -> str:
    extra = ["--base", base, "--affordable", "alpha"]
    if calendar:
        extra += [
            "--calendar-crate",
            "alpha",
            "--calendar-every",
            every,
            "--calendar-marker",
            marker,
        ]
    answer, _ = _radius(root, *extra)
    return answer.get("mutant-mode", "")


def test_the_batch_measures_its_diff_and_the_calendar_measures_everything() -> None:
    """A batch pays for the mutants of the lines it changed; the whole crate is
    measured in the turn of the calendar, and every time the selector cannot
    be sure the calendar is not due. The mode is the selector's answer, so the
    gate has no branch of its own that can decide differently."""
    with tempfile.TemporaryDirectory(prefix="gate-scope-") as tmp:
        root = Path(tmp)
        base, head = _fixture(root)
        check(
            _mutant_mode(root, base, "3", base) == "diff",
            "un lote cuyo calendario espera deberia medir solo su diff",
        )
        check(
            _mutant_mode(root, base, "2", base) == "full",
            "el turno del calendario deberia medir el crate entero, no el diff",
        )
        check(
            _mutant_mode(root, base, "50", head) == "full",
            "un calendario que no se puede contar deberia medir el crate "
            "entero: una duda no puede significar menos medicion",
        )
        check(
            _mutant_mode(root, base, "50", base, calendar=False) == "full",
            "sin calendario declarado nada vuelve a medir el crate entero, asi "
            "que el diff no puede ser el unico modo",
        )

    with tempfile.TemporaryDirectory(prefix="gate-scope-") as tmp:
        root = Path(tmp)
        _fixture(root)
        answer, _ = _radius(
            root,
            "--base",
            "no-existe-este-commit",
            "--affordable",
            "alpha",
            "--calendar-crate",
            "alpha",
            "--calendar-every",
            "50",
            "--calendar-marker",
            "no-existe-este-commit",
        )
        check(
            answer.get("mutant-mode") == "full",
            "un radio indeciso no tiene diff contra el que medir: el modo debe "
            f"ser el crate entero y fue {answer.get('mutant-mode')!r}",
        )


def _gate_mutants_command() -> str:
    """The `run_step "mutants" env ... cargo mutants -j ...` invocation that
    MEASURES, with its continuations. It starts at `run_step` because the
    environment the mutants run in is declared in front of `cargo`; the version
    probe and the `--list` count are not it."""
    lines = GATE.read_text(encoding="utf-8").splitlines()
    for index, line in enumerate(lines):
        if re.search(r'run_step\s+"mutants"\s+env\b', line) and not line.strip().startswith("#"):
            command = [line]
            while command[-1].rstrip().endswith("\\") and index + 1 < len(lines):
                index += 1
                command.append(lines[index])
            return "\n".join(command)
    return ""


def test_the_gate_hands_the_diff_of_the_batch_to_the_mutants() -> None:
    """The diff is built against the base of the batch, which the selector
    resolved; a second resolution in the gate would be a second base."""
    text = GATE.read_text(encoding="utf-8")
    check(
        "radius_field mutant-mode" in text,
        "scripts/test-gate.sh no lee `mutant-mode` del selector: el modo de "
        "los mutantes se decide en dos sitios",
    )
    check(
        "--in-diff" in text,
        "scripts/test-gate.sh no pasa `--in-diff` a cargo-mutants: cada lote "
        "paga el crate entero",
    )
    check(
        re.search(r"git diff[^\n]*\$\{R_BASE\}", text) is not None,
        "el diff del lote no se calcula contra `R_BASE`, la base que resolvio "
        "el selector",
    )
    # A mutant count that could not be taken is not a count of zero: only a
    # zero that was SEEN may skip the measurement.
    check(
        'MUTANT_COUNT}" = "0"' in text and "MUTANT_LIST_RC" in text,
        "scripts/test-gate.sh salta la medicion con un conteo de mutantes que "
        "no se pudo tomar: solo un cero visto puede saltarla",
    )


def test_the_mutation_step_rebuilds_incrementally_without_touching_the_machine() -> None:
    """Each mutant is one rebuild of the mutated library. The machine config
    builds it from scratch and routes it through sccache, which refuses
    incremental compilation; measured on `cognicode-graph-algos` that is
    3.5-3.7 s against 0.9-1.1 s. The two settings are only legitimate where
    they cannot reach another build: in the environment of the one command,
    over its own target directory (AGENTS.md, rule 8). A profile in the
    workspace or a change in `~/.cargo/config.toml` would invalidate the cache
    every other project of the machine shares."""
    command = _gate_mutants_command()
    check(bool(command), "scripts/test-gate.sh no tiene una linea de `cargo mutants`")
    check(
        re.search(r"(^|\s)CARGO_INCREMENTAL=1(\s|$)", command) is not None,
        "el paso de mutantes no pide compilacion incremental: cada mutante "
        "reconstruye la biblioteca desde cero",
    )
    check(
        re.search(r"(^|\s)RUSTC_WRAPPER=(\s|$)", command) is not None,
        "el paso de mutantes deja el `rustc-wrapper` de la maquina (sccache), "
        "que prohibe la compilacion incremental: el ajuste anterior no surte efecto",
    )
    check(
        re.search(r'(^|\s)CARGO_TARGET_DIR="\$\{MUTANTS_TARGET_DIR\}"', command) is not None,
        "el ajuste incremental solo es legitimo sobre el directorio de destino "
        "propio del paso (regla 8): sin el, escribe en la cache compartida",
    )

    text = GATE.read_text(encoding="utf-8").replace(command, "")
    outside = [
        line
        for line in text.splitlines()
        if re.match(r"\s*(export\s+)?(CARGO_INCREMENTAL|RUSTC_WRAPPER)=", line)
    ]
    check(
        not outside,
        "`CARGO_INCREMENTAL` o `RUSTC_WRAPPER` se fijan fuera del comando de "
        f"mutantes y alcanzan a los demas pasos del gate: {outside}",
    )


# --- Parte 2: el paso de mutantes ---------------------------------------------


def runner_ceiling_kib(text: str) -> int | None:
    """The default address-space ceiling the runner imposes, in KiB."""
    match = re.search(r"MUTANT_TEST_VMEM_KB:-(\d+)", text)
    return int(match.group(1)) if match else None


def gate_job_cap(text: str) -> int | None:
    """The number of mutants the gate measures at the same time."""
    match = re.search(r"^\s*MUTANTS_JOBS=(\d+)", text, re.MULTILINE)
    return int(match.group(1)) if match else None


def budget_kib(ceiling_kib: int, jobs: int) -> int:
    return ceiling_kib * jobs


def test_the_memory_budget_of_the_mutation_step_fits() -> None:
    runner_text = RUNNER.read_text(encoding="utf-8")
    gate_text = GATE.read_text(encoding="utf-8")

    ceiling = runner_ceiling_kib(runner_text)
    check(
        ceiling is not None,
        "scripts/mem-capped-runner.sh no declara un techo por defecto: el "
        "paso de mutantes no tendría memoria acotada",
    )
    jobs = gate_job_cap(gate_text)
    check(
        jobs is not None,
        "scripts/test-gate.sh no declara cuántos trabajos lanza a la vez: "
        "el presupuesto de memoria del paso de mutantes no se puede calcular",
    )
    if ceiling is None or jobs is None:
        return

    asked = budget_kib(ceiling, jobs)
    check(
        asked <= BUDGET_KIB,
        f"el paso de mutantes pide {asked // 1024} MiB a la vez "
        f"(techo {ceiling // 1024} MiB x {jobs} trabajos) y el presupuesto es "
        f"{BUDGET_KIB // 1024} MiB: la máquina se queda sin memoria y los "
        f"mutantes que los tests matan se reportan como tiempos agotados",
    )


def jobs_are_attributable(jobs: int) -> bool:
    """Whether a measurement with this many workers at once can be trusted."""
    return jobs == 1


def test_the_mutation_step_measures_one_mutant_at_a_time() -> None:
    """The certificate is per mutant, and per mutant means serial.

    `cargo-mutants` mutates one shared copy of the tree without a lock, so
    two workers at once write to the same file and each one can be measured
    with somebody else's mutation (or with none at all).
    """
    gate_text = GATE.read_text(encoding="utf-8")
    jobs = gate_job_cap(gate_text)
    check(
        jobs is not None,
        "scripts/test-gate.sh no declara cuántos trabajos lanza a la vez: "
        "la atribución del veredicto por mutante no se puede comprobar",
    )
    if jobs is None:
        return
    check(
        jobs_are_attributable(jobs),
        f"el paso de mutantes lanza {jobs} trabajos a la vez y el veredicto "
        f"por mutante deja de ser atribuible: cargo-mutants muta una única "
        f"copia del árbol sin cerrojo, y un trabajo puede medirse con la "
        f"mutación de otro (medido 2026-11-05: siete mutantes de "
        f"god_nodes.rs reportados como supervivientes en una corrida en "
        f"paralelo y los diez atrapados medidos de uno en uno)",
    )


def test_the_detector_sees_a_planted_oversubscription() -> None:
    # A detector that never fires is worse than no detector: it says the
    # budget fits when it does not.
    check(
        budget_kib(6 * 1024 * 1024, 8) > BUDGET_KIB,
        "el detector no ve un presupuesto que se pasa",
    )
    check(
        budget_kib(2 * 1024 * 1024, 8) <= BUDGET_KIB,
        "el detector ve un presupuesto que cabe como un problema",
    )


def test_the_detector_sees_a_planted_parallel_measurement() -> None:
    # The same, for the attribution: a gate that went back to measuring in
    # parallel has to fail the contract, not pass it quietly.
    check(
        not jobs_are_attributable(8),
        "el detector no ve un paso que mide en paralelo",
    )
    check(
        jobs_are_attributable(1),
        "el detector ve una medición en serie como un problema",
    )


def owner_kib(text: str, name: str) -> int | None:
    """A number the owner of the budget declares, in KiB."""
    match = re.search(rf"^\s*{name}=(\d+)", text, re.MULTILINE)
    return int(match.group(1)) if match else None


def focal_plan(jobs: str | None = None) -> dict[str, str] | None:
    """What the focal route would run, as the plan it prints.

    The plan is the route's own answer, not a reading of its source: a
    contract that greps a script can be satisfied by a comment. The plan
    is what the route is about to do.
    """
    args = [str(FOCAL), "--plan", A_FILE]
    if jobs is not None:
        args += ["--jobs", jobs]
    try:
        result = subprocess.run(args, capture_output=True, text=True, timeout=60)
    except (OSError, subprocess.SubprocessError):
        return None
    if result.returncode != 0:
        return None
    plan: dict[str, str] = {}
    for line in result.stdout.splitlines():
        if "=" in line:
            key, _, value = line.partition("=")
            plan[key.strip()] = value.strip()
    return plan


def test_the_focal_mutation_route_carries_the_ceiling() -> None:
    """A focal run asks the machine for the same budget the gate does.

    The ceiling is what keeps a runaway mutant from taking the machine
    with it. Measured 2026-11-05 at 19:40: the kernel's OOM killer
    killed a `cognicode-core` test binary of 37 GB resident and, in the
    same sweep, `coredns`, a container's JVM and two processes of
    another container — none of them this repository's.
    """
    check(
        FOCAL.is_file(),
        "scripts/mutate-file.sh no existe: la corrida focal de mutación no "
        "lleva techo, y es la forma de corrida que produjo el OOM del "
        "2026-11-05",
    )
    if not FOCAL.is_file():
        return

    plan = focal_plan()
    check(
        plan is not None,
        "scripts/mutate-file.sh --plan no devuelve un plan: el contrato no "
        "puede comprobar lo que la ruta haría",
    )
    if plan is None:
        return

    ceiling = int(plan.get("ceiling_kib", "0"))
    jobs = int(plan.get("jobs", "0"))
    budget = int(plan.get("budget_kib", "0"))
    check(ceiling > 0, f"la ruta focal no dice qué techo usa: {plan}")
    check(jobs > 0, f"la ruta focal no dice cuántos trabajos lanza: {plan}")
    check(
        budget > 0,
        f"la ruta focal no declara el presupuesto que se respeta: {plan}",
    )
    if ceiling and jobs and budget:
        check(
            ceiling * jobs <= budget,
            f"la ruta focal pide {ceiling * jobs // 1024} MiB a la vez "
            f"(techo {ceiling // 1024} MiB x {jobs} trabajos) y el "
            f"presupuesto es {budget // 1024} MiB: la máquina se queda sin "
            f"memoria y los mutantes que los tests matan se reportan como "
            f"tiempos agotados",
        )
    check(
        plan.get("runner", "").endswith("mem-capped-runner.sh"),
        f"la ruta focal no ejecuta el binario de test bajo el runner con "
        f"techo: {plan}",
    )
    check(
        plan.get("gitignore") == "true",
        f"la ruta focal copia el árbol entero: son 6,6 GB de copia por "
        f"mutante: {plan}",
    )
    check(
        plan.get("target_dir", "").endswith("mutants-focal"),
        f"la ruta focal no tiene directorio de destino propio: el binario "
        f"del último mutante se queda en la caché compartida y la suite "
        f"posterior ve fallos fantasma (AGENTS.md, regla 8): {plan}",
    )


def test_the_focal_route_caps_its_jobs_at_the_budget() -> None:
    """Asking for more workers than the budget allows does not buy them.

    The jobs are derived from the budget, not taken from the command
    line: the person who asks for eight workers on a machine with less
    free memory than that is the one who pays.
    """
    if not FOCAL.is_file():
        return
    plan = focal_plan(jobs="64")
    check(
        plan is not None,
        "scripts/mutate-file.sh --plan no devuelve un plan: no se puede "
        "comprobar si acota los trabajos al presupuesto",
    )
    if plan is None:
        return

    ceiling = int(plan.get("ceiling_kib", "0"))
    jobs = int(plan.get("jobs", "0"))
    budget = int(plan.get("budget_kib", "0"))
    check(
        jobs < 64,
        f"la ruta focal obedece los 64 trabajos que se le piden: {plan}",
    )
    if ceiling and jobs and budget:
        check(
            ceiling * jobs <= budget,
            f"la ruta focal pide {ceiling * jobs // 1024} MiB a la vez y el "
            f"presupuesto es {budget // 1024} MiB: {plan}",
        )


def test_one_owner_for_the_budget() -> None:
    """The numbers that decide the memory live in one file.

    Two scripts naming the same budget are two sources of truth, and the
    second one rots: the step that reads the stale one asks for more
    memory than the machine has, and the certificate says the gate fits.
    """
    check(
        BUDGET_OWNER.is_file(),
        "scripts/mutants-budget.sh no existe: el presupuesto y los techos "
        "no tienen un dueño único",
    )
    if not BUDGET_OWNER.is_file():
        return

    text = BUDGET_OWNER.read_text(encoding="utf-8")
    budget = owner_kib(text, "MUTANTS_BUDGET_KIB")
    gate_ceiling = owner_kib(text, "MUTANTS_GATE_VMEM_KIB")
    focal_ceiling = owner_kib(text, "MUTANTS_FOCAL_VMEM_KIB")
    check(
        budget is not None,
        "scripts/mutants-budget.sh no declara MUTANTS_BUDGET_KIB: el "
        "presupuesto de memoria de las corridas de mutación no está escrito",
    )
    check(
        gate_ceiling is not None,
        "scripts/mutants-budget.sh no declara MUTANTS_GATE_VMEM_KIB: el "
        "techo del paso de mutantes del gate no está escrito",
    )
    check(
        focal_ceiling is not None,
        "scripts/mutants-budget.sh no declara MUTANTS_FOCAL_VMEM_KIB: el "
        "techo de la corrida focal no está escrito",
    )
    if budget is None or gate_ceiling is None or focal_ceiling is None:
        return

    check(
        budget == BUDGET_KIB,
        f"el presupuesto del dueño ({budget // 1024} MiB) no es el que el "
        f"contrato conoce ({BUDGET_KIB // 1024} MiB): el contrato vigila "
        f"un número que nadie usa",
    )
    check(
        gate_ceiling <= budget,
        f"el techo del gate ({gate_ceiling // 1024} MiB) es mayor que el "
        f"presupuesto ({budget // 1024} MiB)",
    )
    check(
        focal_ceiling <= budget,
        f"el techo de la corrida focal ({focal_ceiling // 1024} MiB) es "
        f"mayor que el presupuesto ({budget // 1024} MiB)",
    )

    gate_text = GATE.read_text(encoding="utf-8")
    check(
        "MUTANTS_GATE_VMEM_KIB" in gate_text,
        "scripts/test-gate.sh no carga el techo del dueño: el valor del "
        "paso de mutantes del gate vive en dos sitios",
    )


def test_the_detector_sees_a_planted_runaway_route() -> None:
    # A detector that never fires is worse than no detector: it says the
    # route fits when it does not.
    check(
        budget_kib(8 * 1024 * 1024, 4) > BUDGET_KIB,
        "el detector no ve un techo que se pasa con cuatro trabajos",
    )
    check(
        budget_kib(4 * 1024 * 1024, 4) <= BUDGET_KIB,
        "el detector ve un techo que cabe como un problema",
    )


def test_no_document_recommends_a_mutation_run_without_a_ceiling() -> None:
    """The command that has no ceiling is the one people copy.

    `AGENTS.md` is the entry point every agent reads, and it recommends
    a focal mutation run: the run that has no ceiling, no target
    directory of its own and no budget. The route that carries all three
    is the one it has to name.
    """
    text = AGENTS_MD.read_text(encoding="utf-8")
    check(
        "cargo mutants --file" not in text,
        "AGENTS.md sigue recomendando una corrida de mutación sin techo "
        "(`cargo mutants --file`): es la forma de corrida que produjo el "
        "OOM del 2026-11-05",
    )
    check(
        "mutate-file.sh" in text,
        "AGENTS.md no nombra la ruta focal de mutación, que es la que lleva "
        "el techo, el directorio de destino propio y el presupuesto",
    )


# --- Parte 3: los dos pasos de test reparten UNA selección ---------------------


def _gate_step_selection(label: str) -> list[str] | None:
    """The arguments the gate gives nextest in the step called `label`, after
    the packages of the radius.

    The contract reads the command line the gate runs, not a copy of it: a
    copy would be a second promise about the same step.
    """
    for line in GATE.read_text(encoding="utf-8").splitlines():
        stripped = line.strip()
        if not stripped.startswith(f'run_test_half "{label}"'):
            continue
        tokens = shlex.split(stripped)
        packages = "${TEST_PKG_ARGS[@]}"
        if packages not in tokens:
            return None
        return tokens[tokens.index(packages) + 1 :]
    return None


def _partition_fixture(root: Path) -> None:
    """A workspace with a test in each kind of target the gate can meet.

    `full` has a library, a binary and an integration test, one test each.
    `onlybin` is a package with a binary and no library, the shape of a
    crate with unit tests and no integration target: a radius made of it
    alone is a radius the gate has
    to be able to run. `notests` is a library without a single test: a radius
    made of it alone is a gate that would check nothing.

    The fixture declares the `gate` profile, empty, so the contract can run
    the step lines of the gate as they are written.
    """
    _write(
        root / "Cargo.toml",
        '[workspace]\nmembers = ["full", "onlybin", "notests"]\nresolver = "2"\n',
    )
    _write(root / ".config" / "nextest.toml", "[profile.gate]\n")
    _write(
        root / "notests" / "Cargo.toml",
        '[package]\nname = "notests"\nversion = "0.1.0"\nedition = "2021"\n',
    )
    _write(root / "notests" / "src" / "lib.rs", "pub fn nothing() {}\n")
    _write(
        root / "full" / "Cargo.toml",
        '[package]\nname = "full"\nversion = "0.1.0"\nedition = "2021"\n',
    )
    _write(
        root / "full" / "src" / "lib.rs",
        "pub fn one() -> u32 {\n    1\n}\n\n"
        "#[cfg(test)]\nmod tests {\n    #[test]\n    fn in_lib() {\n"
        "        assert_eq!(super::one(), 1);\n    }\n}\n",
    )
    _write(
        root / "full" / "src" / "main.rs",
        "fn main() {\n    println!(\"{}\", full::one());\n}\n\n"
        "#[cfg(test)]\nmod tests {\n    #[test]\n    fn in_bin() {}\n}\n",
    )
    _write(
        root / "full" / "tests" / "together.rs",
        "#[test]\nfn in_tests() {\n    assert_eq!(full::one(), 1);\n}\n",
    )
    _write(
        root / "onlybin" / "Cargo.toml",
        '[package]\nname = "onlybin"\nversion = "0.1.0"\nedition = "2021"\n',
    )
    _write(
        root / "onlybin" / "src" / "main.rs",
        "fn main() {}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n"
        "    fn in_only_bin() {}\n}\n",
    )


# Options of `nextest run` that decide what a step does with what it selected,
# not what it selects: `nextest list` does not take them. The profile is
# dropped too, because the fixture is not the repository and has no profile
# of its own; what is under test is the selection.
_RUN_ONLY_PREFIXES = ("--no-tests",)


def _as_list_args(selection: list[str]) -> list[str]:
    return [token for token in selection if not token.startswith(_RUN_ONLY_PREFIXES)]


def _nextest(root: Path, verb: str, *args: str) -> subprocess.CompletedProcess[str]:
    env = dict(os.environ)
    env["CARGO_TARGET_DIR"] = str(root / "target")
    for key in [k for k in env if k.startswith("NEXTEST_")]:
        del env[key]
    return subprocess.run(
        ["cargo", "nextest", verb, *args],
        cwd=root,
        env=env,
        capture_output=True,
        text=True,
        timeout=600,
    )


def _listed(root: Path, *args: str) -> set[str] | None:
    proc = _nextest(root, "list", *args, "--message-format", "json")
    if proc.returncode != 0:
        return None
    suites = json.loads(proc.stdout)["rust-suites"]
    return {
        f"{binary_id} {name}"
        for binary_id, suite in suites.items()
        for name in suite["testcases"]
    }


def _names(tests: set[str]) -> set[str]:
    return {test.rsplit(" ", 1)[-1].rsplit("::", 1)[-1] for test in tests}


def test_the_two_test_steps_split_one_selection() -> None:
    """Each test of the radius runs once, and in the step its kind belongs to.

    The unit step is the tests inside the sources (libraries AND binaries);
    the integration step is the targets under `tests/`. Measured on
    2026-11-12 over the workspace: `--lib` then `--tests` ran 9,254 tests for
    5,667 distinct ones, because `--tests` takes the library and the binaries
    too, and the 566 tests of the binaries never ran in the unit step.
    """
    unit = _gate_step_selection("unit tests")
    integration = _gate_step_selection("integration tests")
    check(
        unit is not None and integration is not None,
        "scripts/test-gate.sh no tiene las dos lineas `run_test_half \"unit tests\"` "
        "y `run_test_half \"integration tests\"` con los paquetes del radio: el "
        "contrato no puede leer lo que el gate corre",
    )
    if unit is None or integration is None:
        return

    with tempfile.TemporaryDirectory(prefix="gate-steps-") as tmp:
        root = Path(tmp)
        _partition_fixture(root)

        everything = _listed(root, "--workspace", "--tests")
        in_unit = _listed(root, "--workspace", *_as_list_args(unit))
        in_integration = _listed(root, "--workspace", *_as_list_args(integration))
        check(
            None not in (everything, in_unit, in_integration),
            "`cargo nextest list` no responde en la fixture con la seleccion "
            f"del gate (unitario: {unit}, integracion: {integration})",
        )
        if everything is None or in_unit is None or in_integration is None:
            return

        twice = in_unit & in_integration
        check(
            not twice,
            f"los dos pasos corren los mismos tests: {sorted(_names(twice))}; "
            "el paso de integracion selecciona objetivos lib o bin",
        )
        missing = everything - (in_unit | in_integration)
        check(
            not missing,
            f"ningun paso corre {sorted(_names(missing))}: la particion deja "
            "tests fuera del gate",
        )
        check(
            {"in_lib", "in_bin", "in_only_bin"} <= _names(in_unit),
            "el paso unitario no corre los tests de la lib y de los binarios "
            f"(corre {sorted(_names(in_unit))})",
        )
        check(
            _names(in_integration) == {"in_tests"},
            "el paso de integracion corre algo distinto de los objetivos de "
            f"`tests/` (corre {sorted(_names(in_integration))})",
        )



def _gate_function(name: str) -> str | None:
    """The source of the shell function `name` of the gate, as it is written."""
    found = re.search(
        rf"^{re.escape(name)}\(\) \{{\n.*?^\}}\n",
        GATE.read_text(encoding="utf-8"),
        re.M | re.S,
    )
    return found.group(0) if found else None


def _gate_test_steps() -> str | None:
    """The gate's own test steps, from step 1 to step 3, as they are written.

    The block is taken whole — the two halves, the release check between
    them, and the call that judges the whole selection — so the order the
    contract runs is the order the gate runs: a guard the gate stops calling,
    or calls before the second half, is a guard the contract sees missing.
    """
    lines = GATE.read_text(encoding="utf-8").splitlines(keepends=True)
    start = next((i for i, l in enumerate(lines) if l.startswith("# 1. Unit tests")), None)
    end = next((i for i, l in enumerate(lines) if l.startswith("# 3. Mutants")), None)
    if start is None or end is None or end <= start:
        return None
    return "".join(lines[start:end])


def test_an_empty_half_passes_and_a_radius_without_tests_fails() -> None:
    """A half of the selection can be empty; the whole selection cannot.

    A crate can have no unit test: a radius made of it leaves the
    unit half with nothing to run, and that half is not a failure. A radius
    with no test at all is a gate that checks nothing, and a gate that checks
    nothing and says green is worse than a slow gate.

    The contract runs the gate's own functions and its own block of test
    steps, in the fixture, with the real nextest: the exit code a half is
    judged by is the one nextest gives, and the order of the calls is the
    gate's, not one the contract writes.
    """
    parts = {
        "run_test_half": _gate_function("run_test_half"),
        "require_a_test_in_the_radius": _gate_function("require_a_test_in_the_radius"),
        "the test steps": _gate_test_steps(),
    }
    absent = [name for name, source in parts.items() if source is None]
    check(
        not absent,
        f"scripts/test-gate.sh no tiene {absent}: el contrato no puede correr "
        "los pasos de test del gate",
    )
    if absent:
        return

    with tempfile.TemporaryDirectory(prefix="gate-halves-") as tmp:
        root = Path(tmp)
        _partition_fixture(root)
        env = dict(os.environ)
        env["CARGO_TARGET_DIR"] = str(root / "target")
        for key in [k for k in env if k.startswith("NEXTEST_")]:
            del env[key]

        for package, expected_rc in (("full", 0), ("onlybin", 0), ("notests", 1)):
            driver = "\n".join(
                [
                    "set -uo pipefail",
                    "overall_rc=0",
                    "EMPTY_HALVES=0",
                    "RUN_UNIT=true",
                    "RUN_INTEGRATION=true",
                    f"TEST_PKG_ARGS=(-p {package})",
                    parts["run_test_half"],
                    parts["require_a_test_in_the_radius"],
                    parts["the test steps"],
                    'exit "$overall_rc"',
                ]
            )
            proc = subprocess.run(
                ["bash", "-c", driver],
                cwd=root,
                env=env,
                capture_output=True,
                text=True,
                timeout=600,
            )
            check(
                proc.returncode == expected_rc,
                f"los pasos de test del gate con el radio «{package}» salen "
                f"rc={proc.returncode}, se esperaba {expected_rc}: "
                f"{proc.stdout.strip().splitlines()[-2:]}",
            )
            if package == "notests":
                # rc=1 alone is what any failing step gives: the red has to be
                # the one that says the radius has no test.
                check(
                    "no tiene ningun test" in proc.stdout,
                    "el radio sin tests sale en rojo, pero no por la guarda "
                    f"del radio: {proc.stdout.strip().splitlines()[-3:]}",
                )

def test_the_selection_explains_dependency_paths_and_blocks_missing_prerequisites() -> None:
    """CGH-334: the selection says WHY each package is in the radius, and a
    missing real prerequisite is classified as BLOCKED instead of being
    silently dropped or reported as a product pass."""
    with tempfile.TemporaryDirectory(prefix="gate-scope-") as tmp:
        root = Path(tmp)
        base, _ = _fixture(root)
        answer, rc = _radius(root, "--base", base, "--affordable", "alpha")
        check(rc == 0, f"el selector no pudo decidir el radio: {answer.get('reason')}")
        reasons = answer.get("test-scope-reasons", "")
        check(
            "alpha <- touched" in reasons and "beta <- alpha -> beta" in reasons,
            f"la seleccion no explica las dependencias del radio: {reasons!r}",
        )
        check(
            "gamma <-" not in reasons,
            f"la explicacion nombra un paquete fuera del radio: {reasons!r}",
        )
        check(
            answer.get("blocked") in ("true", "false")
            and "blocked-reasons" in answer
            and "prerequisite-status" in answer,
            "la seleccion no clasifica prerrequisitos ni declara bloqueos",
        )

        publish, publish_rc = _radius(
            root,
            "--base",
            base,
            "--affordable",
            "alpha",
            "--calendar-crate",
            "beta",
            "--certification",
            "publish",
        )
        check(
            publish_rc == 0,
            f"la certificacion de publicacion no pudo decidir: {publish.get('reason')}",
        )
        check(
            publish.get("test-scope") == "alpha beta gamma",
            f"publicar acoto el radio de tests: {publish.get('test-scope')!r}",
        )
        check(
            publish.get("test-scope-full") == "true",
            "publicar no mantuvo la certificacion completa del workspace",
        )
        check(
            publish.get("mutant-mode") == "full"
            and set(publish.get("mutant-scope", "").split()) == {"alpha", "beta", "gamma"},
            "publicar no midio los mutantes de todo el workspace: "
            f"{publish.get('mutant-scope')!r}",
        )
        check(
            publish.get("workspace") == "alpha beta gamma",
            f"la seleccion no declara el workspace completo: {publish.get('workspace')!r}",
        )
        check(
            publish.get("certification") == "complete"
            and "publicar" in publish.get("reason", ""),
            "la seleccion no declara la certificacion completa antes de publicar",
        )
        check(
            "gamma <- certificacion completa" in publish.get("test-scope-reasons", ""),
            f"la explicacion de publicacion no declara el modo completo: "
            f"{publish.get('test-scope-reasons')!r}",
        )

    module = _selector()
    check(
        "cognicode-core" in module.REQUIRED_PREREQUISITES
        and "go-compiler" in module.REQUIRED_PREREQUISITES["cognicode-core"],
        "la seleccion no declara el compilador Go como prerrequisito de cognicode-core",
    )
    status, blocked, blocked_packages = module.evaluate_prerequisites(
        {"cognicode-core"},
        lambda prereq, package: (
            prereq != "go-compiler",
            "go compiler is not available on PATH" if prereq == "go-compiler" else "",
        ),
    )
    check(
        any(
            entry.startswith("cognicode-core:go-compiler=blocked") for entry in status
        )
        and any("go-compiler" in reason for reason in blocked)
        and blocked_packages == ["cognicode-core"],
        f"un prerrequisito ausente no se clasifico como BLOCKED: "
        f"{status!r} {blocked!r} {blocked_packages!r}",
    )
    status_none, blocked_none, packages_none = module.evaluate_prerequisites(
        {"alpha"}, lambda prereq, package: (False, "should never be probed")
    )
    check(
        not status_none and not blocked_none and not packages_none,
        "la seleccion invento prerrequisitos para un paquete que no los declara",
    )
    gate_text = GATE.read_text()
    check(
        "${GATE_CERTIFICATION:-}" in gate_text and "--certification" in gate_text,
        "scripts/test-gate.sh no permite pedir la certificacion completa antes de publicar",
    )


def _gate_shell_function_sources(names: list[str]) -> dict[str, str]:
    sources = {}
    for name in names:
        source = _gate_function(name)
        if source is None:
            raise RuntimeError(f"scripts/test-gate.sh no tiene la funcion {name}")
        sources[name] = source
    return sources


def _run_gate_driver(functions: dict[str, str], tail: str) -> subprocess.CompletedProcess[str]:
    driver = "\n".join(
        [
            "set -uo pipefail",
            "overall_rc=0",
            *(source for source in functions.values()),
            tail,
        ]
    )
    return subprocess.run(
        ["bash", "-c", driver], capture_output=True, text=True, timeout=60
    )


def test_a_missing_prerequisite_blocks_the_package_and_the_verdict_is_rc3() -> None:
    """CGH-334: a missing real prerequisite excludes the package from the
    executable selection and classifies the gate as BLOCKED (rc=3), while a
    real failure on an executable package keeps rc=1 (FAIL)."""
    try:
        functions = _gate_shell_function_sources(
            [
                "package_is_blocked",
                "runnable_packages",
                "report_blocked_step",
                "build_test_selection",
                "gate_verdict",
            ]
        )
    except RuntimeError as error:
        check(False, str(error))
        return

    partial = _run_gate_driver(
        functions,
        "\n".join(
            [
                'R_TEST="cognicode-core cognicode-graph-algos cognicode-mcp"',
                "R_TEST_FULL=false",
                'R_BLOCKED_PACKAGES="cognicode-core"',
                'R_BLOCKED_REASONS="cognicode-core: go-compiler: missing"',
                'R_BLOCKED="true"',
                "build_test_selection",
                'printf \'available=%s\\n\' "$TEST_SELECTION_AVAILABLE"',
                'printf \'pkgs=%s\\n\' "${TEST_PKG_ARGS[*]}"',
            ]
        ),
    )
    check(
        partial.returncode == 0
        and "available=true" in partial.stdout
        and "pkgs=-p cognicode-graph-algos -p cognicode-mcp" in partial.stdout,
        "un paquete bloqueado no se excluyo de la seleccion ejecutable: "
        f"{partial.stdout!r} {partial.stderr!r}",
    )

    all_blocked = _run_gate_driver(
        functions,
        "\n".join(
            [
                'R_TEST="cognicode-core"',
                "R_TEST_FULL=false",
                'R_BLOCKED_PACKAGES="cognicode-core"',
                'R_BLOCKED_REASONS="cognicode-core: go-compiler: missing"',
                'R_BLOCKED="true"',
                "build_test_selection",
                'report_blocked_step "unit tests"',
                'printf \'available=%s\\n\' "$TEST_SELECTION_AVAILABLE"',
                'printf \'step_rc=%s\\n\' "$overall_rc"',
                "gate_verdict",
            ]
        ),
    )
    check(
        all_blocked.returncode == 3,
        f"un radio enteramente bloqueado no sale rc=3: rc={all_blocked.returncode} "
        f"{all_blocked.stdout!r} {all_blocked.stderr!r}",
    )
    combined = all_blocked.stdout + all_blocked.stderr
    check(
        "available=false" in all_blocked.stdout
        and "step_rc=0" in all_blocked.stdout
        and "BLOCKED (rc=3): unit tests" in all_blocked.stdout
        and "=== test-gate rc=3 ===" in combined,
        f"el paso bloqueado no se clasifico como BLOCKED: {combined!r}",
    )

    real_fail = _run_gate_driver(
        functions,
        "\n".join(
            [
                'R_BLOCKED_PACKAGES="cognicode-core"',
                'R_BLOCKED_REASONS="cognicode-core: go-compiler: missing"',
                'R_BLOCKED="true"',
                "overall_rc=1",
                "gate_verdict",
            ]
        ),
    )
    check(
        real_fail.returncode == 1
        and "BLOCKED: prerequisitos ausentes" in real_fail.stderr
        and "=== test-gate rc=1 ===" in real_fail.stdout,
        "un FAIL real con prerequisito ausente se enmascaró como BLOCKED: "
        f"rc={real_fail.returncode} {real_fail.stdout!r} {real_fail.stderr!r}",
    )

    clean = _run_gate_driver(
        functions,
        '\n'.join(
            [
                'R_BLOCKED_PACKAGES=""',
                'R_BLOCKED_REASONS=""',
                'R_BLOCKED="false"',
                "overall_rc=0",
                "gate_verdict",
            ]
        ),
    )
    check(
        clean.returncode == 0
        and "BLOCKED:" not in (clean.stdout + clean.stderr)
        and "=== test-gate rc=0 ===" in clean.stdout,
        f"un gate sano no sale rc=0: rc={clean.returncode} {clean.stdout!r} {clean.stderr!r}",
    )


def test_publication_paths_require_the_complete_certification() -> None:
    """CGH-334: every publication path forces and verifies the complete
    certification before making anything public, and blocks when it is
    incomplete or a declared prerequisite is missing."""
    check(VERIFIER.is_file(), "falta scripts/ci/require-publish-certification.sh")
    if not VERIFIER.is_file():
        return

    with tempfile.TemporaryDirectory(prefix="gate-publish-") as tmp:
        root = Path(tmp)
        _fixture(root)
        ready_env = dict(os.environ)
        ready_env["GATE_CERTIFICATION"] = "publish"
        ready = subprocess.run(
            ["bash", str(VERIFIER), "--repo-root", str(root)],
            capture_output=True,
            text=True,
            timeout=120,
            env=ready_env,
        )
        check(
            ready.returncode == 0 and "CERTIFIED" in ready.stdout,
            "una seleccion de publicacion completa no fue certificada: "
            f"rc={ready.returncode} {ready.stdout!r} {ready.stderr!r}",
        )

        missing_env = dict(ready_env)
        missing_env.pop("GATE_CERTIFICATION", None)
        missing = subprocess.run(
            ["bash", str(VERIFIER), "--repo-root", str(root)],
            capture_output=True,
            text=True,
            timeout=120,
            env=missing_env,
        )
        check(
            missing.returncode != 0
            and "BLOCKED" in (missing.stdout + missing.stderr)
            and "GATE_CERTIFICATION=publish" in (missing.stdout + missing.stderr),
            "el verificador de publicacion no exige GATE_CERTIFICATION=publish: "
            f"rc={missing.returncode} {missing.stdout!r} {missing.stderr!r}",
        )

    with tempfile.TemporaryDirectory(prefix="gate-publish-blocked-") as tmp:
        root = Path(tmp) / "repo"
        _write(
            root / "Cargo.toml",
            '[workspace]\nmembers = ["cognicode-cli"]\nresolver = "2"\n',
        )
        _write(
            root / "cognicode-cli" / "Cargo.toml",
            '[package]\nname = "cognicode-cli"\nversion = "0.1.0"\nedition = "2021"\n',
        )
        _write(root / "cognicode-cli" / "src" / "lib.rs", "pub fn value() {}\n")
        _git(root, "init", "-q", "-b", "main")
        _commit(root, "chore: base")
        empty_release = Path(tmp) / "empty-release"
        empty_release.mkdir()
        blocked_env = dict(os.environ)
        blocked_env["GATE_CERTIFICATION"] = "publish"
        blocked_env["COGNICODE_RELEASE_BIN_DIR"] = str(empty_release)
        blocked = subprocess.run(
            ["bash", str(VERIFIER), "--repo-root", str(root)],
            capture_output=True,
            text=True,
            timeout=120,
            env=blocked_env,
        )
        check(
            blocked.returncode == 3
            and "BLOCKED" in (blocked.stdout + blocked.stderr)
            and "release-binaries" in (blocked.stdout + blocked.stderr),
            "un prerrequisito ausente no bloquea la certificacion de publicacion: "
            f"rc={blocked.returncode} {blocked.stdout!r} {blocked.stderr!r}",
        )

    just_text = (REPO / "justfile").read_text(encoding="utf-8")
    start = just_text.find("release-publish tag=")
    check(start >= 0, "el justfile no tiene la receta release-publish")
    if start >= 0:
        section = just_text[start:]
        for token in (
            "GATE_CERTIFICATION=publish",
            "require-publish-certification.sh",
            "gh release edit",
        ):
            check(token in section, f"release-publish no invoca {token!r}")
        if all(
            token in section
            for token in (
                "GATE_CERTIFICATION=publish",
                "require-publish-certification.sh",
                "gh release edit",
            )
        ):
            check(
                section.index("require-publish-certification.sh")
                < section.index("gh release edit"),
                "release-publish publica antes de verificar la certificacion",
            )

    preflight_text = (
        REPO / "scripts" / "distribution" / "preflight-sdk-publish.sh"
    ).read_text(encoding="utf-8")
    check(
        "GATE_CERTIFICATION=publish" in preflight_text
        and "require-publish-certification.sh" in preflight_text,
        "preflight-sdk-publish.sh no exige la certificacion completa antes de publicar",
    )
    publish_text = (REPO / "scripts" / "distribution" / "publish-sdk.sh").read_text(
        encoding="utf-8"
    )
    check(
        "GATE_CERTIFICATION=publish" in publish_text
        and "preflight-sdk-publish.sh" in publish_text,
        "publish-sdk.sh no fuerza GATE_CERTIFICATION=publish en su preflight",
    )


def main() -> int:
    for name, fn in sorted(globals().items()):
        if name.startswith("test_") and callable(fn):
            fn()
    if failures:
        print(f"FAIL — {len(failures)} problem(s):")
        for f in failures:
            print(f"  - {f}")
        return 1
    print(
        "PASS — el radio del gate es el cierre inverso, falla cerrado y el "
        "calendario dispara; el paso de mutantes pide memoria dentro de su "
        "presupuesto y mide de uno en uno"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
