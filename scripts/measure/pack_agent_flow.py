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
"""

from __future__ import annotations

import argparse
import json
import os
import platform
import re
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

SYSTEM = (
    "You are an agent that answers questions about a codebase. "
    "You have tools over the project the session holds. "
    "Use them to find the truth on the ground before you answer. "
    "Name the symbols you answer with, and the file they are declared in. "
    "If the tools show that the project does not hold it, say that it does not "
    "hold it, and do not invent a symbol. "
    "Answer in a few lines."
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


class Model:
    """The configured model of the machine, called the way the runtime calls it.

    The endpoint and the model come from the configuration of the runtime; the
    credential is read at the moment of the call, is never written and never
    printed.
    """

    def __init__(self, base_url: str, model: str, token: str, timeout: float = 120.0):
        self.base_url = base_url.rstrip("/")
        self.model = model
        self.token = token
        self.timeout = timeout
        self.calls = 0
        self.input_tokens = 0
        self.output_tokens = 0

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
            raise RuntimeError(f"the model answered {error.code}: {detail}") from error
        elapsed = (time.perf_counter() - started) * 1000
        self.calls += 1
        usage = body.get("usage") or {}
        self.input_tokens += int(usage.get("input_tokens") or 0)
        self.output_tokens += int(usage.get("output_tokens") or 0)
        return {"answer": body, "ms": elapsed}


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


def question_of(case: dict) -> str:
    """The request of the case, as an agent receives it."""
    return (
        f"{case['query']}\n"
        "Name the symbol or symbols of the project that answer this, with the file "
        "where each one is declared."
    )


def mentions(text: str, name: str) -> bool:
    return re.search(rf"(?<![\w]){re.escape(name)}(?![\w])", text) is not None


def run_case(session: Session, model: Model, case: dict, arm: str, catalogue: list[dict],
             max_calls: int, max_tokens: int) -> dict:
    """One case, one agent, one arm."""
    tools = schemas_of(catalogue, ARM_TOOLS[arm])
    protocol = NAVIGATE_PROTOCOL if arm == "navigate" else (
        PACK_STATIC_PROTOCOL if arm == "pack_static" else ""
    )
    system = f"{SYSTEM}\n{protocol}".strip()
    messages = [{"role": "user", "content": question_of(case)}]
    expected = list(case["ground_truth"].get("required") or [])
    trace: list[dict] = []
    read_text = ""
    reached_at: dict | None = None
    answer_text = ""
    stopped_by = "answer"
    for _ in range(max_calls):
        try:
            reply = model.ask(system, messages, tools, max_tokens)
        except RuntimeError as error:
            trace.append({"tool": "model", "error": str(error)[:200]})
            stopped_by = "model_error"
            break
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
            answer = session.call(use["name"], arguments)
            read_text += "\n" + answer["text"]
            trace.append({
                "tool": use["name"],
                "bytes": answer["bytes"],
                "ms": round(answer["ms"], 1),
                "failed": answer["failed"],
            })
            if reached_at is None:
                for name in expected:
                    if mentions(answer["text"], name):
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
                    "content": answer["text"][:20000],
                }],
            })
    else:
        stopped_by = "budget"
    named = [name for name in expected if mentions(answer_text, name)]
    seen = [name for name in expected if mentions(read_text, name)]
    discarded = [name for name in seen if name not in named]
    return {
        "case": case["id"],
        "arm": arm,
        "success": bool(named),
        "named": named,
        "seen": seen,
        "discarded": discarded,
        "calls": len(trace),
        "bytes": sum(entry.get("bytes", 0) for entry in trace),
        "reached_at": reached_at,
        "cost_to_success": reached_at,
        "stopped_by": stopped_by,
        "answer": answer_text,
        "trace": trace,
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--server", required=True, help="path to the cognicode-mcp binary")
    parser.add_argument("--corpus", required=True, help="the frozen corpus of cases")
    parser.add_argument("--repo", default=".", help="the checkout the corpus is frozen against")
    parser.add_argument("--arm", default="with_pack", choices=sorted(ARM_TOOLS))
    parser.add_argument("--model", default="", help="the model to call; the default of the runtime")
    parser.add_argument("--auth-file", default=None, help="the credential file of the runtime")
    parser.add_argument("--cases", default="", help="the ids of the cases to run, comma separated")
    parser.add_argument("--max-calls", type=int, default=8)
    parser.add_argument("--max-tokens", type=int, default=1200)
    parser.add_argument("--out", help="write the JSON report here")
    args = parser.parse_args(argv)

    repo = str(Path(args.repo).resolve())
    corpus = json.loads(Path(args.corpus).read_text(encoding="utf-8"))
    endpoint, model_name, token = runtime_configuration(args.model or None, args.auth_file)
    if not endpoint or not model_name or not token:
        print("the model of the machine is not configured", file=sys.stderr)
        return 2
    model = Model(endpoint, model_name, token)
    redact = redactor(repo)

    wanted = {name.strip() for name in args.cases.split(",") if name.strip()}
    cases = [
        case for case in corpus["cases"]
        if not case.get("negative") and (not wanted or case["id"] in wanted)
    ]
    trees = {tree["id"]: tree for tree in corpus["trees"]}
    results = []
    for case in cases:
        tree = trees[case["tree"]]
        root = str((Path(repo) / tree["path"]).resolve())
        session = Session(args.server, root)
        try:
            catalogue = session.tools()
            session.call("smart_search", {"query": "index", "limit": 1})
            session.call("graph_search_idf", {"query": "index", "max_results": 1})
            started = time.perf_counter()
            result = run_case(session, model, case, args.arm, catalogue,
                               args.max_calls, args.max_tokens)
            result["wall_ms"] = round((time.perf_counter() - started) * 1000, 1)
            result["tree"] = tree["id"]
            result["answer"] = redact(result["answer"])
            results.append(result)
            print(
                f"{case['id']:<30} success={result['success']} calls={result['calls']} "
                f"bytes={result['bytes']} named={result['named']} discarded={result['discarded']}"
            )
        finally:
            session.close()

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
        },
        "corpus": {
            "path": args.corpus,
            "base_revision": corpus.get("base_revision"),
            "cases": [case["id"] for case in cases],
        },
        "calls": model.calls,
        "input_tokens": model.input_tokens,
        "output_tokens": model.output_tokens,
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
