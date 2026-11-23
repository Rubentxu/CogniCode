#!/usr/bin/env python3
"""Context pack against the tools an agent uses today, on one real tree.

The question: to find the symbols that answer a request, what does `pack` cost
and what does it return, next to `smart_search` (ranked symbols) and
`codebase_map` (a map of the project)?

The corpus is frozen. Every case names the tree, the revision the tree was
read at, the kind of task, the symbols the answer has to carry and the test
that confirms them on the ground; a negative case is one whose correct answer
is that the tree holds nothing about the request. The revision is checked
before anything is measured: a corpus that does not apply to the checkout it
runs on is not scored, it is reported.

What is measured, per arm and per case, over several MCP sessions:

  relevance   `name_hit`: an expected symbol is among the first K returned.
              `file_precision`: the share of the first K returned that sit in
              a file the case expects. K is the same for every arm.
  retrieval   `recall_at_5`, `recall_at_10`: the share of the expected symbols
              the arm delivered among its first five and ten. `mrr`: the
              inverse of the rank of the first expected symbol, zero when the
              arm delivered none.
  evidence    the fields the answer carries for the symbol it found, and the
              calls an agent still has to make to locate it when the answer
              only names it.
  latency     wall time of one `tools/call` on a warm session (the graph the
              server holds is already built), and the time of the first call
              of a session, reported apart.
  cost        UTF-8 bytes of the text an agent reads (`content[0].text`), of the
              structured answer, and of the calls that follow. Bytes are an
              upper bound of tokens for the tokenizers in use; they are
              not tokens, and nothing here converts one into the other.
  verdict     every answer is classified: the call failed, the answer found
              nothing and the coverage says that is a fact, the answer found
              nothing and the coverage says that is not a fact, or the answer
              was wrong.

Disciplines the numbers obey:
  - One shared host: the report records the load average before and after and
    the cores, and says so. Percentiles are nearest-rank; with fewer than 20
    samples the p90 is close to the maximum, and the report says how many
    samples it has.
  - A call that fails is counted as a failure next to the times and is never
    folded into a number.
  - Nothing is estimated: a field the answer does not carry is `false`.
  - The server binary is whatever `--server` points at. A debug build is far
    slower than a release one; the comparison is valid inside one binary only.
  - A saving is only accepted when the quality is equivalent and the errors
    are stable. The report shows the quality next to the cost and says which
    of the two moved.
"""

from __future__ import annotations

import argparse
import json
import math
import os
import platform
import re
import subprocess
import sys
import time
from pathlib import Path

K = 10
DEFAULT_WORKSPACE = "crates/cognicode-core/src/application"
DEFAULT_CORPUS = "crates/cognicode-core/testdata/pack_eval/corpus.json"

# Ground truth, written by hand from the declarations of the tree: what a
# person looking for this would expect to land on. `names` are declared symbol
# names, `files` the files that declare them. A phrase in words that never
# appears in an identifier is a "natural" case: it is where a name-weight ranker
# is expected to be weakest, and it is in the set on purpose.
CASES = [
    {"id": "single-flight", "style": "identifier", "query": "single flight",
     "names": ["SingleFlight"], "files": ["application/single_flight.rs"]},
    {"id": "file-facts-cache", "style": "identifier", "query": "file facts cache",
     "names": ["FileFactsCache"], "files": ["services/file_facts_cache.rs"]},
    {"id": "workspace-session", "style": "identifier", "query": "workspace session",
     "names": ["WorkspaceSession"], "files": ["application/workspace_session.rs"]},
    {"id": "hot-paths", "style": "identifier", "query": "hot paths",
     "names": ["hot_paths"], "files": ["services/graph_queries.rs"]},
    {"id": "usage-search", "style": "identifier", "query": "usage search",
     "names": ["UsageSearch"], "files": ["services/usage_search.rs"]},
    {"id": "context-compressor", "style": "identifier", "query": "context compressor",
     "names": ["ContextCompressorService"], "files": ["services/context_compressor.rs"]},
    {"id": "dedupe-work", "style": "natural", "query": "run identical concurrent work only once",
     "names": ["SingleFlight"], "files": ["application/single_flight.rs"]},
    {"id": "facts-per-file", "style": "natural", "query": "remember what was extracted from each source file",
     "names": ["FileFactsCache"], "files": ["services/file_facts_cache.rs"]},
    {"id": "most-called", "style": "natural", "query": "which symbols are called by the most others",
     "names": ["hot_paths"], "files": ["services/graph_queries.rs"]},
]

# `smart_search_ident` is `smart_search` asked the way an agent that knows the
# repo writes an identifier: the words of the query joined with underscores,
# which is also how `pack` hands the intent to the ranker.
EVIDENCE_FIELDS = {
    "line": ("line", "start_line"),
    "range": ("range",),
    "signature": ("signature",),
    "file_digest": ("source_digest",),
    "reason": ("reason",),
    "unambiguous_id": ("id",),
}

# The arms of the comparison, in the order the report prints them. Each one is
# a surface of the server, not an algorithm of this file.
ARMS = ("lexical", "lexical_ident", "idf", "codebase_map", "ppr", "graph_tools", "hybrid", "diff_seed")

# The kinds of task whose answer depends on the relations of the graph and not
# only on the names: a missing dependent is not a fact unless the coverage of
# the graph is complete.
RELATIONAL_TASKS = ("diagnose", "impact", "edit")

METRIC_DEFINITIONS = {
    "recall_at_5": "share of the expected symbols the arm delivered among its first five",
    "recall_at_10": "share of the expected symbols the arm delivered among its first ten",
    "mrr": "inverse of the rank of the first expected symbol the arm delivered, zero when it delivered none",
    "presence": "share of the positive cases where the arm delivered at least one expected symbol",
    "relevance_per_kbyte": "expected symbols delivered per 1000 bytes the agent reads",
    "bytes_per_relevant_symbol": "bytes the agent reads per expected symbol delivered",
    "extra_calls": "calls the agent still has to make to locate a symbol the arm only named",
    "latency_ms": "wall time of the call of the arm, on a warm session",
    "end_to_end_bytes": "bytes the agent reads for the case: the answer and the calls that follow it",
    "abstention_ratio": "share of the positive cases where the arm delivered nothing",
    "abstention_correct": "share of the negative cases where the arm delivered nothing, which is the right answer",
    "false_positive_ratio": "share of the negative cases where the arm delivered something anyway",
}


# ---- pure core -------------------------------------------------------------


def percentile(samples: list[float], q: float) -> float | None:
    """Nearest-rank percentile; `None` when there is nothing to rank."""
    if not samples:
        return None
    ordered = sorted(samples)
    rank = max(1, math.ceil(q / 100 * len(ordered)))
    return ordered[min(rank, len(ordered)) - 1]


def spread(samples: list[float]) -> dict:
    """The median and how noisy it is: the p10-p90 band relative to the p50."""
    p50 = percentile(samples, 50)
    if p50 is None:
        return {"n": 0}
    p10, p90 = percentile(samples, 10), percentile(samples, 90)
    return {
        "n": len(samples),
        "p50": round(p50, 2),
        "p95": round(percentile(samples, 95), 2) if samples else None,
        "p10": round(p10, 2),
        "p90": round(p90, 2),
        "min": round(min(samples), 2),
        "max": round(max(samples), 2),
        "noise": round((p90 - p10) / p50, 3) if p50 else None,
    }


def evidence_of(item: dict | None) -> dict:
    """Which evidence fields one returned symbol carries."""
    item = item or {}
    return {name: any(key in item for key in keys) for name, keys in EVIDENCE_FIELDS.items()}


# ---- the corpus ------------------------------------------------------------


def builtin_corpus() -> dict:
    """The corpus that was written by hand inside this file, in the shape the
    frozen corpus has, so that both travel through the same code."""
    cases = []
    for case in CASES:
        cases.append({
            "id": case["id"],
            "tree": "builtin",
            "task_type": "locate",
            "mode": "diagnose",
            "query": case["query"],
            "negative": False,
            "style": case["style"],
            "ground_truth": {
                "symbols": [
                    {"name": name, "file": file.split("/", 1)[-1], "lines": []}
                    for name in case["names"] for file in case["files"]
                ],
                "required": case["names"],
            },
            "tests": [],
            "note": "",
        })
    return {
        "corpus_version": "builtin/v1",
        "base_revision": None,
        "repo": ".",
        "trees": [{"id": "builtin", "path": DEFAULT_WORKSPACE, "label": "the application layer"}],
        "cases": cases,
    }


def load_corpus(path: str | None) -> dict:
    """The frozen corpus of the file, or the one written by hand here."""
    if not path:
        return builtin_corpus()
    document = json.loads(Path(path).read_text(encoding="utf-8"))
    for key in ("trees", "cases"):
        if key not in document:
            raise ValueError(f"the corpus {path} has no {key}")
    return document


def git(repo: str, *arguments: str) -> tuple[int, str, str]:
    """One git command: its code, its stdout and its stderr."""
    finished = subprocess.run(
        ["git", "-C", repo, *arguments],
        capture_output=True, text=True, timeout=120,
    )
    return finished.returncode, finished.stdout.strip(), finished.stderr.strip()


def verify_freeze(repo: str, corpus: dict) -> dict:
    """Whether the corpus applies to the checkout it is about to be measured on.

    The corpus names the revision it was written at. The revision is compared
    with the HEAD of the checkout and every tree is compared with the index:
    a corpus that does not describe the tree it would be measured on is
    reported, not scored.
    """
    base = corpus.get("base_revision")
    verdict: dict = {"base_revision": base, "problems": []}
    if not base:
        verdict["problems"].append("the corpus names no revision")
        verdict["applies"] = False
        return verdict
    code, head, error = git(repo, "rev-parse", "HEAD")
    if code != 0:
        verdict["problems"].append(f"the checkout has no HEAD: {error}")
        verdict["applies"] = False
        return verdict
    verdict["head"] = head
    if head != base:
        verdict["problems"].append(
            f"the checkout is at {head} and the corpus was written at {base}"
        )
    code, _, error = git(repo, "rev-parse", f"{base}^{{commit}}")
    if code != 0:
        verdict["problems"].append(f"the revision {base} is not in this repository: {error}")
    trees = []
    for tree in corpus["trees"]:
        path = tree["path"]
        code, listing, error = git(repo, "ls-files", "--", path)
        files = len([line for line in listing.splitlines() if line]) if code == 0 else 0
        code, dirty, _ = git(repo, "status", "--porcelain", "--", path)
        entry = {
            "id": tree["id"],
            "path": path,
            "tracked_files": files,
            "dirty": bool(dirty.strip()),
        }
        if code != 0:
            entry["error"] = error
        trees.append(entry)
        if entry["dirty"]:
            verdict["problems"].append(f"the tree {path} has changes that are not committed")
    verdict["trees"] = trees
    verdict["applies"] = not verdict["problems"]
    return verdict


# ---- effects: one MCP session over stdio -----------------------------------


class Session:
    def __init__(self, server: str, workspace: str):
        self.proc = subprocess.Popen(
            [server, "--cwd", workspace, "--profile", "full"],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
            text=True, bufsize=1,
        )
        self.next_id = 1
        self._rpc("initialize", {
            "protocolVersion": "2025-03-26", "capabilities": {},
            "clientInfo": {"name": "context-pack-ab", "version": "1"},
        })
        self._send({"jsonrpc": "2.0", "method": "notifications/initialized"})

    def _send(self, message: dict) -> None:
        self.proc.stdin.write(json.dumps(message) + "\n")
        self.proc.stdin.flush()

    def _rpc(self, method: str, params: dict) -> dict:
        ident = self.next_id
        self.next_id += 1
        self._send({"jsonrpc": "2.0", "id": ident, "method": method, "params": params})
        while True:
            line = self.proc.stdout.readline()
            if not line:
                raise RuntimeError("the server closed the session")
            message = json.loads(line)
            if message.get("id") == ident:
                return message

    def call(self, tool: str, arguments: dict) -> dict:
        """One tool call: its wall time, the text and structure it answered, and
        the links its envelope offers."""
        started = time.perf_counter()
        reply = self._rpc("tools/call", {"name": tool, "arguments": arguments})
        elapsed_ms = (time.perf_counter() - started) * 1000
        result = reply.get("result") or {}
        failed = "error" in reply or result.get("isError") is True
        content = result.get("content") or [{}]
        text = content[0].get("text", "")
        structured = result.get("structuredContent")
        return {
            "ms": elapsed_ms,
            "failed": failed,
            "text": text,
            "text_bytes": len(text.encode()),
            "structured_bytes": len(json.dumps(structured).encode()) if structured else 0,
            "answer": parsed(text),
            "links": (structured or {}).get("_links") or [],
        }

    def close(self) -> None:
        self.proc.kill()
        self.proc.wait()


def identifier_of(query: str) -> str:
    """The words of a query as one snake_case identifier."""
    return "_".join(re.findall(r"[A-Za-z0-9]+", query.lower()))


def parsed(text: str) -> dict:
    try:
        value = json.loads(text)
    except ValueError:
        return {}
    return value if isinstance(value, dict) else {}


def relative_to(path: str, root: str) -> str:
    """The path of a symbol as the tree names it, whatever the server said."""
    if not path:
        return ""
    text = str(path).replace("\\", "/")
    root = str(root).replace("\\", "/").rstrip("/")
    if root and text.startswith(root + "/"):
        return text[len(root) + 1:]
    return text


# ---- the arms --------------------------------------------------------------


def answer_of(reply: dict) -> dict:
    return reply.get("answer") or {}


def names_in_order(items: list[dict], root: str) -> list[str]:
    """The names of the items, in the order the answer lists them."""
    return [str(item.get("name", "")) for item in items if item.get("name")]


def identifiers_in_prose(text: str) -> list[str]:
    """The identifiers a prose answer names, in the order it names them."""
    return re.findall(r"\b[A-Za-z_][A-Za-z0-9_]{2,}\b", text)


def arm_lexical(session: Session, case: dict, root: str, identifier: bool = False) -> dict:
    """The composite search of the server, asked the way a request is written
    or the way an agent that knows the repo writes an identifier."""
    query = identifier_of(case["query"]) if identifier else case["query"]
    reply = session.call("smart_search", {"query": query, "limit": K})
    answer = answer_of(reply)
    items = answer.get("results") or []
    ranked = names_in_order(items, root)
    located = any(item.get("file") for item in items)
    return {
        "arm": "lexical_ident" if identifier else "lexical",
        "tool": "smart_search",
        "arguments": {"query": query, "limit": K},
        "ms": reply["ms"],
        "failed": reply["failed"],
        "bytes": reply["text_bytes"],
        "ranked": ranked,
        "located": located,
        "abstained": not ranked,
        "coverage": {
            "partial": bool(answer.get("partial")),
            "degraded_sources": list(answer.get("degraded_sources") or []),
            "status": "complete" if not answer.get("partial") else "partial",
        },
        "evidence": evidence_of(items[0] if items else None),
        "items": items[:K],
    }


def arm_idf(session: Session, case: dict, root: str) -> dict:
    """The pure lexical ranker of the graph: the names, weighted by how rare
    they are. It takes a name, not a request, so it is asked the identifier."""
    query = identifier_of(case["query"])
    reply = session.call("graph_search_idf", {"query": query, "max_results": K})
    answer = answer_of(reply)
    items = answer.get("results") or []
    ranked = names_in_order(items, root)
    return {
        "arm": "idf",
        "tool": "graph_search_idf",
        "arguments": {"query": query, "max_results": K},
        "ms": reply["ms"],
        "failed": reply["failed"],
        "bytes": reply["text_bytes"],
        "ranked": ranked,
        "located": any(item.get("file") for item in items),
        "abstained": not ranked,
        "coverage": {"status": "complete", "partial": False, "degraded_sources": []},
        "evidence": evidence_of(items[0] if items else None),
        "items": items[:K],
    }


def arm_codebase_map(session: Session, case: dict, root: str) -> dict:
    """The map of the project the server holds: prose that names symbols, in
    the order it names them. It has no file for what it names."""
    reply = session.call("codebase_map", {"format": "compact"})
    answer = answer_of(reply)
    prose = str(answer.get("map") or "")
    # The map prints the root of the project in prose. The path of the machine
    # is not a symbol of the project, so it is taken out of the prose before
    # the identifiers are read out of it.
    prose = prose.replace(str(Path.home()), "").replace(root, "")
    ranked = identifiers_in_prose(prose)
    hot = [item.get("name") for item in (answer.get("hot_symbols") or []) if item.get("name")]
    coverage = answer.get("coverage") or {}
    return {
        "arm": "codebase_map",
        "tool": "codebase_map",
        "arguments": {"format": "compact"},
        "ms": reply["ms"],
        "failed": reply["failed"],
        "bytes": reply["text_bytes"],
        "ranked": ranked,
        "located": False,
        "abstained": not ranked,
        "coverage": {
            "status": str(coverage.get("status", "unknown")),
            "partial": coverage.get("status") != "complete",
            "degraded_sources": [],
            "pending_references_total": coverage.get("pending_references_total"),
            "skipped_files_total": coverage.get("skipped_files_total"),
            "rejected_relations_total": coverage.get("rejected_relations_total"),
        },
        "evidence": evidence_of(None),
        "items": [{"name": name} for name in hot],
        "token_estimate": answer.get("token_estimate"),
    }


def arm_ppr(session: Session, case: dict, root: str) -> dict:
    """The importance of the symbols of the graph: a PageRank over the call
    graph. It does not read the request, so it is the floor of what the graph
    alone believes."""
    reply = session.call("graph_pagerank", {})
    answer = answer_of(reply)
    scores = answer.get("scores") or []
    ordered = sorted(scores, key=lambda pair: pair[1] if len(pair) > 1 else 0, reverse=True)
    ranked = []
    for pair in ordered:
        identifier = str(pair[0]) if pair else ""
        name = identifier.rsplit(":", 2)[0].rsplit(":", 1)[-1]
        if name:
            ranked.append(name)
    return {
        "arm": "ppr",
        "tool": "graph_pagerank",
        "arguments": {},
        "ms": reply["ms"],
        "failed": reply["failed"],
        "bytes": reply["text_bytes"],
        "ranked": ranked[:K],
        "located": True,
        "abstained": not ranked,
        "coverage": {"status": "complete", "partial": False, "degraded_sources": []},
        "evidence": evidence_of(None),
        "items": [],
        "symbol_count": answer.get("symbol_count"),
    }


def arm_graph_tools(session: Session, case: dict, root: str) -> dict:
    """The graph tools an agent uses today to navigate: the usages of the
    symbol the request names. It is the honest baseline of a relational task:
    a ranker that only reads names cannot answer one.

    The answer publishes places, not names, so the expected symbol is
    recognised by the range it declares: a usage inside the range of an
    expected symbol is that symbol.
    """
    anchor = case.get("anchor")
    if not anchor:
        return {}
    reply = session.call("find_usages", {"symbol_name": anchor})
    answer = answer_of(reply)
    usages = answer.get("usages") or []
    ranked = []
    for usage in usages:
        location = f"{relative_to(usage.get('file', ''), root)}:{usage.get('line')}"
        matched = ""
        for symbol in case["ground_truth"].get("symbols", []):
            start, end = (symbol.get("lines") or [0, 0])[:2] or (0, 0)
            if not start:
                continue
            if symbol["file"] == location.rsplit(":", 1)[0] and start <= int(usage.get("line") or 0) <= end:
                matched = symbol["name"]
                break
        ranked.append(matched or f"usage@{location}")
    return {
        "arm": "graph_tools",
        "tool": "find_usages",
        "arguments": {"symbol_name": anchor},
        "ms": reply["ms"],
        "failed": reply["failed"],
        "bytes": reply["text_bytes"],
        "ranked": ranked,
        "located": True,
        "abstained": not ranked,
        "coverage": {"status": "complete", "partial": False, "degraded_sources": []},
        "evidence": evidence_of(None),
        "items": [],
        "total": answer.get("total"),
    }


def arm_hybrid(session: Session, case: dict, root: str, max_tokens: int) -> dict:
    """The pack: the policy of the mode, the walk of the graph and the budget.

    The symbol the request names is the anchor of the pack; the request in
    words is the intent that seeds the walk.
    """
    arguments = {"intent": case["query"], "max_tokens": max_tokens}
    if case.get("anchor"):
        arguments["symbols"] = [case["anchor"]]
    if case.get("mode"):
        arguments["mode"] = case["mode"]
    reply = session.call("pack", arguments)
    answer = answer_of(reply)
    items = answer.get("items") or []
    ranked = names_in_order(items, root)
    coverage = answer.get("coverage") or {}
    snapshot = answer.get("snapshot") or {}
    budget = answer.get("budget") or {}
    used = budget.get("used") or {}
    return {
        "arm": "hybrid",
        "tool": "pack",
        "arguments": arguments,
        "ms": reply["ms"],
        "failed": reply["failed"],
        "bytes": reply["text_bytes"],
        "ranked": ranked,
        "located": any(item.get("file") for item in items),
        "abstained": not ranked,
        "coverage": {
            "status": str(coverage.get("status", "unknown")),
            "partial": coverage.get("status") != "complete",
            "degraded_sources": [],
            "pending_references_total": coverage.get("pending_references_total"),
            "skipped_files_total": coverage.get("skipped_files_total"),
            "rejected_relations_total": coverage.get("rejected_relations_total"),
        },
        "snapshot": {"digest": snapshot.get("digest"), "files": snapshot.get("files")},
        "budget": {
            "limit": budget.get("limit"),
            "used": used,
            "scope": budget.get("scope"),
            "verified": budget.get("verified"),
        },
        "summary": answer.get("summary"),
        "status": answer.get("status"),
        "semantic_coverage": answer.get("semantic_coverage"),
        "unresolved": list(answer.get("unresolved") or []),
        "omitted": answer.get("omitted"),
        "evidence": evidence_of(items[0] if items else None),
        "items": items[:K],
    }


def arm_diff_seed(session: Session, case: dict, root: str, max_tokens: int) -> dict:
    """The pack seeded by a change of the repository. The seed is the change
    itself, so this arm answers a different question than the others: it is
    measured on the cases that declare a change."""
    arguments = {"max_tokens": max_tokens}
    arguments.update(case.get("change") or {})
    reply = session.call("pack", arguments)
    answer = answer_of(reply)
    items = answer.get("items") or []
    ranked = names_in_order(items, root)
    coverage = answer.get("coverage") or {}
    change = answer.get("change") or {}
    return {
        "arm": "diff_seed",
        "tool": "pack",
        "arguments": arguments,
        "ms": reply["ms"],
        "failed": reply["failed"],
        "bytes": reply["text_bytes"],
        "ranked": ranked,
        "located": any(item.get("file") for item in items),
        "abstained": not ranked,
        "coverage": {
            "status": str(coverage.get("status", "unknown")),
            "partial": coverage.get("status") != "complete",
            "degraded_sources": [],
            "pending_references_total": coverage.get("pending_references_total"),
        },
        "change": {
            "base": change.get("base"),
            "head": change.get("head"),
            "files": len(change.get("files") or []),
            "summary": change.get("summary"),
        },
        "evidence": evidence_of(items[0] if items else None),
        "items": items[:K],
    }


# ---- the scoring of one case ----------------------------------------------


def expected_names(case: dict) -> list[str]:
    names = []
    for symbol in case["ground_truth"].get("symbols", []):
        if symbol["name"] not in names:
            names.append(symbol["name"])
    return names


def ranks_of(ranked: list[str], expected: list[str]) -> dict[str, int]:
    """The rank of every expected symbol the arm delivered, one-based."""
    ranks = {}
    for name in expected:
        if name in ranked:
            ranks[name] = ranked.index(name) + 1
    return ranks


def recall(ranks: dict[str, int], expected: list[str], k: int) -> float | None:
    if not expected:
        return None
    return round(sum(1 for rank in ranks.values() if rank <= k) / len(expected), 3)


def mrr(ranks: dict[str, int]) -> float | None:
    if not ranks:
        return 0.0
    return round(1 / min(ranks.values()), 3)


def coverage_is_enough(arm: dict, case: dict) -> bool:
    """Whether the coverage of the answer is enough for the question.

    A name is found or not found in a tree the snapshot hashed: that is a fact
    when the snapshot holds the tree. A dependent is found or not found in a
    graph with holes: that is a fact only when the coverage is complete.
    """
    coverage = arm.get("coverage") or {}
    if coverage.get("status") == "complete" and not coverage.get("partial"):
        return True
    if case.get("task_type") in RELATIONAL_TASKS:
        return False
    snapshot = arm.get("snapshot") or {}
    return bool(snapshot.get("files"))


def classify(arm: dict, case: dict, ranks: dict[str, int]) -> str:
    """What the answer of the arm means for this case."""
    if arm["failed"]:
        return "search_failure"
    if not coverage_is_enough(arm, case):
        return "unknown_coverage"
    if arm["abstained"]:
        return "abstained_correct" if case.get("negative") else "missed"
    if case.get("negative"):
        return "false_positive"
    if not ranks:
        return "not_found"
    if len(ranks) < len(expected_names(case)):
        return "partly_found"
    return "found"


def follow_up(session: Session, arm: dict, case: dict) -> dict:
    """The calls an agent still has to make after the arm answered.

    The rule is one rule for every arm: a symbol the answer only names, with
    no place where it lives, needs one more call to be located.
    """
    expected = expected_names(case)
    hit = [name for name in expected if name in (arm.get("ranked") or [])]
    if not hit or arm.get("located"):
        return {"calls": 0, "bytes": 0}
    reply = session.call("query_symbol_index", {"symbol_name": hit[0]})
    return {"calls": 1, "bytes": reply["text_bytes"], "failed": reply["failed"]}


def measure_case(session: Session, case: dict, root: str, max_tokens: int,
                 arms: tuple[str, ...]) -> dict:
    """One round of one case over one session."""
    record: dict = {}
    for arm in arms:
        if arm == "lexical":
            measured = arm_lexical(session, case, root)
        elif arm == "lexical_ident":
            measured = arm_lexical(session, case, root, identifier=True)
        elif arm == "idf":
            measured = arm_idf(session, case, root)
        elif arm == "codebase_map":
            measured = arm_codebase_map(session, case, root)
        elif arm == "ppr":
            measured = arm_ppr(session, case, root)
        elif arm == "graph_tools":
            measured = arm_graph_tools(session, case, root)
            if not measured:
                continue
        elif arm == "hybrid":
            measured = arm_hybrid(session, case, root, max_tokens)
        elif arm == "diff_seed":
            if not case.get("change"):
                continue
            measured = arm_diff_seed(session, case, root, max_tokens)
        else:
            continue
        expected = expected_names(case)
        ranks = ranks_of(measured["ranked"], expected)
        extra = follow_up(session, measured, case)
        measured["hit_ranks"] = ranks
        measured["recall_at_5"] = recall(ranks, expected, 5)
        measured["recall_at_10"] = recall(ranks, expected, 10)
        measured["mrr"] = mrr(ranks) if expected else None
        measured["hits"] = len(ranks)
        measured["expected"] = len(expected)
        measured["extra_calls"] = extra["calls"]
        measured["extra_bytes"] = extra["bytes"]
        measured["end_to_end_bytes"] = measured["bytes"] + extra["bytes"]
        measured["verdict"] = classify(measured, case, ranks)
        measured["ranked"] = measured["ranked"][:K]
        measured.pop("items", None)
        record[arm] = measured
    return record


def warm_up(session: Session) -> dict:
    """The first call of a session builds the graph and the statistics of the
    ranking; it is reported apart and it is not a measurement.

    The composite search is what builds the graph, and the ranker of the
    identifiers is what builds the statistics. The first call of the
    composite degrades its idf sub-handler while the statistics are being
    built, so the warm-up is two calls: the composite, and then the ranker.
    """
    started = time.perf_counter()
    composite = session.call("smart_search", {"query": "index", "limit": 1})
    ranker = session.call("graph_search_idf", {"query": "index", "max_results": 1})
    return {
        "ms": (time.perf_counter() - started) * 1000,
        "failed": composite["failed"] or ranker["failed"],
        "composite_degraded": list((composite.get("answer") or {}).get("degraded_sources") or []),
    }


def measure_session(server: str, tree: dict, cases: list[dict], rounds: int,
                    max_tokens: int, arms: tuple[str, ...]) -> dict:
    root = str(tree["root"])
    session = Session(server, root)
    try:
        warm = warm_up(session)
        rounds_data = []
        for _ in range(rounds):
            rounds_data.append({
                case["id"]: measure_case(session, case, root, max_tokens, arms)
                for case in cases
            })
        return {"tree": tree["id"], "warm_up_ms": warm["ms"], "rounds": rounds_data}
    finally:
        session.close()


# ---- the report ------------------------------------------------------------


def aggregate(pairs: list[tuple[str, dict]], arm: str) -> dict:
    """The numbers of one arm over every case and every round."""
    runs = [record[arm] for _, record in pairs if arm in record]
    if not runs:
        return {"samples": 0}
    ok = [run for run in runs if not run["failed"]]
    positives = [run for run in runs if run.get("recall_at_5") is not None]
    negatives = [run for run in runs if run.get("recall_at_5") is None]
    verdicts: dict[str, int] = {}
    for run in runs:
        verdicts[run["verdict"]] = verdicts.get(run["verdict"], 0) + 1
    relevant = sum(run["hits"] for run in positives)
    bytes_read = sum(run["end_to_end_bytes"] for run in positives)
    return {
        "samples": len(runs),
        "failed_calls": len(runs) - len(ok),
        "positive_cases": len(positives),
        "negative_cases": len(negatives),
        "recall_at_5": round(sum(run["recall_at_5"] for run in positives) / len(positives), 3) if positives else None,
        "recall_at_10": round(sum(run["recall_at_10"] for run in positives) / len(positives), 3) if positives else None,
        "mrr": round(sum(run["mrr"] for run in positives) / len(positives), 3) if positives else None,
        "presence": round(
            sum(1 for run in positives if run["hits"]) / len(positives), 3) if positives else None,
        "relevance_per_kbyte": round(relevant * 1000 / bytes_read, 3) if bytes_read else None,
        "bytes_per_relevant_symbol": round(bytes_read / relevant, 1) if relevant else None,
        "extra_calls": round(sum(run["extra_calls"] for run in ok) / len(ok), 3) if ok else None,
        "latency_ms": spread([run["ms"] for run in ok]),
        "end_to_end_bytes": spread([run["end_to_end_bytes"] for run in ok]),
        "abstention_ratio": round(
            sum(1 for run in positives if run["abstained"]) / len(positives), 3) if positives else None,
        "abstention_correct": round(
            sum(1 for run in negatives if run["abstained"]) / len(negatives), 3) if negatives else None,
        "false_positive_ratio": round(
            sum(1 for run in negatives if not run["abstained"]) / len(negatives), 3) if negatives else None,
        "verdicts": verdicts,
    }


def saving_verdict(baseline: dict, contender: dict) -> dict:
    """Whether a saving is accepted.

    A saving is accepted only when the quality is equivalent and the errors
    are stable: a cheaper answer that finds less, or that fails more, is not
    a saving.

    Every return carries the same keys (`accepted`, `cheaper`, `reason`), so a
    report can be read without knowing which of the three cases happened: an
    arm that was not measured is not a saving, and says so in `reason`.
    """
    if not baseline.get("samples") or not contender.get("samples"):
        return {
            "accepted": False,
            "cheaper": False,
            "reason": "an arm has no measurement",
        }
    reasons = []
    baseline_quality = baseline.get("recall_at_10")
    contender_quality = contender.get("recall_at_10")
    if baseline_quality is not None and contender_quality is not None:
        if contender_quality < baseline_quality:
            reasons.append(
                f"recall@10 fell from {baseline_quality} to {contender_quality}"
            )
    if contender.get("failed_calls", 0) > baseline.get("failed_calls", 0):
        reasons.append(
            f"failed calls rose from {baseline.get('failed_calls')} to {contender.get('failed_calls')}"
        )
    if contender.get("false_positive_ratio") is not None and baseline.get("false_positive_ratio") is not None:
        if contender["false_positive_ratio"] > baseline["false_positive_ratio"]:
            reasons.append(
                f"the false positives on the negative cases rose from "
                f"{baseline['false_positive_ratio']} to {contender['false_positive_ratio']}"
            )
    baseline_cost = baseline.get("end_to_end_bytes", {}).get("p50")
    contender_cost = contender.get("end_to_end_bytes", {}).get("p50")
    cheaper = (
        baseline_cost is not None and contender_cost is not None and contender_cost < baseline_cost
    )
    if reasons:
        return {
            "accepted": False,
            "cheaper": cheaper,
            "reason": "; ".join(reasons),
        }
    return {
        "accepted": bool(cheaper),
        "cheaper": cheaper,
        "reason": "the quality is equivalent and the errors are stable" if cheaper
        else "the quality is equivalent and the errors are stable, and the cost did not fall",
    }


def summarise(sessions: list[dict], arms: tuple[str, ...], corpus: dict) -> dict:
    """The numbers of every arm, over every case and every round."""
    rounds = [row for session in sessions for row in session["rounds"]]
    report: dict = {
        "samples_per_case": len(rounds),
        "cases": {},
        "arms": {},
        "styles": {},
        "metric_definitions": METRIC_DEFINITIONS,
    }
    styles = {case["id"]: case.get("style", "identifier") for case in corpus["cases"]}
    case_ids = []
    for session in sessions:
        for row in session["rounds"]:
            for case_id in row:
                if case_id not in case_ids:
                    case_ids.append(case_id)
    for case_id in case_ids:
        per_case = {}
        for arm in arms:
            runs = [row[case_id][arm] for row in rounds if case_id in row and arm in row[case_id]]
            if not runs:
                continue
            ok = [run for run in runs if not run["failed"]]
            per_case[arm] = {
                "failed_calls": len(runs) - len(ok),
                "latency_ms": spread([run["ms"] for run in ok]),
                "end_to_end_bytes": spread([run["end_to_end_bytes"] for run in ok]),
                "recall_at_5": runs[0]["recall_at_5"],
                "recall_at_10": runs[0]["recall_at_10"],
                "mrr": runs[0]["mrr"],
                "hits": runs[0]["hits"],
                "expected": runs[0]["expected"],
                "extra_calls": runs[0]["extra_calls"],
                "abstained": runs[0]["abstained"],
                "verdict": runs[0]["verdict"],
                "coverage": runs[0]["coverage"],
                "hit_ranks": runs[0]["hit_ranks"],
                "ranked": runs[0].get("ranked", []),
                "evidence": runs[0].get("evidence"),
                "status": runs[0].get("status"),
                "summary": runs[0].get("summary"),
                "budget": runs[0].get("budget"),
                "snapshot": runs[0].get("snapshot"),
            }
        report["cases"][case_id] = per_case
    pairs = [(case_id, row[case_id]) for row in rounds for case_id in row]
    report["arms"] = {arm: aggregate(pairs, arm) for arm in arms}
    for style in sorted(set(styles.values())):
        selected = [pair for pair in pairs if styles.get(pair[0]) == style]
        report["styles"][style] = {arm: aggregate(selected, arm) for arm in arms}
    report["saving"] = {
        "baseline": "lexical",
        "contender": "hybrid",
        **saving_verdict(
            report["arms"].get("lexical", {}), report["arms"].get("hybrid", {})
        ),
    }
    report["first_call_ms"] = {
        "per_session": [session["warm_up_ms"] for session in sessions],
    }
    return report


def print_table(report: dict, corpus: dict) -> None:
    print(f"samples per case: {report['samples_per_case']}")
    print(f"corpus: {corpus['corpus_version']}, cases: {len(corpus['cases'])}")
    header = (
        f"{'arm':<16}{'recall@5':>10}{'recall@10':>10}{'mrr':>7}{'presence':>10}"
        f"{'rel/kB':>9}{'extra':>7}{'p50 ms':>9}{'p95 ms':>9}{'p50 B':>10}{'abst':>7}{'fp':>7}"
    )
    print(header)
    for arm, metrics in report["arms"].items():
        if not metrics.get("samples"):
            continue
        latency = metrics["latency_ms"]
        cost = metrics["end_to_end_bytes"]
        print(
            f"{arm:<16}{str(metrics.get('recall_at_5')):>10}{str(metrics.get('recall_at_10')):>10}"
            f"{str(metrics.get('mrr')):>7}{str(metrics.get('presence')):>10}"
            f"{str(metrics.get('relevance_per_kbyte')):>9}{str(metrics.get('extra_calls')):>7}"
            f"{str(latency.get('p50')):>9}{str(latency.get('p95')):>9}{str(cost.get('p50')):>10}"
            f"{str(metrics.get('abstention_ratio')):>7}{str(metrics.get('false_positive_ratio')):>7}"
        )
    print()
    print(f"{'case':<28}{'arm':<16}{'verdict':<18}{'hits':>7}{'recall@10':>10}")
    for case_id, per_case in report["cases"].items():
        for arm, metrics in per_case.items():
            print(
                f"{case_id:<28}{arm:<16}{str(metrics['verdict']):<18}"
                f"{str(metrics['hits']) + '/' + str(metrics['expected']):>7}"
                f"{str(metrics['recall_at_10']):>10}"
            )
    saving = report["saving"]
    print()
    for style, per_arm in report.get("styles", {}).items():
        print(f"--- by style: {style}")
        for arm, metrics in per_arm.items():
            if not metrics.get("samples"):
                continue
            print(
                f"    {arm:<16}recall@10={str(metrics.get('recall_at_10')):>6} "
                f"mrr={str(metrics.get('mrr')):>6} presence={str(metrics.get('presence')):>6} "
                f"n={metrics.get('positive_cases')}"
            )
    print()
    print(
        f"saving of the pack over the lexical search: accepted={saving.get('accepted')} "
        f"cheaper={saving.get('cheaper')} ({saving.get('reason')})"
    )
    for arm, metrics in report["arms"].items():
        if metrics.get("samples"):
            print(f"verdicts of {arm}: {json.dumps(metrics['verdicts'])}")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--server", required=True, help="path to the cognicode-mcp binary")
    parser.add_argument("--workspace", default=DEFAULT_WORKSPACE,
                        help="the tree to measure over (used when no corpus names one)")
    parser.add_argument("--corpus", default=DEFAULT_CORPUS,
                        help="the frozen corpus of cases; an empty string measures the built-in one")
    parser.add_argument("--repo", default=".", help="the checkout the corpus is frozen against")
    parser.add_argument("--sessions", type=int, default=2)
    parser.add_argument("--rounds", type=int, default=3)
    parser.add_argument("--max-tokens", type=int, default=2000)
    parser.add_argument("--arms", default=",".join(ARMS),
                        help="the arms of the comparison, comma separated")
    parser.add_argument("--allow-revision-mismatch", action="store_true",
                        help="measure a corpus that does not match the checkout, and say so")
    parser.add_argument("--out", help="write the full JSON report here")
    args = parser.parse_args()

    corpus = load_corpus(args.corpus or None)
    arms = tuple(name for name in args.arms.split(",") if name)
    repo = str(Path(args.repo).resolve())
    freeze = verify_freeze(repo, corpus)
    if not freeze["applies"] and not args.allow_revision_mismatch:
        print("the corpus does not apply to this checkout:", file=sys.stderr)
        for problem in freeze["problems"]:
            print(f"  {problem}", file=sys.stderr)
        return 2

    trees = []
    for tree in corpus["trees"]:
        path = str((Path(repo) / tree["path"]).resolve())
        trees.append({**tree, "root": path})

    sessions = []
    for tree in trees:
        cases = [case for case in corpus["cases"] if case["tree"] == tree["id"]]
        if not cases:
            continue
        for _ in range(args.sessions):
            sessions.append(measure_session(
                args.server, tree, cases, args.rounds, args.max_tokens, arms
            ))

    host = {
        "cores": os.cpu_count(),
        "platform": platform.platform(),
        "loadavg_before": os.getloadavg(),
        "server": args.server,
        "max_tokens": args.max_tokens,
        "k": K,
        "arms": list(arms),
        "repo": repo,
    }
    host["loadavg_after"] = os.getloadavg()
    report = {
        "host": host,
        "corpus": {
            "path": args.corpus,
            "version": corpus["corpus_version"],
            "base_revision": corpus.get("base_revision"),
            "cases": len(corpus["cases"]),
            "trees": [tree["path"] for tree in corpus["trees"]],
            "freeze": freeze,
        },
        **summarise(sessions, arms, corpus),
    }
    # The report is written before the table is printed: a failure while
    # printing must not throw away the measurement that was just taken.
    if args.out:
        Path(args.out).write_text(json.dumps(report, indent=2) + "\n")
    print_table(report, corpus)
    print("host:", json.dumps(host))
    return 0


if __name__ == "__main__":
    sys.exit(main())
