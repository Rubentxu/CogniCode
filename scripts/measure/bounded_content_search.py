#!/usr/bin/env python3
"""Measure a content search over the wire, with the bound the product declares.

This is an explicit measurement instrument, not a suite test. It drives the
real MCP server over the real wire (`tools/call search_content`) and records
what the answer cost and what it said:

  - the wall time of the call, and the CPU time the server spent on it
    (read from `/proc/<pid>/stat`, so the number is the worker's own);
  - the coverage status the answer published, and whether the answer arrived
    at all — a timeout is not an answer, and an answer that never came is
    reported as such instead of as a number;
  - the files the search read, so a bounded answer can be told from a
    complete one that happens to be small.

The same instrument measures the base and the change: the only difference
between the two runs is the binary under test.

    python3 scripts/measure/bounded_content_search.py \
        --server /path/to/cognicode-mcp --workspace /path/to/corpus

The `--capture` mode writes a real `tools/list` to a file, which is how the
published catalogue's provenance is refreshed when the runtime publishes
something new.
"""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
import time
from pathlib import Path


class Server:
    """The MCP server under test, spoken to over stdio."""

    def __init__(
        self, binary: str, workspace: Path, profile: str, allow_write: bool = False
    ) -> None:
        command = [
            binary,
            "--cwd",
            str(workspace),
            "--profile",
            profile,
        ]
        if allow_write:
            # The capture has to be the whole surface: the mutating tools
            # and goals are only announced when the server may run them.
            command.append("--allow-write")
        self.process = subprocess.Popen(
            command,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            text=True,
            bufsize=1,
        )
        self.next_id = 0

    def close(self) -> None:
        try:
            if self.process.stdin:
                self.process.stdin.close()
            self.process.wait(timeout=10)
        except Exception:
            self.process.kill()

    def notify(self, method: str, params: dict | None = None) -> None:
        message = {"jsonrpc": "2.0", "method": method}
        if params is not None:
            message["params"] = params
        assert self.process.stdin is not None
        self.process.stdin.write(json.dumps(message) + "\n")
        self.process.stdin.flush()

    def call(self, method: str, params: dict | None = None, timeout: float = 300.0) -> dict:
        self.next_id += 1
        request_id = self.next_id
        message = {"jsonrpc": "2.0", "id": request_id, "method": method}
        if params is not None:
            message["params"] = params
        assert self.process.stdin is not None
        self.process.stdin.write(json.dumps(message) + "\n")
        self.process.stdin.flush()
        assert self.process.stdout is not None
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            line = self.process.stdout.readline()
            if not line:
                raise RuntimeError("the server closed the transport")
            try:
                answer = json.loads(line)
            except json.JSONDecodeError:
                continue
            if answer.get("id") == request_id:
                return answer
        raise TimeoutError(f"{method} was not answered in {timeout}s")

    def initialize(self) -> None:
        self.call(
            "initialize",
            {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": {"name": "bounded_content_search", "version": "0.0.1"},
            },
        )
        self.notify("notifications/initialized")


def cpu_seconds(pid: int) -> float:
    """The CPU the process has spent, user plus system, in seconds."""
    try:
        with open(f"/proc/{pid}/stat", encoding="utf-8") as handle:
            fields = handle.read().rsplit(") ", 1)[1].split()
        ticks = int(fields[11]) + int(fields[12])
    except (OSError, IndexError, ValueError):
        return 0.0
    return ticks / os.sysconf("SC_CLK_TCK")


def tools_of(server: Server) -> list[dict]:
    """Every tool the server publishes, following the pagination."""
    tools: list[dict] = []
    cursor = None
    for _ in range(20):
        params = {"cursor": cursor} if cursor else {}
        answer = server.call("tools/list", params)
        result = answer.get("result") or {}
        tools.extend(result.get("tools") or [])
        cursor = result.get("nextCursor")
        if not cursor:
            return tools
    return tools


def search(
    server: Server,
    pattern: str,
    regex: bool,
    max_results: int,
    timeout: float,
    repeat: int = 1,
) -> dict:
    """One content search over the wire, with what it cost and what it said.

    With `repeat` above one, the same search is made again over the same
    corpus: the first call pays the cold build of the index and the next
    ones read it, so the two costs are different numbers and both are
    reported.
    """
    pid = server.process.pid
    runs: list[dict] = []
    for _ in range(repeat):
        cpu_before = cpu_seconds(pid)
        started = time.monotonic()
        answer = server.call(
            "tools/call",
            {
                "name": "search_content",
                "arguments": {
                    "pattern": pattern,
                    "regex": regex,
                    "max_results": max_results,
                    "context_lines": 0,
                },
            },
            timeout=timeout,
        )
        wall = time.monotonic() - started
        cpu = cpu_seconds(pid) - cpu_before

        result = answer.get("result") or {}
        is_error = bool(result.get("isError"))
        body: dict = {}
        for content in result.get("content") or []:
            if content.get("type") == "text":
                try:
                    body = json.loads(content.get("text") or "{}")
                except json.JSONDecodeError:
                    body = {}
                break
        coverage = body.get("coverage") or {}
        runs.append(
            {
                "answered": not is_error and bool(body),
                "wall_s": round(wall, 3),
                "cpu_s": round(cpu, 3),
                "coverage_status": coverage.get("status"),
                "files_scanned": body.get("files_scanned"),
                "total": body.get("total"),
                "text_index": body.get("text_index"),
                "skipped_files": coverage.get("skipped_files"),
                "error": (answer.get("error") or {}).get("message"),
            }
        )
    return {"runs": runs}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--server", required=True, help="the cognicode-mcp binary")
    parser.add_argument("--workspace", required=True, help="the corpus to search")
    parser.add_argument("--pattern", default="ZZZ_NO_SUCH_TOKEN_ZZZ")
    parser.add_argument("--regex", action="store_true")
    parser.add_argument("--max-results", type=int, default=1)
    parser.add_argument("--timeout", type=float, default=300.0)
    parser.add_argument(
        "--repeat",
        type=int,
        default=1,
        help="how many times to search the same corpus over the same server",
    )
    parser.add_argument("--profile", default="full")
    parser.add_argument(
        "--allow-write",
        action="store_true",
        help="announce the mutating tools and goals too (the whole surface)",
    )
    parser.add_argument(
        "--capture",
        type=Path,
        help="write the real tools/list to this file and stop",
    )
    args = parser.parse_args()

    server = Server(args.server, Path(args.workspace), args.profile, args.allow_write)
    try:
        server.initialize()
        if args.capture:
            tools = tools_of(server)
            args.capture.write_text(
                json.dumps(tools, indent=2, ensure_ascii=False) + "\n", encoding="utf-8"
            )
            print(f"captured {len(tools)} tools into {args.capture}")
            return 0
        report = search(
            server,
            args.pattern,
            args.regex,
            args.max_results,
            args.timeout,
            args.repeat,
        )
        print(json.dumps(report, ensure_ascii=False))
        return 0 if all(run["answered"] for run in report["runs"]) else 1
    finally:
        server.close()


if __name__ == "__main__":
    sys.exit(main())
