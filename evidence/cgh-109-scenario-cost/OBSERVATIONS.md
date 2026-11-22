# CGH-109 — El coste por escenario, medido con las herramientas que esta máquina ya tiene

Fecha: 2026-11-22 · Repo `CogniCode` · base `092a82776fece22cf89fccbe1bd43930b570ea12`
· Instrumento `scripts/measure/scenario_cost.py`

## Qué se midió y desde dónde sale cada número

El informe `corpus-gates.json` de este directorio es la salida literal del
instrumento, con el comando que lo produjo dentro del propio JSON:

```sh
/usr/bin/python3 scripts/measure/scenario_cost.py corpus-gates --runs 20
```

**El tiempo de pared sale de la ruta `corpus-gates` del instrumento, no de una
lane.** Este repositorio **no tiene lane de PipelineK**: no existe ningún
`*.pipeline.kts` de puertas (los únicos del workspace son
`cognicode-guard/ci/guard-gate.pipeline.kts` y
`cognicode-explorer/explorer-gate.pipeline.kts`, que son de **otros** repos y no
se usan como puerta de este), y el commit `67c474e2` (*"chore: retirar UAT,
e2e, lanes de CI y puertas de merge (#551)"*) retiró las lanes de CI de aquí.
Lo que queda como puerta es el `justfile` (`check`, `lint`, `fmt-check`, `test`,
`gate`, `helm-lane`…) y un único workflow remoto, `.github/workflows/policy-guard.yml`.
No se ha inventado ninguna lane para poder cronometrarla.

La ruta `corpus-gates` llama a **las mismas herramientas que la puerta usaría**,
etapa por etapa, sobre el mismo corpus
(`crates/cognicode-core/testdata/mode_equivalence`), y el informe lo declara en
el campo `wall_time_source` de cada JSON.

## AC1 — ninguna etapa `not_evaluated`

El obstáculo real no era la instalación de las herramientas: `STAGES` solo
definía puertas para `rust` y `helm`, así que `java`, `kotlin`, `go` y
`terraform` caían en `not_evaluated` aunque las seis herramientas estuvieran
presentes, y el motivo que se emitía («{tool} is not installed on this host»)
era falso. La corrección:

- `STAGES` define ahora las puertas que esta máquina sostiene de verdad:
  `java` (compile con `javac`), `kotlin` (compile con `kotlinc`), `go` (build,
  vet, test, format con `go`/`gofmt`) y `terraform` (format con
  `terraform fmt -check`).
- Los motivos se separan: `NO_GATE_REASON` (no hay puerta definida para esa
  parte) y `TOOL_MISSING_REASON` (la herramienta no está en esta máquina). Los
  dos son honestos y distintos.
- El contrato `scripts/ci/test_scenario_cost.py` exige ahora que **toda** parte
  del corpus tenga puerta, de modo que una parte nueva sin puerta rompe el
  contrato en vez de quedarse en `not_evaluated` en silencio.

Verificación (V3):

```
$ grep -c not_evaluated evidence/cgh-109-scenario-cost/corpus-gates.json
0
```

Las puertas son reales, no decorativas: los overlays `malformed` fallan con su
código de salida (`javac` 1, `kotlinc` 1, `go build/vet/test` 1, `gofmt` 2,
`terraform fmt -check` 2) y los overlays `simple`/`semantic` pasan.

## AC2 — tiempo de pared por escenario, etapa por etapa

20 ejecuciones por escenario y por estado (`cold` y `after_edit`), percentiles
nearest-rank, carga media antes y después en el `host` del informe, y
`lock_wait_ms` reportado **aparte** de `compute_ms` (`lock_wait_ms_total` y
`runs_that_waited_for_a_lock`).

Host: 12 CPU lógicos, 15,3 GiB de RAM, kernel 7.0.0-43-generic.
Carga media **antes** `2.30 2.87 3.30` → **después** `3.07 4.40 4.50`.
La máquina es compartida: hay otros builds y agentes corriendo, así que cada
cifra es una medición ruidosa de host único.

Tabla por escenario (p50/p95 del tiempo de pared de la puerta completa, es
decir la suma de sus etapas):

| escenario | estado | etapas | runs | p50 wall (ms) | p95 wall (ms) | p50 compute (ms) | lock_wait_ms total | corridas con lock | códigos de salida de las etapas |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| cross/malformed | cold | fmt, clippy, build, test | 20 | 901 | 993 | 901 | 0 | 0 | 0×60, 101×20 |
| cross/malformed | after_edit | fmt, clippy, build, test | 20 | 769 | 790 | 769 | 0 | 0 | 0×60, 101×20 |
| cross/semantic | cold | fmt, clippy, build, test | 20 | 655 | 689 | 655 | 0 | 0 | 1×20, 101×60 |
| cross/semantic | after_edit | fmt, clippy, build, test | 20 | 486 | 663 | 486 | 0 | 0 | 1×20, 101×60 |
| go/malformed | cold | build, vet, test, format | 20 | 201 | 256 | 201 | 0 | 0 | 1×60, 2×20 |
| go/malformed | after_edit | build, vet, test, format | 20 | 228 | 291 | 228 | 0 | 0 | 1×60, 2×20 |
| go/semantic | cold | build, vet, test, format | 20 | 297 | 311 | 297 | 0 | 0 | 0×80 |
| go/semantic | after_edit | build, vet, test, format | 20 | 298 | 334 | 298 | 0 | 0 | 0×80 |
| go/simple | cold | build, vet, test, format | 20 | 290 | 347 | 290 | 0 | 0 | 0×80 |
| go/simple | after_edit | build, vet, test, format | 20 | 262 | 314 | 262 | 0 | 0 | 0×80 |
| helm/malformed | cold | lint, template | 20 | 151 | 202 | 151 | 0 | 0 | 1×40 |
| helm/malformed | after_edit | lint, template | 20 | 165 | 220 | 165 | 0 | 0 | 1×40 |
| helm/semantic | cold | lint, template | 20 | 171 | 218 | 171 | 0 | 0 | 1×40 |
| helm/semantic | after_edit | lint, template | 20 | 191 | 205 | 191 | 0 | 0 | 1×40 |
| helm/simple | cold | lint, template | 20 | 185 | 226 | 185 | 0 | 0 | 1×20, 0×20 |
| helm/simple | after_edit | lint, template | 20 | 198 | 236 | 198 | 0 | 0 | 1×20, 0×20 |
| java/malformed | cold | compile | 20 | 407 | 624 | 407 | 0 | 0 | 1×20 |
| java/malformed | after_edit | compile | 20 | 557 | 903 | 557 | 0 | 0 | 1×20 |
| java/semantic | cold | compile | 20 | 631 | 823 | 631 | 0 | 0 | 0×20 |
| java/semantic | after_edit | compile | 20 | 607 | 1175 | 607 | 0 | 0 | 0×20 |
| java/simple | cold | compile | 20 | 684 | 2376 | 684 | 0 | 0 | 0×20 |
| java/simple | after_edit | compile | 20 | 587 | 783 | 587 | 0 | 0 | 0×20 |
| kotlin/malformed | cold | compile | 20 | 3492 | 4191 | 3492 | 0 | 0 | 1×20 |
| kotlin/malformed | after_edit | compile | 20 | 4285 | 7001 | 4285 | 0 | 0 | 1×20 |
| kotlin/semantic | cold | compile | 20 | 6340 | 9306 | 6340 | 0 | 0 | 0×20 |
| kotlin/semantic | after_edit | compile | 20 | 5629 | 8618 | 5629 | 0 | 0 | 0×20 |
| kotlin/simple | cold | compile | 20 | 4285 | 5144 | 4285 | 0 | 0 | 0×20 |
| kotlin/simple | after_edit | compile | 20 | 4242 | 5317 | 4242 | 0 | 0 | 0×20 |
| rust/malformed | cold | fmt, clippy, build, test | 20 | 454 | 482 | 454 | 0 | 0 | 1×20, 101×60 |
| rust/malformed | after_edit | fmt, clippy, build, test | 20 | 435 | 450 | 435 | 0 | 0 | 1×20, 101×40, 0×20 |
| rust/semantic | cold | fmt, clippy, build, test | 20 | 762 | 799 | 762 | 0 | 0 | 0×60, 101×20 |
| rust/semantic | after_edit | fmt, clippy, build, test | 20 | 628 | 653 | 628 | 0 | 0 | 0×60, 101×20 |
| rust/simple | cold | fmt, clippy, build, test | 20 | 762 | 786 | 762 | 0 | 0 | 0×60, 101×20 |
| rust/simple | after_edit | fmt, clippy, build, test | 20 | 617 | 644 | 617 | 0 | 0 | 0×60, 101×20 |
| terraform/malformed | cold | format | 20 | 53 | 66 | 53 | 0 | 0 | 2×20 |
| terraform/malformed | after_edit | format | 20 | 53 | 57 | 53 | 0 | 0 | 2×20 |
| terraform/semantic | cold | format | 20 | 54 | 62 | 54 | 0 | 0 | 0×20 |
| terraform/semantic | after_edit | format | 20 | 52 | 62 | 52 | 0 | 0 | 0×20 |
| terraform/simple | cold | format | 20 | 51 | 56 | 51 | 0 | 0 | 0×20 |
| terraform/simple | after_edit | format | 20 | 51 | 58 | 51 | 0 | 0 | 0×20 |

El desglose por etapa (p50/p95 de cada una) está en `corpus-gates.json`, en
`result[].stages`; la tabla resume la puerta completa.

**Sobre el lock:** `lock_wait_ms_total` es 0 en las 40 entradas y
`runs_that_waited_for_a_lock` es 0 en todas. El instrumento lee la espera del
mensaje `Blocking waiting for file lock` que imprime cargo, y en esta corrida
ese mensaje no apareció: el corpus se compila en un `CARGO_TARGET_DIR` privado
por corrida, así que no compitió con el lock de otro build. Es un hecho de
esta corrida, no una garantía del instrumento.

**Fallos que no se excluyen:** las puertas que fallan están en la tabla con su
código de salida (`clippy` 101 — el crate base del corpus no pasa
`clippy -D warnings`, y por eso la etapa corre sin ese flag; `helm lint` 1 —
el `Deployment` del chart del corpus no declara `matchLabels`). No hay ninguna
cifra estimada en el informe.

## AC3 — el tiempo de publicación del check

**Lo que sí se midió, y dónde.** El único check alojado de este repositorio es
`guard`, el job del workflow `policy-guard`, y es un check **requerido** en
`main` (`required_status_checks: ["guard"]`). Ese check **se publica** en un
punto concreto: el trabajo de la lane termina cuando su último paso se
completa, y el check se publica cuando el alojamiento registra la conclusión
del check run. El brazo `check-publication` mide **esa distancia**, con los dos
instantes leídos de la API:

```sh
/usr/bin/python3 scripts/measure/scenario_cost.py check-publication \
  --repo Rubentxu/CogniCode --count 20
```

- `publication_lag_ms`: n=24, p50 **2000 ms**, p95 **2000 ms**, min 1000 ms,
  max 3000 ms.
- La duración del check alojado (`hosted_check_duration_ms`: 5–7 s) se reporta
  **al lado**, nunca en su lugar: AC3 prohíbe inferir el tiempo de publicación
  de la duración del check alojado, y eso es exactamente lo que hace el brazo
  `pr-checks` (`pr-checks.json`, p50 7000 ms / p95 17000 ms sobre 14 check runs
  de 10 PR fusionados).
- La API registra los instantes con resolución de un segundo: el retardo está
  cuantizado a segundos.

**Lo que no existe, y por tanto no se mide:** el check `guard` valida el
mensaje del commit squash, no es una puerta de producto, y **no hay lane de
PipelineK** en este repo que publique un resultado de puerta. El tiempo de
publicación de una puerta de producto sigue sin medirse, y no se estima: la
razón exacta es la ausencia de lane (commit `67c474e2`, PR #551) y de un check
alojado de producto.

## Limitaciones

- **Host compartido**: otros builds y agentes corrieron durante la medición
  (carga 2,3 → 4,5). Los percentiles son de host único; el informe lo dice y
  registra la carga antes y después.
- **`terraform init` / `terraform validate` no son puerta**: `init` descarga el
  provider de `registry.terraform.io` (≈24 s y red) y `validate` además falla
  en el corpus por un defecto real (`modules/network` no declara el argumento
  `cidr`). Quedan fuera de la lista de etapas; no se estiman.
- **Puertas que esta máquina no tiene**: no hay formateador de java, ni linter
  de kotlin, ni `tflint`. No están en la lista de etapas, que es distinto de
  «herramienta ausente»: no son `not_evaluated`, no existen como puerta.
- **Resolución de un segundo** en la API de GitHub para el retardo de
  publicación.
- **Deuda ajena a esta tarea, en rojo en la base limpia**: el clippy
  `--all-targets` por `manual_contains` en
  `crates/cognicode-core/src/application/change_tracking/revision_facts.rs:2650`,
  y el ratchet del walk no registrado de
  `crates/cognicode-core/src/application/services/text_index_policy.rs` (ya
  arreglado en la rama no integrada `fix/core/cgh-178-walk-ratchet`, commit
  `c84842b1`).

## Verificación ejecutada

| id | comando | resultado |
| --- | --- | --- |
| V1 | `python3 scripts/measure/scenario_cost.py --help` | opciones reales: `corpus-gates`, `guard-delta`, `worktree`, `pr-checks`, `check-publication`; `--runs` (por defecto 10) es el flag que controla las ejecuciones |
| V2 | `python3 scripts/measure/scenario_cost.py corpus-gates --runs 20` | 40 entradas (20 escenarios × 2 estados), 20 ejecuciones cada una → `corpus-gates.json` |
| V3 | `grep -c not_evaluated evidence/cgh-109-scenario-cost/corpus-gates.json` | `0` |
| V4 | `cargo test -p cognicode-core --test it mode_equivalence` | NOT_RUN: no se toca Rust ni el corpus; la suite `it` es de integración y hay otros workers compilando en esta máquina de 12 núcleos |
| V5 | `cargo fmt --all --check` | NO APLICA: el cambio es Python + un informe JSON, ningún fichero Rust |
| V6 | `GITHUB_BASE_SHA=092a82776fece22cf89fccbe1bd43930b570ea12 python3 scripts/ci/test_ratchets.py` | ver la sección siguiente |

Contratos del instrumento (los que vigilan el instrumento, no el producto):
`python3 scripts/ci/test_scenario_cost.py` (16 tests, ok) y
`python3 scripts/measure/test_scenario_cost.py` (2 tests, ok).

## Ratchets

<!--RATCHETS-->

```
$ GITHUB_BASE_SHA=092a82776fece22cf89fccbe1bd43930b570ea12 python3 scripts/ci/test_ratchets.py
file-size ratchet: 9 of 899 sources over 2000 production lines (base 092a82776fec)
homonym ratchet: 78 public names declared more than once (base 092a82776fec)
digest ratchet: 2 production use(s) of a hasher other than the owner's in 1 file(s) (base 092a82776fec, 2 in the same files)
file-set ratchet: 27 production directory walk(s) outside the inventory in 18 file(s) (base 092a82776fec, 27 in the same files); 3 inline exclusion entr(ies) in 3 file(s) (3 at the base)
CR-06 production debt: 33 @ 092a82776fec -> 33 on this branch (0 added, 0 retired); 15 of 48 entries are cfg(test)-only, not counted
FAIL — 1 problem(s):
  - crates/cognicode-core/src/application/services/text_index_policy.rs walks a directory (1 time(s)) and is not in REGISTERED_TRAVERSALS: route it through `crates/cognicode-core/src/infrastructure/graph/source_files.rs`, or register it with the reason it cannot be.
```

**V6 queda en rojo por un único problema, y es la deuda heredada que el brief
anticipa.** Todas las cuentas del ratchet son idénticas a las de la base
(`0 added, 0 retired` en la deuda CR-06, `27 in the same files` en el file-set,
`2 in the same files` en el digest), y el único fallo es el walk no registrado
de `text_index_policy.rs`, que ya está arreglado en la rama **no integrada**
`fix/core/cgh-178-walk-ratchet` (commit `c84842b1`). No lo arreglo aquí: es
ajeno a esta tarea y tocaría código Rust de producción.

La rama no toca ningún fichero Rust (`git diff --stat 092a8277` solo lista
`scripts/measure/scenario_cost.py`, `scripts/measure/README.md`,
`scripts/ci/test_scenario_cost.py` y `evidence/cgh-109-scenario-cost/`), así que
este rojo no puede ser efecto de este cambio.
