#!/usr/bin/env python3
"""Mide cuanto cuesta llegar a lo que una tarea necesita desde un `pack`.

Abre sesiones MCP reales (`--profile full`) y compara los brazos que un agente
tiene delante para llegar a la verdad terreno de una tarea:

* `pack_only`: una llamada a `pack` y lo que trae. El pack estatico.
* `pack_links`: el mismo `pack` y despues SOLO los enlaces `_links` que la
  respuesta ofrece para el nivel que la tarea necesita —los hechos:
  `read-range`, `inspect-contract` y `trace-consumers`—, con los argumentos que
  traen.
* `pack_links_inferred`: los mismos hechos y ademas los dos niveles que el
  grafo infiere (`inspect-component`, `inspect-overview`), que el propio enlace
  declara como inferencias y no como hechos del codigo.
* `files`: lo que haria hoy un agente sin grafo: `git grep -l -w` por las
  palabras de la peticion y leer entero cada fichero que casa.

Por brazo y tarea: llamadas, tokens reales con tokenizador, bytes que lee el
agente y exito contra la verdad terreno, con los falsos descartes (la verdad
terreno que era alcanzable en el arbol medido y el brazo no encontro). Ademas:
la autoridad de cada enlace que se siguio (ninguno ensancha permisos si todos
son `read`) y el consejo de parada que dio el `pack`.

Dos modos, el mismo instrumento:

* `--corpus <fichero>` mide sobre un corpus congelado. Por defecto es el de
  CPK-06 (`crates/cognicode-core/testdata/pack_eval/corpus.json`), con sus
  tres arboles y sus 22 casos.
* `--corpus ""` conserva el fixture escrito en este script, con `hub` y doce
  llamantes.

Alcance, dicho sin adornos: la politica de seguimiento es determinista (no es
un agente real), el fixture es pequeno, y la comparacion vale dentro de un
mismo binario, un mismo arbol y una misma revision. Los tokens se cuentan con
un tokenizador real y nombrado en el informe; cuando el tokenizador no esta,
los tokens se quedan sin medir y el informe lo dice, en vez de convertir bytes
en tokens con una regla inventada.

Uso: pack_levels_walk.py --binary <cognicode-mcp> --out informe.json
"""

from __future__ import annotations

import argparse
import importlib.util
import json
import os
import platform
import re
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Any

HERE = Path(__file__).resolve().parent
REPO_ROOT = HERE.parent.parent

# El corpus congelado de CPK-06 (CGH-106). Es el que trae la verdad terreno
# escrita a mano; este instrumento no inventa otro.
DEFAULT_CORPUS = "crates/cognicode-core/testdata/pack_eval/corpus.json"

# El tokenizador que cuenta lo que lee el agente: el BPE `o200k_base`, que
# se cuenta con `tiktoken`. El nombre y la version van en el informe, y
# cuando la biblioteca no esta, los tokens no se miden.
TOKENIZER_LIBRARY = "tiktoken"
TOKENIZER_ENCODING = "o200k_base"

# El tokenizador que publica el servidor MCP: `lexical-v1`, exacto para si
# mismo (`application/context_pack/measure.rs`). Se le pide al `pack` para que
# su presupuesto se mida en tokens exactos y no en una cota de bytes.
PACK_TOKENIZER = "lexical-v1"

# La escalera de niveles de un `pack` (`pack_navigation_links` en
# `interface/hateoas.rs`): los tres primeros son hechos del codigo y los dos
# ultimos son inferencias del grafo, y el enlace lo dice en su razon.
FACT_RELS = ("read-range", "inspect-contract", "trace-consumers")
INFERRED_RELS = ("inspect-component", "inspect-overview")

# Que nivel sigue cada tipo de tarea. La politica es determinista y es la misma
# para todos los brazos: lo que cambia entre brazos es la superficie (seguir o
# no los enlaces), nunca el criterio.
FOLLOW_BY_TASK = {
    "locate": ("read-range", "inspect-contract"),
    "diagnose": ("read-range", "inspect-contract", "trace-consumers"),
    "impact": ("inspect-contract", "trace-consumers"),
    "edit": ("read-range", "inspect-contract"),
}

# Plazo de cada llamada a git: un comando que no responde deja la medicion
# colgada sin decir quien se colgo.
GIT_DEADLINE_SECONDS = 120


# ---- el tokenizador ---------------------------------------------------------


_TOKENIZER: dict[str, Any] = {
    "library": TOKENIZER_LIBRARY,
    "encoding": TOKENIZER_ENCODING,
    "version": None,
    "available": False,
    "reason": None,
}
_ENCODING: Any = None


def tokenizer() -> dict[str, Any]:
    """El tokenizador que cuenta, con su version, o el motivo de no tenerlo.

    La carga es perezosa y el fallo se remembers: el informe declara una vez
    si los tokens se midieron y con que, y no se inventa una conversion de
    bytes cuando el tokenizador no esta.
    """
    global _ENCODING
    if _TOKENIZER["version"] is not None or _TOKENIZER["reason"] is not None:
        return _TOKENIZER
    try:
        import tiktoken  # noqa: PLC0415 - la dependencia es opcional y se declara
    except Exception as error:  # pragma: no cover - depende de la maquina
        _TOKENIZER["reason"] = f"{TOKENIZER_LIBRARY} is not importable here: {error}"
        return _TOKENIZER
    try:
        _ENCODING = tiktoken.get_encoding(TOKENIZER_ENCODING)
    except Exception as error:  # pragma: no cover - depende de la maquina
        _TOKENIZER["reason"] = (
            f"the encoding {TOKENIZER_ENCODING} could not be loaded: {error}"
        )
        return _TOKENIZER
    _TOKENIZER["version"] = getattr(tiktoken, "__version__", "unknown")
    _TOKENIZER["available"] = True
    return _TOKENIZER


def tokens_of(text: str) -> int | None:
    """Los tokens del texto, o `None` cuando no hay tokenizador."""
    tokenizer()
    if not _TOKENIZER["available"]:
        return None
    return len(_ENCODING.encode(text, disallowed_special=()))


# ---- la redaccion -------------------------------------------------------------


# Las rutas de la maquina no son un dato del proyecto: la raiz del arbol y el
# home del usuario son `<repo>` y `<home>` en todo lo que se escribe.
_REDACTIONS: list[tuple[str, str]] = []


def redact(text: str) -> str:
    for needle, name in _REDACTIONS:
        if needle and needle in text:
            text = text.replace(needle, name)
    return text


def redact_value(value: Any) -> Any:
    if isinstance(value, str):
        return redact(value)
    if isinstance(value, list):
        return [redact_value(item) for item in value]
    if isinstance(value, dict):
        return {key: redact_value(item) for key, item in value.items()}
    return value


# ---- el instrumento hermano -------------------------------------------------


def _context_pack_ab():
    """El instrumento de CPK-06: el corpus, su congelado y su sesion MCP.

    Se reusa en vez de reescribirlo: el congelado, la sesion y el vocabulario
    de los veredictos tienen una sola implementacion.
    """
    spec = importlib.util.spec_from_file_location("context_pack_ab", HERE / "context_pack_ab.py")
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules["context_pack_ab"] = module
    spec.loader.exec_module(module)
    return module


def _link_follow():
    """El contador de enlaces seguidos del repositorio (`link_follow.py`).

    Se reusa en vez de recontar los enlaces aqui: el veredicto de un `rel`
    —ofrecido, seguido, sin datos— es el del contador que ya existe.
    """
    spec = importlib.util.spec_from_file_location("link_follow", HERE / "link_follow.py")
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules["link_follow"] = module
    spec.loader.exec_module(module)
    return module


def counted_links(trace: list[dict[str, Any]]) -> dict[str, Any]:
    """Lo que el contador del repositorio dice de la traza de esta corrida.

    La traza se agrupa por sesion, como el contador la espera: un enlace
    offerings cuenta como seguido si una llamada POSTERIOR de la misma sesion
    usa su `tool` con todos sus `required_args`.
    """
    counter = _link_follow()
    sessions: dict[str, list[dict[str, Any]]] = {}
    for entry in trace:
        sessions.setdefault(str(entry.get("session", "0")), []).append(entry)
    counts = counter.follow_counts(list(sessions.values()))
    return {
        "min_offers": counter.MIN_OFFERS,
        "links": counter.report(counts),
    }


# ---- el fixture --------------------------------------------------------------


# Los hechos que el fixture fija: `hub` tiene estos llamantes, repartidos en
# ficheros distintos, y `leaf` solo uno.
CALLERS = [f"caller_{i}" for i in range(12)]


def build_fixture(project: Path) -> None:
    """`hub` con doce llamantes en cuatro ficheros y mas codigo que no lo toca."""
    src = project / "src"
    src.mkdir(parents=True, exist_ok=True)
    (src / "lib.rs").write_text(
        "pub mod a;\npub mod b;\npub mod c;\npub mod d;\npub mod noise;\n\n"
        "/// Scales a reading; the fault of the bug task is here: it must add.\n"
        "pub fn hub(x: i32) -> i32 {\n    x - 1\n}\n",
        encoding="utf-8",
    )
    for index, module in enumerate("abcd"):
        body = "use crate::hub;\n\n" + "".join(
            f"pub fn caller_{3 * index + n}() -> i32 {{\n    hub({n})\n}}\n\n" for n in range(3)
        )
        (src / f"{module}.rs").write_text(body, encoding="utf-8")
    (src / "noise.rs").write_text(
        "".join(f"pub fn unrelated_{n}(v: i32) -> i32 {{\n    v * {n} + 1\n}}\n\n" for n in range(40)),
        encoding="utf-8",
    )
    (project / "Cargo.toml").write_text(
        '[package]\nname = "levelsfix"\nversion = "0.1.0"\nedition = "2021"\n', encoding="utf-8"
    )
    # The fixture is a throwaway tree in a temporary directory. It declares a
    # local remote and signs with the identity of the machine, because a
    # repository without a remote and an identity that is not in the pool is
    # refused by the git policy of the host before the commit happens.
    for command in (
        ["git", "init", "-q"],
        ["git", "remote", "add", "origin", f"file://{project.resolve()}-origin"],
        ["git", "add", "-A"],
        ["git", "commit", "-qm", "chore: fixture"],
    ):
        subprocess.run(
            command,
            cwd=project,
            check=True,
            capture_output=True,
            timeout=GIT_DEADLINE_SECONDS,
        )


TASKS = [
    {
        "name": "architecture",
        "question": "who depends on `hub`",
        "pack": {"symbols": ["hub"], "mode": "architecture", "max_tokens": 2000},
        "follow": ["trace-consumers"],
        "grep": "hub",
        "truth": CALLERS,
    },
    {
        "name": "bug",
        "question": "`hub` returns the wrong value: read the code that is at fault",
        "pack": {"symbols": ["hub"], "mode": "diagnose", "max_tokens": 2000},
        "follow": ["read-range"],
        "grep": "hub",
        "truth": ["x - 1"],
    },
]


def mentions(text: str, name: str) -> bool:
    """La palabra completa aparece: `caller_1` no esta dentro de `caller_10`."""
    return re.search(rf"(?<![\w]){re.escape(name)}(?![\w])", text) is not None


def reached(truth: list[str], text: str) -> bool:
    """Every fact of the ground truth appears as a whole word."""
    return all(mentions(text, item) for item in truth)


def found(truth: list[str], text: str) -> int:
    return sum(1 for item in truth if mentions(text, item))


# ---- la verdad terreno del corpus --------------------------------------------


def required_names(case: dict[str, Any]) -> list[str]:
    """Los simbolos que la respuesta tiene que traer."""
    return list(case["ground_truth"].get("required") or [])


def reachable(case: dict[str, Any], tree_root: Path) -> dict[str, Any]:
    """Si la verdad terreno del caso es alcanzable en el arbol medido.

    El corpus declara el fichero y las lineas de cada simbolo en la revision
    congelada. Aqui se comprueba contra el arbol que se mide: un simbolo que
    ya no esta donde el corpus dice no es alcanzable, y un falso descarte no
    puede atribuirse al brazo.
    """
    entries = []
    for symbol in case["ground_truth"].get("symbols", []):
        lines = symbol.get("lines") or []
        path = Path(tree_root) / symbol.get("file", "")
        declared = False
        if path.is_file() and len(lines) >= 2:
            body = path.read_text(encoding="utf-8", errors="replace").splitlines()
            start, end = int(lines[0]), int(lines[1])
            window = "\n".join(body[max(start - 1, 0):end])
            declared = mentions(window, symbol.get("name", ""))
        entries.append({
            "name": symbol.get("name"),
            "file": symbol.get("file"),
            "lines": lines,
            "declared_at_the_measured_tree": declared,
        })
    if not entries:
        return {"reachable": None, "symbols": entries}
    return {"reachable": all(entry["declared_at_the_measured_tree"] for entry in entries),
            "symbols": entries}


# ---- los brazos ---------------------------------------------------------------


def pack_arguments(case: dict[str, Any], max_tokens: int) -> dict[str, Any]:
    """Los argumentos del `pack` de un caso: el mismo presupuesto en los brazos.

    El simbolo que la peticion nombra es el ancla del pack; la peticion en
    palabras es la intencion que siembra la caminata; el modo es el que el
    corpus declara para el caso.
    """
    arguments: dict[str, Any] = {
        "intent": case["query"],
        "max_tokens": max_tokens,
        "tokenizer": PACK_TOKENIZER,
    }
    if case.get("anchor"):
        arguments["symbols"] = [case["anchor"]]
    if case.get("mode"):
        arguments["mode"] = case["mode"]
    return arguments


def follow_links(
    session: Any,
    links: list[dict[str, Any]],
    rels: tuple[str, ...],
    trace: list[dict[str, Any]],
    session_name: str,
    traced: bool = True,
) -> tuple[list[str], list[dict[str, Any]], set[str]]:
    """Los enlaces del nivel que la tarea pide, con los argumentos que traen.

    Cada enlace seguido queda con su `rel`, su `tool` y su `authority`: una
    autoridad que no sea `read` ensancharia lo que la tarea puede hacer, y eso
    se reporta, no se esconde. Un enlace que el `pack` no ofrecio queda como
    `followed: false`, que es un dato del `pack`, no una exclusion.
    """
    reads: list[str] = []
    followed: list[dict[str, Any]] = []
    authorities: set[str] = set()
    for rel in rels:
        link = next((item for item in links if item.get("rel") == rel), None)
        if link is None:
            followed.append({
                "rel": rel,
                "followed": False,
                "reason": "the pack did not offer this link",
            })
            continue
        link_arguments = dict(link.get("required_args") or {})
        answer = session.call(link["tool"], link_arguments)
        reads.append(answer.get("text") or "")
        authorities.add(str(link.get("authority", "")))
        if traced:
            trace.append({
                "tool": link["tool"],
                "arguments": link_arguments,
                "links": answer.get("links") or [],
                "session": session_name,
            })
        followed.append({
            "rel": rel,
            "followed": True,
            "tool": link["tool"],
            "authority": link.get("authority"),
            "link_reason": link.get("reason"),
            "calls": 1,
            "bytes": answer.get("text_bytes", 0),
            "tokens": tokens_of(answer.get("text") or ""),
            "failed": answer.get("failed", False),
        })
    return reads, followed, authorities


def measure_pack_arm(
    session: Any,
    case: dict[str, Any],
    max_tokens: int,
    follow_rels: tuple[str, ...],
    trace: list[dict[str, Any]],
    session_name: str,
    traced: bool = True,
) -> dict[str, Any]:
    """El `pack` y, si el brazo los sigue, los enlaces del nivel que la tarea pide."""
    arguments = pack_arguments(case, max_tokens)
    reply = session.call("pack", arguments)
    answer = reply.get("answer") or {}
    if traced:
        trace.append({
            "tool": "pack",
            "arguments": arguments,
            "links": reply.get("links") or [],
            "session": session_name,
        })
    link_reads, followed, authorities = follow_links(
        session, reply.get("links") or [], follow_rels, trace, session_name, traced
    )
    text = "\n".join([reply.get("text") or "", *link_reads])
    items = answer.get("items") or []
    advisory = (answer.get("navigation") or {}).get("advisory") or {}
    return {
        "calls": 1 + len([entry for entry in followed if entry["followed"]]),
        "bytes": sum(entry.get("bytes", 0) for entry in followed) + reply.get("text_bytes", 0),
        "tokens": tokens_of(text),
        "read_text": text,
        "delivered": bool(items),
        "items": [item.get("name") for item in items if item.get("name")],
        "followed": followed,
        "links_offered": [link.get("rel") for link in (reply.get("links") or [])],
        "authorities_followed": sorted(authorities),
        "widened": sorted(authority for authority in authorities if authority != "read"),
        "stop_verdict": advisory.get("verdict"),
        "budget": answer.get("budget"),
        "failed": reply.get("failed", False),
    }


def grep_terms(query: str) -> list[str]:
    """Las palabras de la peticion que un `git grep` puede buscar."""
    return sorted({word.lower() for word in re.findall(r"[A-Za-z][A-Za-z0-9_]{2,}", query)})


def measure_files_arm(
    cwd: Path,
    pathspec: str | None,
    query: str,
) -> dict[str, Any]:
    """Lo que haria hoy un agente sin grafo: buscar por palabras y leer entero.

    Cada fichero que casa se lee entero: es lo que un agente hace cuando no
    tiene un grafo que le diga donde mirar.
    """
    terms = grep_terms(query)
    command = ["git", "grep", "-l", "-w", "-i"]
    for term in terms:
        command += ["-e", term]
    if pathspec:
        command += ["--", pathspec]
    listing = subprocess.run(
        command,
        cwd=cwd,
        capture_output=True,
        text=True,
        timeout=GIT_DEADLINE_SECONDS,
    )
    paths = [line for line in listing.stdout.splitlines() if line]
    text = ""
    for path in paths:
        candidate = Path(path)
        if not candidate.is_absolute():
            candidate = Path(cwd) / path
        if candidate.is_file():
            text += candidate.read_text(encoding="utf-8", errors="replace")
    return {
        "calls": 1 + len(paths),
        "bytes": len(listing.stdout.encode()) + len(text.encode()),
        "tokens": tokens_of(text),
        "read_text": text,
        "delivered": bool(paths),
        "files_read": len(paths),
        "terms": terms,
    }


# ---- el veredicto de un caso --------------------------------------------------


def judge(case: dict[str, Any], arm: dict[str, Any]) -> dict[str, Any]:
    """El exito del brazo contra la verdad terreno, y los falsos descartes.

    Un falso descarte es un caso cuya verdad terreno era alcanzable en el arbol
    medido y que el brazo no encontro. Un caso que ningun brazo resuelve no se
    excluye: se cuenta como falso descarte de cada brazo y se nombra.
    """
    expected = required_names(case)
    text = arm.get("read_text") or ""
    named = [name for name in expected if mentions(text, name)]
    missing = [name for name in expected if name not in named]
    if case.get("negative"):
        verdict = "false_positive" if arm.get("delivered") else "abstained_correct"
        success = verdict == "abstained_correct"
        return {"success": success, "verdict": verdict, "named": named, "missing": missing,
                "false_discard": False}
    if not expected:
        return {"success": False, "verdict": "no_ground_truth", "named": named,
                "missing": missing, "false_discard": False}
    if not missing:
        return {"success": True, "verdict": "found", "named": named, "missing": missing,
                "false_discard": False}
    verdict = "partly_found" if named else "not_found"
    return {"success": False, "verdict": verdict, "named": named, "missing": missing,
            "false_discard": True}


# ---- el modo del corpus --------------------------------------------------------


def tree_drift(repo: str, corpus: dict[str, Any]) -> list[dict[str, Any]]:
    """Si los arboles del corpus cambiaron entre la revision congelada y el HEAD.

    El corpus nombra la revision en la que se escribio. Si los arboles que
    mide son los mismos alli y aqui, el corpus aplica al checkout aunque el
    HEAD sea otro, y la comprobacion queda escrita.
    """
    base = corpus.get("base_revision")
    drift = []
    for tree in corpus.get("trees", []):
        changed = []
        if base:
            finished = subprocess.run(
                ["git", "-C", repo, "diff", "--name-only", f"{base}..HEAD", "--", tree["path"]],
                capture_output=True, text=True, timeout=GIT_DEADLINE_SECONDS,
            )
            changed = [line for line in finished.stdout.splitlines() if line]
        drift.append({
            "id": tree["id"],
            "path": tree["path"],
            "changed_since_the_frozen_revision": changed,
        })
    return drift


def measure_corpus(
    binary: Path,
    corpus: dict[str, Any],
    repo: str,
    max_tokens: int,
    wanted: set[str],
) -> tuple[dict[str, Any], list[dict[str, Any]]]:
    """Los brazos sobre los casos del corpus, con una sesion MCP por arbol."""
    harness = _context_pack_ab()
    records: dict[str, Any] = {}
    trace: list[dict[str, Any]] = []
    for tree in corpus.get("trees", []):
        cases = [
            case for case in corpus["cases"]
            if case["tree"] == tree["id"] and (not wanted or case["id"] in wanted)
        ]
        if not cases:
            continue
        root = Path(repo) / tree["path"]
        session = harness.Session(str(binary), str(root))
        try:
            harness.warm_up(session)
            for case in cases:
                record: dict[str, Any] = {
                    "case": case["id"],
                    "tree": tree["id"],
                    "task_type": case.get("task_type"),
                    "style": case.get("style"),
                    "negative": bool(case.get("negative")),
                    "ground_truth": reachable(case, root),
                }
                facts = FOLLOW_BY_TASK.get(case.get("task_type", ""), ())
                arms = {
                    "pack_only": measure_pack_arm(
                        session, case, max_tokens, (), trace,
                        f"{tree['id']}:{case['id']}:pack_only", traced=False,
                    ),
                    "pack_links": measure_pack_arm(
                        session, case, max_tokens, facts, trace,
                        f"{tree['id']}:{case['id']}:pack_links",
                    ),
                    "pack_links_inferred": measure_pack_arm(
                        session, case, max_tokens, facts + INFERRED_RELS, trace,
                        f"{tree['id']}:{case['id']}:pack_links_inferred",
                    ),
                    "files": measure_files_arm(repo, tree["path"], case["query"]),
                }
                for name, arm in arms.items():
                    verdict = judge(case, arm)
                    arm.pop("read_text", None)
                    arm["success"] = verdict["success"]
                    arm["verdict"] = verdict["verdict"]
                    arm["named"] = verdict["named"]
                    arm["missing"] = verdict["missing"]
                    arm["false_discard"] = bool(
                        verdict["false_discard"] and record["ground_truth"]["reachable"] is not False
                    )
                    record[name] = arm
                records[case["id"]] = record
        finally:
            session.close()
    return records, trace


# ---- el modo del fixture --------------------------------------------------------


def measure_fixture(binary: Path) -> tuple[dict[str, Any], list[dict[str, Any]]]:
    """El fixture escrito en este script: `hub` y doce llamantes."""
    harness = _context_pack_ab()
    records: dict[str, Any] = {}
    trace: list[dict[str, Any]] = []
    with tempfile.TemporaryDirectory() as tmp:
        project = Path(tmp) / "fixture"
        build_fixture(project)
        _REDACTIONS.append((str(project), "<fixture>"))
        cache = Path(tmp) / "cache"
        cache.mkdir()
        os.environ["XDG_CACHE_HOME"] = str(cache)
        session = harness.Session(str(binary), str(project))
        try:
            session.call("build_graph", {"directory": str(project)})
            for task in TASKS:
                arguments = dict(task["pack"])
                arguments["tokenizer"] = PACK_TOKENIZER
                reply = session.call("pack", arguments)
                answer = reply.get("answer") or {}
                trace.append({
                    "tool": "pack",
                    "arguments": arguments,
                    "links": reply.get("links") or [],
                    "session": task["name"],
                })
                reads = [reply.get("text") or ""]
                link_reads, followed, authorities = follow_links(
                    session, reply.get("links") or [], tuple(task["follow"]), trace, task["name"]
                )
                reads.extend(link_reads)
                text = "\n".join(reads)
                truth = task["truth"]
                record = {
                    "case": task["name"],
                    "question": task["question"],
                    "ground_truth": {"reachable": None, "symbols": []},
                }
                pack_only_text = reply.get("text") or ""
                missing_only = [item for item in truth if not mentions(pack_only_text, item)]
                record["pack_only"] = {
                    "calls": 1,
                    "bytes": reply.get("text_bytes", 0),
                    "tokens": tokens_of(pack_only_text),
                    "success": reached(truth, pack_only_text),
                    "verdict": "found" if not missing_only else "not_found",
                    "missing": missing_only,
                    "facts_found": f"{found(truth, pack_only_text)}/{len(truth)}",
                    "stop_verdict": ((answer.get("navigation") or {}).get("advisory") or {}).get("verdict"),
                    "links_offered": [link.get("rel") for link in (reply.get("links") or [])],
                }
                missing_links = [item for item in truth if not mentions(text, item)]
                record["pack_links"] = {
                    "calls": 1 + len([entry for entry in followed if entry["followed"]]),
                    "bytes": sum(entry.get("bytes", 0) for entry in followed) + reply.get("text_bytes", 0),
                    "tokens": tokens_of(text),
                    "success": reached(truth, text),
                    "verdict": "found" if not missing_links else "not_found",
                    "missing": missing_links,
                    "facts_found": f"{found(truth, text)}/{len(truth)}",
                    "followed": followed,
                    "authorities_followed": sorted(authorities),
                    "widened": sorted(authority for authority in authorities if authority != "read"),
                    "stop_verdict": ((answer.get("navigation") or {}).get("advisory") or {}).get("verdict"),
                }
                files = measure_files_arm(project, None, task["grep"])
                files_text = files.pop("read_text")
                files["success"] = reached(truth, files_text)
                files["verdict"] = "found" if reached(truth, files_text) else "not_found"
                files["missing"] = [item for item in truth if not mentions(files_text, item)]
                files["facts_found"] = f"{found(truth, files_text)}/{len(truth)}"
                record["files"] = files
                records[task["name"]] = record
        finally:
            session.close()
    return records, trace


# ---- el informe -----------------------------------------------------------------


def summarise(records: dict[str, Any], arms: tuple[str, ...]) -> dict[str, Any]:
    """Los numeros de cada brazo: llamadas, tokens, exito y falsos descartes."""
    summary: dict[str, Any] = {}
    for arm in arms:
        runs = [record[arm] for record in records.values() if arm in record]
        if not runs:
            continue
        positives = [run for run in runs if not run.get("negative")]
        tokens = [run["tokens"] for run in runs if run.get("tokens") is not None]
        summary[arm] = {
            "cases": len(runs),
            "positive_cases": len(positives),
            "calls_total": sum(run.get("calls", 0) for run in runs),
            "calls_mean": round(sum(run.get("calls", 0) for run in runs) / len(runs), 2),
            "bytes_total": sum(run.get("bytes", 0) for run in runs),
            "tokens_total": sum(tokens) if len(tokens) == len(runs) else None,
            "tokens_mean": round(sum(tokens) / len(tokens), 1) if tokens else None,
            "tokens_measured": len(tokens),
            "successes": sum(1 for run in runs if run.get("success")),
            "success_rate": round(sum(1 for run in runs if run.get("success")) / len(runs), 3),
            "false_discards": sum(1 for run in runs if run.get("false_discard")),
            "verdicts": _verdicts(runs),
        }
    return summary


def _verdicts(runs: list[dict[str, Any]]) -> dict[str, int]:
    counts: dict[str, int] = {}
    for run in runs:
        verdict = str(run.get("verdict"))
        counts[verdict] = counts.get(verdict, 0) + 1
    return counts


def link_summary(records: dict[str, Any]) -> dict[str, Any]:
    """Los enlaces que se ofrecieron, los que se siguieron y su autoridad."""
    offered: dict[str, int] = {}
    followed: dict[str, int] = {}
    authorities: dict[str, set[str]] = {}
    by_rel: dict[str, dict[str, Any]] = {}
    widened: list[dict[str, Any]] = []
    for record in records.values():
        for arm_name, arm in record.items():
            if not isinstance(arm, dict) or "followed" not in arm:
                continue
            for entry in arm["followed"]:
                offered[entry["rel"]] = offered.get(entry["rel"], 0) + 1
                if not entry.get("followed"):
                    continue
                followed[entry["rel"]] = followed.get(entry["rel"], 0) + 1
                authority = str(entry.get("authority"))
                authorities.setdefault(entry["rel"], set()).add(authority)
                row = by_rel.setdefault(entry["rel"], {
                    "followed": 0, "bytes": 0, "tokens": 0, "tokens_measured": 0,
                    "tools": set(), "authorities": set(),
                })
                row["followed"] += 1
                row["bytes"] += entry.get("bytes", 0)
                if entry.get("tokens") is not None:
                    row["tokens"] += entry["tokens"]
                    row["tokens_measured"] += 1
                row["tools"].add(entry.get("tool"))
                row["authorities"].add(authority)
                if authority != "read":
                    widened.append({
                        "case": record.get("case"),
                        "arm": arm_name,
                        "rel": entry["rel"],
                        "tool": entry.get("tool"),
                        "authority": authority,
                    })
    for row in by_rel.values():
        row["tools"] = sorted(tool for tool in row["tools"] if tool)
        row["authorities"] = sorted(authority for authority in row["authorities"] if authority)
        row["tokens_mean"] = round(row["tokens"] / row["followed"], 1) if row["followed"] else None
    return {
        "offered": offered,
        "followed": followed,
        "authorities": {rel: sorted(values) for rel, values in sorted(authorities.items())},
        "by_rel": by_rel,
        "widened": widened,
    }


def unresolved_cases(records: dict[str, Any], arms: tuple[str, ...]) -> list[dict[str, Any]]:
    """Los casos que ningun brazo resuelve: son un dato, no una exclusion."""
    unresolved = []
    for record in records.values():
        if not any(record.get(arm, {}).get("success") for arm in arms):
            unresolved.append({
                "case": record.get("case"),
                "tree": record.get("tree"),
                "task_type": record.get("task_type"),
                "negative": record.get("negative"),
                "missing": sorted({
                    name
                    for arm in arms
                    for name in (record.get(arm, {}).get("missing") or [])
                }),
            })
    return unresolved


def print_table(report: dict[str, Any]) -> None:
    print(f"tokenizer: {json.dumps(report['tokenizer'])}")
    corpus = report.get("corpus") or {}
    if corpus:
        print(f"corpus: {corpus.get('version')} at {corpus.get('base_revision')}, "
              f"cases: {corpus.get('cases')}")
    header = (
        f"{'arm':<22}{'calls':>7}{'c/case':>8}{'tokens':>12}{'t/case':>10}"
        f"{'bytes':>12}{'ok':>5}{'rate':>7}{'falsos':>8}"
    )
    print(header)
    for arm, metrics in (report.get("arms") or {}).items():
        print(
            f"{arm:<22}{str(metrics.get('calls_total')):>7}{str(metrics.get('calls_mean')):>8}"
            f"{str(metrics.get('tokens_total')):>12}{str(metrics.get('tokens_mean')):>10}"
            f"{str(metrics.get('bytes_total')):>12}{str(metrics.get('successes')):>5}"
            f"{str(metrics.get('success_rate')):>7}{str(metrics.get('false_discards')):>8}"
        )
    print()
    links = report.get("links") or {}
    for rel, row in (links.get("by_rel") or {}).items():
        print(
            f"  {rel:<20}{row['followed']:>6} follows{row['tokens']:>12} tokens"
            f"{str(row['tokens_mean']):>10} per follow   authority={','.join(row['authorities'])}"
        )
    print(f"  widened authority: {links.get('widened')}")
    print()
    print(f"{'case':<32}{'arm':<22}{'verdict':<18}{'missing':>10}")
    for case_id, record in (report.get("cases") or {}).items():
        for arm, metrics in record.items():
            if not isinstance(metrics, dict) or "verdict" not in metrics:
                continue
            print(
                f"{case_id:<32}{arm:<22}{str(metrics.get('verdict')):<18}"
                f"{str(metrics.get('missing') or ''):>10}"
            )


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--binary", type=Path, required=True, help="the cognicode-mcp binary")
    parser.add_argument("--corpus", default=DEFAULT_CORPUS,
                        help="the frozen corpus of cases; an empty string measures the fixture")
    parser.add_argument("--repo", default=".", help="the checkout the corpus is frozen against")
    parser.add_argument("--max-tokens", type=int, default=2000,
                        help="the budget of the pack, in tokens of the server tokenizer")
    parser.add_argument("--cases", default="", help="the ids of the cases to run, comma separated")
    parser.add_argument("--allow-revision-mismatch", action="store_true",
                        help="measure a corpus that does not match the checkout, and say so")
    parser.add_argument("--out", type=Path, help="write the JSON report here")
    parser.add_argument("--trace-out", type=Path,
                        help="write the link trace (JSONL) here, for link_follow.py")
    args = parser.parse_args(argv)
    if not args.binary.exists():
        print(f"missing cognicode-mcp: {args.binary}", file=sys.stderr)
        return 2

    harness = _context_pack_ab()
    report: dict[str, Any] = {
        "instrument": "pack_levels_walk",
        "binary": str(args.binary),
        "host": {
            "cores": os.cpu_count(),
            "loadavg_before": os.getloadavg(),
            "platform": platform.platform(),
        },
        "tokenizer": tokenizer(),
        "policy": {
            "model": "a deterministic follow policy: no language model takes part in the measurement",
            "budget": {"max_tokens": args.max_tokens, "tokenizer": PACK_TOKENIZER},
            "follow_by_task": {task: list(rels) for task, rels in FOLLOW_BY_TASK.items()},
            "fact_rels": list(FACT_RELS),
            "inferred_rels": list(INFERRED_RELS),
        },
    }

    if args.corpus:
        corpus = harness.load_corpus(args.corpus)
        repo = str(Path(args.repo).resolve())
        _REDACTIONS.extend([
            (repo, "<repo>"),
            (str(Path.home()), "<home>"),
        ])
        freeze = harness.verify_freeze(repo, corpus)
        report["corpus"] = {
            "path": args.corpus,
            "version": corpus.get("corpus_version"),
            "base_revision": corpus.get("base_revision"),
            "cases": len(corpus.get("cases", [])),
            "trees": [tree["path"] for tree in corpus.get("trees", [])],
            "freeze": freeze,
            "tree_drift": tree_drift(repo, corpus),
        }
        if not freeze["applies"] and not args.allow_revision_mismatch:
            print("the corpus does not apply to this checkout:", file=sys.stderr)
            for problem in freeze["problems"]:
                print(f"  {problem}", file=sys.stderr)
            return 2
        wanted = {name.strip() for name in args.cases.split(",") if name.strip()}
        records, trace = measure_corpus(args.binary, corpus, repo, args.max_tokens, wanted)
        arms = ("pack_only", "pack_links", "pack_links_inferred", "files")
    else:
        records, trace = measure_fixture(args.binary)
        arms = ("pack_only", "pack_links", "files")

    report["cases"] = records
    report["arms"] = summarise(records, arms)
    report["links"] = link_summary(records)
    report["link_follow"] = counted_links(trace)
    report["unresolved"] = unresolved_cases(records, arms)
    report["host"]["loadavg_after"] = os.getloadavg()
    report = redact_value(report)

    if args.trace_out:
        args.trace_out.parent.mkdir(parents=True, exist_ok=True)
        with args.trace_out.open("w", encoding="utf-8") as handle:
            for entry in redact_value(trace):
                handle.write(json.dumps(entry) + "\n")
        report["trace"] = str(args.trace_out)

    text = json.dumps(report, indent=2)
    if args.out:
        args.out.parent.mkdir(parents=True, exist_ok=True)
        args.out.write_text(text + "\n", encoding="utf-8")
    print_table(report)
    return 0


if __name__ == "__main__":
    sys.exit(main())
