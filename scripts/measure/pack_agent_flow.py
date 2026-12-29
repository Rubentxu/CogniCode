#!/usr/bin/env python3
"""A real agent that answers a question about a tree, with and without the pack.

The question this answers is not "does the pack return the right symbols" but
"does an agent that has the pack reach the answer for less reading". So the
agent here is a real one: a model decides which tool to call, the tool answers
over a real MCP session, and the model decides when it has enough.

The arms are the same agent with a different surface:

  `no_pack`      the retrieval tools an agent has today: the composite
                 search, the identifier ranker, the usages, the code of a
                 symbol and the map of the project.
  `with_pack`    the same tools and the pack.
  `navigate`     the same tools as `no_pack`, with the protocol of an active
                 navigation: look, inspect, navigate, compare, stop.
  `pack_static`  the pack and the search, and the instruction to answer from
                 what the pack carries.

What is measured, per arm and per case:

  success       the answer names the symbol the corpus says the answer has to
                carry. The corpus is the truth on the ground; the model never
                sees it.
  cost          the calls the agent made and the bytes it read, and the calls
                and the bytes it had spent at the moment it reached the
                symbol (the cost to success).
  discards      the expected symbols the agent saw and left behind: it read
                a result that named them and did not carry them into the
                answer.

Disciplines the numbers obey:
  - The prompts of the session are never written to disk. What is written is
    the trace of the calls (tool, bytes, wall time) and the redacted answer.
  - Everything written is redacted: the root of the tree and the home of the
    user become `<repo>` and `<home>`, so no private path reaches the report.
  - The model is named in the report, and so is how it was called.
  - The comparison is inside one model, one binary, one tree and one revision.

CIB-01 (`--cib01`) adds two arms over the same runner, and a receipt of the
four runs (two questions x two arms):

  `A`  shell only: ripgrep search, git grep, find listing and direct file
       reading, executed in the tree root with a timeout and an output cap.
  `C`  the same shell surface plus an LSP surface (rust-analyzer definition
       and references for a named symbol in a named file) plus the CogniCode
       retrieval tools over a real MCP session. No Guard tool is offered.

Both arms share the model, the system prompt, the question template, the
call/token budget, the timeouts and the read access (the same tree root).
Every run starts clean sessions: a fresh model counter, a fresh MCP session
and a fresh LSP server when the arm carries one.

CIB-02 (`--cib02`) completes the profile ladder over the same runner and
writes a smoke receipt (2 questions x 4 profiles x 2 repetitions, in a
recorded reproducible shuffled order; declared non-confirmatory):

  `A`  shell only (as in CIB-01).
  `B`  the same shell plus the LSP surface alone (no CogniCode session).
  `C`  the CIB-01 C arm: shell + LSP + CogniCode.
  `D`  C plus a consultive read-only Guard surface: only allowlisted
       catalogue/capability/explain/preview tools reach the Guard session;
       admission and mutation tools are denied by the executor. The
       published Guard (pinned Core) and the local opt-in variant are
       separate strata, selected per smoke and never merged.

No profile offers a `ctx` or codegraph fallback tool, so the `ctx` chain
into codegraph stays unreachable in every profile, A/B included. Each
run records the tools effectively invoked (`invoked_tools`) beside the
tools offered, and each trace entry carries a coverage outcome:
`supported`, `unsupported` (not offered / denied) or `unknown` (failed /
timed out), with its reason.

CIB-04 (`--cib04`, CGH-349) runs the same profiles over the CIB-03 pilot
split (4 questions x 2 prompt replicas x 4 profiles = 32 sessions, frozen
in `cib04_preregistro.md` before any session). Its corpus carries prompts
only, so its runner verdict is `deferred_blind_scoring`: answers are
sealed first and scored afterwards, blind to arm, with the corpus scorer.
CIB-04 trace entries additionally carry `elapsed_ms` (time to first
supported evidence); legacy modes are byte-for-byte unchanged.

What a CIB-01 run records, separately and never merged into one another:

  provider usage   what the provider supplied per model call and in total:
                   input, output, cache read, cache creation and reasoning
                   tokens (reasoning is null when the provider does not
                   supply it, never an invented zero).
  tool I/O         bytes the tools returned, and an estimated token count
                   kept apart with its method named. The estimate is never
                   billing: only the provider usage above is supplied, and
                   no bytes/4 figure is ever added to it.
  latency          per model call, per tool call (grouped by kind: shell,
                   lsp, cogni), session setup, and total wall time.
  evaluation       fact (the required symbols are named), location (a
                   file:line citation that still points at the required
                   symbol in the pinned tree) and revision (the checkout
                   under measurement is the pinned commit). A citation to
                   the right file at a line that no longer holds the symbol
                   is `stale`, not a pass.

A run that falls (model error, timeout, exhausted budget, session failure)
keeps its record: partial trace, usage spent so far, partial answer and the
evaluator verdict over whatever answer exists. A run that cannot start at
all (provider unconfigured, server or LSP binary missing) is recorded
`NOT_RUN` with its cause, and still appears in the receipt.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import random
import re
import select
import shutil
import subprocess
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path
from typing import Callable

HERE = Path(__file__).resolve().parent

# The tools an agent has today. The pack is the only difference between the
# two arms of the comparison, and the schemas come from the server itself.
RETRIEVAL_TOOLS = (
    "smart_search",
    "graph_search_idf",
    "query_symbol_index",
    "find_usages",
    "get_symbol_code",
    "codebase_map",
)
PACK_TOOL = "pack"

ARM_TOOLS = {
    "no_pack": RETRIEVAL_TOOLS,
    "with_pack": RETRIEVAL_TOOLS + (PACK_TOOL,),
    "navigate": RETRIEVAL_TOOLS,
    "pack_static": RETRIEVAL_TOOLS + (PACK_TOOL,),
}

# ---- CIB-01 arms -------------------------------------------------------------
#
# `A` is the shell an agent has without semantic context. `C` is the same
# shell plus the LSP surface plus the CogniCode retrieval surface. No Guard
# tool name appears in either: Guard is out of this measurement by design.

SHELL_TOOL_NAMES = ("rg_search", "git_grep", "find_files", "read_file")
LSP_TOOL_NAMES = ("lsp_definition", "lsp_references")
COGNI_TOOL_NAMES = RETRIEVAL_TOOLS + (PACK_TOOL,)
CIB01_ARMS = ("A", "C")

# CIB-02 profiles over the same runner: `B` is the same shell plus the LSP
# surface alone; `D` is `C` plus a consultive, read-only Guard surface. The
# terminal (shell) is present in every profile. No profile offers a `ctx`
# or codegraph fallback tool: `ctx` chains CogniCode into codegraph, and
# that chain must stay unreachable in A/B (and everywhere here) so the
# comparison isolates the surfaces it names.
GUARD_READONLY_TOOLS = (
    "guard_next_actions",
    "guard_capabilities",
    "guard_doctor",
    "guard_explain",
    "guard_fix_preview",
    "guard_rules_list",
)
# Admission and mutation Guard tools: never offered by D, named as denied
# in every profile registry so their absence is checked, not assumed.
GUARD_DENIED_TOOLS = (
    "guard_check",
    "guard_scan",
    "guard_evolution_transition",
    "guard_evolution_advance",
    "guard_evolution_rollback",
    "guard_ledger_decision_record",
    "guard_ledger_debt_record",
    "guard_ledger_debt_resolve",
    "guard_ledger_handoff_make",
    "guard_ledger_handoff_accept",
    "guard_ledger_revalidate",
    "guard_propose_transition",
    "guard_propose_intent",
    "guard_propose_rule",
    "guard_profile_set",
)
FALLBACK_TOOL_NAMES = (
    "ctx_outline",
    "ctx_symbol",
    "ctx_usages",
    "ctx_section",
    "codegraph_explore",
    "codegraph_search",
)
PROFILES = ("A", "B", "C", "D")
ARM_TOOL_NAMES = {
    "A": SHELL_TOOL_NAMES,
    "B": SHELL_TOOL_NAMES + LSP_TOOL_NAMES,
    "C": SHELL_TOOL_NAMES + LSP_TOOL_NAMES + COGNI_TOOL_NAMES,
    "D": SHELL_TOOL_NAMES + LSP_TOOL_NAMES + COGNI_TOOL_NAMES + GUARD_READONLY_TOOLS,
}
_TOOL_UNIVERSE = (
    set(SHELL_TOOL_NAMES) | set(LSP_TOOL_NAMES) | set(COGNI_TOOL_NAMES)
    | set(GUARD_READONLY_TOOLS) | set(GUARD_DENIED_TOOLS) | set(FALLBACK_TOOL_NAMES)
)
ARM_DENIED_TOOLS = {
    arm: tuple(sorted(_TOOL_UNIVERSE - set(names)))
    for arm, names in ARM_TOOL_NAMES.items()
}

SHELL_SCHEMAS = [
    {
        "name": "rg_search",
        "description": "Search the tree with ripgrep: lines matching a pattern, with file and line number. Optional path is relative to the tree root.",
        "input_schema": {
            "type": "object",
            "properties": {
                "pattern": {"type": "string"},
                "path": {"type": "string"},
            },
            "required": ["pattern"],
        },
    },
    {
        "name": "git_grep",
        "description": "Search the tracked files with git grep -n for a pattern.",
        "input_schema": {
            "type": "object",
            "properties": {"pattern": {"type": "string"}},
            "required": ["pattern"],
        },
    },
    {
        "name": "find_files",
        "description": "List files in the tree with find; optional name glob such as '*.rs'.",
        "input_schema": {
            "type": "object",
            "properties": {
                "pattern": {"type": "string"},
                "path": {"type": "string"},
            },
        },
    },
    {
        "name": "read_file",
        "description": "Read a file of the tree directly, by path relative to the tree root, with optional 1-based line offset and line limit.",
        "input_schema": {
            "type": "object",
            "properties": {
                "path": {"type": "string"},
                "offset": {"type": "integer"},
                "limit": {"type": "integer"},
            },
            "required": ["path"],
        },
    },
]

LSP_SCHEMAS = [
    {
        "name": "lsp_definition",
        "description": "Ask the language server where a symbol is defined: give a file (relative to the tree root) that mentions the symbol and the symbol name.",
        "input_schema": {
            "type": "object",
            "properties": {
                "file": {"type": "string"},
                "symbol": {"type": "string"},
            },
            "required": ["file", "symbol"],
        },
    },
    {
        "name": "lsp_references",
        "description": "Ask the language server for the references of a symbol: give a file (relative to the tree root) that mentions the symbol and the symbol name.",
        "input_schema": {
            "type": "object",
            "properties": {
                "file": {"type": "string"},
                "symbol": {"type": "string"},
            },
            "required": ["file", "symbol"],
        },
    },
]

SYSTEM = (
    "You are an agent that answers questions about a codebase. "
    "You have tools over the project the session holds. "
    "Use them to find the truth on the ground before you answer. "
    "Name the symbols you answer with, and the file they are declared in. "
    "If the tools show that the project does not hold it, say that it does not "
    "hold it, and do not invent a symbol. "
    "Answer in a few lines."
)

# CIB-04 (CGH-349) system prompt, frozen in cib04_preregistro.md/.json before
# any pilot session: the CIB-01/02 SYSTEM without its final "Answer in a few
# lines." sentence, because the pilot questions are multi-part reading
# questions scored on atomic claims. The preregistration test pins this text
# to the preregistered string so code and preregistration cannot drift.
CIB04_SYSTEM = (
    "You are an agent that answers questions about a codebase. "
    "You have tools over the project the session holds. "
    "Use them to find the truth on the ground before you answer. "
    "Name the symbols you answer with, and the file they are declared in. "
    "If the tools show that the project does not hold it, say that it does not "
    "hold it, and do not invent a symbol."
)

NAVIGATE_PROTOCOL = (
    "Navigate actively: look for the candidates, inspect the ones that matter, "
    "navigate to what they use and what uses them, compare the candidates, and "
    "stop as soon as the question is answered. "
    "Do not read the whole file of a symbol you have not chosen."
)

PACK_STATIC_PROTOCOL = (
    "The pack is the context of the project you were given. "
    "Answer from what the pack carries, and use the other tools only if the "
    "pack does not carry what the question needs."
)


# ---- the model --------------------------------------------------------------


class ModelTimeout(RuntimeError):
    """The provider did not answer within the configured timeout."""


class ModelError(RuntimeError):
    """The provider answered with an error, or its answer could not be read."""


USAGE_KEYS = (
    "input_tokens",
    "output_tokens",
    "cache_read_input_tokens",
    "cache_creation_input_tokens",
    "reasoning_tokens",
)


def provider_usage_of(usage: dict) -> dict:
    """The usage fields a provider actually supplied, normalized by name.

    `reasoning_tokens` is None when the provider supplies none (some supply
    it as `thinking_tokens` inside `output_tokens_details`, some as an
    OpenAI-style nested detail); an absent field is never an invented zero.
    Only the names are kept: nothing else from the body reaches the report.
    """
    usage = usage or {}
    details = usage.get("output_tokens_details") or {}
    prompt_details = usage.get("prompt_tokens_details") or {}
    reasoning = usage.get("reasoning_tokens")
    if reasoning is None:
        reasoning = details.get("reasoning_tokens", details.get("thinking_tokens"))
    cache_read = usage.get("cache_read_input_tokens")
    if cache_read is None:
        cache_read = prompt_details.get("cached_tokens")
    cache_creation = usage.get("cache_creation_input_tokens")
    return {
        "input_tokens": int(usage.get("input_tokens") or usage.get("prompt_tokens") or 0),
        "output_tokens": int(usage.get("output_tokens") or usage.get("completion_tokens") or 0),
        "cache_read_input_tokens": int(cache_read or 0),
        "cache_creation_input_tokens": int(cache_creation or 0),
        "reasoning_tokens": int(reasoning) if reasoning is not None else None,
        "fields_seen": sorted(
            key for key in usage if isinstance(usage.get(key), (int, dict))
        ),
    }


class Model:
    """The configured model of the machine, called the way the runtime calls it.

    The endpoint and the model come from the configuration of the runtime; the
    credential is read at the moment of the call, is never written and never
    printed. Provider usage is accumulated exactly as supplied: per call in
    `per_call`, in total in the counters. A failed call is still recorded in
    `per_call` (with its latency and no usage), so a fallen run keeps the
    shape of what it spent.
    """

    def __init__(self, base_url: str, model: str, token: str, timeout: float = 120.0):
        self.base_url = base_url.rstrip("/")
        self.model = model
        self.token = token
        self.timeout = timeout
        self.calls = 0
        self.input_tokens = 0
        self.output_tokens = 0
        self.cache_read_input_tokens = 0
        self.cache_creation_input_tokens = 0
        self.reasoning_tokens: int | None = None
        self.usage_fields_seen: set[str] = set()
        self.per_call: list[dict] = []

    def usage_snapshot(self) -> dict:
        """The supplied usage so far, with reasoning null when never supplied."""
        return {
            "input_tokens": self.input_tokens,
            "output_tokens": self.output_tokens,
            "cache_read_input_tokens": self.cache_read_input_tokens,
            "cache_creation_input_tokens": self.cache_creation_input_tokens,
            "reasoning_tokens": self.reasoning_tokens,
            "model_calls": self.calls,
            "fields_seen": sorted(self.usage_fields_seen),
        }

    def ask(self, system: str, messages: list[dict], tools: list[dict], max_tokens: int) -> dict:
        payload = {
            "model": self.model,
            "max_tokens": max_tokens,
            "system": system,
            "messages": messages,
            "tools": tools,
        }
        request = urllib.request.Request(
            f"{self.base_url}/messages",
            data=json.dumps(payload).encode(),
            headers={
                "content-type": "application/json",
                "authorization": f"Bearer {self.token}",
                "anthropic-version": "2023-06-01",
            },
            method="POST",
        )
        started = time.perf_counter()
        try:
            with urllib.request.urlopen(request, timeout=self.timeout) as response:
                body = json.loads(response.read().decode())
        except urllib.error.HTTPError as error:
            detail = error.read().decode()[:300]
            elapsed = (time.perf_counter() - started) * 1000
            self.per_call.append({"ms": round(elapsed, 1), "usage": None,
                                  "stop_reason": None, "error": f"http {error.code}"})
            raise ModelError(f"the model answered {error.code}: {detail}") from error
        except (urllib.error.URLError, TimeoutError, OSError) as error:
            elapsed = (time.perf_counter() - started) * 1000
            self.per_call.append({"ms": round(elapsed, 1), "usage": None,
                                  "stop_reason": None, "error": f"timeout: {error}"[:200]})
            raise ModelTimeout(
                f"the model did not answer within {self.timeout}s: {error}"
            ) from error
        elapsed = (time.perf_counter() - started) * 1000
        self.calls += 1
        usage = provider_usage_of(body.get("usage") or {})
        self.input_tokens += usage["input_tokens"]
        self.output_tokens += usage["output_tokens"]
        self.cache_read_input_tokens += usage["cache_read_input_tokens"]
        self.cache_creation_input_tokens += usage["cache_creation_input_tokens"]
        if usage["reasoning_tokens"] is not None:
            self.reasoning_tokens = (self.reasoning_tokens or 0) + usage["reasoning_tokens"]
        self.usage_fields_seen.update(usage["fields_seen"])
        record = {
            "ms": round(elapsed, 1),
            "usage": {key: usage[key] for key in USAGE_KEYS},
            "stop_reason": body.get("stop_reason"),
            "error": None,
        }
        self.per_call.append(record)
        return {"answer": body, "ms": elapsed, "usage": record["usage"],
                "stop_reason": body.get("stop_reason")}


def runtime_configuration(model_name: str | None, auth_file: str | None) -> tuple[str, str, str]:
    """The endpoint, the model and the credential of the runtime."""
    home = Path(os.environ.get("MINIMAX_HOME", Path.home() / ".minimax"))
    config = home / "config.yaml"
    endpoint, model = "", ""
    if config.exists():
        import yaml  # noqa: PLC0415 - the runtime ships the dependency

        document = yaml.safe_load(config.read_text(encoding="utf-8"))
        providers = (document or {}).get("provider") or {}
        provider = providers.get("minimax") or {}
        options = provider.get("options") or {}
        endpoint = str(options.get("baseURL") or "")
        model = str((provider.get("models") or {}).get(model_name, {}).get("name") or model_name or "")
        if not model:
            model = str((document or {}).get("defaultModel") or "").split("/")[-1]
        token = str(options.get("apiKey") or "")
    else:
        token = ""
    token = os.environ.get("COGNICODE_EVAL_TOKEN", token)
    if auth_file:
        token = _token_of(Path(auth_file))
    elif not token or len(token) < 20:
        default = home / "auth" / "prod" / "en" / "mcode-public" / "auth.json"
        if default.exists():
            token = _token_of(default)
    return endpoint, model, token


def _token_of(path: Path) -> str:
    document = json.loads(path.read_text(encoding="utf-8"))
    records = document.get("records") or {}
    for record in records.values():
        token = record.get("accessToken")
        if token:
            return str(token)
    return ""


# ---- the session ------------------------------------------------------------


class Session:
    """One MCP session over stdio, the way an agent talks to the server."""

    def __init__(self, server: str, workspace: str):
        self.proc = subprocess.Popen(
            [server, "--cwd", workspace, "--profile", "full"],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
            text=True, bufsize=1,
        )
        self.next_id = 1
        self._rpc("initialize", {
            "protocolVersion": "2025-03-26", "capabilities": {},
            "clientInfo": {"name": "pack-agent-flow", "version": "1"},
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

    def tools(self) -> list[dict]:
        answer = self._rpc("tools/list", {})
        return (answer.get("result") or {}).get("tools") or []

    def call(self, tool: str, arguments: dict) -> dict:
        started = time.perf_counter()
        reply = self._rpc("tools/call", {"name": tool, "arguments": arguments})
        elapsed = (time.perf_counter() - started) * 1000
        result = reply.get("result") or {}
        content = result.get("content") or [{}]
        text = content[0].get("text", "")
        return {
            "ms": elapsed,
            "failed": "error" in reply or result.get("isError") is True,
            "text": text,
            "bytes": len(text.encode()),
        }

    def close(self) -> None:
        self.proc.kill()
        self.proc.wait()


# ---- tool token estimate ------------------------------------------------------
#
# An estimate over tool output, kept apart from the provider usage and never
# presented as billing. With tiktoken it is that tokenizer's count; without
# it, it is the labelled bytes/4 heuristic. The method travels with the
# number so a reader can never mistake the estimate for a supplied count.

_ESTIMATE_ENCODER = None
_ESTIMATE_TRIED = False


def estimate_tokens(text: str) -> tuple[int, str]:
    """Estimate the tokens of a tool text; name the method beside the count."""
    global _ESTIMATE_ENCODER, _ESTIMATE_TRIED
    if not _ESTIMATE_TRIED:
        _ESTIMATE_TRIED = True
        try:
            import tiktoken  # optional, declared when present

            _ESTIMATE_ENCODER = tiktoken.get_encoding("o200k_base")
        except Exception:  # noqa: BLE001 - absence is a declared fallback
            _ESTIMATE_ENCODER = None
    if _ESTIMATE_ENCODER is not None:
        return len(_ESTIMATE_ENCODER.encode(text)), "tiktoken:o200k_base"
    size = len(text.encode())
    return ((size + 3) // 4) if size else 0, "bytes_div_4_heuristic"


def _capped(text: str, max_bytes: int) -> tuple[str, bool]:
    raw = text.encode()
    if len(raw) <= max_bytes:
        return text, False
    return raw[:max_bytes].decode(errors="replace") + "\n[output truncated]", True


# ---- executors ----------------------------------------------------------------
#
# One executor answers `call(tool, arguments)` per surface. Each returns the
# text the model will see (already capped), its byte length, its latency and
# whether it failed, plus `kind`: shell, lsp or cogni. A tool that cannot run
# answers with `failed=True` and the cause as text; it never raises into the
# agent loop, and it never pretends to have searched.


class ShellExecutor:
    """Arm A at the wire: rg, git grep, find and direct reads in the tree."""

    def __init__(self, root: str, timeout_s: float = 30.0, max_bytes: int = 20000):
        self.root = Path(root).resolve()
        self.timeout_s = timeout_s
        self.max_bytes = max_bytes

    def _inside(self, relative: str | None) -> Path:
        candidate = self.root if not relative else (self.root / relative).resolve()
        if candidate != self.root and self.root not in candidate.parents:
            raise ValueError(f"path escapes the tree root: {relative}")
        return candidate

    def _run(self, argv: list[str], no_match_codes: tuple[int, ...] = (1,)) -> dict:
        started = time.perf_counter()
        try:
            done = subprocess.run(
                argv, cwd=self.root, capture_output=True, text=True,
                timeout=self.timeout_s, check=False,
            )
        except subprocess.TimeoutExpired:
            elapsed = (time.perf_counter() - started) * 1000
            return {"text": f"timeout after {self.timeout_s}s: {' '.join(argv[:2])}",
                    "ms": elapsed, "failed": True, "timed_out": True, "kind": "shell"}
        except OSError as error:
            elapsed = (time.perf_counter() - started) * 1000
            return {"text": f"could not run {' '.join(argv[:2])}: {error}",
                    "ms": elapsed, "failed": True, "timed_out": False, "kind": "shell"}
        elapsed = (time.perf_counter() - started) * 1000
        text = done.stdout.strip()
        if done.returncode in no_match_codes and not text:
            text = "no matches"
            failed = False
        else:
            failed = done.returncode not in (0, *no_match_codes)
            if failed and not text:
                text = (done.stderr.strip() or f"exit {done.returncode}")[:400]
        text, _truncated = _capped(text, self.max_bytes)
        return {"text": text, "ms": elapsed, "failed": failed,
                "timed_out": False, "kind": "shell"}

    def call(self, tool: str, arguments: dict) -> dict:
        arguments = arguments or {}
        try:
            if tool == "rg_search":
                pattern = str(arguments.get("pattern") or "")
                if not pattern:
                    return self._failed("rg_search needs a pattern")
                place = self._inside(arguments.get("path"))
                return self._run(["rg", "-n", "--no-heading", "--max-count", "50",
                                  "--", pattern, str(place)])
            if tool == "git_grep":
                pattern = str(arguments.get("pattern") or "")
                if not pattern:
                    return self._failed("git_grep needs a pattern")
                return self._run(["git", "grep", "-n", "--", pattern])
            if tool == "find_files":
                place = self._inside(arguments.get("path"))
                argv = ["find", str(place), "-type", "f"]
                if arguments.get("pattern"):
                    argv += ["-name", str(arguments["pattern"])]
                return self._run(argv, no_match_codes=())
            if tool == "read_file":
                return self._read(arguments)
        except (ValueError, OSError) as error:
            return self._failed(str(error))
        return self._failed(f"unknown shell tool: {tool}")

    def _read(self, arguments: dict) -> dict:
        started = time.perf_counter()
        path = self._inside(str(arguments.get("path") or ""))
        if not path.is_file():
            return {"text": f"no such file in the tree: {arguments.get('path')}",
                    "ms": (time.perf_counter() - started) * 1000,
                    "failed": True, "timed_out": False, "kind": "shell"}
        lines = path.read_text(encoding="utf-8", errors="replace").splitlines()
        offset = max(1, int(arguments.get("offset") or 1))
        limit = int(arguments.get("limit") or 200)
        selected = lines[offset - 1: offset - 1 + limit]
        text = "\n".join(selected)
        text, _truncated = _capped(text, self.max_bytes)
        return {"text": text, "ms": (time.perf_counter() - started) * 1000,
                "failed": False, "timed_out": False, "kind": "shell"}

    @staticmethod
    def _failed(cause: str) -> dict:
        return {"text": cause, "ms": 0.0, "failed": True,
                "timed_out": False, "kind": "shell"}

    def close(self) -> None:
        return None


class CogniExecutor:
    """The CogniCode retrieval surface over one real MCP session."""

    def __init__(self, session: Session):
        self.session = session

    def call(self, tool: str, arguments: dict) -> dict:
        answer = self.session.call(tool, arguments or {})
        return {**answer, "timed_out": False, "kind": "cogni"}

    def close(self) -> None:
        self.session.close()


class GuardSession:
    """One Guard MCP session over stdio (no workspace/profile arguments)."""

    def __init__(self, server: str):
        self.proc = subprocess.Popen(
            [server], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL, text=True, bufsize=1,
        )
        self.next_id = 1
        self._rpc("initialize", {
            "protocolVersion": "2025-03-26", "capabilities": {},
            "clientInfo": {"name": "pack-agent-flow", "version": "1"},
        })
        self._send({"jsonrpc": "2.0", "method": "notifications/initialized"})

    def _send(self, message: dict) -> None:
        assert self.proc.stdin is not None
        self.proc.stdin.write(json.dumps(message) + "\n")
        self.proc.stdin.flush()

    def _rpc(self, method: str, params: dict) -> dict:
        ident = self.next_id
        self.next_id += 1
        self._send({"jsonrpc": "2.0", "id": ident, "method": method, "params": params})
        assert self.proc.stdout is not None
        while True:
            line = self.proc.stdout.readline()
            if not line:
                raise RuntimeError("the Guard server closed the session")
            message = json.loads(line)
            if message.get("id") == ident:
                return message

    def tools(self) -> list[dict]:
        answer = self._rpc("tools/list", {})
        return (answer.get("result") or {}).get("tools") or []

    def call(self, tool: str, arguments: dict) -> dict:
        started = time.perf_counter()
        reply = self._rpc("tools/call", {"name": tool, "arguments": arguments})
        elapsed = (time.perf_counter() - started) * 1000
        result = reply.get("result") or {}
        content = result.get("content") or [{}]
        text = content[0].get("text", "")
        return {
            "ms": elapsed,
            "failed": "error" in reply or result.get("isError") is True,
            "text": text,
            "bytes": len(text.encode()),
        }

    def close(self) -> None:
        self.proc.kill()
        self.proc.wait()


class GuardExecutor:
    """Profile D's Guard surface: consultive and read-only, deny by default.

    Only the allowlisted consultive tools reach the Guard session. Every
    other name -- admission (`guard_check`), mutation, transition, ledger
    writes, anything unlisted -- is answered as denied here, so a D session
    cannot admit or edit anything through this executor, whatever the
    model asks for.
    """

    def __init__(self, session):
        self.session = session

    def call(self, tool: str, arguments: dict) -> dict:
        if tool not in GUARD_READONLY_TOOLS:
            return {"text": f"tool denied in the read-only Guard profile D: {tool}",
                    "ms": 0.0, "failed": True, "timed_out": False,
                    "kind": "guard", "denied": True}
        answer = self.session.call(tool, arguments or {})
        return {**answer, "timed_out": False, "kind": "guard", "denied": False}

    def close(self) -> None:
        self.session.close()


class LspExecutor:
    """The LSP surface over one rust-analyzer session (definition, references).

    The server answers `null` until its workspace load finishes, so a request
    is retried until it answers or the per-call wait expires; the waiting is
    inside the tool latency the trace records. A missing or dead server is a
    failed tool answer with the cause, never a silent empty result.
    """

    def __init__(self, root: str, server: str, wait_s: float = 60.0):
        self.root = Path(root).resolve()
        self.server = server
        self.wait_s = wait_s
        self.proc: subprocess.Popen | None = None
        self._buf = b""
        self._next_id = 1
        self._opened: set[str] = set()
        self.start_error: str | None = None

    def available(self) -> bool:
        resolved = shutil.which(self.server) if "/" not in self.server else self.server
        return bool(resolved) and Path(resolved).is_file() and os.access(resolved, os.X_OK)

    # -- wire -------------------------------------------------------------------
    def _send(self, message: dict) -> None:
        assert self.proc is not None and self.proc.stdin is not None
        data = json.dumps(message).encode()
        self.proc.stdin.write(b"Content-Length: %d\r\n\r\n" % len(data) + data)
        self.proc.stdin.flush()

    def _read_message(self, deadline: float) -> dict | None:
        assert self.proc is not None and self.proc.stdout is not None
        fd = self.proc.stdout.fileno()
        while True:
            head, sep, rest = self._buf.partition(b"\r\n\r\n")
            if sep:
                length = None
                for line in head.split(b"\r\n"):
                    if line.lower().startswith(b"content-length:"):
                        length = int(line.split(b":", 1)[1].strip())
                if length is not None and len(rest) >= length:
                    self._buf = rest[length:]
                    return json.loads(rest[:length].decode())
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                return None
            ready, _, _ = select.select([fd], [], [], min(remaining, 0.5))
            if not ready:
                if self.proc.poll() is not None:
                    raise EOFError("the language server closed the session")
                continue
            chunk = os.read(fd, 65536)
            if not chunk:
                raise EOFError("the language server closed the session")
            self._buf += chunk

    def _request_once(self, method: str, params: dict, timeout_s: float):
        ident = self._next_id
        self._next_id += 1
        self._send({"jsonrpc": "2.0", "id": ident, "method": method, "params": params})
        deadline = time.monotonic() + timeout_s
        while True:
            message = self._read_message(deadline)
            if message is None:
                return _TIMEOUT
            if message.get("id") == ident:
                if "error" in message:
                    raise RuntimeError(f"{method}: {message['error']}")
                return message.get("result")

    def _request_until(self, method: str, params: dict, deadline: float):
        result = None
        while time.monotonic() < deadline:
            result = self._request_once(method, params, min(10.0, max(0.1, deadline - time.monotonic())))
            if result is _TIMEOUT:
                return None
            if result:
                return result
            time.sleep(0.5)
        return result

    def _ensure_started(self) -> bool:
        if self.proc is not None and self.proc.poll() is None:
            return True
        if not self.available():
            self.start_error = f"lsp server not executable: {self.server}"
            return False
        try:
            self.proc = subprocess.Popen(
                [self.server], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                stderr=subprocess.DEVNULL,
            )
            self._buf = b""
            self._opened = set()
            root_uri = self.root.as_uri()
            result = self._request_once("initialize", {
                "processId": None,
                "rootUri": root_uri,
                "capabilities": {},
                "workspaceFolders": [{"uri": root_uri, "name": self.root.name}],
            }, timeout_s=min(30.0, self.wait_s))
            if result is _TIMEOUT:
                self.start_error = "lsp initialize timed out"
                self._kill()
                return False
            self._send({"jsonrpc": "2.0", "method": "initialized", "params": {}})
            return True
        except (OSError, EOFError, RuntimeError) as error:
            self.start_error = f"lsp server could not start: {error}"
            self._kill()
            return False

    def _kill(self) -> None:
        if self.proc is None:
            return
        proc, self.proc = self.proc, None
        try:
            proc.kill()
            proc.wait(timeout=5)
        except (OSError, subprocess.SubprocessError):
            return  # closing must not mask the cause being recorded

    # -- tools --------------------------------------------------------------------
    def _locate(self, relative: str, symbol: str) -> tuple[Path, int, int] | None:
        candidate = (self.root / relative).resolve()
        if candidate != self.root and self.root not in candidate.parents:
            raise ValueError(f"path escapes the tree root: {relative}")
        if not candidate.is_file():
            return None
        pattern = re.compile(rf"(?<![\w]){re.escape(symbol)}(?![\w])")
        for number, line in enumerate(candidate.read_text(encoding="utf-8", errors="replace").splitlines()):
            found = pattern.search(line)
            if found:
                return candidate, number, found.start()
        return None

    def _open(self, path: Path) -> str:
        uri = path.as_uri()
        if uri not in self._opened:
            self._send({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {
                "textDocument": {"uri": uri, "languageId": "rust", "version": 1,
                                 "text": path.read_text(encoding="utf-8", errors="replace")},
            }})
            self._opened.add(uri)
        return uri

    @staticmethod
    def _format(locations, root: Path) -> str:
        if isinstance(locations, dict):
            locations = [locations]
        lines = []
        for item in (locations or [])[:50]:
            uri = item.get("uri") or ""
            start = (item.get("targetRange") or item.get("range") or {}).get("start") or {}
            shown = uri
            if uri.startswith("file://"):
                try:
                    shown = str(Path(uri[len("file://"):]).relative_to(root))
                except ValueError:
                    shown = uri[len("file://"):]
            lines.append(f"{shown}:{int(start.get('line', 0)) + 1}:{int(start.get('character', 0)) + 1}")
        return "\n".join(lines)

    def call(self, tool: str, arguments: dict) -> dict:
        started = time.perf_counter()

        def done(text: str, failed: bool) -> dict:
            return {"text": text, "ms": (time.perf_counter() - started) * 1000,
                    "failed": failed, "timed_out": False, "kind": "lsp"}

        if tool not in LSP_TOOL_NAMES:
            return done(f"unknown lsp tool: {tool}", True)
        if not self._ensure_started():
            return done(f"lsp unavailable: {self.start_error}", True)
        arguments = arguments or {}
        symbol = str(arguments.get("symbol") or "")
        relative = str(arguments.get("file") or "")
        try:
            located = self._locate(relative, symbol) if symbol and relative else None
            if located is None:
                return done(f"{symbol or '?'} not found in {relative or '?'}", True)
            path, line0, char0 = located
            uri = self._open(path)
            position = {"textDocument": {"uri": uri},
                        "position": {"line": line0, "character": char0}}
            deadline = time.monotonic() + self.wait_s
            if tool == "lsp_definition":
                result = self._request_until("textDocument/definition", position, deadline)
                text = self._format(result, self.root)
                return done(text or f"no definition found for {symbol} within {self.wait_s}s", False)
            params = {**position, "context": {"includeDeclaration": True}}
            result = self._request_until("textDocument/references", params, deadline)
            text = self._format(result, self.root)
            return done(text or f"no references found for {symbol} within {self.wait_s}s", False)
        except (ValueError, OSError, EOFError, RuntimeError) as error:
            self._kill()
            return done(f"lsp error: {error}", True)

    def close(self) -> None:
        self._kill()


class _Timeout:
    """Sentinel for an LSP request slice that expired."""


_TIMEOUT = _Timeout()


class CompositeExecutor:
    """Routes each tool name to the executor of its surface."""

    def __init__(self, routes: dict[str, object]):
        self.routes = routes

    def call(self, tool: str, arguments: dict) -> dict:
        executor = self.routes.get(tool)
        if executor is None:
            return {"text": f"tool not offered in this arm: {tool}", "ms": 0.0,
                    "failed": True, "timed_out": False, "kind": "unknown"}
        return executor.call(tool, arguments)  # type: ignore[attr-defined]

    def close(self) -> None:
        seen: set[int] = set()
        for executor in self.routes.values():
            if id(executor) not in seen:
                seen.add(id(executor))
                executor.close()  # type: ignore[attr-defined]


# ---- redaction --------------------------------------------------------------


def redactor(root: str) -> Callable[[str], str]:
    """The paths of the machine become `<repo>` and `<home>`."""
    home = str(Path.home())
    pairs = [(str(Path(root).resolve()), "<repo>"), (home, "<home>")]

    def redact(text: str) -> str:
        for needle, name in pairs:
            if needle and needle in text:
                text = text.replace(needle, name)
        return text

    return redact


# ---- the agent --------------------------------------------------------------


def schemas_of(catalogue: list[dict], names: tuple[str, ...]) -> list[dict]:
    """The schemas of the tools of the arm, as the server published them."""
    wanted = []
    for entry in catalogue:
        if entry.get("name") in names:
            wanted.append({
                "name": entry["name"],
                "description": (entry.get("description") or "")[:400],
                "input_schema": entry.get("inputSchema") or {"type": "object", "properties": {}},
            })
    return wanted


def _sealed_meta(case: dict) -> dict | None:
    """The sealed-corpus meta of a case (CIB-04 pilot or CIB-06 gate/confirmatory).

    Both generations carry the same meta shape (question, replica, split,
    pinned commit) and the same frozen prompts; the key differs only by
    task, so prompt handling stays one path instead of per-task copies.
    """
    return case.get("cib04") or case.get("cib06")


# CIB-06 forced final round (CGH-351, frozen in cib06_preregistro.json):
# appended verbatim when the exploration budget exhausts under
# forced_final=True. Byte-identical to the preregistration.
FORCED_FINAL_MESSAGE = (
    "You must now answer. The tool budget is over: no more tools are "
    "available. Write the final answer now, from the evidence you already "
    "gathered: short atomic claims, one fact per line prefixed with '- ', "
    "each followed by its evidence citation as path:startline-endline. "
    "Cover every part of the question; where the evidence does not answer "
    "a part, say so explicitly for that part instead of guessing. Do not "
    "call tools and do not add preamble."
)


def question_of(case: dict) -> str:
    """The request of the case, as an agent receives it."""
    sealed = _sealed_meta(case)
    if sealed:
        # Frozen CIB-04/CIB-06 user-message template (cib04_preregistro.md,
        # reused byte-for-byte by cib06_preregistro.md): the replica prompt
        # plus the atomic-claims/evidence contract. This is the only prompt
        # shape sealed-corpus sessions may use.
        return (
            f"{case['query']}\n\n"
            f"Answer from the tree you have access to, at the pinned commit "
            f"{sealed['pinned_commit']} of {sealed['repo']}. Break the answer "
            "into short atomic claims, one fact per line prefixed with '- '. "
            "After each claim, cite evidence as path:startline-endline from "
            "the project root you were given that supports exactly that "
            "claim. Cover every part of the question. If the evidence does "
            "not answer a part, say so explicitly for that part instead of "
            "guessing."
        )
    return (
        f"{case['query']}\n"
        "Name the symbol or symbols of the project that answer this, with the file "
        "where each one is declared."
    )


def mentions(text: str, name: str) -> bool:
    return re.search(rf"(?<![\w]){re.escape(name)}(?![\w])", text) is not None


CITATION_RE = re.compile(r"([A-Za-z0-9_][A-Za-z0-9_./\-]*\.[A-Za-z0-9]+):(\d+)(?:-(\d+))?")


def parse_citations(text: str) -> list[dict]:
    """The `file:line` citations an answer carries, in order of appearance."""
    citations = []
    for match in CITATION_RE.finditer(text or ""):
        cited = match.group(1)
        if "://" in cited or cited.startswith("www."):
            continue
        citations.append({
            "file": cited,
            "line": int(match.group(2)),
            "end_line": int(match.group(3)) if match.group(3) else None,
        })
    return citations


def evaluate_answer(answer: str, case: dict, tree_root: str,
                    pinned_revision: str | None, head_revision: str | None) -> dict:
    """Verify fact, location and revision of an answer against the pinned tree.

    Fact: every required symbol is named. Location: at least one citation
    points at a line that still holds a required symbol in its ground-truth
    file; a citation to the right file at a line that no longer holds it is
    `stale`, to another existing file is `wrong_file`, to nothing is
    `missing_file`. Revision: the tree under measurement is the pinned
    commit the question was frozen against.
    """
    ground_truth = case.get("ground_truth") or {}
    required = list(ground_truth.get("required") or [])
    symbols = list(ground_truth.get("symbols") or [])
    named = [name for name in required if mentions(answer or "", name)]
    fact_ok = bool(required) and len(named) == len(required)
    root = Path(tree_root).resolve()
    verdicts = []
    for citation in parse_citations(answer or ""):
        cited = citation["file"]
        resolved: str | None = None
        gt_symbol = None
        for symbol in symbols:
            gt_file = str(symbol.get("file") or "")
            if cited == gt_file or cited.endswith("/" + gt_file) or gt_file.endswith("/" + cited):
                resolved = gt_file
                gt_symbol = symbol
                break
        if resolved is None:
            # Answers often cite from the repository root while the tree is a
            # subdirectory of it: keep stripping leading segments until the
            # remainder exists inside the tree.
            parts = cited.split("/")
            for start in range(len(parts)):
                candidate = "/".join(parts[start:])
                if candidate and (root / candidate).is_file():
                    resolved = candidate
                    break
        location = {**citation, "resolved_file": resolved}
        if resolved is None or not (root / resolved).is_file():
            location["verdict"] = "missing_file"
        elif gt_symbol is None:
            location["verdict"] = "wrong_file"
        else:
            lines = (root / resolved).read_text(
                encoding="utf-8", errors="replace").splitlines()
            line_no = citation["line"]
            on_line = lines[line_no - 1] if 1 <= line_no <= len(lines) else ""
            bounds = gt_symbol.get("lines") or []
            in_range = len(bounds) == 2 and bounds[0] <= line_no <= bounds[1]
            holds_symbol = any(mentions(on_line, name) for name in required)
            location["verdict"] = "current" if (in_range or holds_symbol) else "stale"
        verdicts.append(location)
    location_ok = any(item["verdict"] == "current" for item in verdicts)
    revision_match = bool(pinned_revision) and pinned_revision == head_revision
    if not fact_ok:
        verdict = "wrong_answer"
    elif not verdicts:
        verdict = "missing_citation"
    elif not location_ok:
        verdict = "stale_citation"
    elif not revision_match:
        verdict = "revision_mismatch"
    else:
        verdict = "correct"
    return {
        "fact": {"required": required, "named": named, "ok": fact_ok},
        "location": {"citations": verdicts, "ok": location_ok},
        "revision": {"pinned": pinned_revision, "head": head_revision,
                     "match": revision_match},
        "verdict": verdict,
    }


def _usage_delta(before: dict, after: dict) -> dict:
    delta = {}
    for key in ("input_tokens", "output_tokens", "cache_read_input_tokens",
                "cache_creation_input_tokens", "model_calls"):
        delta[key] = int(after.get(key) or 0) - int(before.get(key) or 0)
    if before.get("reasoning_tokens") is None and after.get("reasoning_tokens") is None:
        delta["reasoning_tokens"] = None
    else:
        delta["reasoning_tokens"] = int(after.get("reasoning_tokens") or 0) - int(
            before.get("reasoning_tokens") or 0)
    delta["fields_seen"] = sorted(set(after.get("fields_seen") or []))
    return delta


def run_case(executor, model: Model, case: dict, arm: str, tools: list[dict],
             max_calls: int, max_tokens: int, forced_final: bool = False) -> dict:
    """One case, one agent, one arm, over any executor surface.

    The record survives its own failure: a model error, a timeout or an
    exhausted budget returns the partial trace, the usage spent so far
    (provider-supplied, as a delta over the model counters) and whatever
    answer exists, with `status` naming how it stopped.
    """
    protocol = NAVIGATE_PROTOCOL if arm == "navigate" else (
        PACK_STATIC_PROTOCOL if arm == "pack_static" else ""
    )
    # Sealed-corpus cases (CIB-04/CIB-06) carry their own frozen system
    # prompt (see CIB04_SYSTEM); every other mode keeps SYSTEM byte-for-byte.
    base_system = CIB04_SYSTEM if _sealed_meta(case) else SYSTEM
    system = f"{base_system}\n{protocol}".strip()
    messages = [{"role": "user", "content": question_of(case)}]
    expected = list(case["ground_truth"].get("required") or [])
    trace: list[dict] = []
    read_text = ""
    reached_at: dict | None = None
    answer_text = ""
    stopped_by = "answer"
    status = "completed"
    error_text: str | None = None
    before = model.usage_snapshot()
    calls_before = len(getattr(model, "per_call", []) or [])
    model_ms = 0.0
    started = time.perf_counter()
    for _ in range(max_calls):
        try:
            reply = model.ask(system, messages, tools, max_tokens)
        except ModelTimeout as error:
            trace.append({"tool": "model", "error": str(error)[:200]})
            stopped_by = "timeout"
            status = "timeout"
            error_text = str(error)[:300]
            break
        except RuntimeError as error:
            trace.append({"tool": "model", "error": str(error)[:200]})
            stopped_by = "model_error"
            status = "model_error"
            error_text = str(error)[:300]
            break
        model_ms += float(reply.get("ms") or 0)
        content = (reply["answer"].get("content") or [])
        tool_uses = [block for block in content if block.get("type") == "tool_use"]
        texts = [block.get("text", "") for block in content if block.get("type") == "text"]
        if texts:
            answer_text = "\n".join(texts)
        if not tool_uses:
            break
        messages.append({"role": "assistant", "content": content})
        for use in tool_uses:
            arguments = use.get("input") or {}
            try:
                answer = executor.call(use["name"], arguments)
            except Exception as error:  # noqa: BLE001 - a tool fall is trace, not a lost run
                answer = {"text": f"tool error: {error}", "ms": 0.0,
                          "failed": True, "timed_out": False, "kind": "unknown"}
            text = str(answer.get("text") or "")
            size = int(answer.get("bytes") or len(text.encode()))
            estimated, method = estimate_tokens(text)
            kind = str(answer.get("kind") or "unknown")
            read_text += "\n" + text
            # Coverage vocabulary (CIB-02): a tool the profile does not
            # offer (or Guard denies) is `unsupported`; a failed or
            # timed-out tool is `unknown`; both keep their reason. An
            # incomplete coverage never reads as a supported empty result.
            if answer.get("denied") or kind == "unknown":
                outcome, reason = "unsupported", text[:200]
            elif answer.get("timed_out"):
                outcome, reason = "unknown", f"timeout: {text[:160]}"
            elif answer.get("failed"):
                outcome, reason = "unknown", text[:200]
            else:
                outcome, reason = "supported", ""
            trace.append({
                "tool": use["name"],
                "kind": kind,
                "bytes": size,
                "estimated_tokens": estimated,
                "estimate_method": method,
                "ms": round(float(answer.get("ms") or 0), 1),
                "failed": bool(answer.get("failed")),
                "timed_out": bool(answer.get("timed_out")),
                "outcome": outcome,
                "reason": reason,
            })
            if _sealed_meta(case):
                # CIB-04 only: elapsed session time when this tool result
                # returned, so time-to-first-evidence is measured from the
                # trace itself instead of reconstructed after the fact.
                # Legacy modes keep their trace shape byte-for-byte.
                trace[-1]["elapsed_ms"] = round(
                    (time.perf_counter() - started) * 1000, 1)
            if reached_at is None:
                for name in expected:
                    if mentions(text, name):
                        reached_at = {
                            "name": name,
                            "calls": len(trace),
                            "bytes": sum(entry.get("bytes", 0) for entry in trace),
                        }
                        break
            messages.append({
                "role": "user",
                "content": [{
                    "type": "tool_result",
                    "tool_use_id": use.get("id"),
                    "content": text[:20000],
                }],
            })
    else:
        stopped_by = "budget"
        status = "budget_exhausted"
    # CIB-06 corrected design (CGH-351): on budget exhaustion, exactly one
    # forced final round with no tools turns gathered evidence into an
    # answer. It never fires on early completion or timeout/model-error
    # stops, its call counts in provider usage, and a failed or empty
    # forced reply keeps the previous answer text. Status is unchanged:
    # the exploration budget did exhaust; `forced` records the outcome.
    forced: dict | None = None
    if forced_final:
        forced = {"invoked": False, "outcome": "not_invoked", "error": None}
        if status == "budget_exhausted":
            forced["invoked"] = True
            forced["outcome"] = "error"
            messages.append({"role": "user", "content": FORCED_FINAL_MESSAGE})
            try:
                reply = model.ask(system, messages, [], max_tokens)
            except (ModelTimeout, RuntimeError) as error:
                forced["error"] = str(error)[:300]
            else:
                model_ms += float(reply.get("ms") or 0)
                final_texts = [block.get("text", "")
                               for block in (reply["answer"].get("content") or [])
                               if block.get("type") == "text"]
                joined = "\n".join(final_texts)
                if joined.strip():
                    answer_text = joined
                    forced["outcome"] = "answered"
                else:
                    forced["outcome"] = "empty"
            forced["answer_chars"] = len(answer_text)
    named = [name for name in expected if mentions(answer_text, name)]
    seen = [name for name in expected if mentions(read_text, name)]
    discarded = [name for name in seen if name not in named]
    by_kind: dict[str, dict] = {}
    for entry in trace:
        if entry["tool"] == "model":
            continue
        bucket = by_kind.setdefault(entry["kind"], {
            "calls": 0, "bytes": 0, "estimated_tokens": 0, "ms": 0.0})
        bucket["calls"] += 1
        bucket["bytes"] += entry["bytes"]
        bucket["estimated_tokens"] += entry["estimated_tokens"]
        bucket["ms"] = round(bucket["ms"] + entry["ms"], 1)
    tool_entries = [entry for entry in trace if entry["tool"] != "model"]
    result = {
        "case": case["id"],
        "arm": arm,
        "status": status,
        "error": error_text,
        "success": bool(named),
        "named": named,
        "seen": seen,
        "discarded": discarded,
        "calls": len(trace),
        "bytes": sum(entry.get("bytes", 0) for entry in trace),
        "provider_usage": _usage_delta(before, model.usage_snapshot()),
        "model_calls": list(getattr(model, "per_call", []) or [])[calls_before:],
        "tool_io": {
            "calls": len(tool_entries),
            "bytes": sum(entry["bytes"] for entry in tool_entries),
            "estimated_tokens": sum(entry["estimated_tokens"] for entry in tool_entries),
            "estimate_method": tool_entries[0]["estimate_method"] if tool_entries else "none",
            "by_kind": by_kind,
        },
        "phases": {
            "model_ms": round(model_ms, 1),
            "tool_ms": round(sum(entry["ms"] for entry in tool_entries), 1),
            "wall_ms": round((time.perf_counter() - started) * 1000, 1),
        },
        "reached_at": reached_at,
        "cost_to_success": reached_at,
        "stopped_by": stopped_by,
        "answer": answer_text,
        "trace": trace,
        # The tools the model effectively invoked in this session, distinct
        # and sorted: offered is not invoked, and the CIB-01 residual (the
        # model never calling the LSP surface) stays visible here.
        "invoked_tools": sorted({entry["tool"] for entry in tool_entries}),
    }
    if forced is not None:
        result["forced_final"] = forced
    return result


def _version_of(argv: list[str]) -> str:
    try:
        done = subprocess.run(argv, capture_output=True, text=True, timeout=15, check=False)
        text = (done.stdout or done.stderr).strip().splitlines()
        return text[0][:200] if text else f"unavailable (exit {done.returncode})"
    except (OSError, subprocess.TimeoutExpired) as error:
        return f"unavailable ({error})"


def _head_sha(repo: str) -> str:
    try:
        done = subprocess.run(["git", "-C", repo, "rev-parse", "HEAD"],
                              capture_output=True, text=True, timeout=15, check=False)
        return done.stdout.strip() or "unknown"
    except (OSError, subprocess.TimeoutExpired):
        return "unknown"


def _executable(path: str | None) -> bool:
    if not path:
        return False
    resolved = shutil.which(path) if "/" not in path else path
    return bool(resolved) and Path(resolved).is_file() and os.access(resolved, os.X_OK)


def build_executor(arm: str, server: str | None, lsp_server: str | None,
                   tree_root: str, shell_timeout_s: float = 30.0,
                   lsp_wait_s: float = 60.0,
                   guard_server: str | None = None) -> tuple[object, list[dict], float]:
    """The executor, tool schemas and setup latency of one arm over one tree.

    Raises RuntimeError with the cause when a binary the arm needs is not
    executable; the caller decides whether that is a lost run (legacy) or a
    preserved NOT_RUN record (CIB-01).
    """
    started = time.perf_counter()
    shell = ShellExecutor(tree_root, timeout_s=shell_timeout_s)
    if arm == "A":
        return shell, list(SHELL_SCHEMAS), (time.perf_counter() - started) * 1000
    if arm == "B":
        lsp = LspExecutor(tree_root, lsp_server or "rust-analyzer", wait_s=lsp_wait_s)
        if not lsp.available():
            raise RuntimeError(f"lsp server not executable: {lsp.server}")
        routes_b: dict[str, object] = {}
        for name in SHELL_TOOL_NAMES:
            routes_b[name] = shell
        for name in LSP_TOOL_NAMES:
            routes_b[name] = lsp
        tools_b = list(SHELL_SCHEMAS) + list(LSP_SCHEMAS)
        return CompositeExecutor(routes_b), tools_b, (time.perf_counter() - started) * 1000
    if arm in ("C", "D"):
        if not _executable(server):
            raise RuntimeError(f"cognicode-mcp server not executable: {server}")
        lsp = LspExecutor(tree_root, lsp_server or "rust-analyzer", wait_s=lsp_wait_s)
        if not lsp.available():
            raise RuntimeError(f"lsp server not executable: {lsp.server}")
        session = Session(server or "", tree_root)
        try:
            catalogue = session.tools()
            session.call("smart_search", {"query": "index", "limit": 1})
            session.call("graph_search_idf", {"query": "index", "max_results": 1})
        except Exception:
            session.close()
            lsp.close()
            raise
        cogni = CogniExecutor(session)
        routes: dict[str, object] = {}
        for name in SHELL_TOOL_NAMES:
            routes[name] = shell
        for name in LSP_TOOL_NAMES:
            routes[name] = lsp
        for name in COGNI_TOOL_NAMES:
            routes[name] = cogni
        tools = list(SHELL_SCHEMAS) + list(LSP_SCHEMAS) + schemas_of(catalogue, COGNI_TOOL_NAMES)
        if arm == "D":
            if not _executable(guard_server):
                session.close()
                lsp.close()
                raise RuntimeError(
                    f"cognicode-guard-mcp server not executable: {guard_server}")
            gsession = GuardSession(guard_server or "")
            try:
                gcatalogue = gsession.tools()
            except Exception:
                gsession.close()
                session.close()
                lsp.close()
                raise
            guard = GuardExecutor(gsession)
            for name in GUARD_READONLY_TOOLS:
                routes[name] = guard
            tools += schemas_of(gcatalogue, GUARD_READONLY_TOOLS)
        return CompositeExecutor(routes), tools, (time.perf_counter() - started) * 1000
    if not _executable(server):
        raise RuntimeError(f"cognicode-mcp server not executable: {server}")
    session = Session(server or "", tree_root)
    catalogue = session.tools()
    session.call("smart_search", {"query": "index", "limit": 1})
    session.call("graph_search_idf", {"query": "index", "max_results": 1})
    tools = schemas_of(catalogue, ARM_TOOLS[arm])
    return CogniExecutor(session), tools, (time.perf_counter() - started) * 1000


def _not_run_record(case: dict, arm: str, tree_id: str, cause: str) -> dict:
    return {
        "case": case["id"],
        "arm": arm,
        "status": "NOT_RUN",
        "error": cause,
        "success": False,
        "named": [],
        "seen": [],
        "discarded": [],
        "calls": 0,
        "bytes": 0,
        "provider_usage": None,
        "model_calls": [],
        "tool_io": {"calls": 0, "bytes": 0, "estimated_tokens": 0,
                    "estimate_method": "none", "by_kind": {}},
        "phases": {"model_ms": 0.0, "tool_ms": 0.0, "wall_ms": 0.0,
                   "session_setup_ms": 0.0},
        "wall_ms": 0.0,
        "reached_at": None,
        "cost_to_success": None,
        "stopped_by": "not_run",
        "answer": "",
        "trace": [],
        "tree": tree_id,
        "evaluation": {"verdict": "not_run", "cause": cause},
    }


def _run_cib01(args, repo: str, corpus: dict, cases: list[dict], trees: dict,
               endpoint: str, model_name: str, token: str,
               redact: Callable[[str], str], command: list[str]) -> int:
    """The CIB-01 receipt: every (question, arm) run, fallen or not, in one file."""
    import datetime  # only the receipt stamps a moment

    arms = [name.strip() for name in (args.arms or "A,C").split(",") if name.strip()]
    unknown = [name for name in arms if name not in CIB01_ARMS]
    if unknown or not arms:
        print(f"unknown CIB-01 arms: {unknown or arms}; expected from {CIB01_ARMS}", file=sys.stderr)
        return 2
    pinned = corpus.get("base_revision")
    head = _head_sha(repo)
    timeouts = {"model_s": args.model_timeout, "shell_s": args.shell_timeout,
                "lsp_wait_s": args.lsp_wait}
    corpus_bytes = Path(args.corpus).read_bytes()
    manifest = {
        "kind": "cib01-receipt",
        "version": 1,
        "started_at": datetime.datetime.now(datetime.timezone.utc).isoformat(),
        "pinned_revision": pinned,
        "head_revision": head,
        "revision_match": bool(pinned) and pinned == head,
        "corpus": {
            "path": args.corpus,
            "sha256": hashlib.sha256(corpus_bytes).hexdigest(),
            "cases": [case["id"] for case in cases],
            "questions": [
                {"id": case["id"], "query": case["query"], "tree": case["tree"],
                 "required": list((case.get("ground_truth") or {}).get("required") or [])}
                for case in cases
            ],
        },
        "arms": {name: {"tools": list(ARM_TOOL_NAMES[name])} for name in arms},
        "budget": {"max_calls": args.max_calls, "max_tokens": args.max_tokens,
                   "timeouts": timeouts},
        "provider": {"model": model_name or None, "endpoint": endpoint or None,
                     "protocol": "messages"},
        "binaries": {"server": args.server or None, "lsp_server": args.lsp_server},
        "versions": {
            "python": sys.version.split()[0],
            "rg": _version_of(["rg", "--version"]) if shutil.which("rg") else "unavailable",
            "git": _version_of(["git", "--version"]),
            "find": _version_of(["find", "--version"]) if shutil.which("find") else "unavailable",
            "cognicode_mcp": _version_of([args.server, "--version"]) if _executable(args.server) else "unavailable",
            "rust_analyzer": _version_of([args.lsp_server, "--version"]) if _executable(args.lsp_server) else "unavailable",
            "runner_head": head,
        },
        "command": command,
    }
    provider_configured = bool(endpoint and model_name and token)
    runs: list[dict] = []
    for case in cases:
        tree = trees[case["tree"]]
        root = str((Path(repo) / tree["path"]).resolve())
        for arm in arms:
            if not provider_configured:
                record = _not_run_record(case, arm, tree["id"],
                                         "model of the machine is not configured")
                record["timeouts"] = timeouts
                runs.append(record)
                print(f"{case['id']:<30} arm={arm} NOT_RUN (model not configured)")
                continue
            model = Model(endpoint, model_name, token, timeout=args.model_timeout)
            executor = None
            try:
                executor, tools, setup_ms = build_executor(
                    arm, args.server, args.lsp_server, root,
                    shell_timeout_s=args.shell_timeout, lsp_wait_s=args.lsp_wait)
                result = run_case(executor, model, case, arm, tools,
                                  args.max_calls, args.max_tokens)
            except Exception as error:  # noqa: BLE001 - a fallen run keeps its record
                cause = f"{type(error).__name__}: {error}"[:300]
                record = _not_run_record(case, arm, tree["id"], cause)
                record["status"] = "session_error"
                record["provider_usage"] = model.usage_snapshot()
                record["model_calls"] = list(model.per_call)
                record["timeouts"] = timeouts
                runs.append(record)
                print(f"{case['id']:<30} arm={arm} session_error={cause}")
                continue
            finally:
                if executor is not None:
                    executor.close()  # type: ignore[attr-defined]
            result["tree"] = tree["id"]
            result["answer"] = redact(result["answer"])
            result["evaluation"] = evaluate_answer(result["answer"], case, root, pinned, head)
            result["phases"]["session_setup_ms"] = round(setup_ms, 1)
            result["wall_ms"] = round(setup_ms + result["phases"]["wall_ms"], 1)
            result["timeouts"] = timeouts
            runs.append(result)
            print(
                f"{case['id']:<30} arm={arm} status={result['status']} "
                f"verdict={result['evaluation']['verdict']} calls={result['calls']} "
                f"bytes={result['tool_io']['bytes']} named={result['named']}"
            )
    summary: dict = {
        "runs": len(runs),
        "completed": sum(1 for run in runs if run["status"] == "completed"),
        "not_run": sum(1 for run in runs if run["status"] == "NOT_RUN"),
        "by_arm": {},
    }
    for arm in arms:
        arm_runs = [run for run in runs if run["arm"] == arm]
        verdicts: dict[str, int] = {}
        for run in arm_runs:
            verdict = (run.get("evaluation") or {}).get("verdict", "unknown")
            verdicts[verdict] = verdicts.get(verdict, 0) + 1
        summary["by_arm"][arm] = {
            "runs": len(arm_runs),
            "correct": verdicts.get("correct", 0),
            "verdicts": verdicts,
            "provider_input_tokens": sum(
                (run.get("provider_usage") or {}).get("input_tokens", 0) for run in arm_runs),
            "provider_output_tokens": sum(
                (run.get("provider_usage") or {}).get("output_tokens", 0) for run in arm_runs),
            "tool_bytes": sum(run["tool_io"]["bytes"] for run in arm_runs),
        }
    report = {"manifest": manifest, "runs": runs, "summary": summary}
    text = json.dumps(report, indent=2)
    if args.out:
        Path(args.out).write_text(text + "\n", encoding="utf-8")
    print(json.dumps(summary, indent=2))
    return 0


def _sha256_of(path: str | None) -> str:
    """The sha256 of a binary, or empty when it is not a readable file."""
    if not path:
        return ""
    resolved = shutil.which(path) if "/" not in path else path
    if not resolved or not Path(resolved).is_file():
        return ""
    digest = hashlib.sha256()
    with open(resolved, "rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def cib02_plan(cases: list[dict], arms, reps: int, seed: int) -> list[dict]:
    """The smoke sessions in their recorded random order (2 x 4 x 2 = 16).

    The shuffle is reproducible from `seed`: the receipt names the seed and
    the execution order, so the order is evidence, not a hidden variable.
    """
    sessions = [
        {"session_id": f"{case['id']}::{arm}::r{rep}",
         "case": case["id"], "arm": arm, "rep": rep}
        for case in cases for arm in arms for rep in range(1, reps + 1)
    ]
    random.Random(seed).shuffle(sessions)
    for position, session in enumerate(sessions):
        session["position"] = position
    return sessions


def cib02_strata(arm_d_stratum: str, published_binary: str, local_binary: str) -> dict:
    """The Guard strata, declared apart and never merged into one another.

    `published` is the published Guard against its pinned Core; `local-optin`
    is the local opt-in variant. A smoke selects one stratum for profile D;
    the other is recorded NOT_RUN with its cause, in its own block.
    """
    def block(name: str, binary: str) -> dict:
        if name == arm_d_stratum:
            if binary:
                return {"status": "selected", "binary": binary}
            return {"status": "NOT_RUN", "binary": None,
                    "cause": f"{name} Guard binary not configured for this smoke"}
        return {"status": "NOT_RUN", "binary": binary or None,
                "cause": "stratum not selected for this smoke; "
                         "recorded separately, never merged"}

    return {
        "published": block("published", published_binary),
        "local-optin": block("local-optin", local_binary),
    }


def _run_cib02(args, repo: str, corpus: dict, cases: list[dict], trees: dict,
               endpoint: str, model_name: str, token: str,
               redact: Callable[[str], str], command: list[str]) -> int:
    """The CIB-02 smoke receipt: 2 questions x 4 profiles x 2 repetitions.

    Smoke only: it evidences profile isolation and the tools effectively
    invoked per session. It is not a confirmatory estimate, and provider
    tokens are recorded exactly as supplied -- sessions without supplied
    usage are declared absent, never estimated as billing. Every session
    keeps its record, fallen or not, in the recorded execution order.
    """
    import datetime  # only the receipt stamps a moment

    arms = [name.strip() for name in (args.arms or "A,B,C,D").split(",") if name.strip()]
    unknown = [name for name in arms if name not in PROFILES]
    if unknown or not arms:
        print(f"unknown CIB-02 profiles: {unknown or arms}; expected from {PROFILES}",
              file=sys.stderr)
        return 2
    pinned = corpus.get("base_revision")
    head = _head_sha(repo)
    timeouts = {"model_s": args.model_timeout, "shell_s": args.shell_timeout,
                "lsp_wait_s": args.lsp_wait}
    corpus_bytes = Path(args.corpus).read_bytes()
    strata = cib02_strata(args.guard_stratum, args.guard_server,
                          args.guard_local_server)
    selected_guard = (args.guard_server if args.guard_stratum == "published"
                      else args.guard_local_server)
    selected_stratum = strata[args.guard_stratum]
    plan = cib02_plan(cases, arms, args.reps, args.seed)
    manifest = {
        "kind": "cib02-smoke-receipt",
        "version": 1,
        "confirmatory": False,
        "declaration": (
            "Smoke only (2 questions x 4 profiles x 2 repetitions): profile "
            "isolation and effectively invoked tools. Not a confirmatory "
            "estimate. Provider tokens are recorded as supplied; absent "
            "usage is declared absent, never estimated as billing."),
        "started_at": datetime.datetime.now(datetime.timezone.utc).isoformat(),
        "pinned_revision": pinned,
        "head_revision": head,
        "revision_match": bool(pinned) and pinned == head,
        "seed": args.seed,
        "execution_order": [session["session_id"] for session in plan],
        "corpus": {
            "path": args.corpus,
            "sha256": hashlib.sha256(corpus_bytes).hexdigest(),
            "cases": [case["id"] for case in cases],
            "questions": [
                {"id": case["id"], "query": case["query"], "tree": case["tree"],
                 "required": list((case.get("ground_truth") or {}).get("required") or [])}
                for case in cases
            ],
        },
        "arms": {
            name: {"allowed": list(ARM_TOOL_NAMES[name]),
                   "denied": list(ARM_DENIED_TOOLS[name])}
            for name in arms
        },
        "strata": strata,
        "index": {"backend_profile": "full",
                  "warmed_by": "build_executor index warmup (arms C/D)"},
        "budget": {"max_calls": args.max_calls, "max_tokens": args.max_tokens,
                   "reps": args.reps, "forced_final": bool(args.forced_final),
                   "timeouts": timeouts},
        "provider": {"model": model_name or None, "endpoint": endpoint or None,
                     "protocol": "messages"},
        "binaries": {"server": args.server or None,
                     "lsp_server": args.lsp_server,
                     "guard_mcp": selected_guard or None,
                     "guard_stratum": args.guard_stratum},
        "hashes": {
            "server_sha256": _sha256_of(args.server),
            "lsp_server_sha256": _sha256_of(args.lsp_server),
            "guard_mcp_sha256": _sha256_of(selected_guard),
            "corpus_sha256": hashlib.sha256(corpus_bytes).hexdigest(),
        },
        "versions": {
            "python": sys.version.split()[0],
            "rg": _version_of(["rg", "--version"]) if shutil.which("rg") else "unavailable",
            "git": _version_of(["git", "--version"]),
            "find": _version_of(["find", "--version"]) if shutil.which("find") else "unavailable",
            "cognicode_mcp": _version_of([args.server, "--version"]) if _executable(args.server) else "unavailable",
            "rust_analyzer": _version_of([args.lsp_server, "--version"]) if _executable(args.lsp_server) else "unavailable",
            "guard_mcp": _version_of([selected_guard, "--version"]) if _executable(selected_guard) else "unavailable",
            "runner_head": head,
        },
        "command": command,
    }
    provider_configured = bool(endpoint and model_name and token)
    by_id = {case["id"]: case for case in cases}
    runs: list[dict] = []

    def session_fields(session: dict) -> dict:
        return {
            "session_id": session["session_id"],
            "rep": session["rep"],
            "position": session["position"],
            "seed": args.seed,
            "stratum": args.guard_stratum if session["arm"] == "D" else None,
        }

    for session in plan:
        case = by_id[session["case"]]
        arm = session["arm"]
        tree = trees[case["tree"]]
        root = str((Path(repo) / tree["path"]).resolve())
        if not provider_configured:
            record = _not_run_record(case, arm, tree["id"],
                                     "model of the machine is not configured")
            record["timeouts"] = timeouts
            record["invoked_tools"] = []
            record.update(session_fields(session))
            runs.append(record)
            print(f"{session['session_id']:<55} NOT_RUN (model not configured)")
            continue
        if arm == "D" and selected_stratum["status"] == "NOT_RUN":
            record = _not_run_record(case, arm, tree["id"],
                                     selected_stratum.get("cause", "stratum NOT_RUN"))
            record["timeouts"] = timeouts
            record["invoked_tools"] = []
            record.update(session_fields(session))
            runs.append(record)
            print(f"{session['session_id']:<55} NOT_RUN ({record['error']})")
            continue
        model = Model(endpoint, model_name, token, timeout=args.model_timeout)
        executor = None
        try:
            executor, tools, setup_ms = build_executor(
                arm, args.server, args.lsp_server, root,
                shell_timeout_s=args.shell_timeout, lsp_wait_s=args.lsp_wait,
                guard_server=selected_guard)
            result = run_case(executor, model, case, arm, tools,
                              args.max_calls, args.max_tokens,
                              forced_final=args.forced_final)
        except Exception as error:  # noqa: BLE001 - a fallen session keeps its record
            cause = f"{type(error).__name__}: {error}"[:300]
            record = _not_run_record(case, arm, tree["id"], cause)
            if "not executable" not in cause:
                record["status"] = "session_error"
            record["provider_usage"] = model.usage_snapshot()
            record["model_calls"] = list(model.per_call)
            record["timeouts"] = timeouts
            record["invoked_tools"] = []
            record.update(session_fields(session))
            runs.append(record)
            print(f"{session['session_id']:<55} {record['status']}={cause}")
            continue
        finally:
            if executor is not None:
                executor.close()  # type: ignore[attr-defined]
        result["tree"] = tree["id"]
        result["answer"] = redact(result["answer"])
        result["evaluation"] = evaluate_answer(result["answer"], case, root, pinned, head)
        result["phases"]["session_setup_ms"] = round(setup_ms, 1)
        result["wall_ms"] = round(setup_ms + result["phases"]["wall_ms"], 1)
        result["timeouts"] = timeouts
        result.update(session_fields(session))
        runs.append(result)
        print(
            f"{session['session_id']:<55} status={result['status']} "
            f"verdict={result['evaluation']['verdict']} invoked={result['invoked_tools']}"
        )
    summary: dict = {
        "sessions": len(runs),
        "completed": sum(1 for run in runs if run["status"] == "completed"),
        "not_run": sum(1 for run in runs if run["status"] in ("NOT_RUN", "session_error")),
        "confirmatory": False,
        "provider_usage_absent_sessions": [
            run.get("session_id") for run in runs if run.get("provider_usage") is None
        ],
        "by_arm": {},
    }
    for arm in arms:
        arm_runs = [run for run in runs if run["arm"] == arm]
        verdicts: dict[str, int] = {}
        for run in arm_runs:
            verdict = (run.get("evaluation") or {}).get("verdict", "unknown")
            verdicts[verdict] = verdicts.get(verdict, 0) + 1
        summary["by_arm"][arm] = {
            "sessions": len(arm_runs),
            "correct": verdicts.get("correct", 0),
            "verdicts": verdicts,
            "invoked_tools": sorted({tool for run in arm_runs
                                     for tool in run.get("invoked_tools", [])}),
            "provider_input_tokens": sum(
                (run.get("provider_usage") or {}).get("input_tokens", 0) for run in arm_runs),
            "provider_output_tokens": sum(
                (run.get("provider_usage") or {}).get("output_tokens", 0) for run in arm_runs),
            "tool_bytes": sum(run["tool_io"]["bytes"] for run in arm_runs),
        }
    report = {"manifest": manifest, "runs": runs, "summary": summary}
    text = json.dumps(report, indent=2)
    if args.out:
        Path(args.out).write_text(text + "\n", encoding="utf-8")
    print(json.dumps(summary, indent=2))
    return 0


def _run_cib04(args, repo: str, corpus: dict, cases: list[dict], trees: dict,
               endpoint: str, model_name: str, token: str,
               redact: Callable[[str], str], command: list[str],
               kind: str = "cib04") -> int:
    """The CIB-04 pilot receipt: pilot split x profiles A-D x 2 replicas.

    Frozen in cib04_preregistro.md (the first commit of this branch):
    8 prompt-cases (4 questions x 2 replicas) x 4 profiles x 1 rep = 32
    sessions in a seed-shuffled recorded order. The runner corpus carries
    prompts only -- no gold -- so the runner evaluation here is deferred:
    answers are scored blind afterwards with the CIB-03 corpus scorer, and
    the scores are sealed before the arm labels are unmasked (see the
    preregistration). The receipt is rewritten after every session, so an
    interrupted attempt keeps every record produced so far and the rest
    stays NOT_RUN by absence, declared incomplete in the manifest summary.
    """
    import datetime  # only the receipt stamps a moment

    arms = [name.strip() for name in (args.arms or "A,B,C,D").split(",") if name.strip()]
    unknown = [name for name in arms if name not in PROFILES]
    if unknown or not arms:
        print(f"unknown CIB-04 profiles: {unknown or arms}; expected from {PROFILES}",
              file=sys.stderr)
        return 2
    timeouts = {"model_s": args.model_timeout, "shell_s": args.shell_timeout,
                "lsp_wait_s": args.lsp_wait}
    corpus_bytes = Path(args.corpus).read_bytes()
    strata = cib02_strata(args.guard_stratum, args.guard_server,
                          args.guard_local_server)
    selected_guard = (args.guard_server if args.guard_stratum == "published"
                      else args.guard_local_server)
    selected_stratum = strata[args.guard_stratum]
    plan = cib02_plan(cases, arms, 1, args.seed)
    prereg_path = Path(repo) / "scripts" / "measure" / f"{kind}_preregistro.json"
    manifest = {
        "kind": "cib04-pilot-receipt" if kind == "cib04" else "cib06-gate-receipt",
        "version": 1,
        "confirmatory": False,
        "declaration": (
            "CIB-04 pilot (CGH-349): 4 pilot questions x 2 replicas x 4 "
            "profiles = 32 sessions. Scoring is deferred to blind "
            "post-sealing evaluation with the CIB-03 corpus scorer; the "
            "runner verdict here is deferred_blind_scoring, never a score. "
            "Corpus seal SEALED_UNSIGNED_PENDING_HUMAN_SIGNATURE. Provider "
            "tokens are recorded as supplied; absent usage is absent."
            if kind == "cib04" else
            "CIB-06 Fase A gate (CGH-351): dev questions x 2 replicas x "
            "selected profiles under the corrected design (exploration "
            "budget plus one forced final round on exhaustion). Scoring "
            "is deferred to blind post-sealing evaluation with the CIB-03 "
            "corpus scorer; the runner verdict here is "
            "deferred_blind_scoring, never a score. Corpus seal "
            "SEALED_UNSIGNED_PENDING_HUMAN_SIGNATURE. Provider tokens are "
            "recorded as supplied; absent usage is absent."),
        "started_at": datetime.datetime.now(datetime.timezone.utc).isoformat(),
        "split": "pilot" if kind == "cib04" else "dev",
        "seed": args.seed,
        "execution_order": [session["session_id"] for session in plan],
        "sessions_planned": len(plan),
        "preregistration": {
            "path": f"scripts/measure/{kind}_preregistro.json",
            "sha256": _sha256_of(str(prereg_path)) if prereg_path.is_file() else None,
        },
        "corpus": {
            "path": args.corpus,
            "sha256": hashlib.sha256(corpus_bytes).hexdigest(),
            "cases": [case["id"] for case in cases],
            "questions": [
                {"id": case["id"], "question_id": _sealed_meta(case)["question_id"],
                 "replica_index": _sealed_meta(case)["replica_index"],
                 "tree": case["tree"], "pinned_commit": _sealed_meta(case)["pinned_commit"]}
                for case in cases
            ],
        },
        "arms": {
            name: {"allowed": list(ARM_TOOL_NAMES[name]),
                   "denied": list(ARM_DENIED_TOOLS[name])}
            for name in arms
        },
        "strata": strata,
        "index": {"backend_profile": "full",
                  "warmed_by": "build_executor index warmup (arms C/D)"},
        "budget": {"max_calls": args.max_calls, "max_tokens": args.max_tokens,
                   "reps": 1, "forced_final": kind == "cib06",
                   "timeouts": timeouts},
        "provider": {"model": model_name or None, "endpoint": endpoint or None,
                     "protocol": "messages"},
        "binaries": {"server": args.server or None,
                     "lsp_server": args.lsp_server,
                     "guard_mcp": selected_guard or None,
                     "guard_stratum": args.guard_stratum},
        "hashes": {
            "server_sha256": _sha256_of(args.server),
            "lsp_server_sha256": _sha256_of(args.lsp_server),
            "guard_mcp_sha256": _sha256_of(selected_guard),
            "corpus_sha256": hashlib.sha256(corpus_bytes).hexdigest(),
        },
        "versions": {
            "python": sys.version.split()[0],
            "rg": _version_of(["rg", "--version"]) if shutil.which("rg") else "unavailable",
            "git": _version_of(["git", "--version"]),
            "find": _version_of(["find", "--version"]) if shutil.which("find") else "unavailable",
            "cognicode_mcp": _version_of([args.server, "--version"]) if _executable(args.server) else "unavailable",
            "rust_analyzer": _version_of([args.lsp_server, "--version"]) if _executable(args.lsp_server) else "unavailable",
            "guard_mcp": _version_of([selected_guard, "--version"]) if _executable(selected_guard) else "unavailable",
            "runner_head": _head_sha(repo),
        },
        "command": command,
    }
    provider_configured = bool(endpoint and model_name and token)
    by_id = {case["id"]: case for case in cases}
    runs: list[dict] = []

    def session_fields(session: dict, case: dict) -> dict:
        meta = _sealed_meta(case)
        return {
            "session_id": session["session_id"],
            "rep": session["rep"],
            "position": session["position"],
            "seed": args.seed,
            "stratum": args.guard_stratum if session["arm"] == "D" else None,
            "question_id": meta["question_id"],
            "replica_index": meta["replica_index"],
            "difficulty": meta["difficulty"],
            "family": meta["family"],
            "question_repo": meta["repo"],
            "pinned_commit": meta["pinned_commit"],
            "negative_design": meta["negative_design"],
        }

    def write_report(complete: bool) -> None:
        summary: dict = {
            "sessions_planned": len(plan),
            "sessions_recorded": len(runs),
            "complete": complete,
            "completed": sum(1 for run in runs if run["status"] == "completed"),
            "not_run": sum(1 for run in runs if run["status"] in ("NOT_RUN", "session_error")),
            "confirmatory": False,
            "provider_usage_absent_sessions": [
                run.get("session_id") for run in runs if run.get("provider_usage") is None
            ],
            "by_arm": {},
        }
        for arm in arms:
            arm_runs = [run for run in runs if run["arm"] == arm]
            verdicts: dict[str, int] = {}
            for run in arm_runs:
                verdict = (run.get("evaluation") or {}).get("verdict", "unknown")
                verdicts[verdict] = verdicts.get(verdict, 0) + 1
            summary["by_arm"][arm] = {
                "sessions": len(arm_runs),
                "verdicts": verdicts,
                "invoked_tools": sorted({tool for run in arm_runs
                                         for tool in run.get("invoked_tools", [])}),
                "provider_input_tokens": sum(
                    (run.get("provider_usage") or {}).get("input_tokens", 0) for run in arm_runs),
                "provider_output_tokens": sum(
                    (run.get("provider_usage") or {}).get("output_tokens", 0) for run in arm_runs),
                "tool_bytes": sum(run["tool_io"]["bytes"] for run in arm_runs),
            }
        report = {"manifest": manifest, "runs": runs, "summary": summary}
        if args.out:
            Path(args.out).write_text(json.dumps(report, indent=2) + "\n",
                                      encoding="utf-8")

    for session in plan:
        case = by_id[session["case"]]
        arm = session["arm"]
        tree = trees[case["tree"]]
        root = str((Path(repo) / tree["path"]).resolve())
        if not provider_configured:
            record = _not_run_record(case, arm, tree["id"],
                                     "model of the machine is not configured")
            record["timeouts"] = timeouts
            record["invoked_tools"] = []
            record.update(session_fields(session, case))
            runs.append(record)
            write_report(False)
            print(f"{session['session_id']:<55} NOT_RUN (model not configured)", flush=True)
            continue
        if arm == "D" and selected_stratum["status"] == "NOT_RUN":
            record = _not_run_record(case, arm, tree["id"],
                                     selected_stratum.get("cause", "stratum NOT_RUN"))
            record["timeouts"] = timeouts
            record["invoked_tools"] = []
            record.update(session_fields(session, case))
            runs.append(record)
            write_report(False)
            print(f"{session['session_id']:<55} NOT_RUN ({record['error']})", flush=True)
            continue
        model = Model(endpoint, model_name, token, timeout=args.model_timeout)
        executor = None
        try:
            executor, tools, setup_ms = build_executor(
                arm, args.server, args.lsp_server, root,
                shell_timeout_s=args.shell_timeout, lsp_wait_s=args.lsp_wait,
                guard_server=selected_guard)
            result = run_case(executor, model, case, arm, tools,
                              args.max_calls, args.max_tokens,
                              forced_final=kind == "cib06")
        except Exception as error:  # noqa: BLE001 - a fallen session keeps its record
            cause = f"{type(error).__name__}: {error}"[:300]
            record = _not_run_record(case, arm, tree["id"], cause)
            if "not executable" not in cause:
                record["status"] = "session_error"
            record["provider_usage"] = model.usage_snapshot()
            record["model_calls"] = list(model.per_call)
            record["timeouts"] = timeouts
            record["invoked_tools"] = []
            record.update(session_fields(session, case))
            runs.append(record)
            write_report(False)
            print(f"{session['session_id']:<55} {record['status']}={cause}", flush=True)
            continue
        finally:
            if executor is not None:
                executor.close()  # type: ignore[attr-defined]
        result["tree"] = tree["id"]
        result["answer"] = redact(result["answer"])
        tree_head = _head_sha(root)
        result["evaluation"] = {
            "verdict": "deferred_blind_scoring",
            "citations": parse_citations(result["answer"]),
            "tree_head": tree_head,
            "pinned_commit": _sealed_meta(case)["pinned_commit"],
            "revision_match": tree_head == _sealed_meta(case)["pinned_commit"],
        }
        result["phases"]["session_setup_ms"] = round(setup_ms, 1)
        result["wall_ms"] = round(setup_ms + result["phases"]["wall_ms"], 1)
        result["timeouts"] = timeouts
        result.update(session_fields(session, case))
        runs.append(result)
        write_report(False)
        print(
            f"{session['session_id']:<55} status={result['status']} "
            f"invoked={result['invoked_tools']}", flush=True)
    write_report(True)
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--server", default="", help="path to the cognicode-mcp binary (required unless --cib01 arm A only)")
    parser.add_argument("--corpus", required=True, help="the frozen corpus of cases")
    parser.add_argument("--repo", default=".", help="the checkout the corpus is frozen against")
    parser.add_argument("--arm", default="with_pack", choices=sorted(set(ARM_TOOLS) | set(CIB01_ARMS) | set(PROFILES)))
    parser.add_argument("--cib01", action="store_true", help="run the CIB-01 arms and write the four-run receipt")
    parser.add_argument("--cib02", action="store_true", help="run the CIB-02 smoke (2x4x2) and write its receipt")
    parser.add_argument("--cib04", action="store_true", help="run the CIB-04 pilot (8 prompt-cases x4 profiles = 32 sessions) and write its receipt incrementally")
    parser.add_argument("--cib06", action="store_true", help="run a CIB-06 sealed-corpus phase (dev gate A/C or B/D shards) with the corrected design and write its receipt incrementally")
    parser.add_argument("--forced-final", action="store_true", help="enable the CIB-06 forced final round on budget exhaustion (with --cib02 smoke repeat; --cib06 always forces)")
    parser.add_argument("--arms", default="A,C", help="comma separated arms/profiles (with --cib01 or --cib02)")
    parser.add_argument("--reps", type=int, default=2, help="repetitions per profile in the CIB-02 smoke")
    parser.add_argument("--seed", type=int, default=347, help="seed of the recorded CIB-02 shuffled order")
    parser.add_argument("--guard-server", default=os.environ.get("COGNICODE_GUARD_MCP_SERVER", "cognicode-guard-mcp"),
                        help="path to the published cognicode-guard-mcp binary (CIB-02 profile D)")
    parser.add_argument("--guard-local-server", default="",
                        help="path to the local opt-in cognicode-guard-mcp binary (CIB-02 stratum)")
    parser.add_argument("--guard-stratum", default="published", choices=("published", "local-optin"),
                        help="Guard stratum selected for profile D in the CIB-02 smoke")
    parser.add_argument("--lsp-server", default=os.environ.get("COGNICODE_LSP_SERVER", "rust-analyzer"),
                        help="path to the rust-analyzer binary of the CIB-01 C arm")
    parser.add_argument("--model", default="", help="the model to call; the default of the runtime")
    parser.add_argument("--auth-file", default=None, help="the credential file of the runtime")
    parser.add_argument("--cases", default="", help="the ids of the cases to run, comma separated")
    parser.add_argument("--max-calls", type=int, default=8)
    parser.add_argument("--max-tokens", type=int, default=1200)
    parser.add_argument("--model-timeout", type=float, default=120.0)
    parser.add_argument("--shell-timeout", type=float, default=30.0)
    parser.add_argument("--lsp-wait", type=float, default=60.0)
    parser.add_argument("--out", help="write the JSON report here")
    args = parser.parse_args(argv)
    command = list(argv) if argv is not None else list(sys.argv[1:])

    repo = str(Path(args.repo).resolve())
    corpus = json.loads(Path(args.corpus).read_text(encoding="utf-8"))
    endpoint, model_name, token = runtime_configuration(args.model or None, args.auth_file)
    if not (endpoint and model_name and token) and not args.cib01 and not args.cib02 and not args.cib04 and not args.cib06:
        print("the model of the machine is not configured", file=sys.stderr)
        return 2
    redact = redactor(repo)

    wanted = {name.strip() for name in args.cases.split(",") if name.strip()}
    cases = [
        case for case in corpus["cases"]
        if not case.get("negative") and (not wanted or case["id"] in wanted)
    ]
    trees = {tree["id"]: tree for tree in corpus["trees"]}
    if args.cib01:
        return _run_cib01(args, repo, corpus, cases, trees, endpoint, model_name,
                          token, redact, command)
    if args.cib02:
        return _run_cib02(args, repo, corpus, cases, trees, endpoint, model_name,
                          token, redact, command)
    if args.cib04:
        return _run_cib04(args, repo, corpus, cases, trees, endpoint, model_name,
                          token, redact, command)
    if args.cib06:
        return _run_cib04(args, repo, corpus, cases, trees, endpoint, model_name,
                          token, redact, command, kind="cib06")
    model = Model(endpoint, model_name, token, timeout=args.model_timeout)
    results = []
    for case in cases:
        tree = trees[case["tree"]]
        root = str((Path(repo) / tree["path"]).resolve())
        executor, tools, _setup_ms = build_executor(
            args.arm, args.server, args.lsp_server, root,
            shell_timeout_s=args.shell_timeout, lsp_wait_s=args.lsp_wait)
        try:
            result = run_case(executor, model, case, args.arm, tools,
                               args.max_calls, args.max_tokens)
            result["wall_ms"] = result["phases"]["wall_ms"]
            result["tree"] = tree["id"]
            result["answer"] = redact(result["answer"])
            results.append(result)
            print(
                f"{case['id']:<30} success={result['success']} calls={result['calls']} "
                f"bytes={result['bytes']} named={result['named']} discarded={result['discarded']}"
            )
        finally:
            executor.close()  # type: ignore[attr-defined]

    report = {
        "arm": args.arm,
        "host": {
            "cores": os.cpu_count(),
            "platform": platform.platform(),
            "loadavg_before": os.getloadavg(),
        },
        "model": {
            "name": model_name,
            "endpoint": endpoint,
            "protocol": "messages",
            "max_calls": args.max_calls,
            "max_tokens": args.max_tokens,
            "timeout_s": args.model_timeout,
        },
        "corpus": {
            "path": args.corpus,
            "base_revision": corpus.get("base_revision"),
            "cases": [case["id"] for case in cases],
        },
        "calls": model.calls,
        "input_tokens": model.input_tokens,
        "output_tokens": model.output_tokens,
        "cache_read_input_tokens": model.cache_read_input_tokens,
        "cache_creation_input_tokens": model.cache_creation_input_tokens,
        "reasoning_tokens": model.reasoning_tokens,
        "results": results,
    }
    report["summary"] = {
        "cases": len(results),
        "success_rate": round(sum(1 for r in results if r["success"]) / len(results), 3) if results else None,
        "mean_calls": round(sum(r["calls"] for r in results) / len(results), 2) if results else None,
        "mean_bytes": round(sum(r["bytes"] for r in results) / len(results), 1) if results else None,
        "discarded": sum(len(r["discarded"]) for r in results),
    }
    report["host"]["loadavg_after"] = os.getloadavg()
    text = json.dumps(report, indent=2)
    if args.out:
        Path(args.out).write_text(text + "\n")
    print(json.dumps(report["summary"], indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
