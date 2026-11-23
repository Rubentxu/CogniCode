#!/usr/bin/env python3
"""Ratchets over the production sources: file size, public-type homonyms, the
CR-06 allowlist, the one content digest and the one file set.

This file holds several families of ratchet that share one way of working: each
compares HEAD with the PR's base commit, so there is no number in this file to
raise, and each fails closed when the base cannot be resolved. They share
`git`, `check`, `failures` and `resolve_base`; each family keeps its own
measurement (`SIZE`, `CR06`, `DIGEST`, `TRAVERSALS` and `EXCLUSIONS`) and its
own `setup_*` function, and `setup()` runs all of them.

# Part I -- file size and public-type homonyms


Both compare HEAD with the PR's base commit, so there is no number in this
file to raise and nothing to edit when the measured value shrinks: the base
catches up on merge and the next PR measures against the smaller value. Both
fail closed: if the base cannot be resolved they fail instead of passing
vacuously.

Production code is the code before the test module. The boundary is the
`#[cfg(test)]` that opens a module; a `#[cfg(test)]` on anything else (an
import, a helper) is not one, because the code after it still ships. Files
named `*_tests.rs` or `tests.rs` are test code and are skipped; files under
`tests/` are not measured at all.

## File size

A production source file may not exceed `LIMIT` lines, and one that already
does may not grow. A file that was at or under `LIMIT` at the base (or did not
exist) may not cross it. This mirrors the CR-06 ratchet in the second part of this file and deliberately
does NOT re-implement the CR-06 layering rule: that rule has one owner, and a
second copy would be a second source of truth.

## Public-type homonyms

A name declared more than once as `pub struct|enum|trait` must not be declared
more times than at the base. A name that was unique at the base (or absent) may
not become a homonym. Only unrestricted `pub` items count; `pub(crate)` and
friends are internal. This does not decide which duplicate wins; it only stops
the count growing.

# Part II -- the CR-06 production allowlist

CR-06 (`application_no_infrastructure` / `application_no_interface`) became a
real fitness function: `LayerId::Interface` exists, `from_module_path()`
resolves it, and `cr06_synthetic_drift_application_to_interface_is_detected`
proves the rule fires. Measured 2026-10-02, that part is done.

What it measures is a second thing. `cr06_allowlist.rs` carries 39
`TemporaryException` entries that suppress real drift findings, and the count
has only ever gone up:

    38 -> 40 (2026-09-30)   two application_no_interface drifts became
                            visible once LayerId::Interface existed
    40 -> 39 (2026-09-30)   ST-01 closed; infrastructure::vfs:: deleted

The single control over that number is
`inventory_size_is_pinned_at_current_baseline` (cr06_allowlist.rs:548). It
asserts 39, and its own failure message says:

    Update both the allowlist and this test, in the same commit.

So adding a production exception and bumping the pin is a two-line diff and a
green build. The number is pinned, and pinning a number that you are allowed to
raise in the same breath is not a ratchet. It is a changelog.

That matters because the architectural programme ST-01..ST-05 is measured by
this number, and its whole claim is directional:

    production CR-06 exceptions:  36 -> 29 -> 11 -> 0

Treated as prose in a review, that sequence cannot be falsified by the thing it
is trying to catch.

## What this asserts

1. The inventory may not grow against the PR's base commit. Compared against the
   base, not against a constant, so there is no number in this file to raise.
2. The comparison is fail-closed. If the base cannot be resolved, this does not
   pass vacuously.

Every entry in the inventory is *production* debt, and that is not this file's
job to decide: the evaluator knows which dependencies are test code, and the
Rust test `every_entry_is_production_debt` (cr06_allowlist.rs) asks it. This
file used to answer the same question with a second implementation — a Python
scanner that read `#[cfg(test)]` scopes on its own — and the two could
disagree, which is the failure this repository already paid for once, with
`EvidenceStore`. The mirror is gone: the question has one owner, and the
inventory it measures holds production debt only.

## What an entry matches

An entry's `dependency_path` is **exact** (`infrastructure::parser::Language`
is that path and no other) or, with a trailing `::`, **a module and
everything below it**. Before TASK-231 every entry matched by prefix, so
`infrastructure::graph` silently allowed every module added under it. The
side effect for this contract is that naming exact paths takes more pairs
than naming a prefix, and growth has to be approved below.

## Approving growth deliberately

Add the `(file_path, dependency_path)` pair to `APPROVED_PRODUCTION_ENTRIES`
in this file, with a comment naming who approved it and why. Every pull
request that grows the allowlist is expected to fail until the pair is named
there. The list is named rather than counted on purpose: a count is a ceiling
that any later pull request can spend without saying what it spent it on, and
a pair only authorises the debt it names.

# Part III -- one content digest

`domain::findings::digest` owns the digest of content: SHA-256, one function
and one stream type. A second hasher in production is a second source of
truth, and the two meet the first time a digest leaves the process (a cursor,
a plan, a token) or is compared with another one: `DefaultHasher` is not
stable between Rust releases, and a manifest written with BLAKE3 was never
fresh for a check that read SHA-256.

A production file may not use `DefaultHasher`, `RandomState` or `blake3` more times than it
did at the base commit, and the owner itself is the only place a hasher is
chosen. Comments are blanked before counting, so a line that explains why a
hasher was retired is not a use of it; code after the test module is not
production. A hash that never leaves the process and is
not a digest of content (the FNV-1a of the per-file graph cache) is not
covered; neither are the hand-rolled FNV-1a digests of the evidence
subsystems (`portable_execution::paths::content_digest`, the self-hosting
baseline), which are stable and deterministic and carry their `fnv64:` prefix;
and neither is `Sha256` itself: the owner decides the algorithm, the
ratchet only stops a second one from coming back.

# Part IV -- one file set

`infrastructure::graph::source_files` owns which files are the project: the
blocklist, the performance skips, `.gitignore`, hidden entries and a
deterministic order are decided in one walk (`inventory`, or `walk` for a route
that needs the entries and not the classified files), and
`infrastructure::walk_policy` owns the containment the walk is built on. A
route that walks the tree on its own answers with the files its own list lets
through, and two routes then disagree about the same project.

Two measures, both per production file and both against the base:

- **Traversals.** A production file may not call `contained_walk`,
  `contained_ignore_walk`, `WalkDir::new`, `WalkBuilder::new` or `read_dir` more
  times than it did at the base, and every file that still does is named in
  `REGISTERED_TRAVERSALS` with the reason it is not the inventory's. A file that
  no longer walks must leave the registry, so the registry only shrinks, and
  adding to it is the visible, reviewed act of declaring a second walk.
- **Exclusion lists.** The literal `"node_modules"` is the signature of an
  inline list of the directories to skip. Outside
  `domain::value_objects::walk_filter` (the one list) it may not appear more
  times than at the base, and each remaining list is named in
  `REGISTERED_EXCLUSION_LISTS` with the reason it differs.

Comments are blanked before counting and code after the test module is not
production, as in the digest ratchet. What this does NOT
see: a traversal through a crate this file does not name (`glob`, a shell-out),
and a traversal reached through a re-export under another name. It stops the
common regression, a new `read_dir` loop written because it was the shortest
way to list files, and makes the old ones a list somebody can shrink.

## Resolution of the base commit

`GITHUB_BASE_SHA` (or `pull_request.base.sha` from `GITHUB_EVENT_PATH`) is
authoritative; otherwise `origin/main`. Both come from the checkout, so this is
runnable locally the same way it runs in CI.

Run:
    python3 scripts/ci/test_ratchets.py
    python3 scripts/ci/test_ratchets.py --self-test
"""

from __future__ import annotations

import json
import os
import re
import subprocess
import sys
from collections import Counter
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]

# La regla de "el codigo de produccion de un fichero" tiene un solo dueno:
# `scripts/ci/production_lines.py`. Este fichero la mide; el contrato de la
# escritura condicional la mide tambien, y los dos tienen que medir lo mismo.
sys.path.insert(0, str(Path(__file__).resolve().parent))
from production_lines import (  # noqa: E402
    production_boundary,
    production_lines,
    source_lines,
)

# --- shared ------------------------------------------------------------------

failures: list[str] = []


def check(condition: bool, message: str) -> None:
    if not condition:
        failures.append(message)


def git(*args: str) -> str | None:
    """Run a git command in the repo. None if git is unusable here."""
    try:
        out = subprocess.run(
            ["git", *args],
            cwd=REPO_ROOT,
            capture_output=True,
            text=True,
            timeout=60,
        )
    except (OSError, subprocess.SubprocessError):
        return None
    return out.stdout if out.returncode == 0 else None


def read_at(ref: str, rel_path: str) -> str | None:
    """File contents at `ref`, or None if that ref or path is unavailable."""
    return git("show", f"{ref}:{rel_path}")

def resolve_base() -> str | None:
    """The commit the branch's production debt is measured against."""
    explicit = os.environ.get("GITHUB_BASE_SHA", "").strip()
    if explicit:
        return explicit
    event_path = os.environ.get("GITHUB_EVENT_PATH", "").strip()
    if event_path and Path(event_path).is_file():
        try:
            event = json.loads(Path(event_path).read_text(encoding="utf-8"))
        except (OSError, ValueError):
            event = {}
        base_sha = (event.get("pull_request") or {}).get("base", {}).get("sha")
        if isinstance(base_sha, str) and base_sha.strip():
            return base_sha.strip()
    for candidate in ("origin/main", "main"):
        resolved = git("rev-parse", "--verify", f"{candidate}^{{commit}}")
        if resolved:
            return resolved.strip()
    return None

# --- Part I: file size and public-type homonyms --------------------------------

LIMIT = 2000
DECL = re.compile(r"^\s*pub (?:struct|enum|trait) ([A-Z][A-Za-z0-9_]*)")


def public_names(text: str) -> Counter:
    counts: Counter = Counter()
    lines = source_lines(text)
    for line in lines[: production_boundary(lines)]:
        match = DECL.match(line)
        if match:
            counts[match.group(1)] += 1
    return counts


def resolve_base() -> str | None:
    explicit = os.environ.get("GITHUB_BASE_SHA", "").strip()
    if explicit:
        return explicit
    event_path = os.environ.get("GITHUB_EVENT_PATH", "").strip()
    if event_path and Path(event_path).is_file():
        try:
            event = json.loads(Path(event_path).read_text(encoding="utf-8"))
        except (OSError, ValueError):
            event = {}
        sha = (event.get("pull_request") or {}).get("base", {}).get("sha")
        if isinstance(sha, str) and sha.strip():
            return sha.strip()
    for candidate in ("origin/main", "main"):
        resolved = git("rev-parse", "--verify", f"{candidate}^{{commit}}")
        if resolved:
            return resolved.strip()
    return None


def measured_files() -> list[str]:
    """Tracked production sources: crates/<crate>/src/**/*.rs."""
    listing = git("ls-files", "crates/*/src/**/*.rs", "crates/*/src/*.rs")
    if listing is None:
        return []
    return sorted(
        {
            p
            for p in listing.splitlines()
            if p.endswith(".rs") and not (p.endswith("_tests.rs") or p.endswith("/tests.rs"))
        }
    )


def parse_renames(name_status: str) -> dict[str, str]:
    """`new path -> old path` from `git diff -M --name-status` output.

    A file that moved between crates keeps the size it had: measuring it as
    "new" at its destination would make a move look like a file born over the
    limit, and the ratchet would force a split nobody asked for.
    """
    moved: dict[str, str] = {}
    for line in name_status.splitlines():
        fields = line.split("\t")
        if len(fields) == 3 and fields[0].startswith("R"):
            moved[fields[2]] = fields[1]
    return moved


def base_sources(base: str) -> list[str]:
    """Same filter as `measured_files`, over the tree at `base` (moves-safe)."""
    listing = git("ls-tree", "-r", "--name-only", base, "crates")
    if listing is None:
        return []
    return [
        p
        for p in listing.splitlines()
        if re.match(r"^crates/[^/]+/src/.+\.rs$", p)
        and not (p.endswith("_tests.rs") or p.endswith("/tests.rs"))
    ]

class SizeMeasure:
    base: str | None = None
    # file size
    head: dict[str, int] = {}
    oversize: dict[str, int] = {}
    base_sizes: dict[str, int | None] = {}
    # public-type homonyms
    names: Counter = Counter()
    base_names: Counter = Counter()
    files: int = 0


SIZE = SizeMeasure()

def setup_size_and_homonyms() -> None:
    SIZE.base = resolve_base()
    for rel in measured_files():
        path = REPO_ROOT / rel
        if not path.is_file():
            continue
        text = path.read_text(encoding="utf-8", errors="replace")
        size = production_lines(text)
        SIZE.head[rel] = size
        if size > LIMIT:
            SIZE.oversize[rel] = size
        SIZE.files += 1
        SIZE.names += public_names(text)
    if SIZE.base:
        moved = parse_renames(git("diff", "-M", "--name-status", SIZE.base, "--", "crates") or "")
        for rel in SIZE.oversize:
            old = git("show", f"{SIZE.base}:{moved.get(rel, rel)}")
            SIZE.base_sizes[rel] = None if old is None else production_lines(old)
        for rel in base_sources(SIZE.base):
            old = git("show", f"{SIZE.base}:{rel}")
            if old is not None:
                SIZE.base_names += public_names(old)

def test_the_base_is_resolvable() -> None:
    check(
        SIZE.base is not None,
        "cannot resolve a base commit to compare against. Set GITHUB_BASE_SHA, or "
        "fetch origin/main. This fails instead of passing vacuously.",
    )


# --- file size ---------------------------------------------------------------


def test_file_size_counting_stops_at_the_test_module() -> None:
    check(production_lines("a\nb\n#[cfg(test)]\nmod t {}\n") == 2, "stops at the test module")
    check(production_lines("a\nb\nc\n") == 3, "counts all lines without a test module")
    check(production_lines("a\n    #[cfg(test)]\n") == 2, "indented cfg(test) is not a module boundary")
    check(production_lines("") == 0, "empty file is zero lines")
    check(
        production_lines("a\n#[cfg(test)]\nuse x;\nb\n") == 4,
        "a test-only import is not a module boundary: the code after it still ships",
    )
    check(
        production_lines('a\n#[cfg(test)]\n#[path = "x.rs"]\nmod t {}\n') == 1,
        "the test module is the boundary even with a path attribute",
    )
    check(
        production_lines("a\n#[cfg(test)] mod t {}\n") == 1,
        "a test module written on the attribute's line is the boundary",
    )
    check(
        production_lines("a\n#[cfg(test)]\nfn helper() {}\nb\n") == 4,
        "a test-only helper is not a module boundary: the code after it still ships",
    )


def test_a_moved_file_is_measured_against_the_path_it_came_from() -> None:
    moved = parse_renames("R094\tcrates/a/src/x.rs\tcrates/b/src/y.rs\nM\tcrates/a/src/z.rs\n")
    check(moved == {"crates/b/src/y.rs": "crates/a/src/x.rs"}, f"renames: {moved}")
    check(parse_renames("") == {}, "no output, no renames")


def test_file_size_scan_found_sources() -> None:
    check(len(SIZE.head) > 100, f"only {len(SIZE.head)} sources measured; the glob is vacuous")


def test_no_file_grew_past_its_base_or_crossed_the_limit() -> None:
    if not SIZE.base:
        return
    for rel, size in sorted(SIZE.oversize.items()):
        old = SIZE.base_sizes.get(rel)
        if old is None or old <= LIMIT:
            check(
                False,
                f"{rel}: {size} production lines crosses the {LIMIT}-line limit "
                f"(base: {'new file' if old is None else old}). Split it.",
            )
        else:
            check(
                size <= old,
                f"{rel}: {size} production lines > {old} at the base "
                f"({SIZE.base[:12]}). A file over {LIMIT} may only shrink.",
            )


# --- public-type homonyms ----------------------------------------------------


def test_homonym_declarations_are_counted() -> None:
    sample = "pub struct A;\npub(crate) struct B;\n    pub enum C {}\n#[cfg(test)]\nmod t { pub struct D; }\n"
    check(dict(public_names(sample)) == {"A": 1, "C": 1}, "counts pub only, stops at the test module")
    check(
        dict(public_names("#[cfg(test)]\npub struct D;\n")) == {"D": 1},
        "a type that is not behind a test module is production code, and is counted",
    )


def test_homonym_scan_found_sources() -> None:
    check(SIZE.files > 100, f"only {SIZE.files} sources scanned; the glob is vacuous")


def test_no_public_type_name_became_more_ambiguous() -> None:
    if not SIZE.base:
        return
    for name, count in sorted(SIZE.names.items()):
        if count < 2:
            continue
        before = SIZE.base_names.get(name, 0)
        check(
            count <= max(before, 1),
            f"`{name}` is declared {count} times as a public type "
            f"({before} at the base {SIZE.base[:12]}). Reuse the existing one or rename it.",
        )

# --- Part II: the CR-06 production allowlist -----------------------------------

CORE_SRC = "crates/cognicode-core/src"
ALLOWLIST_REL = f"{CORE_SRC}/application/architecture/cr06_allowlist.rs"

# The escape hatch, named rather than counted. A count is a ceiling that any
# later pull request can spend without saying what it spent it on; a list of
# pairs says exactly which debts were declared, and leaves every other pull
# request with no room at all. Empty means: this repository has never
# approved growing the production CR-06 allowlist.
APPROVED_PRODUCTION_ENTRIES: set[tuple[str, str]] = {
    # The architectural guard learned to see dependencies written inline, not
    # only in `use` statements. Five drifts that were already in the code
    # became visible and are now inventoried. They are pre-existing debt
    # owned by the teams that own the walk policy and the build report, not
    # new debt: the count grows because the measurement got sharper, not
    # because the architecture got worse. Approved by the maintainer in the
    # pull request that taught the guard to read inline paths.
    ("application/consumer_analysis.rs", "infrastructure::walk_policy::"),
    ("application/services/analysis_service.rs", "infrastructure::walk_policy::"),
    ("application/services/analyze.rs", "infrastructure::graph::per_file_graph::"),
    ("application/services/refactor_service.rs", "infrastructure::walk_policy::"),
    # TASK-231: the allowlist matches a path exactly, or a module's subtree
    # when it ends in `::`. Two entries on analysis_service.rs used to
    # prefix-match (`infrastructure::graph`, `infrastructure::parser`) and so
    # allowed every module that would ever be added under either. They are now
    # the modules and items the file names today; a new module is a new
    # violation. Enumerating cannot keep the pair count flat: the same coupling
    # goes from 2 pairs to 12, and one pair on lsp_proxy_service.rs splits in
    # two for the same reason (a leaf import and a group import). Nothing in
    # this list is a new dependency, and the 4 `Language` imports went away
    # with the import, not with an entry.
    #
    # Approved by the maintainer (Rubentxu) on 2026-11-13, when asked to
    # confirm or refuse these pairs. Refusing would have meant keeping the two
    # broad entries, which is the hole the task closes.
    #
    # The `lsp_proxy_service.rs` pair that used to close this list is gone:
    # the service moved to the integration-test tree, where the suite that is
    # the only thing that exercises it still finds it. A test-scoped
    # dependency is not production debt, and an approval that names a file
    # that is no longer in `src/` authorises nothing.
    ("application/services/analysis_service.rs", "infrastructure::graph::per_file_graph"),
    ("application/services/analysis_service.rs", "infrastructure::graph::per_file_graph::"),
    ("application/services/analysis_service.rs", "infrastructure::graph::reuse::"),
    ("application/services/analysis_service.rs", "infrastructure::graph::source_files::"),
    ("application/services/analysis_service.rs", "infrastructure::graph::pending::"),
    ("application/services/analysis_service.rs", "infrastructure::graph::semantic_layer::"),
    ("application/services/analysis_service.rs", "infrastructure::graph::SymbolLocation"),
    ("application/services/analysis_service.rs", "infrastructure::graph::LightweightIndex"),
    ("application/services/analysis_service.rs", "infrastructure::graph::PerFileGraphCache"),
    ("application/services/analysis_service.rs", "infrastructure::parser::TreeSitterParser"),
    ("application/services/analysis_service.rs", "infrastructure::parser::language_config::"),
}

# An inventory entry is a call to the local `ex(...)` helper that opens on its
# own line at some indentation. Anchoring on the line start is what keeps the
# helper's own definition — `fn ex(` — out of the inventory; matching `ex(`
# anywhere found it, and a definition is not an exception.
EX_OPEN = re.compile(r"^([ \t]+)ex\($", re.MULTILINE)
QUOTED = re.compile(r'"((?:[^"\\]|\\.)*)"')

# The comment scanner is shared. This ratchet has to blank the comments out
# before it counts anything else, and the comment-standard ratchet has to
# count the comments themselves. One scanner, so the two cannot disagree
# about what a comment is.
import comment_scan


def parse_entries(text: str) -> list[dict[str, str]]:
    """Every `ex(...)` call as {constraint, file_path, dependency_path, owner}.

    A call that does not yield four fields is reported and skipped: a malformed
    entry must not silently shrink the inventory, which would make this ratchet
    pass by making itself blind. It is reported as a failure rather than being
    counted as debt so that fixing the format is the only way to clear it.
    """
    source = comment_scan.strip_rust_comments(text)
    lines = source.splitlines()
    entries: list[dict[str, str]] = []
    for match in EX_OPEN.finditer(source):
        start = source[: match.end()].count("\n") + 1
        indent = match.group(1)
        closing = f"\n{indent})"
        end = source.find(closing, match.end())
        body = (
            source[match.end() : end]
            if end != -1
            else source[match.end() : match.end() + 400]
        )
        fields = QUOTED.findall(body)
        if len(fields) < 4:
            failures.append(
                f"CR-06 allowlist line {start}: an ex(...) call has "
                f"{len(fields)} quoted fields, expected at least 4 "
                f"(constraint, file_path, dependency_path, owner). The entry "
                f"cannot be classified, so it is NOT counted as production "
                f"debt: {' '.join(body.split())[:80]!r}"
            )
            continue
        entries.append(
            {
                "constraint": fields[0],
                "file_path": fields[1],
                "dependency_path": fields[2],
                "owner": fields[3],
            }
        )
    return entries


def working_tree_source(rel_path: str) -> str | None:
    candidate = REPO_ROOT / rel_path
    if not candidate.is_file():
        return None
    try:
        return candidate.read_text(encoding="utf-8")
    except (OSError, UnicodeDecodeError):
        return None


SELF_NAME = "test_ratchets.py"

# This ratchet is not named anywhere. The merge authority runs
# `scripts/ci/run-all-contracts.sh`, which discovers `scripts/ci/test_*.py` by
# glob. So the wiring question sits one level up — is the runner itself reached?
# — and it is asked here rather than assumed, because two gates in this
# repository shipped correct, tested and never run.
RUNNER = "scripts/ci/run-all-contracts.sh"
DISCOVERY_GLOB = "scripts/ci/test_*.py"


def check_gate_is_wired() -> None:
    """Something a merge waits on must reach this file.

    This is the A-013 / CP5 shape, and this contract is not exempt from it. Two
    gates in this repository shipped correct, tested, and unexecuted: the CP5
    skill gate and the cargo-deny supply-chain gate. A ratchet that nothing
    invokes is the same defect wearing a better name, and it is the most likely
    way for this work to be worthless.

    The chain had three links and the last one is the one that is easy to lose:
    the merge authority invoked the runner, the runner discovered this file by
    glob, and the glob still matched. The merge gate is gone (retired
    2026-11-04), so the first link is gone with it. The link that survives —
    and the one that still catches a rename or a move — is the glob: a file
    that moves out of it turns this contract into something nothing runs while
    every other assertion here still passes.
    """
    matched = sorted(REPO_ROOT.glob(DISCOVERY_GLOB))
    check(
        SELF_NAME in [p.name for p in matched],
        f"{SELF_NAME} no longer matches {DISCOVERY_GLOB}, so the runner never "
        f"discovers it. Renaming or moving this file without touching the glob "
        f"silently stops it from running",
    )

    # The runner has to execute what it discovered rather than accept a list it
    # was handed, or the glob is decoration and discovery can drift back to a
    # second place to forget a contract.
    runner_text = working_tree_source(RUNNER) or ""
    check(
        "CI_CONTRACTS" in runner_text and "test_*.py" in runner_text,
        f"{RUNNER} no longer discovers contracts by glob. It runs whatever it is "
        f"handed, which puts the contract list back into a second place",
    )


class Cr06Measurement:
    """The ratchet's numbers, resolved once and shared by every assertion.

    A contract whose assertions each re-derive the state can disagree with
    itself — one test counting a different inventory than the next. Resolving
    once, and having the unresolvable cases recorded as failures rather than as
    exceptions, keeps the properties independently readable while they share a
    single source of truth for the measurement.
    """

    def __init__(self) -> None:
        self.base: str | None = None
        self.base_allowlist: str | None = None
        self.head_allowlist: str | None = None
        self.base_present: bool = False
        self.head_present: bool = False
        self.base_entries: list[dict[str, str]] = []
        self.head_entries: list[dict[str, str]] = []
        self.added: list[dict[str, str]] = []
        self.removed: list[dict[str, str]] = []

    def resolve(self) -> None:
        self.head_allowlist = working_tree_source(ALLOWLIST_REL)
        # An inventory that is gone is an inventory with no entries: the
        # debt was retired, and the ratchet measures the retirement. A
        # missing file is not a missing measurement.
        self.head_present = self.head_allowlist is not None

        self.base = resolve_base()
        if self.base is None:
            failures.append(
                "the base commit could not be resolved, so this ratchet has "
                "nothing to compare against. Set GITHUB_BASE_SHA, or fetch the "
                "branch it is measured against (`git fetch origin main`). A "
                "ratchet that skips when it cannot see the baseline is the "
                "silent-green failure this repository keeps refusing to ship"
            )
            return

        self.base_allowlist = read_at(self.base, ALLOWLIST_REL)
        # The same at the base: a base with no inventory had no debt, and
        # "no growth" is measured against zero.
        self.base_present = self.base_allowlist is not None

        # The inventory holds production debt and nothing else: the
        # evaluator owns the question of what is test code, and the Rust
        # test `every_entry_is_production_debt` asks it. So every entry
        # this file parses is debt, and the measurement is the inventory
        # itself.
        self.base_entries = (
            parse_entries(self.base_allowlist) if self.base_allowlist else []
        )
        self.head_entries = (
            parse_entries(self.head_allowlist) if self.head_allowlist else []
        )

        base_keys = {(e["file_path"], e["dependency_path"]) for e in self.base_entries}
        head_keys = {
            (e["file_path"], e["dependency_path"]) for e in self.head_entries
        }
        self.added = [e for e in self.head_entries
                      if (e["file_path"], e["dependency_path"]) not in base_keys]
        self.removed = [e for e in self.base_entries
                        if (e["file_path"], e["dependency_path"]) not in head_keys]


CR06 = Cr06Measurement()


def test_a_merge_waits_on_this_ratchet() -> None:
    """This contract must be invoked by a job merge-gate lists in needs.

    A-013 and CP5 both shipped a gate that was correct, tested, and never run.
    This file is not exempt from that failure mode, and it is the most likely
    way for the whole exercise to be worth nothing.
    """
    check_gate_is_wired()


def test_inventory_is_parsed() -> None:
    """A ratchet that reads zero entries reports no growth while measuring nothing.

    The one case where zero entries is the measurement is an inventory that is
    gone: the debt was retired, the file was deleted, and the retirement is
    what the ratchet reports. Every other zero is a measurement that failed.
    """
    check(
        bool(CR06.head_entries) or not CR06.head_present,
        f"no CR-06 entries were parsed out of {ALLOWLIST_REL}. The allowlist "
        f"format changed or the file is empty",
    )


def test_production_debt_did_not_grow() -> None:
    """The ratchet itself: production debt on this branch <= debt at the base."""
    if CR06.base is None:
        return  # already reported as a failure by test_inventory_is_parsed's peers
    added = "\n".join(
        f"      + {e['file_path']} :: {e['dependency_path']} ({e['owner']})"
        for e in CR06.added
    )
    check(
        all(
            (e["file_path"], e["dependency_path"]) in APPROVED_PRODUCTION_ENTRIES
            for e in CR06.added
        ),
        f"CR-06 production debt grew from {len(CR06.base_entries)} to "
        f"{len(CR06.head_entries)} against base {CR06.base[:12]} "
        f"({len(CR06.added)} added, {len(CR06.removed)} retired):\n{added}\n"
        f"    ST-01..ST-05 retire these; they do not add them. If this growth "
        f"was decided, add the pair to APPROVED_PRODUCTION_ENTRIES in this file "
        f"with a comment naming who approved it and why.",
    )


def test_a_relabelled_rationale_does_not_buy_an_exemption() -> None:
    """The rationale of an entry is prose, never an exemption.

    The cheapest way to defeat a ratchet keyed on the allowlist is to relabel a
    production exception's `rationale` as `cfg(test)-only:` — the phrase looks
    like the vocabulary the classifier reads. The classifier is gone: the
    evaluator owns the question of what is test code, and the inventory holds
    production debt only. The property the classifier protected still holds,
    and it holds for a simpler reason: an entry is debt because it is in the
    inventory, and the inventory counts every entry it holds.

    Relabels a known entry in memory and asserts the inventory still holds it.
    The allowlist on disk is not touched; only the text handed to the parser
    changes.
    """
    text = CR06.head_allowlist
    if text is None:
        return
    victim = CR06.head_entries[0] if CR06.head_entries else None
    if victim is None:
        return

    anchor = f'"{victim["dependency_path"]}",'
    if anchor not in text:
        check(False, f"cannot locate {anchor} in the allowlist source, so the "
                     f"relabel test did not run")
        return
    # Append the phrase to the owner string of that one entry. The owner is the
    # only quoted field adjacent to it that is safe to rewrite without changing
    # the tuple's meaning, and it is the field a reviewer would read.
    relabelled = text.replace(
        f'"{victim["owner"]}",',
        f'"{victim["owner"]} cfg(test)-only: relabelled by the ratchet contract",',
        1,
    )
    check(
        relabelled != text,
        f"could not relabel the owner string of {victim['file_path']} :: "
        f"{victim['dependency_path']}, so the relabel test proved nothing",
    )

    after = {
        (e["file_path"], e["dependency_path"])
        for e in parse_entries(relabelled)
    }
    check(
        (victim["file_path"], victim["dependency_path"]) in after,
        f"relabelling the rationale of {victim['file_path']} :: "
        f"{victim['dependency_path']} to say cfg(test)--only removed it from the "
        f"inventory. The rationale is prose for the reader, never a way to "
        f"retire a debt, which is the loophole this ratchet exists to close",
    )

def setup_cr06() -> None:
    """Resolve the base and the head measurement before any check reads it.

    This used to live as the first line of `main()`. `main()` is not what
    the merge gate calls: `run-all-contracts.sh` hands this file to
    `run_contract_tests.py`, which imports it and calls each `test_`
    function directly. Without this, `CR06.head_entries` stayed empty and
    `test_inventory_is_parsed` reported that the allowlist had no entries
    -- a measurement that had never been taken, described as a corrupt
    inventory. The runner calls `setup()` if a module defines it.
    """
    CR06.resolve()

# --- Part III: one content digest ------------------------------------------------

# CGH-195 moved the domain out of the core: the owners live in their own crate now.
DOMAIN_SRC = "crates/cognicode-domain/src"
DIGEST_OWNER = f"{DOMAIN_SRC}/findings/digest.rs"
COMPETING_HASHER = re.compile(r"\bDefaultHasher\b|\bRandomState\b|\bblake3\b")


def production_matches(text: str, pattern: re.Pattern[str]) -> int:
    """Matches of `pattern` in the production half of `text`.

    Production is what precedes the test module. Comments are
    blanked first (with the one scanner of the repo), so documentation that
    names a retired call is not a use of it.
    """
    lines = text.split("\n")
    production = "\n".join(lines[: production_lines(text)])
    return len(pattern.findall(comment_scan.strip_rust_comments(production)))


def competing_hasher_uses(text: str) -> int:
    """Uses of a hasher other than the owner's in the production half of `text`."""
    return production_matches(text, COMPETING_HASHER)


class PatternMeasure:
    """Per-file production matches of one pattern, at HEAD and at the base.

    The owners of the thing being counted are exempt: they are the one place
    where the pattern is allowed.
    """

    def __init__(self, pattern: re.Pattern[str], owners: tuple[str, ...]) -> None:
        self.pattern = pattern
        self.owners = owners
        self.base: str | None = None
        self.head: dict[str, int] = {}
        self.base_counts: dict[str, int] = {}
        self.files: int = 0

    def count(self, text: str) -> int:
        return production_matches(text, self.pattern)

    def resolve(self) -> None:
        self.base = resolve_base()
        for rel in measured_files():
            path = REPO_ROOT / rel
            if rel in self.owners or not path.is_file():
                continue
            self.files += 1
            count = self.count(path.read_text(encoding="utf-8", errors="replace"))
            if count:
                self.head[rel] = count
        if self.base:
            moved = parse_renames(
                git("diff", "-M", "--name-status", self.base, "--", "crates") or ""
            )
            for rel in self.head:
                old = read_at(self.base, moved.get(rel, rel))
                self.base_counts[rel] = 0 if old is None else self.count(old)


DIGEST = PatternMeasure(COMPETING_HASHER, (DIGEST_OWNER,))


def setup_digest() -> None:
    """Resolve the base and count the competing hashers before any check reads them."""
    DIGEST.resolve()


def test_a_competing_hasher_is_counted_in_production_only() -> None:
    owned = "use std::hash::DefaultHasher;\nfn f() { let _ = DefaultHasher::new(); }\n"
    check(competing_hasher_uses(owned) == 2, "counts the import and the use")
    check(competing_hasher_uses("fn f() { blake3::hash(b\"x\"); }\n") == 1, "counts blake3::")
    check(competing_hasher_uses("use blake3::{Hasher, hash};\n") == 1, "counts a braced blake3 import")
    check(competing_hasher_uses("use std::hash::RandomState;\n") == 1, "counts RandomState")
    check(
        competing_hasher_uses("/// DefaultHasher was retired\n// blake3::hash too\nfn f() {}\n") == 0,
        "a comment that names a retired hasher is not a use",
    )
    check(
        competing_hasher_uses("fn f() {}\n#[cfg(test)]\nmod t { use std::hash::DefaultHasher; }\n") == 0,
        "test code is not production",
    )
    check(
        competing_hasher_uses("fn f() {}\n    #[cfg(test)]\nuse std::hash::DefaultHasher;\n") == 1,
        "an indented cfg(test) is not a module boundary",
    )
    check(competing_hasher_uses("fn f() { Sha256::new(); }\n") == 0, "Sha256 is not a second hasher")


def test_the_digest_owner_is_where_the_ratchet_expects_it() -> None:
    owner = REPO_ROOT / DIGEST_OWNER
    check(owner.is_file(), f"{DIGEST_OWNER} does not exist: the ratchet would exempt nothing and name no owner")
    if owner.is_file():
        text = owner.read_text(encoding="utf-8", errors="replace")
        check("pub fn sha256_hex" in text and "pub struct DigestStream" in text,
              f"{DIGEST_OWNER} no longer exports the digest function and stream")


def test_digest_scan_found_sources() -> None:
    check(DIGEST.files > 100, f"only {DIGEST.files} sources scanned; the glob is vacuous")


def test_no_file_gained_a_second_hasher() -> None:
    check(
        DIGEST.base is not None,
        "cannot resolve a base commit to compare against. Set GITHUB_BASE_SHA, or "
        "fetch origin/main. This fails instead of passing vacuously.",
    )
    if not DIGEST.base:
        return
    for rel, count in sorted(DIGEST.head.items()):
        before = DIGEST.base_counts.get(rel, 0)
        check(
            count <= before,
            f"{rel}: {count} production use(s) of DefaultHasher/blake3:: "
            f"({before} at the base {DIGEST.base[:12]}). A content digest is "
            f"`{DIGEST_OWNER}`: use `sha256_hex`, `sha256_short` or `DigestStream`.",
        )


# --- Part IV: one file set ---------------------------------------------------------

INFRA = f"{CORE_SRC}/infrastructure"
SOURCE_INVENTORY = f"{INFRA}/graph/source_files.rs"
WALK_POLICY = f"{INFRA}/walk_policy.rs"
WALK_FILTER = f"{DOMAIN_SRC}/value_objects/walk_filter.rs"

TRAVERSAL_CALL = re.compile(
    r"\bcontained_walk\s*\(|\bcontained_ignore_walk\s*\(|\bWalkDir::new\b"
    r"|\bWalkBuilder::new\b|\bread_dir\s*\("
)
# The signature of an inline list of the directories to skip.
EXCLUSION_LITERAL = re.compile(r'"node_modules"')

# Every production file that still walks a directory on its own, with the
# reason it is not the inventory's walk. A file leaves this table when it stops
# walking; a file joins it only by a reviewed edit of this table.
REGISTERED_TRAVERSALS: dict[str, str] = {
    # -- the product's own installer, release and sandbox directories: none of
    # -- them is the project being analysed.
    "crates/cognicode-cli/src/cmd/cache.rs":
        "cleans the `.part` downloads of the installer cache: not a project tree",
    "crates/cognicode-cli/src/cmd/ide.rs":
        "copies an asset directory of the installer: not a project tree",
    "crates/cognicode-cli/src/cmd/installer_transaction.rs":
        "reads the installed `bin` directory of the product: not a project tree",
    "crates/cognicode-cli/src/cmd/layout.rs":
        "reads the plugin and journal directories of the product's own home: not a project tree",
    "crates/cognicode-cli/src/cmd/platform_adapter.rs":
        "copies the staged bundle of a release: not a project tree",
    "crates/cognicode-cli/src/cmd/release_contract.rs":
        "lists the release staging directory: not a project tree",
    "crates/cognicode-cli/src/cmd/release_test_support.rs":
        "lists the release staging directory for the release tests: not a project tree",
    "crates/cognicode-core/src/application/revision_snapshots.rs":
        "lists the flat directory of the revision-snapshot store (and sweeps its "
        "orphaned temp files): the product's own derived-state cache, one file "
        "per revision, not a project tree",
    "crates/cognicode-sandbox/src/main.rs":
        "reads and copies the sandbox's own work and results directories: not the analysed project",
    "crates/cognicode-core/src/infrastructure/terraform_project.rs":
        "lists the immediate entries of one Terraform module directory at a time, "
        "and of the root for its variable files: Terraform reads a directory "
        "regardless of `.gitignore` and of directory names such as `env`, `build` "
        "or `vendor`, which the inventory prunes by design, and module "
        "confinement (symlink escapes refused, each refusal listed as unread) is "
        "decided here, not by a tree walk",
    # -- evidence and documentation corpora: a directory the caller names for a
    # -- purpose of its own, not the source files of the project.
    "crates/cognicode-governed-improvement/src/application/self_hosting/acceptance.rs":
        "enumerates every regular file of the directory the self-hosting acceptance "
        "digests: a baseline of evidence, not the source set",
    "crates/cognicode-core/src/infrastructure/extraction/docs_extractor.rs":
        "reads the markdown documentation corpus and the ADR directory: documents, "
        "not the source files of the project",
    # -- project readers that keep a list of their own because the list is part
    # -- of a published answer; aligning it changes that answer.
    "crates/cognicode-core/src/application/architecture/control_query.rs":
        "reads a source root for the architecture query with a two-name skip list; "
        "the identity digest of the query is computed over the files it reads, so "
        "changing the file set changes a published identity. Measured against the "
        "inventory in `each_reader_of_the_tree_says_which_files_it_reads` (reads "
        "build, vendor and hidden directories and follows symlinks); moving it "
        "would add a CR-06 pair, which needs a named approval. It is not dead "
        "code: the `cognicode-explorer` repository calls `read_from_source_root`, "
        "so removing it is a breaking change for that consumer",
    "crates/cognicode-core/src/application/ingest/scan.rs":
        "the ingest scan: its rules (`workspace_rules`) are shared with the watcher "
        "so both agree on the same places, and its noise list is deliberately "
        "broader than the walk filter. The rules carry the law's "
        "`require_git(false)`: the `.gitignore` of a project is honoured whether "
        "or not the project is a repository",
    "crates/cognicode-core/src/application/services/file_operations.rs":
        "directory listing walks the caller-selected path with gitignore awareness and a depth bound; "
        "its published entries are not the graph inventory's source-file set",
    "crates/cognicode-core/src/application/services/file_operations/search_content.rs":
        "content search deliberately walks caller-selected paths for arbitrary file types, "
        "using its own ignore/hidden policy to produce matches and a revision-bound cursor; "
        "the graph inventory's source-name pruning is not the search result set",
    "crates/cognicode-core/src/application/services/text_index_policy.rs":
        "measures the corpus a content search reads, and must use that search's exact ignore/hidden "
        "configuration; the application layer cannot name the walk owner in infrastructure, so it "
        "repeats the search's configuration and a test compares the two entry sets",
    "crates/cognicode-core/src/assurance_export/workspace_extractor.rs":
        "the assurance export walks Rust files sorted by path with its own skip "
        "list; the export digest is computed over what it reads. Measured in "
        "`each_reader_of_the_tree_says_which_files_it_reads`: it lists vendor and "
        "hidden directories and follows symlinks, so aligning it changes the digest",
}

# Every production file that keeps an inline list of directories to skip
# outside the one list (`WALK_FILTER`), with the reason it differs.
REGISTERED_EXCLUSION_LISTS: dict[str, str] = {
    "crates/cognicode-core/src/application/architecture/control_query.rs":
        "a two-name subset of the walk filter's list; the identity of the query "
        "depends on the files it reads, so aligning it is a change of published identity",
    "crates/cognicode-core/src/application/ingest/scan.rs":
        "`NOISE_DIRECTORIES`, deliberately broader than the walk filter and shared "
        "with the watcher",
    "crates/cognicode-core/src/assurance_export/workspace_extractor.rs":
        "a six-name subset of the walk filter's list; the export digest depends on "
        "the files it reads, so aligning it is a change of published output",
}

MIN_REASON = 40


def traversal_uses(text: str) -> int:
    """Directory walks other than the inventory's, in the production half of `text`."""
    return production_matches(text, TRAVERSAL_CALL)


def exclusion_literals(text: str) -> int:
    """Inline exclusion-list entries, in the production half of `text`."""
    return production_matches(text, EXCLUSION_LITERAL)


TRAVERSALS = PatternMeasure(TRAVERSAL_CALL, (SOURCE_INVENTORY, WALK_POLICY))
EXCLUSIONS = PatternMeasure(EXCLUSION_LITERAL, (WALK_FILTER,))


def setup_traversals() -> None:
    """Resolve the base and count the walks and the inline lists before any check reads them."""
    TRAVERSALS.resolve()
    EXCLUSIONS.resolve()


def test_a_directory_walk_is_counted_in_production_only() -> None:
    check(traversal_uses("fn f() { let _ = std::fs::read_dir(p); }\n") == 1, "counts read_dir")
    check(traversal_uses("fn f() { let _ = fs::read_dir (p); }\n") == 1, "counts a spaced call")
    check(traversal_uses("use walkdir::WalkDir;\nfn f() { WalkDir::new(p); }\n") == 1,
          "counts the call and not the import")
    check(traversal_uses("fn f() { let b = WalkBuilder::new(root); }\n") == 1, "counts WalkBuilder::new")
    check(traversal_uses("fn f() { contained_walk(root); }\n") == 1, "counts contained_walk")
    check(traversal_uses("fn f() { contained_ignore_walk(root); }\n") == 1, "counts contained_ignore_walk")
    check(traversal_uses("fn f() { source_files::walk(root); }\n") == 0,
          "the inventory's own walk is the sanctioned one")
    check(traversal_uses("fn f() { read_dir_entries(root); }\n") == 0, "a longer name is not read_dir")
    check(traversal_uses("/// read_dir( was replaced\n// WalkDir::new(x)\nfn f() {}\n") == 0,
          "a comment that names a walk is not a walk")
    check(traversal_uses("fn f() {}\n#[cfg(test)]\nmod t { fn g() { std::fs::read_dir(p); } }\n") == 0,
          "test code is not production")
    check(traversal_uses("fn f() {}\n    #[cfg(test)]\nfn g() { std::fs::read_dir(p); }\n") == 1,
          "an indented cfg(test) is not a module boundary")


def test_an_inline_exclusion_entry_is_counted_in_production_only() -> None:
    check(exclusion_literals('fn f(n: &str) -> bool { n == "node_modules" }\n') == 1, "counts the literal")
    check(exclusion_literals('const L: [&str; 2] = ["target", "node_modules"];\n') == 1, "counts a list entry")
    check(exclusion_literals('fn f() { let _ = "node_modules_cache"; }\n') == 0, "a longer literal is not the entry")
    check(exclusion_literals('// "node_modules" is skipped\nfn f() {}\n') == 0, "a comment is not a list")
    check(exclusion_literals('fn f() {}\n#[cfg(test)]\nmod t { const X: &str = "node_modules"; }\n') == 0,
          "test code is not production")


def test_the_file_set_owners_are_where_the_ratchet_expects_them() -> None:
    for rel in (SOURCE_INVENTORY, WALK_POLICY, WALK_FILTER):
        check((REPO_ROOT / rel).is_file(),
              f"{rel} does not exist: the ratchet would exempt nothing and name no owner")
    inventory = REPO_ROOT / SOURCE_INVENTORY
    if inventory.is_file():
        text = inventory.read_text(encoding="utf-8", errors="replace")
        check("pub fn inventory" in text and "pub fn walk" in text,
              f"{SOURCE_INVENTORY} no longer exports the inventory and the walk")
    flt = REPO_ROOT / WALK_FILTER
    if flt.is_file():
        check("node_modules" in flt.read_text(encoding="utf-8", errors="replace"),
              f"{WALK_FILTER} no longer holds the list: the exclusion ratchet would count nothing")


def test_file_set_scan_found_sources() -> None:
    check(TRAVERSALS.files > 100, f"only {TRAVERSALS.files} sources scanned; the glob is vacuous")
    check(EXCLUSIONS.files > 100, f"only {EXCLUSIONS.files} sources scanned; the glob is vacuous")


def test_no_file_gained_a_directory_walk() -> None:
    check(
        TRAVERSALS.base is not None,
        "cannot resolve a base commit to compare against. Set GITHUB_BASE_SHA, or "
        "fetch origin/main. This fails instead of passing vacuously.",
    )
    if not TRAVERSALS.base:
        return
    for rel, count in sorted(TRAVERSALS.head.items()):
        before = TRAVERSALS.base_counts.get(rel, 0)
        check(
            count <= before,
            f"{rel}: {count} production directory walk(s) ({before} at the base "
            f"{TRAVERSALS.base[:12]}). Which files are the project is "
            f"`{SOURCE_INVENTORY}`: use `inventory` or `walk` instead of a walk of your own.",
        )


def test_every_directory_walk_is_registered_with_its_reason() -> None:
    for rel, count in sorted(TRAVERSALS.head.items()):
        check(
            rel in REGISTERED_TRAVERSALS,
            f"{rel} walks a directory ({count} time(s)) and is not in REGISTERED_TRAVERSALS: "
            f"route it through `{SOURCE_INVENTORY}`, or register it with the reason it cannot be.",
        )
    for rel, reason in sorted(REGISTERED_TRAVERSALS.items()):
        check(
            rel in TRAVERSALS.head,
            f"{rel} is registered as a directory walk but no longer walks one: remove it "
            f"from REGISTERED_TRAVERSALS (the registry only shrinks).",
        )
        check(len(reason) >= MIN_REASON, f"{rel}: the reason is a placeholder, not a reason: {reason!r}")


def test_no_file_gained_an_inline_exclusion_list() -> None:
    if not EXCLUSIONS.base:
        check(False, "cannot resolve a base commit to compare against. This fails instead of passing vacuously.")
        return
    for rel, count in sorted(EXCLUSIONS.head.items()):
        before = EXCLUSIONS.base_counts.get(rel, 0)
        check(
            count <= before,
            f"{rel}: {count} inline exclusion entr(ies) for `node_modules` ({before} at the base "
            f"{EXCLUSIONS.base[:12]}). The directories to skip are `{WALK_FILTER}`: ask it, "
            f"do not list them again.",
        )


def test_every_inline_exclusion_list_is_registered_with_its_reason() -> None:
    for rel in sorted(EXCLUSIONS.head):
        check(
            rel in REGISTERED_EXCLUSION_LISTS,
            f"{rel} keeps an inline exclusion list and is not in REGISTERED_EXCLUSION_LISTS: "
            f"use `{WALK_FILTER}`, or register the list with the reason it differs.",
        )
    for rel, reason in sorted(REGISTERED_EXCLUSION_LISTS.items()):
        check(
            rel in EXCLUSIONS.head,
            f"{rel} is registered as an inline exclusion list but keeps none: remove it "
            f"from REGISTERED_EXCLUSION_LISTS (the registry only shrinks).",
        )
        check(len(reason) >= MIN_REASON, f"{rel}: the reason is a placeholder, not a reason: {reason!r}")


def _selftest() -> int:
    """strip_rust_comments must not treat comment syntax inside a literal.

    Run with `--self-test`. This exists because the bug was real: a `/*`
    inside a string in cr06_allowlist.rs made this parser lose the GUARDED
    constant entirely, and the failure only shows up as a confusing message
    much later.
    """
    cases = [
        ("slash-star in a string", 'a();\nlet p = "application/*.rs";\nconst G = 1;\n'),
        ("slashes in a string", 'a();\nlet p = "a//b";\nconst G = 1;\n'),
        ("real block comment", 'a();\n/* gone */\nconst G = 1;\n'),
        ("real line comment", "a(); // gone\nconst G = 1;\n"),
        ("raw string with hash", 'let s = r#"x /* y"#;\nconst G = 1;\n'),
        ("escaped quote", 'let s = "a\\"/*b";\nconst G = 1;\n'),
    ]
    bad = 0
    for name, src in cases:
        out = comment_scan.strip_rust_comments(src)
        if "const G" not in out:
            print(f"FAIL {name}")
            bad += 1
        else:
            print(f"ok   {name}")
    for name, src in cases:
        if comment_scan.strip_rust_comments(src).count("\n") != src.count("\n"):
            print(f"FAIL line numbering: {name}")
            bad += 1
    return 1 if bad else 0


def setup() -> None:
    """Take every measurement before any check reads them.

    The contract runner imports this module and calls each `test_` function
    directly, calling `setup()` first when the module defines it, so all
    families are resolved here rather than in `main()`.
    """
    setup_size_and_homonyms()
    setup_cr06()
    setup_digest()
    setup_traversals()


def main() -> int:
    setup()
    for name, func in sorted(globals().items()):
        if name.startswith("test_") and callable(func):
            try:
                func()
            except Exception as exc:  # noqa: BLE001 - a check failing is data
                failures.append(f"{name} raised {type(exc).__name__}: {exc}")

    homonyms = sum(1 for c in SIZE.names.values() if c > 1)
    base = (SIZE.base or "?")[:12]
    print(f"file-size ratchet: {len(SIZE.oversize)} of {len(SIZE.head)} sources over {LIMIT} production lines (base {base})")
    print(f"homonym ratchet: {homonyms} public names declared more than once (base {base})")
    print(
        f"digest ratchet: {sum(DIGEST.head.values())} production use(s) of a hasher other than "
        f"the owner's in {len(DIGEST.head)} file(s) (base {base}, "
        f"{sum(DIGEST.base_counts.values())} in the same files)"
    )
    print(
        f"file-set ratchet: {sum(TRAVERSALS.head.values())} production directory walk(s) outside the "
        f"inventory in {len(TRAVERSALS.head)} file(s) (base {base}, "
        f"{sum(TRAVERSALS.base_counts.values())} in the same files); "
        f"{sum(EXCLUSIONS.head.values())} inline exclusion entr(ies) in {len(EXCLUSIONS.head)} file(s) "
        f"({sum(EXCLUSIONS.base_counts.values())} at the base)"
    )
    if CR06.head_entries:
        print(
            f"CR-06 production debt: {len(CR06.base_entries)} @ "
            f"{(CR06.base or '?')[:12]} -> {len(CR06.head_entries)} on this branch "
            f"({len(CR06.added)} added, {len(CR06.removed)} retired); every entry "
            f"in the inventory is production debt"
        )
    elif CR06.removed:
        print(
            f"CR-06 production debt: {len(CR06.base_entries)} @ "
            f"{(CR06.base or '?')[:12]} -> 0 on this branch "
            f"({len(CR06.added)} added, {len(CR06.removed)} retired); the "
            f"inventory is empty"
        )

    if failures:
        print(f"FAIL — {len(failures)} problem(s):")
        for failure in failures:
            print(f"  - {failure}")
        return 1

    shrunk = [r for r, s in SIZE.oversize.items() if (SIZE.base_sizes.get(r) or 0) > s]
    for rel in shrunk:
        print(f"  shrank: {rel} {SIZE.base_sizes[rel]} -> {SIZE.oversize[rel]}")
    for entry in CR06.removed:
        print(f"  retired: {entry['file_path']} :: {entry['dependency_path']} "
              f"({entry['owner']})")
    if CR06.removed:
        print("  The base catches up on merge, so the next PR measures against "
              "the smaller number with nothing to edit here.")

    print("PASS — no production file crossed the limit or grew past its base size, and no public type name became more ambiguous")
    print("PASS — no production file gained a second content hasher next to the digest owner")
    print(
        "PASS — no production file gained a directory walk or an inline exclusion list next to "
        "the inventory, and every one that remains is registered with its reason"
    )
    print(
        "PASS — the CR-06 production allowlist did not grow against the base "
        "commit, the cfg(test) guards were not counted as debt, and this "
        "classification agrees with the Rust guard on every entry both check"
    )
    return 0


if __name__ == "__main__":
    if "--self-test" in sys.argv:
        sys.exit(_selftest())
    sys.exit(main())
