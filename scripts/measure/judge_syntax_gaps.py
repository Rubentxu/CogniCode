#!/usr/bin/env python3
"""Judge the files the bundled grammars cannot read, with the compiler.

An instrument, not a suite test. `syntax_gaps.py` lists the files of a corpus
that carry a syntax fault and the rate of that fault per corpus and language.
It never decides what a fault means: a file can be broken, or valid code the
grammar cannot read.

This script is that decision. It consumes what `syntax_gaps.py` wrote — its
`--faults` list and its `--json` table — and asks the compiler of the language
about every faulty file:

  valid          the compiler parsed the file: it is valid code, and the fault
                 belongs to the grammar. This is a false gap.
  invalid        the compiler rejected the file's syntax: the file is broken.
  unclassifiable the compiler could not judge the file — it is not installed,
                 it cannot run, or it did not answer. It is counted apart, and
                 it is never rounded to either side.

The compiler decides, never the grammar. For Java the compiler is asked to
stop right after it has parsed (`-XDshould-stop.ifNoError=PARSE`), so what it
answers is the parser's: an unresolved symbol or a missing dependency is the
resolver's business, not a fault of the syntax. For Kotlin the compiler names
the family of every diagnostic (`-Xrender-internal-diagnostic-names`), and only
a `SYNTAX` one is about the syntax.

Example:
  scripts/measure/syntax_gaps.py --git okio=/path/to/okio --json > rates.json \\
      --faults faults.tsv
  scripts/measure/judge_syntax_gaps.py --rates rates.json --faults faults.tsv
"""

from __future__ import annotations

import argparse
import collections
import json
import os
import shutil
import subprocess
import sys
import tempfile

#: How long one compilation may take.
COMPILE_TIMEOUT_SECONDS = 300

#: The diagnostics of the Kotlin compiler that are about the syntax.
KOTLIN_SYNTAX_MARKER = "error: [SYNTAX]"


def compiler(binary: str, override: str | None) -> str | None:
    """The compiler to ask, or `None` when there is none."""
    if override:
        return override if os.path.isfile(override) else None
    return shutil.which(binary)


def judge_java(javac: str, path: str, workdir: str) -> tuple[str, str]:
    """What the Java compiler says about `path`."""
    classes = os.path.join(workdir, "classes")
    os.makedirs(classes, exist_ok=True)
    try:
        done = subprocess.run(
            [
                javac,
                "-XDshould-stop.ifNoError=PARSE",
                "-d",
                classes,
                path,
            ],
            capture_output=True,
            timeout=COMPILE_TIMEOUT_SECONDS,
            check=False,
        )
    except (OSError, subprocess.TimeoutExpired) as error:
        return "unclassifiable", f"the compiler could not run: {error}"
    if done.returncode == 0:
        return "valid", "the compiler parsed the file"
    detail = done.stderr.decode(errors="replace").strip().splitlines()
    return "invalid", detail[0] if detail else f"the compiler exited with {done.returncode}"


def judge_kotlin(kotlinc: str, path: str, workdir: str) -> tuple[str, str]:
    """What the Kotlin compiler says about `path`."""
    classes = os.path.join(workdir, "classes")
    os.makedirs(classes, exist_ok=True)
    try:
        done = subprocess.run(
            [
                kotlinc,
                "-Xrender-internal-diagnostic-names",
                "-Xmulti-platform",
                "-d",
                classes,
                path,
            ],
            capture_output=True,
            timeout=COMPILE_TIMEOUT_SECONDS,
            check=False,
        )
    except (OSError, subprocess.TimeoutExpired) as error:
        return "unclassifiable", f"the compiler could not run: {error}"
    errors = done.stderr.decode(errors="replace")
    diagnostics = [line for line in errors.splitlines() if "error:" in line]
    syntax = [line for line in diagnostics if KOTLIN_SYNTAX_MARKER in line]
    if syntax:
        return "invalid", syntax[0].strip()
    if done.returncode == 0 or diagnostics:
        return "valid", "the compiler parsed the file"
    return "unclassifiable", f"the compiler said nothing: {errors.strip()[:200]}"


def judge(language: str, path: str, javac: str | None, kotlinc: str | None) -> tuple[str, str]:
    """What the compiler of `language` says about `path`."""
    if not os.path.isfile(path):
        return "unclassifiable", "the file is not there"
    with tempfile.TemporaryDirectory(prefix="judge-syntax-gaps-") as workdir:
        if language == "Java":
            if javac is None:
                return "unclassifiable", "no `javac` on PATH"
            return judge_java(javac, path, workdir)
        if language == "Kotlin":
            if kotlinc is None:
                return "unclassifiable", "no `kotlinc` on PATH"
            return judge_kotlin(kotlinc, path, workdir)
    return "unclassifiable", f"no compiler for {language}"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--faults", required=True, help="the TSV `syntax_gaps.py --faults` wrote")
    parser.add_argument("--rates", required=True, help="the JSON `syntax_gaps.py --json` wrote")
    parser.add_argument("--javac", help="the `javac` to ask, instead of the one on PATH")
    parser.add_argument("--kotlinc", help="the `kotlinc` to ask, instead of the one on PATH")
    parser.add_argument("--classified", help="write the judgement of every faulty file to this TSV")
    parser.add_argument("--json", action="store_true", help="print the table as JSON")
    args = parser.parse_args()

    with open(args.rates) as source:
        rates = json.load(source)
    with open(args.faults) as source:
        faults = [line.rstrip("\n").split("\t") for line in source if line.strip()]

    javac = compiler("javac", args.javac)
    kotlinc = compiler("kotlinc", args.kotlinc)

    counts: dict[tuple[str, str], collections.Counter] = {}
    classified = []
    for corpus, language, path, where, detail in faults:
        verdict, reason = judge(language, path, javac, kotlinc)
        row = counts.setdefault((corpus, language), collections.Counter())
        row["faults"] += 1
        row[verdict] += 1
        classified.append((corpus, language, verdict, path, where, reason))

    rows = []
    for entry in rates:
        key = (entry["corpus"], entry["language"])
        row = counts.get(key, collections.Counter())
        faults_of_corpus = row["faults"]
        false_gaps = row["valid"]
        rows.append(
            {
                "corpus": entry["corpus"],
                "language": entry["language"],
                "files_read": entry["files"],
                "faults": faults_of_corpus,
                "false_gaps": false_gaps,
                "invalid": row["invalid"],
                "unclassifiable": row["unclassifiable"],
                "false_gap_rate_of_faults_pct": round(
                    100.0 * false_gaps / faults_of_corpus, 3
                )
                if faults_of_corpus
                else 0.0,
                "false_gap_rate_of_files_pct": round(
                    100.0 * false_gaps / entry["files"], 3
                )
                if entry["files"]
                else 0.0,
            }
        )

    if args.json:
        print(json.dumps(rows, indent=2))
    else:
        print(
            f"{'corpus':<14}{'language':<9}{'read':>7}{'faults':>8}{'false':>7}"
            f"{'invalid':>9}{'unclass':>9}{'of faults%':>12}{'of files%':>11}"
        )
        for row in rows:
            print(
                f"{row['corpus']:<14}{row['language']:<9}{row['files_read']:>7}"
                f"{row['faults']:>8}{row['false_gaps']:>7}{row['invalid']:>9}"
                f"{row['unclassifiable']:>9}{row['false_gap_rate_of_faults_pct']:>12}"
                f"{row['false_gap_rate_of_files_pct']:>11}"
            )

    if args.classified:
        with open(args.classified, "w") as out:
            for corpus, language, verdict, path, where, reason in classified:
                out.write("\t".join([corpus, language, verdict, path, where, reason]) + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
