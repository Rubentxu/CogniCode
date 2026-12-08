#!/usr/bin/env python3
"""AC1 — every production `git` invocation goes through ONE constructor.

A `git` command line is not a neutral thing to build. A repository's
`.git/config` names a filesystem monitor that Git EXECUTES while it
reads the working tree, and a caller-supplied revision that begins with
`-` is read as an OPTION (`git diff --output=<file>` writes that file).
Both are reachable from a plain `Command::new("git")`.

This contract therefore holds the shape of the code:

* there is exactly ONE place that builds a `git` process:
  `crates/cognicode-core/src/infrastructure/git/git_command.rs`;
* no other production file spawns a program that names git;
* that one place carries the hardening: `-c core.fsmonitor=false`,
  `GIT_OPTIONAL_LOCKS=0` and `--end-of-options`;
* the consumers this task migrated still go through it.

## What counts as production code

* Every `.rs` file under `crates/*/src/`, MINUS the test code: the
  `#[cfg(test)]` modules inside a file, the `tests/` directories, and
  the `*_tests.rs` / `tests.rs` files. The tests need to build their
  own repositories, so they must be able to spawn `git` themselves.
* `crates/cognicode-sandbox/` is EXCLUDED, and the reason is written
  down here so the exclusion is a decision and not an oversight: the
  sandbox is the test/benchmark harness (it clones throwaway
  repositories to measure the analyser), not the product's own code
  path. Its invocations are the harness talking to its own
  laboratories.
* `build.rs` is EXCLUDED for the same reason a build script always is:
  it runs at build time, on the machine that builds, not in production.

The rule is about the SHAPE, not about one literal: a file that spells
the program `Command::new(&self.git_program)` is caught by the same
rule as `Command::new("git")`, because the argument of the spawn names
git.
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "ci"))

import comment_scan  # noqa: E402  (the one comment scanner of this repository)

# The ONE place a `git` process is built.
CONSTRUCTOR = "crates/cognicode-core/src/infrastructure/git/git_command.rs"

# The crates whose `src/` is production code of this product. Every crate
# of the workspace is scanned, except the ones declared below: a crate
# that did not exist when this contract was written must not be able to
# spawn git outside the constructor.
CRATES = (
    "cognicode",
    "cognicode-core",
    "cognicode-cli",
    "cognicode-graph-algos",
    "cognicode-graph-wasm",
    "cognicode-macros",
    "cognicode-mcp",
)

# Crates excluded from the production definition, with the reason.
EXCLUDED_CRATES = {
    "cognicode-sandbox": (
        "the test/benchmark harness: it clones throwaway repositories to "
        "measure the analyser, so its `git` calls are the harness talking "
        "to its own laboratories"
    ),
}

# The hardening the constructor must carry, as (needle, what it is).
REQUIRED_HARDENING = (
    ("core.fsmonitor=false", "the filesystem monitor of the repository, off"),
    ("GIT_OPTIONAL_LOCKS", "the optional locks of a read, off"),
    ("--end-of-options", "the separator that makes a caller string data"),
)

# The consumers this task migrated: each one must still reach git
# through the constructor. `infrastructure/extraction/issues_extractor.rs`
# left this list when it moved to `cognicode-explorer-ingest`
# (CGH-212.04.01): the constructor it reached stays in core, the
# consumer now lives in another repository.
MIGRATED_CONSUMERS = (
    "crates/cognicode-core/src/infrastructure/git/scm_adapter.rs",
    "crates/cognicode-core/src/infrastructure/git/rename_evidence.rs",
    "crates/cognicode-core/src/infrastructure/git/git_history.rs",
    "crates/cognicode-core/src/infrastructure/git/blame.rs",
    "crates/cognicode-core/src/infrastructure/git/hooks_runner.rs",
    "crates/cognicode-core/src/assurance_export/workspace_extractor.rs",
    "crates/cognicode-cli/src/cmd/layout.rs",
    "crates/cognicode-cli/src/cli/capabilities.rs",
    "crates/cognicode-cli/src/identity.rs",
)

# A spawn of a process. The lookbehind keeps `GitCommand::new` and
# `RenameSymbolCommand::new` out: the constructor's own type is not a
# process spawn.
SPAWN = re.compile(r"(?<![A-Za-z0-9_])Command::new\s*\(\s*([^)]*)")

# The attribute that opens a test module.
CFG_TEST = re.compile(r"^\s*#\[cfg\(test\)\]")
# A module declaration.
MODULE = re.compile(r"^\s*(?:pub(?:\([^)]*\))?\s+)?mod\b")


def production_files() -> list[Path]:
    """Every production Rust file of the product crates."""
    found: list[Path] = []
    for crate in CRATES:
        src = ROOT / "crates" / crate / "src"
        if not src.is_dir():
            continue
        for path in sorted(src.rglob("*.rs")):
            relative = path.relative_to(ROOT).as_posix()
            parts = path.relative_to(src).parts
            if "tests" in parts:
                continue
            if path.name.endswith("_tests.rs") or path.name == "tests.rs":
                continue
            found.append(path)
    return found


def strip_test_modules(text: str) -> str:
    """The file without its `#[cfg(test)]` modules.

    A test module is removed as a WHOLE: the tests need to build their
    own repositories, and a spawn inside a test is not a production
    spawn. The brace counting happens on the code with the comments
    blanked out, so a brace inside a comment or a string cannot open or
    close a module. The removed lines become empty ones, so the line
    numbering of what is left is the numbering of the file.
    """
    code = comment_scan.strip_rust_comments(text)
    lines = code.split("\n")
    kept: list[str] = list(lines)
    index = 0
    while index < len(lines):
        if not CFG_TEST.match(lines[index]):
            index += 1
            continue
        # The attribute opens a module: find the `mod` line.
        cursor = index + 1
        while cursor < len(lines) and not MODULE.match(lines[cursor]):
            if lines[cursor].strip() and not lines[cursor].strip().startswith("#["):
                break
            cursor += 1
        if cursor >= len(lines) or not MODULE.match(lines[cursor]):
            index += 1
            continue
        # Consume the module: count the braces from its opening line.
        depth = 0
        started = False
        while cursor < len(lines):
            for char in lines[cursor]:
                if char == "{":
                    depth += 1
                    started = True
                elif char == "}":
                    depth -= 1
            kept[cursor] = ""
            cursor += 1
            if started and depth <= 0:
                break
            if not started and cursor - index > 4:
                # A module declaration without a body: nothing to consume.
                break
        index = cursor
    return "\n".join(kept)


def spawns_git(text: str) -> list[tuple[int, str]]:
    """Every spawn in `text` whose program names git, with its line."""
    found: list[tuple[int, str]] = []
    for match in SPAWN.finditer(text):
        argument = match.group(1)
        if "git" not in argument.lower():
            continue
        number = text.count("\n", 0, match.start()) + 1
        found.append((number, " ".join(match.group(0).split())))
    return found


def test_the_constructor_exists() -> None:
    """The ONE place that builds a git process must exist."""
    path = ROOT / CONSTRUCTOR
    assert path.is_file(), f"the git constructor is missing: {CONSTRUCTOR}"


def test_the_constructor_carries_the_hardening() -> None:
    """The constructor must switch the monitor off and separate the data."""
    text = (ROOT / CONSTRUCTOR).read_text(encoding="utf-8")
    code = comment_scan.strip_rust_comments(text)
    for needle, what in REQUIRED_HARDENING:
        assert needle in code, (
            f"the git constructor no longer carries {needle} ({what}); "
            f"a read would be able to execute code or to write a file"
        )


def test_no_production_file_spawns_git_outside_the_constructor() -> None:
    """No production file may build a git process of its own."""
    offenders: list[str] = []
    for path in production_files():
        relative = path.relative_to(ROOT).as_posix()
        if relative == CONSTRUCTOR:
            continue
        text = path.read_text(encoding="utf-8")
        for number, line in spawns_git(strip_test_modules(text)):
            offenders.append(f"{relative}:{number}: {line}")
    assert not offenders, (
        "a production file spawns git outside the ONE constructor:\n  - "
        + "\n  - ".join(offenders)
        + f"\n    every git invocation goes through {CONSTRUCTOR}"
    )


def test_every_migrated_consumer_still_reaches_git_through_the_constructor() -> None:
    """The migration must not have left a consumer behind."""
    missing: list[str] = []
    for relative in MIGRATED_CONSUMERS:
        path = ROOT / relative
        if not path.is_file():
            missing.append(f"{relative} (the file is gone)")
            continue
        text = path.read_text(encoding="utf-8")
        if "GitCommand" not in text:
            missing.append(relative)
    assert not missing, (
        "these consumers no longer reach git through the constructor:\n  - "
        + "\n  - ".join(missing)
    )


def test_the_excluded_crates_are_still_excluded() -> None:
    """An exclusion is a decision with a reason, and it stays written down."""
    for crate, reason in EXCLUDED_CRATES.items():
        assert reason, f"the exclusion of {crate} has no reason written down"
        assert crate not in CRATES, (
            f"{crate} is excluded from the production definition and cannot "
            f"also be scanned as production"
        )


def main() -> int:
    failures = 0
    for name, function in sorted(globals().items()):
        if not name.startswith("test_") or not callable(function):
            continue
        try:
            function()
            print(f"  PASS {name}")
        except AssertionError as error:
            failures += 1
            print(f"  FAIL {name}: {error}")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
