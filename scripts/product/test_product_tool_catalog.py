#!/usr/bin/env python3
"""Focused black-box tests for the generated MCP tool catalog.

MEDIDO 2026-10-15. La validacion de schema vivia tras un
`try: import jsonschema / except ImportError: return`, asi que en un runner
limpio —donde `jsonschema` no esta — la comprobacion se saltaba en silencio y
el test reportaba PASS. El catalogo de tools publicado dejaba de validarse
contra su schema y el gate seguia verde.

El import NO esta guardado, y esa es la decision. El mismo requisito lo
resuelven los dos hermanos de forma distinta y por eso habia tres reglas:
`validate_schemas.py:80` levanta `RuntimeError` cuando Draft202012Validator es
None, y `test_profiles.py:66` importa sin guardar. Un import sin guardar es la
forma mas simple de las tres porque no necesita ninguna instruccion: si la
dependencia falta, `ImportError` sube, el runner lo reporta como FAIL y el
gate esta rojo. Una dependencia que falta es un fallo de infraestructura, y
por eso tiene que mostrarse como fallo y no como PASS.

La contraparte —que la dependencia este declarada en el runner— es la stage
`contract-toolchain` de `merge-gate.pipeline.kts`, que instala
`jsonschema==4.25.1` ANTES de `contracts`. Las dos mitades son necesarias:
declararla sin quitar el `try` deja el salto silencioso; quitar el `try` sin
declararla deja el CI permanentemente rojo.
"""

from __future__ import annotations

import json
import subprocess
import tempfile
from pathlib import Path

# Unguarded on purpose — see the module docstring. A missing dependency must
# fail this contract loudly, not silently skip the validation it exists for.
import jsonschema

ROOT = Path(__file__).resolve().parents[2]
GENERATOR = ROOT / "scripts/product/generate_tool_catalog.py"
SYNC = ROOT / "scripts/product/sync_tool_catalog_with_the_capture.py"
MASTER = ROOT / "crates/cognicode-core/product/tools.json"
CAPTURE = ROOT / "product/tool-catalog-runtime.json"
PROFILES = ROOT / "product/profiles.json"
SCHEMA = ROOT / "product/schemas/tools.v1.schema.json"
BASELINE = "ebdb62febc0b1a4853cdc6e172d0b6ae1fb49018"


def run(*args: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        ["python3", str(GENERATOR), *args],
        text=True,
        capture_output=True,
        check=False,
        timeout=120,
    )


def fixture() -> list[dict]:
    return [
        {
            "name": "zeta_tool",
            "description": "Zeta operation. More details.",
            "inputSchema": {"type": "object", "properties": {"value": {"type": "string"}}},
            "_meta": {
                "cognicode": {
                    "stability": "stable",
                    "category": "graph",
                    "authority": "read",
                    "requires_graph": True,
                    "requires_persistence": False,
                    "estimated_latency_ms": 120,
                }
            },
        },
        {
            "name": "alpha_tool",
            "description": "Alpha operation.",
            "inputSchema": {"type": "object"},
            "_meta": {
                "cognicode": {
                    "stability": "experimental",
                    "category": "aix",
                    "authority": "read",
                    "requires_graph": False,
                    "requires_persistence": False,
                    "estimated_latency_ms": 500,
                }
            },
        },
    ]


def test_generation_is_sorted_and_preserves_runtime_metadata() -> None:
    with tempfile.TemporaryDirectory() as directory:
        source = Path(directory) / "tools-list.json"
        output = Path(directory) / "tools.json"
        source.write_text(json.dumps(fixture()), encoding="utf-8")
        result = run(
            "--input",
            str(source),
            "--output",
            str(output),
            "--source-commit",
            BASELINE,
        )
        assert result.returncode == 0, result.stderr
        catalog = json.loads(output.read_text(encoding="utf-8"))
        assert catalog["schema_version"] == "cognicode.tools/v1"
        assert catalog["source_commit"] == BASELINE
        assert [tool["name"] for tool in catalog["tools"]] == ["alpha_tool", "zeta_tool"]
        alpha = catalog["tools"][0]
        assert alpha["stability"] == "experimental"
        assert alpha["public_profiles"] == ["experimental"]
        assert alpha["output_schema"] is None
        assert alpha["requirements"]["cache"] is None
        assert alpha["requirements_status"] == "not_declared"
        zeta = catalog["tools"][1]
        assert zeta["input_schema"] == fixture()[0]["inputSchema"]
        assert zeta["public_profiles"] == ["reviewer"]


def test_duplicate_names_are_rejected_without_output() -> None:
    with tempfile.TemporaryDirectory() as directory:
        source = Path(directory) / "tools-list.json"
        output = Path(directory) / "tools.json"
        duplicate = fixture() + [fixture()[0]]
        source.write_text(json.dumps(duplicate), encoding="utf-8")
        result = run(
            "--input",
            str(source),
            "--output",
            str(output),
            "--source-commit",
            BASELINE,
        )
        assert result.returncode != 0
        assert not output.exists()


def test_invalid_source_commit_is_rejected_without_output() -> None:
    with tempfile.TemporaryDirectory() as directory:
        source = Path(directory) / "tools-list.json"
        output = Path(directory) / "tools.json"
        source.write_text(json.dumps(fixture()), encoding="utf-8")
        result = run(
            "--input",
            str(source),
            "--output",
            str(output),
            "--source-commit",
            "not-a-sha",
        )
        assert result.returncode != 0
        assert not output.exists()


def test_committed_catalog_is_self_consistent_and_schema_valid() -> None:
    """The published catalog must be internally consistent, schema-valid,
    and describe exactly the surface the runtime exposes.

    MEDIDO 2026-10-15. Este test hacia tres preguntas y contestaba mal las
    tres:

    1. Regeneraba `tools.json` desde la captura commiteada y comparaba byte
       a byte. Eso solo puede pasar si `tools.json` es un artefacto generado,
       y no lo es: `infrastructure/tool_catalog.rs` lo declara fuente de verdad
       ("si se añade una tool, va a `tools.json` primero, luego el loader la
       expone"), y nueve campos —`limitations`, `prerequisites`,
       `follow_ups`, `required_args`, `intent_tags`, `language_scope`,
       `feature`, `impact_direction_floor`, `precision_floor`— no tienen
       origen en `_meta.cognicode`. Un generador que reconstruye el
       documento borra esos nueve y aun así el resultado valida.
    2. La captura commiteada tenía 73 tools de un commit de hace tres
       releases, y el literal `== 73` venía de ella. Ambos envejecidos por
       el mismo motivo y ninguno lo senalaba.
    3. La captura venía de un build por defecto, que oculta los tres tools
       con feature gate. Comparar eso contra el catálogo maestro mide que la
       captura esta mal, no que el catalogo este mal.

    Lo que si se puede afirmar, y es lo que importa, es que el runtime
    publica exactamente el conjunto que el documento declara. Eso se
    comprueba por nombre, que es lo que la arquitectura garantiza; el resto
    del documento es autoria humana y lo vigilan el schema y el conteo.
    """
    catalog = json.loads((ROOT / "crates/cognicode-core/product/tools.json").read_text(encoding="utf-8"))
    capture = json.loads(
        (ROOT / "product/tool-catalog-runtime.json").read_text(encoding="utf-8")
    )

    published = [tool["name"] for tool in catalog["tools"]]
    exposed = [tool["name"] for tool in capture]
    assert sorted(exposed) == sorted(published), (
        "el runtime expone un conjunto de tools distinto del que publica "
        f"product/tools.json. Solo en el runtime: "
        f"{sorted(set(exposed) - set(published))}. Solo en el catalogo: "
        f"{sorted(set(published) - set(exposed))}. Una tool que el documento "
        "publica y el runtime no expone es una promesa que el producto no "
        "cumple; una que el runtime expone y el documento no publica es una "
        "superficie sin contrato."
    )

    assert len(published) == len(set(published)), "duplicate tool names in the catalog"
    assert catalog["runtime_tool_count"] == len(catalog["tools"])

    schema = json.loads(SCHEMA.read_text(encoding="utf-8"))
    jsonschema.validate(catalog, schema)


def test_public_profiles_authorize_mutating_operations_only_for_write_profiles() -> None:
    """A mutating operation cannot be published under a read-only profile.

    Authorization is checked against the postures published in
    product/profiles.json: every profile listed in a tool's
    public_profiles must be able to perform the operation.
    """
    profiles = json.loads(PROFILES.read_text(encoding="utf-8"))
    mutating = {
        profile["id"]: profile["mutating"] for profile in profiles["profiles"]
    }
    catalog = json.loads(MASTER.read_text(encoding="utf-8"))
    for tool in catalog["tools"]:
        name = tool["name"]
        listed = tool["public_profiles"]
        assert listed, f"{name} publishes no profile"
        assert set(listed) <= set(mutating), f"{name}: unknown profile in {listed}"
        metadata = tool.get("runtime_metadata") or {}
        writes = metadata.get("authority") in {"mutating", "execute", "network"} or (
            metadata.get("mutates_workspace") is True
        ) or tool.get("authority") in {"mutating", "execute", "network"}
        if writes:
            authorized = {pid for pid, can_write in mutating.items() if can_write}
            assert set(listed) <= authorized, (
                f"{name} mutates the workspace yet is published in read-only "
                f"profiles {sorted(set(listed) - authorized)}"
            )
    by_name = {tool["name"]: tool for tool in catalog["tools"]}
    assert by_name["change"]["public_profiles"] == ["developer"]
    assert by_name["reparse_on_edit"]["public_profiles"] == ["developer"]
    # The mutating generator rule keeps the same invariant for a new tool.
    fixture_tool = {
        "name": "mutating_experimental",
        "description": "Writes. Experimental.",
        "inputSchema": {"type": "object"},
        "_meta": {
            "cognicode": {
                "stability": "experimental",
                "category": "graph",
                "authority": "mutating",
                "mutates_workspace": True,
                "requires_graph": False,
                "requires_persistence": False,
                "estimated_latency_ms": 10,
            }
        },
    }
    with tempfile.TemporaryDirectory() as directory:
        source = Path(directory) / "tools-list.json"
        output = Path(directory) / "tools.json"
        source.write_text(json.dumps([fixture_tool]), encoding="utf-8")
        result = run("--input", str(source), "--output", str(output), "--source-commit", BASELINE)
        assert result.returncode == 0, result.stderr
        entry = json.loads(output.read_text(encoding="utf-8"))["tools"][0]
        assert entry["public_profiles"] == ["developer"]


def test_sync_generation_is_identical_twice() -> None:
    """Two generations of the catalogue produce the same bytes.

    The published catalogue and capture are regenerable artifacts: running
    the merge twice over the same inputs has to produce identical output and
    leave the documents as a fixed point of --check.
    """
    with tempfile.TemporaryDirectory() as directory:
        work = Path(directory)
        master = work / "tools.json"
        capture = work / "capture.json"
        contracts = work / "contracts.json"
        master.write_text(MASTER.read_text(encoding="utf-8"), encoding="utf-8")
        capture.write_text(CAPTURE.read_text(encoding="utf-8"), encoding="utf-8")
        document = json.loads(master.read_text(encoding="utf-8"))
        contracts.write_text(
            json.dumps(
                {
                    tool["name"]: tool["output_schema"]
                    for tool in document["tools"]
                    if tool.get("output_schema") is not None
                },
                indent=2,
            ),
            encoding="utf-8",
        )
        base = [
            "python3",
            str(SYNC),
            "--master",
            str(master),
            "--capture",
            str(capture),
            "--output-contracts",
            str(contracts),
        ]
        first = subprocess.run(
            base, text=True, capture_output=True, check=False, timeout=120
        )
        assert first.returncode == 0, first.stderr
        first_master = master.read_bytes()
        first_capture = capture.read_bytes()
        second = subprocess.run(
            base, text=True, capture_output=True, check=False, timeout=120
        )
        assert second.returncode == 0, second.stderr
        assert master.read_bytes() == first_master, "master generation is not idempotent"
        assert capture.read_bytes() == first_capture, "capture generation is not idempotent"
        check = subprocess.run(
            [*base, "--check"], text=True, capture_output=True, check=False, timeout=120
        )
        assert check.returncode == 0, check.stderr


def test_generator_is_idempotent_and_detects_drift() -> None:
    """Two generations from one capture are identical bytes, and --check turns
    red when the observed catalogue is deliberately changed."""
    with tempfile.TemporaryDirectory() as directory:
        work = Path(directory)
        outputs = [work / "tools.first.json", work / "tools.second.json"]
        for output in outputs:
            result = subprocess.run(
                [
                    "python3",
                    str(GENERATOR),
                    "--input",
                    str(CAPTURE),
                    "--output",
                    str(output),
                    "--source-commit",
                    BASELINE,
                ],
                text=True,
                capture_output=True,
                check=False,
                timeout=120,
            )
            assert result.returncode == 0, result.stderr
        assert outputs[0].read_bytes() == outputs[1].read_bytes(), (
            "two generations from the same capture differ"
        )
        # Healthy control: the untouched generation is a fixed point of --check.
        healthy = subprocess.run(
            [
                "python3",
                str(GENERATOR),
                "--input",
                str(CAPTURE),
                "--output",
                str(outputs[0]),
                "--source-commit",
                BASELINE,
                "--check",
            ],
            text=True,
            capture_output=True,
            check=False,
            timeout=120,
        )
        assert healthy.returncode == 0, healthy.stderr
        # A deliberate incompatible change in the observed contract.
        drifted = json.loads(outputs[0].read_text(encoding="utf-8"))
        build_graph = next(
            tool for tool in drifted["tools"] if tool["name"] == "build_graph"
        )
        result_schema = build_graph["output_schema"]["properties"]["result"]
        result_schema["properties"].pop("budget")
        result_schema["required"].remove("budget")
        outputs[0].write_text(json.dumps(drifted, indent=2) + "\n", encoding="utf-8")
        red = subprocess.run(
            [
                "python3",
                str(GENERATOR),
                "--input",
                str(CAPTURE),
                "--output",
                str(outputs[0]),
                "--source-commit",
                BASELINE,
                "--check",
            ],
            text=True,
            capture_output=True,
            check=False,
            timeout=120,
        )
        assert red.returncode != 0, "a drifted catalogue must turn --check red"


def test_sync_check_is_red_when_an_observed_contract_is_mutated() -> None:
    """Two sync generations are identical and a deliberate shape change is caught."""
    with tempfile.TemporaryDirectory() as directory:
        work = Path(directory)
        master = work / "tools.json"
        capture = work / "capture.json"
        contracts = work / "contracts.json"
        master.write_text(MASTER.read_text(encoding="utf-8"), encoding="utf-8")
        capture.write_text(CAPTURE.read_text(encoding="utf-8"), encoding="utf-8")
        document = json.loads(master.read_text(encoding="utf-8"))
        contracts.write_text(
            json.dumps(
                {
                    tool["name"]: tool["output_schema"]
                    for tool in document["tools"]
                    if tool.get("output_schema") is not None
                },
                indent=2,
            ),
            encoding="utf-8",
        )
        base = [
            "python3",
            str(SYNC),
            "--master",
            str(master),
            "--capture",
            str(capture),
            "--output-contracts",
            str(contracts),
        ]
        healthy = subprocess.run(
            [*base, "--check"], text=True, capture_output=True, check=False, timeout=120
        )
        assert healthy.returncode == 0, healthy.stderr
        drifted = json.loads(master.read_text(encoding="utf-8"))
        build_graph = next(
            tool for tool in drifted["tools"] if tool["name"] == "build_graph"
        )
        result_schema = build_graph["output_schema"]["properties"]["result"]
        result_schema["properties"].pop("budget")
        result_schema["required"].remove("budget")
        master.write_text(json.dumps(drifted, indent=2) + "\n", encoding="utf-8")
        red = subprocess.run(
            [*base, "--check"], text=True, capture_output=True, check=False, timeout=120
        )
        assert red.returncode != 0, (
            "a deliberately incompatible published contract must turn --check red"
        )


if __name__ == "__main__":
    tests = [
        test_generation_is_sorted_and_preserves_runtime_metadata,
        test_duplicate_names_are_rejected_without_output,
        test_invalid_source_commit_is_rejected_without_output,
        test_committed_catalog_is_self_consistent_and_schema_valid,
        test_public_profiles_authorize_mutating_operations_only_for_write_profiles,
        test_sync_generation_is_identical_twice,
        test_generator_is_idempotent_and_detects_drift,
        test_sync_check_is_red_when_an_observed_contract_is_mutated,
    ]
    for test in tests:
        test()
        print(f"PASS {test.__name__}")
