#!/usr/bin/env python3
"""The radius of a gate run: the packages a batch touched, and the ones that can break.

WHAT THIS ANSWERS
-----------------
A gate that always measures everything is a gate whose cost does not depend on
what changed. This script answers the question that lets the gate look at less:

    for a batch (a base commit and the tree on top of it), which packages of the
    workspace did the batch touch, which of them can break because of that, and
    which of them are worth mutating

The three answers are different on purpose:

    touched       the packages whose own files the batch changed
    test scope    the touched packages AND everything that depends on them
    mutant scope the touched packages that are affordable to mutate, plus the
                  crate that carries the graph logic when its turn comes

WHY A PACKAGE GRAPH AND NOT A LIST OF FILES
--------------------------------------------
A file filter asks "does this path look like something this crate cares
about?", and the answer is a guess. A package graph asks "can this crate's
behaviour change because of what changed?", and the answer is a fact: a package
can only be affected by a change in itself or in one of its dependencies. Cargo
already knows that graph, so this script asks cargo and not a heuristic.

This matters because the previous attempt at a fast gate got it wrong. The
retired `scripts/test-fast.sh` selected by path and its fallback path ran
`cargo test --workspace --lib` only, so an integration test that had just been
written never ran: the suite was green because it had not looked. A gate that
reports green without looking is worse than a slow gate, because it is trusted.

FAILING CLOSED, PER ANSWER
--------------------------
Every uncertain answer is MORE measurement, never less.

    radius       If the base cannot be resolved, cargo cannot describe the
                 workspace, or the diff cannot be read, the answer is the whole
                 workspace and every package the gate can mutate, with the
                 reason in the same breath. A changed path no package owns
                 and no catalog class recognizes (a shared fixture, for
                 example) is the same kind of uncertainty (CGH-244): it
                 widens to the whole workspace and is never treated as
                 innocuous by default. Only paths the catalog proves
                 innocuous (documentation with no proven test consumer,
                 `.cargo/mutants.toml`) narrow.

    calendar     If the calendar cannot be counted, the crate that carries the
                 graph logic is measured NOW. An uncertain calendar must not
                 turn into a calendar that never fires.

An empty scope would mean "nothing to check", which is the one answer a gate
must never give by accident.

The decision lives HERE and nowhere else, so the caller has no branch of its
own that can be wrong: the gate reads the answer, and the answer is always an
answer.

THE CALENDAR
------------
The crate that carries the graph logic is measured on a turn, not on every
batch. The unit of the calendar is the commit on the certified line: it is
countable from git, it is auditable by anyone, and it needs no state file that
could disagree with the history. The marker is a commit that declares where
the counting starts and the period is how many commits the crate waits between
measurements, so the age of a hole is bounded by that many commits.

The turn is a CROSSING, not a remainder. A batch does not always have the same
size, so a rule of the form "measure when the count is a multiple of N" can
step over the multiple and never fire. The rule here is "measure when the
batch crosses a multiple of N commits since the marker": the position at the
start of the batch and the position at the end are both counted, and the batch
fires when the two fall in different periods. Every multiple is crossed by
exactly one batch, because the batches tile the history.

THE TURN THAT IS NOT REPEATED
-----------------------------
Measuring the crate whole costs about 39 minutes, and a second measurement of
a crate that has not changed produces the same verdicts: the hole did not age,
because nothing that could be mutated moved. So a turn that is DUE is skipped
when, and only when, all of this is proven:

    * the last line `Medición del calendario:` of the crate in the JOURNAL is a
      PASS, its sha is 40 hex and an ancestor of HEAD, and no later line that
      names the crate is malformed (a red measurement with a typo is the last
      word, not noise);
    * `cargo-mutants` and `rustc` are the versions that line recorded;
    * `git diff` finds nothing between that sha and HEAD in the crate, in the
      workspace crates it depends on, in `.cargo/`, in `rust-toolchain.toml` and
      in the two scripts that fix the ceiling and the runner of the mutants;
    * the root `Cargo.toml` says the same by meaning (edition, rust-version,
      lints, profiles and third-party versions are inherited by the crates), once
      the workspace version, the `version` next to an internal `path` and the
      list of members, which are what a release changes, are set aside;
    * the working tree has no change or untracked file in any of those, nor in
      the JOURNAL that was read.

Skipping is an act of trust earned on proof: every doubt (a missing or
unreadable journal, a short or foreign sha, another tool version, a diff that
cannot be read) measures the crate, and the answer says WHY in
`calendar-skip-refused`. An answer that skips names the commit it compared
with in `calendar-anchor`, so the gate can print it.

The anchor is NOT advanced here and the marker is not touched: the turn is a
crossing of a multiple of the period, so a skipped turn leaves the count
exactly where it was and the next crossing asks the same question again.

What the comparison does NOT cover, measured over the last 200 merges to main:
  * `Cargo.lock` (15 of 200): comparing it whole would make a period of 50
    merges almost never skippable; that a patch bump of `serde` flips a mutant
    verdict has not been measured, and nobody has had to claim it.
  * `scripts/test-gate.sh` (9 of 200), where the flags of the mutation step
    live: comparing it whole would cancel the skip nearly every period, and a
    change of those flags is a change of the gate that its own task measures.

THE MUTATION MODE
-----------------
A batch pays for the mutants of the lines it changed (`diff`); the crate is
measured whole (`full`) on its turn of the calendar. The two halves hold each
other up: the diff keeps the cost of a batch proportional to what it touched,
and the calendar bounds how long a hole outside any diff can live.

The mode is `diff` only when the calendar is declared AND says it waits. Every
other case is `full`: a calendar that fires, one that cannot be counted, a run
without a calendar (nothing would ever measure the crate whole) and a radius
that could not be determined (there is no base to diff against). An uncertain
answer is more measurement, never less.

Usage:
    scripts/gate_scope.py --field test-scope
    scripts/gate_scope.py --field mutant-scope --affordable cognicode-graph-algos
    scripts/gate_scope.py --field test-scope-reasons
    scripts/gate_scope.py --explain --calendar-crate cognicode-graph-algos \\
        --calendar-every 50 --calendar-marker <sha>
    scripts/gate_scope.py --certification publish --explain

CGH-334 additions:
  * `test-scope-reasons` explains every selected package (touched, proven
    consumer, or the inverse dependency path from one of them).
  * `blocked` / `blocked-reasons` classify a missing real prerequisite
    (release-profile binaries, loopback socket, git history, Go compiler) as
    a BLOCKED condition instead of dropping the suite silently.
  * `--certification publish` keeps the complete certification (whole
    workspace and whole mutant mode) before publishing; it never narrows.

Exit:
    0  the radius was determined
    1  it could not be determined: the answer on stdout is the WHOLE gate, and
       the reason is in `reason`
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import socket
import subprocess
import sys
import tomllib
from pathlib import Path


class Undetermined(Exception):
    """The radius could not be determined, so the caller has to measure everything."""


class SkipRefused(Exception):
    """The turn of the calendar cannot be skipped, so the crate is measured whole."""


GIT_DEADLINE_S = 120

JOURNAL_REL = Path("docs") / "roadmap" / "JOURNAL.md"
WORKSPACE_MANIFEST_REL = Path("Cargo.toml")
# What decides the verdict of a mutant besides the crate and its workspace
# dependencies: the mutation configuration (and the cargo configuration that
# sits next to it), the toolchain the repository pins, and the two scripts that
# fix the ceiling and the runner of the test binaries. They are compared byte
# for byte with the anchor. The root manifest is compared by meaning (below).
VERDICT_INPUTS = (
    Path(".cargo"),
    Path("rust-toolchain.toml"),
    Path("scripts") / "mutants-budget.sh",
    Path("scripts") / "mem-capped-runner.sh",
)
# The line a block close writes in the JOURNAL after it measured the crate of the
# calendar whole. The fields are ONE promise in two places: this tuple is what
# the parser requires, and `AGENTS.md` carries the template that writes them.
RECEIPT_LABEL = "Medición del calendario:"
RECEIPT_KEYS = ("crate", "sha", "cargo-mutants", "rustc", "resultado")

# Paths whose change can reach every crate, whichever crate the batch also
# touched (CGH-236): the workspace manifest and lockfile, the pinned
# toolchain, the cargo configuration and the clippy configuration are read
# by every build in the workspace. A change to any of them is therefore
# never answered with a narrowed radius, even when the batch also touches
# one concrete crate: the global change still reaches the crates the local
# closure does not.
GLOBAL_PATHS = frozenset(
    {
        "Cargo.toml",
        "Cargo.lock",
        "rust-toolchain",
        "rust-toolchain.toml",
        "clippy.toml",
        ".clippy.toml",
        # The cargo build configuration. `.cargo/mutants.toml` is NOT here:
        # it configures the mutation step, not a build, and the calendar
        # skip already compares it byte for byte with its anchor.
        ".cargo/config.toml",
        ".cargo/config",
    }
)

# Build/gate machinery no package owns (CGH-236 round 2): the directories
# that hold the gate, the test runner and the CI configuration, the
# workspace test fixtures, and the configuration FILES at the repository
# root. None of them is reachable through the package graph, so a change
# there mixed with a concrete crate used to be discarded and only the
# `not touched` branch saved it. By class, not by enumeration: any
# non-document path under those prefixes, and any root configuration
# file (a task runner such as `justfile`, the `.tool-versions` pin, or a
# `*.toml`/`*.json`/`*.yaml`/`*.yml`/`*.lock`/`*.sh` at the root such as
# `deny.toml`), is of wide or unknown impact.
#
# The default for everything else is WIDE (CGH-244): an unowned path no
# catalog class above recognizes -- a shared fixture tree such as
# `sandbox/fixtures/`, which real crates read by relative path, or any
# other tree or root file -- has UNKNOWN impact, and unknown is never
# innocuous by default. Discarding it because a concrete crate was also
# touched let a shared-fixture change plus a local change drop a real
# consumer from the radius. Only the two proven exclusions below may
# narrow; every later exclusion must be justified the same way, by
# proof that the path decides no verdict the radius owes.
#
# Two deliberate exclusions:
#   * Documentation in its proven locations only, and only when no test
#     is proven to consume it: a `.md` under `docs/` or at the repository
#     root keeps the established semantics (CGH-236), because such
#     markdown decides no build or gate verdict, so it mixed with a
#     crate keeps the minimal closure. The suffix and the directory are
#     NOT the proof (CGH-249): a document a test reads and asserts on
#     decides that test's verdict, so consumed documents are recognized
#     before this exclusion (`CONSUMED_RESOURCES` below, CGH-256).
#     Any other `.md` is not proven innocuous by its suffix either:
#     inside the package container the container rule answers, and in a
#     shared fixture or resource tree (outside every package) it is
#     content a crate may read, so the general rule applies and it widens.
#   * `.cargo/mutants.toml`: it configures the mutation step, not a
#     build, and the calendar skip already compares it byte for byte
#     with its anchor, so widening the radius for it would cancel a skip
#     the anchor has already proven. Every other `.cargo/` file is
#     build configuration and is wide.
MACHINERY_PREFIXES = (
    "scripts/",
    ".cargo/",
    ".config/",
    ".github/",
    "tests/",
)
MACHINERY_ROOT_NAMES = frozenset(
    {"justfile", ".justfile", "makefile", "dockerfile", ".tool-versions"}
)
MACHINERY_ROOT_SUFFIXES = (".toml", ".json", ".yaml", ".yml", ".lock", ".sh")
MACHINERY_EXCLUDED = frozenset({".cargo/mutants.toml"})

# Resources a test reads and asserts on (CGH-249, generalized by
# CGH-256): recognized BEFORE the documentation exclusion below, so the
# `.md` suffix and the root/`docs/` location never discard them. The
# proof for each entry is its named consumer -- a test that joins/reads
# the path and asserts on its content -- not its extension, directory,
# or a mere mention: a document that is only CITED creates no entry and
# no dependency. Each entry maps the resource to (consumer test,
# consumer package), and the selector shows that path
# (change -> consumption -> test/package) in its explanation:
#   * `AGENTS.md` -- `crates/cognicode-cli/tests/it/test_taxonomy_contract.rs`
#     reads it and asserts the gate steps and that there are no other
#     test classes (CGH-249).
#   * `docs/roadmap/ROADMAP.md`, `docs/roadmap/CURRENT.md` and
#     `docs/cognicode-community-productization/16-ACTION-REGISTER.md` --
#     `crates/cognicode-core/tests/it/roadmap_claims_contract.rs` reads
#     each by `repo_root().join(...)` + `read_to_string` and asserts on
#     its declarations (roadmap authority, snapshot marker, register IDs).
#   * `README.md`/`README.es.md` -- `scripts/ci/test_readme_contract.py`;
#     `CHANGELOG.md` -- `scripts/ci/test_release_truth_convergence.py`.
#     The consumer is a Python contract, not a cargo package (None), so
#     no package can be selected for it: the conservative fallback (the
#     whole workspace) is kept and the explanation declares that the
#     impact coverage ends there.
# When the named package exists in the workspace, the resource selects
# exactly that package (plus its inverse closure) instead of widening;
# when it does not, or there is no package, the fallback above applies.
# Remove or retarget an entry when its consumer test stops reading the
# resource. This single catalog is the only consumed-resource list:
# there is no parallel selector and no second catalog.
CONSUMED_RESOURCES: dict[str, tuple[str, str | None]] = {
    "AGENTS.md": (
        "crates/cognicode-cli/tests/it/test_taxonomy_contract.rs",
        "cognicode-cli",
    ),
    "docs/roadmap/ROADMAP.md": (
        "crates/cognicode-core/tests/it/roadmap_claims_contract.rs",
        "cognicode-core",
    ),
    "docs/roadmap/CURRENT.md": (
        "crates/cognicode-core/tests/it/roadmap_claims_contract.rs",
        "cognicode-core",
    ),
    "docs/cognicode-community-productization/16-ACTION-REGISTER.md": (
        "crates/cognicode-core/tests/it/roadmap_claims_contract.rs",
        "cognicode-core",
    ),
    "README.md": ("scripts/ci/test_readme_contract.py", None),
    "README.es.md": ("scripts/ci/test_readme_contract.py", None),
    "CHANGELOG.md": ("scripts/ci/test_release_truth_convergence.py", None),
}


def _is_gate_machinery(path: str) -> bool:
    """Whether an unowned path belongs to a build/gate machinery class."""
    if path in MACHINERY_EXCLUDED or path.lower().endswith(".md"):
        return False
    if path.startswith(MACHINERY_PREFIXES):
        return True
    if "/" not in path:
        return path.lower() in MACHINERY_ROOT_NAMES or path.endswith(
            MACHINERY_ROOT_SUFFIXES
        )
    return False


def _bounded(args: list[str], cwd: Path) -> "subprocess.CompletedProcess[str]":
    """Run a command with a deadline; a command that does not answer is an
    undetermined radius, never a hang."""
    try:
        return subprocess.run(
            args, cwd=cwd, capture_output=True, text=True, timeout=GIT_DEADLINE_S
        )
    except subprocess.TimeoutExpired as error:
        raise Undetermined(
            f"`{' '.join(args)}` no respondio en {GIT_DEADLINE_S} s"
        ) from error


def _run(args: list[str], cwd: Path) -> str:
    """Run a command and return its stdout, or fail closed."""
    proc = _bounded(args, cwd)
    if proc.returncode != 0:
        detail = (proc.stderr or proc.stdout).strip().splitlines()
        raise Undetermined(
            f"`{' '.join(args)}` no se pudo ejecutar: "
            f"{detail[0] if detail else f'rc={proc.returncode}'}"
        )
    return proc.stdout


def _git(args: list[str], repo: Path) -> str:
    return _run(["git", *args], repo)


def _is_ancestor(repo: Path, ancestor: str, descendant: str) -> bool:
    """Whether `ancestor` is on the history of `descendant`."""
    return _bounded(["git", "merge-base", "--is-ancestor", ancestor, descendant], repo).returncode == 0


def _workspace(repo: Path) -> tuple[dict[str, str], dict[str, set[str]]]:
    """The packages of the workspace and who depends on them.

    Returns the package name to its root directory, and the package name to the
    set of packages that depend on it. Cargo is the authority for both: a
    second implementation of the dependency graph here would drift exactly the
    way a hardcoded path once did.
    """
    raw = _run(["cargo", "metadata", "--format-version", "1", "--no-deps"], repo)
    try:
        metadata = json.loads(raw)
    except json.JSONDecodeError as error:
        raise Undetermined(f"`cargo metadata` no devolvió JSON legible: {error}") from error

    members = {package["name"] for package in metadata["packages"]}
    roots = {
        package["name"]: str(Path(package["manifest_path"]).parent.resolve())
        for package in metadata["packages"]
    }
    dependents: dict[str, set[str]] = {name: set() for name in members}
    for package in metadata["packages"]:
        for dependency in package["dependencies"]:
            name = dependency["name"]
            if name in members:
                dependents[name].add(package["name"])
    return roots, dependents


# Real prerequisites of the selected suites, per workspace package. The
# selection classifies a missing one as a BLOCKED condition instead of
# silently dropping the suite or presenting an infrastructure gap as PASS.
REQUIRED_PREREQUISITES: dict[str, tuple[str, ...]] = {
    "cognicode-cli": ("release-binaries", "loopback-socket", "git-history"),
    "cognicode-core": ("go-compiler", "git-history"),
    "cognicode-mcp": ("loopback-socket",),
}


class PrerequisiteProbe:
    """Probe the real machine prerequisites the selected suites assume."""

    def __init__(self, repo: Path) -> None:
        self.repo = repo
        self._release_dir: Path | None = None

    def release_dir(self) -> Path:
        if self._release_dir is not None:
            return self._release_dir
        override = os.environ.get("COGNICODE_RELEASE_BIN_DIR")
        if override:
            self._release_dir = Path(override)
            return self._release_dir
        candidates: list[Path] = []
        try:
            raw = _run(["cargo", "metadata", "--format-version", "1", "--no-deps"], self.repo)
            target = json.loads(raw).get("target_directory")
            if target:
                candidates.append(Path(target) / "release")
        except Undetermined:
            pass
        env_target = os.environ.get("CARGO_TARGET_DIR")
        if env_target:
            candidates.append(Path(env_target) / "release")
        candidates.append(self.repo / "target" / "release")
        for candidate in candidates:
            if candidate.is_dir():
                self._release_dir = candidate
                return candidate
        self._release_dir = candidates[0] if candidates else self.repo / "target" / "release"
        return self._release_dir

    def check(self, prerequisite: str, package: str) -> tuple[bool, str]:
        if prerequisite == "go-compiler":
            if shutil.which("go") is not None:
                return True, ""
            return False, (
                "go compiler is not on PATH; the Go fixture oracle "
                "(interprocedural_taint_go_cgh259) cannot be built or run"
            )
        if prerequisite == "git-history":
            if shutil.which("git") is not None:
                return True, ""
            return False, (
                "git is not on PATH; integration suites that create temporary "
                "repositories and history cannot run"
            )
        if prerequisite == "loopback-socket":
            try:
                with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
                    sock.bind(("127.0.0.1", 0))
                return True, ""
            except OSError as error:
                return False, f"cannot bind a loopback IPv4 socket: {error}"
        if prerequisite == "release-binaries":
            directory = self.release_dir()
            missing = [
                name
                for name in ("cognicode", "cogh", "cognicode-release")
                if not os.access(directory / name, os.X_OK)
            ]
            if not missing:
                return True, ""
            return False, (
                f"release-profile binaries missing in {directory}: "
                f"{', '.join(missing)}; build them with "
                "`cargo build --release -p cognicode-cli --bins` "
                "and `cargo build --release -p cognicode-mcp`"
            )
        return True, ""


def evaluate_prerequisites(
    packages: set[str], check
) -> tuple[list[str], list[str], list[str]]:
    """Return (status lines, blocked reasons, blocked packages) for the selection."""
    status: list[str] = []
    blocked: list[str] = []
    blocked_packages: set[str] = set()
    for package in sorted(packages):
        for prerequisite in REQUIRED_PREREQUISITES.get(package, ()):
            ok, reason = check(prerequisite, package)
            status.append(f"{package}:{prerequisite}={'ok' if ok else 'blocked'}")
            if not ok:
                blocked.append(f"{package}: {prerequisite}: {reason}")
                blocked_packages.add(package)
    return status, blocked, sorted(blocked_packages)


def _scope_explanations(
    test_scope: set[str],
    touched: set[str],
    consumers: set[str],
    dependents: dict[str, set[str]],
    whole_reason: str,
) -> str:
    """Explain why every selected package is in the test radius.

    For a narrowed scope the explanation is the inverse dependency path from
    a touched (or proven consumer) package to the selected package; for a
    whole-workspace answer it names the fallback that widened the radius.
    """
    if whole_reason:
        return "; ".join(f"{package} <- {whole_reason}" for package in sorted(test_scope))
    seeds = touched | consumers
    parent: dict[str, str | None] = {seed: None for seed in sorted(seeds)}
    frontier = sorted(seeds)
    while frontier:
        nxt: list[str] = []
        for node in frontier:
            for dependent in sorted(dependents.get(node, ())):
                if dependent not in parent:
                    parent[dependent] = node
                    nxt.append(dependent)
        frontier = nxt
    lines: list[str] = []
    for package in sorted(test_scope):
        if package in touched:
            lines.append(f"{package} <- touched")
        elif package in consumers:
            lines.append(f"{package} <- proven consumer")
        elif package in parent:
            chain: list[str] = []
            node: str | None = package
            while node is not None:
                chain.append(node)
                node = parent.get(node)
            chain.reverse()
            origin = chain[0]
            suffix = " (consumer)" if origin in consumers else ""
            lines.append(f"{package} <- {' -> '.join(chain)}{suffix}")
        else:
            lines.append(f"{package} <- whole workspace")
    return "; ".join(lines)


def _resolve_base(repo: Path, requested: str | None) -> str:
    """The commit the batch starts from.

    The caller may name it. Without a name, the base is where this branch
    diverged from the main branch, which is the right answer for a branch. On
    the main branch itself there is no divergence to measure against, and the
    caller has to say where the batch started: guessing would silently measure
    an empty batch.
    """
    if requested:
        return _git(["rev-parse", "--verify", f"{requested}^{{commit}}"], repo).strip()

    head = _git(["rev-parse", "HEAD"], repo).strip()
    main_ref = None
    for candidate in ("origin/main", "main"):
        probe = _bounded(["git", "rev-parse", "--verify", f"{candidate}^{{commit}}"], repo)
        if probe.returncode == 0:
            main_ref = candidate
            break
    if main_ref is None:
        raise Undetermined("no hay ninguna rama `main` que sirva de referencia")

    main_sha = _git(["rev-parse", "--verify", f"{main_ref}^{{commit}}"], repo).strip()
    if head == main_sha:
        raise Undetermined(
            "HEAD es la propia `main`: sin una base explicita no hay lote que medir "
            "(pasa `--base <commit>` con el commit donde empezo el lote)"
        )
    return _git(["merge-base", "HEAD", main_ref], repo).strip()


def _changed_paths(repo: Path, base: str) -> list[str]:
    """Every path the batch changed, tracked or not, names intact.

    The diff is against the working tree, not against the last commit: the gate
    measures the tree it is about to certify, and a tree with uncommitted
    changes is a tree whose tests may fail. A file that is not tracked yet
    is part of that tree too, so the untracked listing joins the diff
    (CGH-236). Both listings are NUL-delimited (`-z`): a name with a space
    or a newline is one path, not two broken halves.
    """
    tracked = _git(["diff", "--name-only", "--no-renames", "-z", base], repo)
    untracked = _git(["ls-files", "--others", "--exclude-standard", "-z"], repo)
    return [path for chunk in (tracked, untracked) for path in chunk.split("\0") if path]


def _wide_impact(
    path: str, package_roots: list[str], package_names: set[str]
) -> bool:
    """Whether a path no package owns can still reach the whole workspace.

    True for the workspace-level configuration (`GLOBAL_PATHS`, mainly
    `.cargo/config.toml`), for a path inside the directory that holds the
    packages (for example `crates/`) but owned by none of them, and for
    build/gate machinery no package owns (`_is_gate_machinery`:
    `scripts/`, `.cargo/`, `.config/`, `.github/`, `tests/` and the root
    configuration files): its impact cannot be proven narrow, so the
    answer is the conservative fallback (CGH-236 round 2).

    True also for every other unowned path the catalog does not
    recognize (CGH-244): a shared fixture outside every package (for
    example `sandbox/fixtures/`, read by relative path from crates the
    package graph does not connect to it), any other tree, or a plain
    root file. Unrecognized impact is unknown impact, and unknown is
    never innocuous by default: treating it as innocuous answered a
    smaller radius precisely when a local change was added to it.

    True also for a consumed resource (`CONSUMED_RESOURCES`, CGH-256)
    whose proven consumer is not a package of this workspace (a Python
    contract, or a package the workspace does not have): no package can
    be selected for it, so the fallback applies. When the consumer
    package does exist, the resource is not wide: it selects that
    package (see `_touched_packages`) instead of the whole workspace.

    False only for the proven innocuous paths: documentation in its
    proven locations (a `.md` under `docs/` or at the repository root)
    with no proven consumer test, which decides no build or gate
    verdict, and `.cargo/mutants.toml`
    (`MACHINERY_EXCLUDED`), which the calendar skip already compares
    with its anchor. A batch that touches no package at all is answered
    with the whole workspace upstream, whatever this returns.
    """
    if path in MACHINERY_EXCLUDED:
        return False
    # The container and machinery rules answer before the documentation
    # exclusion, so a suffix never short-circuits them (CGH-244 round 2):
    # a `.md` in the package container widens exactly as it did on the
    # CGH-236 base.
    if path in GLOBAL_PATHS or _is_gate_machinery(path):
        return True
    parts = path.split("/")
    if len(parts) >= 2 and any(
        len(root_parts) >= 2 and root_parts[0] == parts[0]
        for root in package_roots
        if root not in ("", ".")
        for root_parts in [root.split("/")]
    ):
        return True
    # A resource a test is proven to consume decides that test's verdict,
    # so it is recognized before the documentation exclusion (CGH-249,
    # CGH-256): neither its `.md` suffix nor its root/`docs/` location
    # makes it innocuous. Documentation with no proven consumer keeps
    # the exclusion below; a mere citation is not consumption and
    # creates no entry in `CONSUMED_RESOURCES`.
    if path in CONSUMED_RESOURCES:
        _test, package = CONSUMED_RESOURCES[path]
        return package is None or package not in package_names
    if path.lower().endswith(".md") and (len(parts) == 1 or parts[0] == "docs"):
        return False
    # CGH-244: no catalog class recognizes this path, so its impact is
    # unknown. A `.md` outside the proven documentation locations lands
    # here too: a shared fixture is content, not documentation, and
    # unknown widens; it is never innocuous by default.
    return True


def _touched_packages(
    repo: Path, base: str, roots: dict[str, str]
) -> tuple[set[str], bool, set[str], list[str]]:
    """The packages whose own files the batch changed, and whether the
    batch also carries a change of wide or unknown impact.

    Returns (touched, wide, consumers, consumption_paths). `wide` is
    True when a global-configuration path or a path of unknown impact
    changed (CGH-236, CGH-244): discarding it because some concrete
    package was also touched would answer a narrower radius than the
    batch can break, which is exactly the failure a gate must not have.
    An unowned path is of unknown impact unless the catalog proves it
    innocuous (see `_wide_impact`). Adding such a change to a batch can
    therefore only widen the answer, never shrink it.

    `consumers` are the packages a changed consumed resource selects
    (CGH-256): a resource in `CONSUMED_RESOURCES` whose named consumer
    package exists here. `consumption_paths` renders each such change
    as `resource -> consumer test -> consumer package` (or, when the
    consumer has no package, `resource -> consumer test`), the path the
    explanation shows. A resource whose consumer package is absent
    contributes no consumer and is answered by `_wide_impact`'s
    fallback.
    """
    changed = _changed_paths(repo, base)
    consumers: set[str] = set()
    consumption_paths: list[str] = []
    for path in changed:
        entry = CONSUMED_RESOURCES.get(path)
        if entry is None:
            continue
        test, package = entry
        if package is not None and package in roots:
            consumers.add(package)
            consumption_paths.append(f"{path} -> {test} -> {package}")
        else:
            consumption_paths.append(f"{path} -> {test}")
    prefixes = {
        name: root if root.endswith("/") else root + "/"
        for name, root in roots.items()
    }
    package_roots = [
        os.path.relpath(root, repo).replace(os.sep, "/") for root in roots.values()
    ]

    touched: set[str] = set()
    wide = False
    for path in changed:
        absolute = str((repo / path).resolve())
        owners = [
            name for name, prefix in prefixes.items() if absolute.startswith(prefix)
        ]
        if owners:
            touched.update(owners)
        elif _wide_impact(path, package_roots, set(roots)):
            wide = True
    return touched, wide, consumers, sorted(consumption_paths)


def _closure(touched: set[str], dependents: dict[str, set[str]]) -> set[str]:
    """The touched packages and everything that depends on them."""
    scope = set(touched)
    frontier = list(touched)
    while frontier:
        current = frontier.pop()
        for dependent in dependents.get(current, ()):
            if dependent not in scope:
                scope.add(dependent)
                frontier.append(dependent)
    return scope


def _position(repo: Path, marker: str, upto: str) -> int:
    """How many commits of the certified line sit between the marker and `upto`.

    The line is the first-parent chain: the main line plus the batch's own
    commits, which is what the certified tree is made of.
    """
    raw = _git(["rev-list", "--count", "--first-parent", f"{marker}..{upto}"], repo)
    return int(raw.strip())


def _next_turn(count: int, every: int) -> int:
    """Merges left until the count reaches the next multiple of the period."""
    return (count // every + 1) * every - count


def _calendar_fires(
    repo: Path, marker: str, base: str, every: int
) -> tuple[bool, int, int]:
    """Whether the crate on the calendar is measured for this batch.

    Returns (fires, position at the end of the batch, position at its start).
    The batch fires when the two positions fall in different periods, which is
    the crossing of a multiple of `every` commits since the marker.

    A marker that is not on the history of the base means the count cannot be
    established, and that is a failure to measure, not an excuse to skip.
    """
    if every < 1:
        raise Undetermined(f"el periodo del calendario no es un numero: {every}")
    if not _is_ancestor(repo, marker, base):
        raise Undetermined(
            f"el marcador del calendario ({marker[:12]}) no esta en la historia de la base"
        )
    head = _git(["rev-parse", "HEAD"], repo).strip()
    start = _position(repo, marker, base)
    end = _position(repo, marker, head)
    return (end // every) > (start // every), end, start


def _parse_receipt(rest: str) -> dict[str, str] | None:
    """The fields of one receipt line, or None when it is not a receipt.

    A receipt is exactly the keys of `RECEIPT_KEYS`, each once, as `key=value`
    tokens with a value. Anything else (a stray token, a missing value, a
    repeated key) is not a receipt: this parser does not guess what a line
    meant.
    """
    fields: dict[str, str] = {}
    for token in rest.split():
        key, separator, value = token.partition("=")
        value = value.strip("`")
        if not separator or not value or key in fields:
            return None
        fields[key] = value
    return fields if set(fields) == set(RECEIPT_KEYS) else None


def _last_receipt(repo: Path, crate: str) -> dict[str, str]:
    """The last `Medición del calendario:` line of `crate`, as its fields.

    The last line of the crate in the journal is the one that counts: a red
    measurement after a green one withdraws the anchor, and a green one after
    a red one restores it. The lines of another crate say nothing about this one.

    A line that names the crate but is not a well-formed receipt also counts as
    the last word: a red measurement written with a typo must not leave the
    previous green one standing. A later well-formed line replaces it.
    """
    path = repo / JOURNAL_REL
    try:
        text = path.read_text(encoding="utf-8")
    except (OSError, UnicodeDecodeError) as error:
        raise SkipRefused(f"no se pudo leer el JOURNAL ({JOURNAL_REL}): {error}") from error

    names_the_crate = re.compile(rf"(?<![\w-]){re.escape(crate)}(?![\w-])")
    last: dict[str, str] | None = None
    malformed: int | None = None
    for number, line in enumerate(text.splitlines(), start=1):
        body = line.strip().lstrip("-*` ")
        if not body.startswith(RECEIPT_LABEL):
            continue
        rest = body[len(RECEIPT_LABEL) :]
        fields = _parse_receipt(rest)
        if fields is None:
            if names_the_crate.search(rest):
                last, malformed = None, number
        elif fields["crate"] == crate:
            last, malformed = fields, None
    if malformed is not None:
        raise SkipRefused(
            f"la linea {malformed} del JOURNAL nombra {crate} pero no es un recibo "
            f"«{RECEIPT_LABEL}» valido ({', '.join(RECEIPT_KEYS)})"
        )
    if last is None:
        raise SkipRefused(
            f"el JOURNAL no tiene ninguna linea «{RECEIPT_LABEL}» del crate {crate}"
        )
    return last


def _tool_versions(repo: Path) -> tuple[str, str]:
    """The versions of `cargo-mutants` and `rustc`, in the form the receipt records.

    A version that cannot be read is not a version that matches.
    """
    proc = _bounded(["cargo", "mutants", "--version"], repo)
    found = re.search(r"cargo-mutants\s+(\S+)", proc.stdout) if proc.returncode == 0 else None
    if not found:
        raise SkipRefused("no se pudo leer la version de cargo-mutants")
    mutants = found.group(1)

    proc = _bounded(["rustc", "--version"], repo)
    found = re.match(r"rustc\s+(\S+)\s+\((\S+)", proc.stdout) if proc.returncode == 0 else None
    if not found:
        raise SkipRefused("no se pudo leer la version de rustc")
    return mutants, f"{found.group(1)}/{found.group(2)}"


def _dependency_closure(crate: str, dependents: dict[str, set[str]]) -> set[str]:
    """The workspace crates `crate` depends on, directly or not.

    `dependents` answers "who depends on X"; this is the same graph read the
    other way round. A crate that nothing in the workspace feeds has an empty
    closure, and then its own directory is all there is to compare.
    """
    dependencies: dict[str, set[str]] = {}
    for provider, consumers in dependents.items():
        for consumer in consumers:
            dependencies.setdefault(consumer, set()).add(provider)
    seen: set[str] = set()
    frontier = [crate]
    while frontier:
        for provider in dependencies.get(frontier.pop(), ()):
            if provider not in seen:
                seen.add(provider)
                frontier.append(provider)
    return seen


def _manifest_meaning(text: str) -> dict[str, object]:
    """What a workspace manifest says about how crates are built, not what it
    says about which crates or which release it names.

    The crates inherit edition, rust-version, lints, profiles and the versions
    of third-party dependencies from the root manifest, so those are part of
    what a mutant's verdict depends on. Three things are not, and they are what
    a release changes: the workspace version, the `version` that sits next to
    the `path` of an internal dependency, and the list of members. Dropping
    them is what lets a release bump leave the anchor standing.
    """
    data = tomllib.loads(text)
    workspace = data.get("workspace")
    if isinstance(workspace, dict):
        package = workspace.get("package")
        if isinstance(package, dict):
            package.pop("version", None)
        workspace.pop("members", None)
        workspace.pop("exclude", None)
        dependencies = workspace.get("dependencies")
        if isinstance(dependencies, dict):
            for spec in dependencies.values():
                if isinstance(spec, dict) and "path" in spec:
                    spec.pop("version", None)
    return data


def _workspace_manifest_changed(repo: Path, sha: str) -> bool:
    """Whether the root manifest means something else than it did at `sha`."""
    rel = WORKSPACE_MANIFEST_REL.as_posix()
    then = _git(["show", f"{sha}:{rel}"], repo)
    now = _git(["show", f"HEAD:{rel}"], repo)
    if then == now:
        return False
    try:
        return _manifest_meaning(then) != _manifest_meaning(now)
    except tomllib.TOMLDecodeError as error:
        raise SkipRefused(f"{rel} no se pudo leer para compararlo: {error}") from error


def _skip_anchor(
    repo: Path, crate: str, roots: dict[str, str], dependents: dict[str, set[str]]
) -> str:
    """The commit of the last green whole-crate measurement, if it still holds.

    Returns its sha when the crate, what it is built from and the tools are
    those of that measurement. Raises `SkipRefused` with the reason otherwise:
    the caller then measures the crate whole.
    """
    receipt = _last_receipt(repo, crate)
    if receipt["resultado"] != "PASS":
        raise SkipRefused(f"la ultima medicion de {crate} no fue PASS ({receipt['resultado']})")
    sha = receipt["sha"]
    if not re.fullmatch(r"[0-9a-f]{40}", sha):
        raise SkipRefused(f"el SHA del recibo ({sha}) no son 40 hex")
    if not _is_ancestor(repo, sha, "HEAD"):
        raise SkipRefused(f"el SHA del recibo ({sha[:12]}) no es ancestro de HEAD")

    mutants, rustc = _tool_versions(repo)
    if mutants != receipt["cargo-mutants"]:
        raise SkipRefused(
            f"cargo-mutants es {mutants} y el recibo midio con {receipt['cargo-mutants']}"
        )
    if rustc != receipt["rustc"]:
        raise SkipRefused(f"rustc es {rustc} y el recibo midio con {receipt['rustc']}")

    members = [crate, *sorted(_dependency_closure(crate, dependents))]
    compared = [os.path.relpath(roots[name], repo) for name in members] + [
        str(path) for path in VERDICT_INPUTS
    ]
    where = ", ".join(compared)
    committed = _bounded(["git", "diff", "--quiet", sha, "HEAD", "--", *compared], repo)
    if committed.returncode == 1:
        raise SkipRefused(f"hay cambios desde {sha[:12]} en {where}")
    if committed.returncode != 0:
        raise SkipRefused(
            f"`git diff --quiet` no pudo comparar con {sha[:12]} (rc={committed.returncode})"
        )
    if _workspace_manifest_changed(repo, sha):
        raise SkipRefused(
            f"hay cambios desde {sha[:12]} en {WORKSPACE_MANIFEST_REL} "
            "(mas que la version o la lista de miembros)"
        )
    # What is not committed is not in the history, so the anchor cannot vouch for
    # it. The journal and the root manifest are watched too: the first holds the
    # receipt this decision read, the second is compared by meaning above.
    watched = [*compared, str(WORKSPACE_MANIFEST_REL), str(JOURNAL_REL)]
    if _git(
        ["status", "--porcelain=v1", "-z", "--untracked-files=all", "--", *watched], repo
    ).strip("\0").strip():
        raise SkipRefused(f"hay cambios sin confirmar en {', '.join(watched)}")
    return sha


def _declared_roots(roots: dict[str, str], args: argparse.Namespace) -> set[str]:
    """The packages the gate declares it may mutate, checked against reality."""
    affordable = {name for name in (args.affordable or "").split(",") if name}
    unknown = affordable - set(roots)
    if unknown:
        raise Undetermined(
            f"los paquetes mutables declarados no estan en el workspace: "
            f"{', '.join(sorted(unknown))}"
        )
    return affordable


def decide(args: argparse.Namespace) -> dict[str, object]:
    """Everything the gate needs to know about the radius of this batch."""
    repo = Path(args.repo_root).resolve()
    if not (repo / ".git").exists():
        raise Undetermined(f"el repositorio {repo} no existe o no es un repositorio")

    base = _resolve_base(repo, args.base)
    roots, dependents = _workspace(repo)
    touched, wide_impact, consumers, consumption_paths = _touched_packages(
        repo, base, roots
    )
    affordable = _declared_roots(roots, args)

    # A batch that touched no package of the workspace leaves every test
    # standing: the whole workspace is the scope, because a test that reads a
    # file outside its crate has no dependency edge to be selected by. The
    # same whole workspace is the answer when the batch carries a global
    # configuration change or a path of unknown impact (CGH-236): that
    # change reaches crates outside the touched closure, so discarding it
    # because a concrete package was also touched would narrow the radius
    # below what the batch can break. A purely local batch keeps the
    # minimal inverse closure. A consumed resource seeds its proven
    # consumer package (CGH-256), whose inverse closure joins the touched
    # one; the consumer is selected even when no package was touched.
    seeds = touched | consumers
    certification = getattr(args, "certification", "task")
    publish_certification = certification == "publish"
    whole = wide_impact or not seeds or publish_certification
    test_scope = set(roots) if whole else _closure(seeds, dependents)
    if publish_certification:
        whole_reason = "certificacion completa antes de publicar (no se acota el radio)"
    elif wide_impact:
        whole_reason = "cambio global o de impacto desconocido: todo el workspace"
    elif not seeds:
        whole_reason = "sin paquetes tocados: todo el workspace"
    else:
        whole_reason = ""
    scope_explanations = _scope_explanations(
        test_scope, touched, consumers, dependents, whole_reason
    )
    # Where the impact coverage ends, stated in the same answer (CGH-256):
    # at the proven consumer when one was selected, at the whole
    # workspace under the conservative fallback, else at the inverse
    # closure of what was touched. Nothing beyond that is claimed.
    if publish_certification:
        impact_coverage = (
            "certificacion completa antes de publicar: todo el workspace y "
            "los mutantes enteros; la seleccion no acota una publicacion"
        )
    elif whole:
        impact_coverage = (
            "la cobertura del impacto termina en todo el workspace "
            "(fallback conservador): no hay evidencia suficiente para "
            "excluir trabajo fuera de el"
        )
    elif consumption_paths:
        impact_coverage = (
            "la cobertura del impacto termina en el consumidor probado "
            "y su cierre inverso: fuera de ese camino no se afirma consumo"
        )
    else:
        impact_coverage = (
            "la cobertura del impacto termina en el cierre inverso de "
            "los paquetes tocados"
        )

    mutant_scope = touched & affordable
    calendar_state = "waits"
    calendar_count = 0
    calendar_start = 0
    calendar_reason = ""
    calendar_anchor = ""
    skip_refused = ""
    if args.calendar_crate:
        if args.calendar_crate not in roots:
            raise Undetermined(
                f"el crate del calendario ({args.calendar_crate}) no esta en el workspace"
            )
        try:
            fires, calendar_count, calendar_start = _calendar_fires(
                repo, args.calendar_marker, base, args.calendar_every
            )
            calendar_state = "fires" if fires else "waits"
        except Undetermined as error:
            # Fail closed: an uncertain calendar measures the crate NOW. An
            # uncertain calendar must not become a calendar that never fires.
            fires = True
            calendar_state = "unknown"
            calendar_reason = str(error)
        if calendar_state == "fires":
            # Only a turn that is DUE can be skipped, and only on proof. Any
            # doubt, including a git or a tool that does not answer, keeps the
            # turn: a skip that is not certain is less measurement.
            try:
                calendar_anchor = _skip_anchor(repo, args.calendar_crate, roots, dependents)
                calendar_state = "skipped"
                fires = False
            except (SkipRefused, Undetermined) as error:
                skip_refused = str(error)
        if fires:
            mutant_scope.add(args.calendar_crate)

    reason = calendar_reason
    if wide_impact or publish_certification:
        # A global or unknown-impact change can move the verdicts of the
        # affordable crates without touching them, so their mutants are
        # measured whole, not only on the lines of the diff (CGH-236).
        # Publishing requires the complete certification, so a publish
        # selection never narrows the test scope, the mutant scope or the
        # mutant mode: every package of the workspace is mutated whole.
        if publish_certification:
            mutant_scope |= set(roots)
        else:
            mutant_scope |= affordable
        if publish_certification:
            reason = "certificacion completa antes de publicar: no se acota el radio"
            if calendar_reason:
                reason = f"{reason}; {calendar_reason}"
        elif not reason:
            reason = (
                "hay un cambio global o de impacto desconocido: "
                "el radio es todo el workspace"
            )
    # `diff` needs a calendar that has been counted and either is not due or
    # was due and is proven redundant: without a counted calendar, nothing
    # would ever measure the whole crate.
    mutant_mode = (
        "diff"
        if not wide_impact
        and not publish_certification
        and args.calendar_crate
        and calendar_state in ("waits", "skipped")
        else "full"
    )
    probe = PrerequisiteProbe(repo)
    prerequisite_status, blocked_reasons, blocked_packages = evaluate_prerequisites(
        test_scope, probe.check
    )
    return {
        "status": "ok",
        "base": base,
        "touched": sorted(touched),
        "test-scope": sorted(test_scope),
        "test-scope-full": sorted(test_scope) == sorted(roots),
        "test-scope-reasons": scope_explanations,
        "mutant-scope": sorted(mutant_scope),
        "mutant-mode": mutant_mode,
        "calendar": calendar_state,
        "calendar-count": calendar_count,
        "calendar-start": calendar_start,
        "calendar-next": _next_turn(calendar_count, args.calendar_every)
        if args.calendar_crate and calendar_state != "unknown"
        else 0,
        "calendar-anchor": calendar_anchor,
        "calendar-skip-refused": skip_refused,
        "workspace": sorted(roots),
        "consumption-paths": "; ".join(consumption_paths),
        "impact-coverage": impact_coverage,
        "certification": "complete" if publish_certification else "radius",
        "prerequisite-status": "; ".join(prerequisite_status),
        "blocked": bool(blocked_reasons),
        "blocked-reasons": "; ".join(blocked_reasons),
        "blocked-packages": blocked_packages,
        "reason": reason,
    }


def _whole_gate(args: argparse.Namespace, reason: str) -> dict[str, object]:
    """The answer when the radius could not be determined: the whole gate.

    The workspace is read one more time on purpose. If even that fails there
    is nothing to fall back to but an empty scope, and an empty scope is the
    one answer a gate must never give, so that case raises instead.
    """
    repo = Path(args.repo_root).resolve()
    roots, _ = _workspace(repo)
    affordable = {name for name in (args.affordable or "").split(",") if name}
    affordable = affordable & set(roots)
    certification = getattr(args, "certification", "task")
    publish_certification = certification == "publish"
    if publish_certification:
        mutant_scope = set(roots)
    else:
        mutant_scope = set(affordable)
        if args.calendar_crate and args.calendar_crate in roots:
            mutant_scope.add(args.calendar_crate)
    probe = PrerequisiteProbe(repo)
    prerequisite_status, blocked_reasons, blocked_packages = evaluate_prerequisites(
        set(roots), probe.check
    )
    return {
        "status": "undetermined",
        "base": "",
        "touched": [],
        "test-scope": sorted(roots),
        "test-scope-full": True,
        "test-scope-reasons": "; ".join(
            f"{package} <- whole workspace: radio no determinado" for package in sorted(roots)
        ),
        "mutant-scope": sorted(mutant_scope),
        "mutant-mode": "full",
        "calendar": "unknown",
        "calendar-count": 0,
        "calendar-start": 0,
        "calendar-next": 0,
        "calendar-anchor": "",
        "calendar-skip-refused": "",
        "workspace": sorted(roots),
        "consumption-paths": "",
        "impact-coverage": (
            "la cobertura del impacto termina en todo el workspace "
            "(fallback conservador): el radio no pudo determinarse"
        ),
        "certification": "complete" if publish_certification else "radius",
        "prerequisite-status": "; ".join(prerequisite_status),
        "blocked": bool(blocked_reasons),
        "blocked-reasons": "; ".join(blocked_reasons),
        "blocked-packages": blocked_packages,
        "reason": reason,
    }


def main() -> int:
    parser = argparse.ArgumentParser(
        description="El radio de una corrida del gate: los paquetes que el lote toco."
    )
    parser.add_argument(
        "--base",
        default=None,
        help="el commit donde empezo el lote; sin el, la divergencia con `main`",
    )
    parser.add_argument(
        "--repo-root", default=".", help="la raiz del repositorio que se mide"
    )
    parser.add_argument(
        "--affordable",
        default="",
        help="los paquetes que el gate puede mutar por coste, separados por comas",
    )
    parser.add_argument(
        "--calendar-crate", default="", help="el crate que se mide en su turno"
    )
    parser.add_argument(
        "--calendar-every",
        type=int,
        default=1,
        help="cada cuantas fusiones se mide el crate del calendario",
    )
    parser.add_argument(
        "--calendar-marker", default="", help="el commit donde empieza la cuenta del calendario"
    )
    parser.add_argument(
        "--certification",
        choices=["task", "publish"],
        default="task",
        help=(
            "task: el radio por impacto del lote; publish: certificacion "
            "completa (todo el workspace y mutantes enteros) antes de publicar"
        ),
    )
    parser.add_argument(
        "--field",
        default="",
        choices=[
            "",
            "status",
            "base",
            "touched",
            "workspace",
            "test-scope",
            "test-scope-full",
            "test-scope-reasons",
            "mutant-scope",
            "mutant-mode",
            "calendar",
            "calendar-anchor",
            "calendar-skip-refused",
            "consumption-paths",
            "impact-coverage",
            "certification",
            "prerequisite-status",
            "blocked",
            "blocked-reasons",
            "blocked-packages",
        ],
        help="un unico campo, separado por espacios, para consumo del shell",
    )
    parser.add_argument(
        "--explain",
        action="store_true",
        help="el radio entero, en prosa, para el log del gate",
    )
    args = parser.parse_args()

    try:
        result = decide(args)
    except Undetermined as error:
        result = _whole_gate(args, str(error))

    if args.explain:
        if result["status"] != "ok":
            print(f"radio: NO DETERMINADO - {result['reason']}")
            print("el gate corre ENTERO: no se acota nada")
        else:
            print(f"radio: base {result['base'][:12]}")
        print(f"  tocado:         {', '.join(result['touched']) or '(ninguno)'}")
        print(f"  radio de test:  {', '.join(result['test-scope'])}")
        print(f"  radio de mutes: {', '.join(result['mutant-scope']) or '(vacio)'}")
        print(
            f"  modo de mutes:  {result['mutant-mode']} "
            + (
                "(solo los mutantes del diff del lote)"
                if result["mutant-mode"] == "diff"
                else "(el crate entero)"
            )
        )
        print(
            f"  calendario:     {result['calendar']} "
            f"({result['calendar-count']} fusiones desde el marcador; "
            f"{result['calendar-start']} al empezar el lote; "
            f"el siguiente turno, a {result['calendar-next']} fusiones)"
        )
        if result["calendar-anchor"]:
            print(
                f"  turno omitido:  sin cambios desde {result['calendar-anchor'][:12]} "
                "(ultima medicion PASS del crate entero)"
            )
        elif result["calendar-skip-refused"]:
            print(f"  turno medido:   {result['calendar-skip-refused']}")
        if result["consumption-paths"]:
            print(f"  consumo:        {result['consumption-paths']}")
        if result["impact-coverage"]:
            print(f"  cobertura:      {result['impact-coverage']}")
        if result["test-scope-reasons"]:
            print("  dependencias:")
            for entry in result["test-scope-reasons"].split("; "):
                print(f"    - {entry}")
        if result["blocked"]:
            print(f"  bloqueos:       {result['blocked-reasons']}")
            print(f"  bloqueados:     {', '.join(result['blocked-packages'])}")
        else:
            print("  bloqueos:       (ninguno)")
        if result["certification"] == "complete":
            print("  certificacion:  completa (publicacion; no se acota el radio)")
        if result["reason"]:
            print(f"  motivo:         {result['reason']}")
        return 0 if result["status"] == "ok" else 1

    if args.field:
        value = result[args.field]
        if isinstance(value, bool):
            print("true" if value else "false")
        elif isinstance(value, list):
            print(" ".join(value))
        else:
            print(value)
        return 0 if result["status"] == "ok" else 1

    # The machine interface: one `key=value` per line, so the caller reads it
    # without evaluating anything it did not write.
    print(f"status={result['status']}")
    print(f"base={result['base']}")
    print(f"touched={' '.join(result['touched'])}")
    print(f"workspace={' '.join(result['workspace'])}")
    print(f"test-scope={' '.join(result['test-scope'])}")
    print(f"test-scope-full={'true' if result['test-scope-full'] else 'false'}")
    print(f"test-scope-reasons={result['test-scope-reasons']}")
    print(f"mutant-scope={' '.join(result['mutant-scope'])}")
    print(f"mutant-mode={result['mutant-mode']}")
    print(f"calendar={result['calendar']}")
    print(f"calendar-count={result['calendar-count']}")
    print(f"calendar-start={result['calendar-start']}")
    print(f"calendar-next={result['calendar-next']}")
    print(f"calendar-anchor={result['calendar-anchor']}")
    print(f"calendar-skip-refused={result['calendar-skip-refused']}")
    print(f"consumption-paths={result['consumption-paths']}")
    print(f"impact-coverage={result['impact-coverage']}")
    print(f"certification={result['certification']}")
    print(f"prerequisite-status={result['prerequisite-status']}")
    print(f"blocked={'true' if result['blocked'] else 'false'}")
    print(f"blocked-reasons={result['blocked-reasons']}")
    print(f"blocked-packages={' '.join(result['blocked-packages'])}")
    print(f"reason={result['reason']}")
    return 0 if result["status"] == "ok" else 1


if __name__ == "__main__":
    sys.exit(main())
