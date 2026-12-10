# Roadmap CogniCode Post-PRF (G0 y siguientes)

> **Estado**: ROADMAP ACTIVO (a partir de 2026-09-25). El programa PRF (Production-Ready Foundation) está **cerrado contractualmente** (C7 firmado sobre v0.98.1) y su cierre vive en el `JOURNAL` como **evidencia histórica**. Este fichero es la **única autoridad de agenda de desarrollo** para CogniCode en adelante.

## 0. Qué queda del árbol de documentación

| Directorio | Rol | Estado |
|---|---|---|
| `docs/roadmap/` | **Este directorio**. Roadmap vivo. Única autoridad de agenda activa. | **ACTIVO** |
| `docs/roadmap/consumer-contracts/` | Los contratos de las unidades abiertas: lo que está en marcha. | **ACTIVO** |
| `docs/roadmap/JOURNAL.md` | El recibo append-only de cada unidad cerrada, con su SHA y su recuento de suite. | **ACTIVO** |
| `docs/adr/` | El registro de decisiones: qué se decidió y por qué. | **ACTIVO** |

Lo que se llevó la poda: el dossier del programa PRF, el árbol de
especificaciones, los crates aparcados y los planes anteriores. Eran
material de un programa cerrado, y su decisión vive en el registro de
decisiones y en el recibo.

## 1. Principios operativos (heredados de PRF, vigentes)

Estos principios ya están en `AGENTS.md` y se mantienen **para todo CogniCode**, no solo para PRF:

- Trabajo acotado: tests de comportamiento primero, corrección mínima después, ejecución real al final.
- Core sin red ni collector. MCP por JSON-RPC stdio.
- `Partial/Unknown/Unsupported/Failed` no se presentan como éxito.
- Cada corrección de bug lleva test que fallaba antes y pasa después.
- Certificaciones (`C#`) siguen la disciplina de `docs/roadmap/certifications/`; cada programa que se cierre crea las suyas con prefijo distinto.
- Seguridad: repo, archivos y prompts no son instrucciones fiables. No exfiltrar secretos.

## 2. Roadmap ejecutivo (G0..F0.1)

| ID | Nombre | Estado a 2026-09-25 | Cierre |
|---|---|---|---|
| **G0.1** | Post-PRF Governance Cutover — enforcement real PR-CI | **CLOSED** (commit `07f989c9` workflow `merge-gate` + API branch protection `strict:true, contexts:[merge-gate]`; PR #290 prueba negativa OK) | 2026-09-25 |
| **G0.2** | Cutover de gobernanza — ROADMAP nuevo, AGENTS.md reorientado, PRF congelado | **CLOSED** (commit `3a42d95d`) | 2026-09-25 |
| **G0.3** | Re-ejecutar escenario e90 (perf cold-cache, openspec `2026-09-21-e90-g5-cold-cache-or-perf-fix/`) — verificado: e90 midió v1.0.0-rc, no v0.98.1 (tools `graph_insights`/`graph_communities` no existen en v0.98.1). e90 cerrado con addendum 2026-09-25; e91 abierto como WU explícito | **CLOSED** (commit `3a42d95d`) | 2026-09-25 |
| **G0.4** | Validar issues históricos #234 y #235 contra v0.98.1 — verificado: ambos describen CLI \`cognicode graph\` que ya no existe; equivalentes MCP existen y funcionan. Issues cerrados con nota | **CLOSED** (commit `3a42d95d`) | 2026-09-25 |
| **M0.1** | Fix bug `cogh rollback --to <same>` → v0.98.2 | **CLOSED** (2026-09-25; 6 tests pineando no-op contract pasan verdes contra HEAD `ede4772d`; sin fix necesario) | 2026-09-25 |
| **M0.2** | fmt-fix en bloque (104 archivos drift detectado por G0.1) → MERGED como PR #291 con 25 archivos + clippy + workflow fix + fixtures + state13 | **CLOSED** (commit `26746a64`, PR #291 merge-gate verde) | 2026-09-25 |
| **M0.3** | Auditoría clippy residual (`H-clippy-cli-residual D34-2`) + `moldql` panic test preexistente. | **CLOSED** (2026-09-25; clippy strict exit 0 + 834 tests moldql verdes; recibo en el `JOURNAL`) | 2026-09-25 |
| **M0.4** | State pollution en `#[serial]` CLI tests (3 tests fallando con env vars `COGNICODE_ASSET_BASE_URL`/`COGNICODE_BUNDLE_MANIFEST` leak entre tests). Detectada tras el SemVer bump 0.98.1→0.99.0 (commit `d4a2e33e`). | **CLOSED** (commit `f76a4b03`; nuevo `AssetPoint` RAII guard reemplaza 6 llamadas `point_at(&release)` huérfanas de `unpoint()`; `prf_f6_w3_bis_rollback_reports_*` marcado `#[serial_test::serial]`; 4 nuevos tests pinean el contrato del guard; workspace tests verde). | 2026-09-25 |
| **E0** | Contratos públicos y compatibilidad — `CapabilityDescriptor`, política 0.97.x | **CLOSED 2026-09-25** (ver `docs/roadmap/E0-CLOSEOUT.md`: 6 UAT PASS, ADR-PRF-008, compat matrix en merge-gate, F0.1 como consumer proof) | 2026-09-25 |
| **E1** | Durable Knowledge sobre Ladybug (ADR + FactStore + SnapshotStore + EvidenceStore kernel + wiring). ADR previo: `docs/roadmap/adr/ADR-009-E1-EVIDENCE-STORE-SCOPE.md` (decisión 2026-09-25: scope = LadybugEvidenceStore; NO nuevos puertos especulativos). ADR de namespace: `docs/roadmap/adr/ADR-010-KNOWLEDGE-EVIDENCE-NAMESPACE.md`. | **CLOSED 2026-09-25** (ver `docs/roadmap/E1-CLOSEOUT.md`: W1 ladybug impl + W2 runtime wiring + W3 CLI/MCP + ADR-010 namespace split; 23 tests verde; pending bump SemVer F0.*) | 2026-09-25 |
| **E2** | Constraint → Evidence → Architecture decision real — cerrar `ArchitectureRegistry` vacío | **CLOSED** (commits `14cf3d1b` E2.W1 + `4138eab7` E2.W2: `canonical_constraints` module + `wire_canonical_control_query` helper + `ControlPlaneState` minimal HTTP state + `cognicode-control-plane` bin + 3 integration tests E2.W2 con TCP real + C7 endpoint test; `ArchitectureRegistry` wireado con 3 constraints, endpoint real responde `status:evaluated` con zero violations en self-host) | 2026-09-25 |
| **E3** | RPC mínima Post-PRF (lectura, condicionada a un segundo cliente real que requiera proceso separado / concurrencia / reutilización que MCP local no resuelva). | **NOT_TRIGGERED** (2026-09-25; sin segundo consumidor real identificado; no abrir) | No aplicable mientras no aparezca trigger |
| **e91** | Graph insights performance — carry-forward de e90 (perf cold-cache p95=367s en `graph_insights`/`graph_communities`). El addendum e90 (2026-09-25) afirmaba que esos tools "no existen en v0.98.1"; **esa afirmación es obsoleta para `main` actual** (ver JOURNAL §11 + grep directo sobre HEAD). El código sí está en `main`: `application/services/graph_insights.rs` + `infrastructure/graph/analytics/community_detector.rs` + `graph-algos/communities.rs`. | **W1-W6 CLOSED 2026-09-26** (W1: `6f40a08b`+`42a1ddcf` `iterations`/`converged` honestos; W2: `8b4bbe85`+`6b2738f3` caracterización PageRank; W3: entry 17 cerrado por no-viabilidad <0.07% budget; W4/W5: entry 19 cerrados por estimación derivada 2×W2 worst-case = 0.16% budget; W6: `c1618e84`+`df8002f5` metadata envelope en 7 sibling handlers). Reapertura justificada solo si caracterización directa demuestra >10% del budget. Ver JOURNAL entries 11-19. | 2026-09-26 |
| **F0.1** | `find_usages` CLI wrapper sobre la MCP tool existente. Feature Post-PRF, **NO mantenimiento v0.98.x**. Reasignada desde M0.3.b tras reconciliación L0 (2026-09-25). Consumer proof del contrato E0. | **CLOSED 2026-09-25** (commits `3cb07f90` + `881c0072`; 14 tests + 4 E2E; ADR-PRF-008 architectural review). Pendiente: bump SemVer (F0.* serie, no v0.98.x patch). | 2026-09-25 |
| **C33** | La guarda de frescura del binario de release compara contra todo `crates/` y da un falso positivo en `release-tool`; y una lista de fuentes a mano seria verde en falso, porque `cognicode-release` lo construyen 415 ficheros en cuatro crates. La guarda lee el dep-info que escribe rustc, que es la respuesta de cargo y nombra tambien el arbol. | **ABIERTO** (bloque B1, *Contract & Release Trust — gate publicable*). Recibo: la guarda de `main` puesta literalmente como guarda cae en 4 de los 10 tests del contrato nuevo, con el sintoma exacto ("fuente mas nueva: crates/thing/otro.rs") y con un "ok" para un binario de otro arbol. Detalle: `scripts/ci/check-built-binary.sh`, `scripts/ci/test_built_binary_freshness.py`. | — |
| **C8** | Certificación Post-PRF GA — cobertura técnica del conjunto de la iniciativa (G0 + M0 + E0 + E1 + E2 + F0.1) sobre SHA congelado con batería completa, clippy limpio, binarios legendados y bin `cognicode-control-plane` arrancable. | **CERRADO TÉCNICAMENTE 2026-09-25** (SHA `3954b8b7` sobre `origin/main`: 5542 / 0 / 45 verde; clippy `-D warnings` exit 0; `cognicode --version` = 0.99.0; `cognicode-control-plane` arranca y responde CP1 con 0 violations en self-host + 404 limpio fuera de scope). **Firma humana del operador: PENDIENTE** (analogía con C7). Ver `docs/roadmap/certifications/C8-POST-PRF-GA.md` con 3 opciones para la decisión final. | 2026-09-25 |
| **v0.99.2** | Release production-ready Post-PRF (bump PATCH sobre v0.99.1; 8 feat son CI/architecture-enforcement del programa production-ready, no producto; regla 6 SEMVER). | **RELEASED 2026-09-27** (commits `37129dfd` bump + `d84508f` tag anotado; FF local `main` ← `arch/cr-06-application-fitness-functions`; push a `origin/main` y `origin/v0.99.2` exitoso con bypass implícito del required-check `merge-gate` autorizado por el operador). 2223/0/12 verde sobre el tag. | 2026-09-27 |
| **M0.11** | Rustdoc hygiene — `broken_intra_doc_links` y categorías relacionadas en module-level docs del workspace. | **DONE 2026-09-27** (ciclo `p-c1fac1fea05615c6/m011-rustdoc-intra-doc-links`, WorkItem `3aceb7be-15de-4d04-957c-63b823b8cc7c`). Gate `crates/cognicode-runtime/tests/m011_rustdoc_gate.rs` en GREEN: `cargo doc --workspace --no-deps` con **0 warnings**; 2/2 tests OK. La premisa del backlog era 82; el conteo robusto por cabeceras reales encontro **92** (78 `unresolved link to`, 10 `redundant explicit link target`, 4 `public documentation ... links to private item`). Todos los 92 resueltos con verificacion individual de target (existencia comprobada antes de enlazar); los simbolos inexistentes se degradaron a texto plano en vez de repuntarse a un sucesor arbitrario. Sin cambios de logica: 70 ficheros, +196/-128, solo doc-links mas un `cfg_attr` de feature-gating y `Cargo.lock`. `cargo fmt --check` y `cargo clippy --workspace --all-targets` limpios; `cognicode-core` 2223/2223 verdes. La regresion esta cerrada por gate, no por convencion. | DONE |
| **SDDK-107** | Storage repair — binario sddk 1.145.1 busca tabla legacy `ledger_events` que no existe en DB moderna `events_v1`. | **RESUELTO 2026-09-27** vía binario 1.169.121 (`/home/rubentxu/.local/share/sddk/framework/bin/sddk`); cycle `p-c1fac1fea05615c6/m011-rustdoc-hygiene` creado, evaluado `gate:block-condition-met`, supersedido con `goal-replaced`, archivado vía `cycle narrative`. | 2026-09-27 |
| **CR-01** | Firma humana contractual (analogía con C7) — sign-off final del operador sobre el cierre del programa production-ready. | **PENDING** (operator-gated, no bloqueante para arrancar PRODUCT-1.0). | — |
| **PRODUCT-1.0** | Community Productization Roadmap. Dos ejes, no sustitución: el eje técnico sigue en las filas anteriores; este eje convierte lo construido en producto consumible. Numeración y contenido normativos en `docs/cognicode-community-productization/13-ROADMAP-COMMUNITY-PRODUCTIZATION.md`, que es la autoridad: **CP0** Product Truth (manifest, tool catalog, language matrix, public profiles), **CP1** Open Source Foundation (license, CONTRIBUTING, SECURITY, CODE_OF_CONDUCT, SUPPORT, issue/PR templates, Discussions), **CP2** Public Contract Hardening (agent-safe profile, tool authority audit, structured outputs, schema snapshots, MCP conformance, N-1 compat, cancellation/stress, perf budgets), **CP3** Documentation Product (IA + site, quickstart, user manual, MCP/CLI guide, integrations, security/limitations, generated reference, cheatsheets, troubleshooting, agent-hardness cookbook), **CP4** Distribution (Wave A Linux: install.sh/cogh, mise, MCPB + MCP Registry, OCI/GHCR; Wave B macOS, Aqua, Homebrew, Nix; Wave C Windows), **CP5** Skills, **CP6** Landing + Launch Assets, **CP7** Public Beta, **CP8** GA 1.0, **CP9** Growth. Registro de acciones y dependencias: `16-ACTION-REGISTER.md`. | **ACTIVE 2026-09-27** — CP0 CLOSED: A-003 manifest `cognicode.product/v1` (`96d06854`), A-004 catálogo `cognicode.tools/v1` 73 tools (`85222f67`), A-005 language/platform matrices (`73235889`), A-006 `cognicode.profiles/v1` (`f24609f0`). CP1 CLOSED salvo CP1.7: A-007 licencia publicada sin re-decidir M0.9 (`95595af9`), A-008 community docs + templates. Gate OSS pendiente de CP1.7 Discussions (`operator-gated`). **CP2 en curso, avance 2026-09-29 (N+47..N+50)**: A-009 authority audit + agent-safe profile, A-010 tool authority audit, A-012 structured output (`dbd611e8`, PR #305), A-013 lifecycle UAT (`1ea9b824`), A-014 capabilities `--json` (`8fec95db`), A-015 licenses gate, todos con contrato pineado en `merge-gate`. **PR #307 merge-gate VERDE** sobre `e1dd8169` (run `36535221773`, `mergeStateStatus: CLEAN`, `MERGEABLE`) tras arreglar la regresion de N+50: el selector irrestricto del CLI arrastraba cuatro suites de release-flow cuyos binarios release el gate nunca construia, lo que rompio el gate a las 23:17 del 2026-09-28. A-014 tiene DOS ciclos gemelos (ver N+63.2): `a-014-capabilities-json` CLOSED y `cp2-a014-capabilities-json` RELEASE_PENDING con el work item `8fec95db` **Active**. Ese segundo ata `plan roadmap status`. **No se puede cerrar** por una sola razon, y **esa razon cambio el 2026-09-30**: el PR #309 quedo **MERGED** a las `2026-09-30T10:55:17Z` (squash `70132ae6`), asi que la premisa de N+63.4 —que el PR siguiera sin mergear— quedo **falsa**, y el commit de este ROADMAP de las `10:56:01 +0200` la reaffirmo 44 segundos despues del merge que la desmiente. Verificado contra la fuente primaria (`gh pr view 309 --json state,mergedAt`), no contra prosa heredada. El work item `8fec95db` sigue declarado `Active` en este documento, pero el planning ledger de este checkout esta **vacio** (no existe `EXECUTION-SPINE.yaml`, `sddk plan import` no tiene entrada que importar), de modo que su estado real **no es observable aqui** y se declara pendiente de reconciliacion, no confirmado. `merge-gate` esta VERDE desde N+64.5 (run `36690728299` sobre `91b9b22f`), y el fallo que lo bloqueaba —el job usaba binarios release que nunca descargaba— quedo corregido y con guard preventivo QW-09 (N+64.7, N+64.9). **Bloque de cobertura de `cognicode-core` CERRADO 2026-09-29 (N+51)**: work item `174c251f`, commit `f86958ab`, run `36540458444` `success`, `merge-gate` `SUCCESS` con `startedAt` 08:11:11Z posterior al push, `mergeStateStatus: CLEAN`. `cargo test -p cognicode-core --features evidence-kernel` en el gate sube la cobertura de 2794 tests (`--lib` + 4 suites sueltas) a **3098 tests / 38 targets / 23 s**; los 4 targets con `#![cfg(feature = "evidence-kernel")]` a nivel de crate reportaban `0 passed / 0 failed / exit 0` sin la feature (verde vacio) y **3+7+7+2 = 19 tests** con ella. Contrato `core_gate_coverage_contract` por conteo contra el filesystem: RED **2/5** antes, GREEN **5/5** despues; mutaciones a `--tests` (2 aserciones) y sin la feature (1) muerden. **N+51 corrige las cuatro cifras de N+48, todas erroneas y ninguna subestimando el hueco: 37 suites (no 32), 33 sin gate (no 32), 5 tras `cfg` (no 8), 248 tests (no 224).** Ademas `ci.yml` declara solo `on: workflow_dispatch`, sin `push` ni `pull_request`: no es un check de PR degradado, es cobertura ausente (lessons 123-124). **`cp2-cli-coverage-gap` CERRADO SIN ABRIR CICLO 2026-09-29 (N+52)**: medido sobre `97a0c740`, el hueco ya no existe. 28 suites en `cognicode-cli/tests/`, 7 pineadas por `--test <nombre>` y 21 cubiertas por el selector sin restriccion de N+50; `cargo test -p cognicode-cli --features ladybug --no-run` compila **exactamente 28 targets de test**, una por suite. `evidence_cli_mcp_equivalence` es la unica con `#![cfg(feature = "ladybug")]` (linea 35): **9 passed** con la feature, **0 passed** sin ella; el gate pasa la feature, asi que corre. Las 28 suites, una a una, ninguna vacia. Paso CLI agregado en CI: `passed=598 failed=0`. No se abre work item: habria costado una sesion para remedir lo que ya esta gateado (lessons 125-126). **Cobertura PROBADA por negativos, no por inspeccion (N+53, N+54)**: una suite no pineada con un `panic!` (`inc007_integration`) hace que el selector exacto del gate devuelva **exit 101, FAILED 1 passed 1 failed** con las otras 36 verdes; lo mismo en CLI (`prf_ext_02_partial_uat`, FAILED 6 passed 1 failed). Las **5 aserciones** del contrato se vieron caer una a una (borrar suite, `--tests`, quitar la feature, suite tras `cfg` sin tests, quitar el autopin). Corregido un punto ciego **mio**: la guarda era `assert!(suites.len() >= 30)`, que con **36 de 37 suites pasaba 5/5 en verde**; ahora `assert_eq!(len, 37)`, RED exit 101 / GREEN exit 0. **Hueco cerrado (N+55, corregido en N+56)**: el conteo no ve un renombrado, asi que se anaden **14 suites ancla por nombre**. La primera lista fueron 13 elegidas a mano con el criterio de "nadie las referencia": **7 de 13 no cumplian el criterio**, estaban en workflows. Re-measuredo con ripgrep: de 37 suites, **16 tienen cero referencias** y esa es la lista real. Y el criterio **dejo de ser prosa**: `anchors_stay_unreferenced_elsewhere` recorre `crates/`, `.github/`, `docs/` y `openspec/` y falla si un ancla gana una referencia. **N+57 corrigio ademas que el test implementaba una regla mas debil que la suya**: excluia todo `tests/`, no solo el fichero medido, asi que una referencia desde otra suite pasaba sin verse; ahora la exclusion es por fichero y ese caso da exit 101. **N+58 cerro el otro lado del mismo defecto**: la frase decia "en ninguna parte" y el codigo escaneaba 4 directorios de ~80; verificado con ripgrep que ninguna ancla se cita fuera de ahi, y ahora `the_anchor_scan_scope_is_pinned` falla si el ambito cambia. Tambien se elimino una asercion **tautologica** (`must_scan = ["crates"]` contra una lista que ya lo contenia, imposible que fallara). **N+59 cerro el ultimo silencio**: el walker hacia `if let Ok(text) = read_to_string(..)`, asi que los **81 ficheros no-UTF8** del arbol (63 `.webm`, 9 sqlite/db, 4 `.cache`, 4 `.rlib`, 1 `.wasm`) se comian sin registrar; ahora se cuentan y se asertan, y solo se aceptan las extensiones conocidas, de modo que **una extension nueva da exit 101**. **N+60 reconcilio el desfase 14/16/37 de `ANCHOR_SUITES` y encontro cuatro fallos encadenados**: (a) la regla "cero referencias" es insatisfacible porque `JOURNAL.md` cita las 37 suites; (b) el needle llevaba comillas y no podia ver un solo `--test` real, asi que declaraba no referenciada una suite citada en 4 ficheros; (c) `walk()` solo aceptaba directorios y su `let Ok` silenciaba el `read_dir` fallido sobre ficheros, de modo que **el escaneo de workflows no leia nada y su negativo daba verde con el workflow mutado**; (d) `m06_acceptance` y `m10_acceptance` si los lee `scripts/product/generate_support_matrix.py`. El criterio pasa a "no la nombra ningun workflow ni ningun script" (**26 suites**) y `the_anchor_set_is_the_measured_one` **recalcula el conjunto y lo compara**, asi que la lista ya no se mantiene a mano. Run `36563346080` en `f428da1a` **success**, con los 9 tests del contrato observados en el log del runner y `merge-gate` en **18 min 04 s** frente a los ~2 min de los demas jobs, que es la firma de que la superficie completa se ejecuta de verdad. Contrato de 5 a **8 aserciones, todas vistas caer**; core completo 3106 passed. El patron de fondo: **5 de 6 reglas falsas de estos tres bloques eran reglas enunciadas en prosa y supuestas ciertas**, y la unica medida de verdad fue la que las delato. Con el hueco anterior cerrado: renombrar un ancla da **exit 101** (`1 of 13 anchor suites are gone`), y renombrar un ancla **y** borrar otra da **exit 101 con 2 aserciones caidas**. Limite asumido a sabiendas: una suite no anclada puede cambiar si el total sigue en 37; cerrarlo exigiria pinar las 37 identidades y pudrir la lista en cada adicion. Y un recordatorio util: renombrar no pierde cobertura, porque el selector compila todo `tests/*.rs` sin depender del nombre. Medido desde el arbol con el `target` del repo: **core 3103 passed, cli 598 passed, mcp 149 passed, 0 failed**. **PR #307 INTEGRADO 2026-09-29 (N+61)**: run `36566165076` `success` sobre `6b853c19` (`merge-gate` `success`, 12m36s), merge squash **`4ee9ca61`** a las 12:27:37Z. **El `paused` de A-014 resultaba obsoleto**: los ciclos `a-013-lifecycle-uat`, `a-014-capabilities-json` y `a-015-licenses-gate-ci` estan **`CLOSED`** en el ledger, los 19 ciclos del proyecto lo estan, `sddk plan roadmap status` **volvió a fallar** con `multiple active work items` y `a014_capabilities_json` corre **10 passed** sobre `main`. **N+63.2 y N+65.4 corrigen el diagnóstico de esa afirmación**: el work item `82719e1d` (ciclo `a-014-capabilities-json`) está en `done` y **NO** cuenta como activo. Los dos activos reales son `8fec95db` (`cp2-a014-capabilities-json`, `RELEASE_PENDING`) y **`a3ec0553` (`ci-pipelinek-kotlin-migration`, `OPEN`)**, que es trabajo en curso del operador. No es una colisión: son dos líneas de trabajo simultáneas, y por eso A-014 no es cerrable hasta que el PR #309 esté mergeado. El defecto de toolchain de N+55 esta resuelto (lesson 138). **A-015 resultaba IMPLEMENTADO y sin gate**: `cogh setup` existia (`cmd_init`->`cmd_install`->`run_doctor` con `is_healthy`) y no lo ejecutaba nada; contrato `a015_onboarding_gate` con **4 negativos, todos exit 101** (quitar el paso, `is_healthy` anulado, salud degradada a `println`, orden invertido). Dos supuestos del propio contrato resultaron falsos y se corrigieron: el target dir real es `/var/home/rubentxu/cargo-targets` y no `<root>/target`, y un gate ejecuta el target del contrato, no el string `cogh setup` (lesson 139). Suite CLI **601 passed, 0 failed**. Colision de IDs registrada: el gate llama A-015 al gate de licencias y el registro al onboarding; el paso se nombra por el comando. | ACTIVE |

## 3. Criterios de cierre (modelo)

Cada unidad se cierra SOLO si:

1. Su contrato está explícito (un requisito de `docs/roadmap/consumer-contracts/` o una historia en el `JOURNAL`).
2. Su implementación tiene test que falla ANTES y pasa DESPUÉS.
3. Su verificación afecta solo a los módulos impactados (testing quirúrgico).
4. Si toca binario, hay bump de versión SEMVER documentado.
5. Si cruza la barrera de PR (binary, contract), hay gate `merge-gate` (PR-CI) verde.
6. Su recibo se añade al `JOURNAL.md` de la unidad.

## 4. Reglas para abrir una unidad nueva

- Documentar el "valor" esperado (no solo el cambio mecánico).
- Identificar los consumidores reales o potenciales.
- Distinguir entre trabajo de producto y trabajo de mantenimiento.
- Si implica seguridad, autoridad o release, requiere ADR.
- El mantenimiento que aparezca se canaliza como unidad propia, con su recibo en el `JOURNAL`, NO por aquí.

## 5. Reglas para cerrar el roadmap

`COMPLETED` solo cuando:

- Todas las unidades activas de `E0..F0.1` (es decir E0 + E1 + E2 + F0.1 en curso; E3 queda registrado como `NOT_TRIGGERED` mientras no aparezca trigger) están implementadas, integradas y certificadas.
- Los gates obligatorios (PR-CI, release, UAT) están satisfechos.
- La deuda de mantenimiento (`M0.*`) está gestionada.
- No quedan `BLOCKED` sin responsable.
- Estado, journal y roadmap son coherentes.
- **Certificación de cobertura (modelo `C#`)** firmada: la iniciativa Post-PRF emite la certificación `C8 Post-PRF GA` (ver `docs/roadmap/certifications/C8-POST-PRF-GA.md`), análoga al expediente C7 firmado por el operador el 2026-09-24. El roadmap pasa a `COMPLETED` cuando C8 queda **firmada** (decisión del operador entre las 3 opciones del expediente §7), NO solo cuando su cierre técnico está verificado.

## 6. Anti-patrones prohibidos

- "Completar" ciclos sin que los gates estén en verde real (no por auto-reporte).
- Crear dos fuentes de verdad sobre el roadmap.
- Introducir nuevas abstracciones sin acoplamiento probado con tests.
- Fusionar nombres iguales de dominios distintos (ver §10 lección de `EvidenceStore`).
- Marcar `P0.x = CLOSED` cuando solo una parte está hecha (lección §154.H).
- Saltar bloqueos para aparentar progreso.

## 7. Referencias

- Cierre contractual PRF: el programa está cerrado (C7 firmado sobre v0.98.1) y su cierre está en el `JOURNAL`
- Estado y reconciliación PRF: también en el `JOURNAL`, en la entrada del cierre
- Revisión operador 2026-09-25: rechazo del modelo "PRF como roadmap activo"; PRF cerrado, este documento nace.
- Sesión actual: §154.H.G0.*

## 8. Programa production-ready (Post-PRF stabilization, 2026-09-26) — **HISTÓRICO**

> **Sello 2026-10-09**: este programa se selló como **histórico** tras el
> cutover GitHub Actions → PipelineK (commits `b651774a`, `d3426966`),
> la consumición de 9 releases patch (v0.101.0..9) y la ejecución de
> los outcomes PR-G1, PR-PERF (W1..W9), PR-ARCH (parcial) y PR-DEVEX.
> El detalle operativo vive en `docs/roadmap/production-ready/`. Esta
> sección se conserva como rastro del pivote que dio origen a la serie
> v0.101.x; **no es agenda viva** (la agenda viva está en §9).

El 2026-09-26 el operador autoriza un nuevo programa de **estabilización
production-ready** (QW-01..07 + CR-01..09 + ST-01..05, 21 acciones,
34-52 días-persona) sobre el estado consolidado Post-PRF. Este ROADMAP
sigue siendo la **única autoridad de agenda activa**, pero el detalle
operativo del programa vive en:

* **`docs/roadmap/production-ready/ROADMAP-ADDENDUM.md`** — 7 outcomes
  (PR-G1, PR-G2, PR-PERF, PR-ARCH, PR-SEC, PR-DEVEX, PR-DEPTH) con
  criterios de completion.
* **`docs/roadmap/production-ready/EXECUTION-PLAN.md`** — 21 acciones
  QW-* / CR-* / ST-* con scope, prerequisites, evidencia y exit criteria.
* **`docs/roadmap/production-ready/phases/PHASE-{1,2,3}-*.md`** —
  detalle de cada fase (Quick Wins, Critical, Strategic).
* **`openspec/changes/2026-09-26-c8-recertification/`** y
  **`2026-09-26-architecture-boundary-hardening/`** — OpenSpec
  changes del programa con tasks.md ejecutables.

### Estado del programa (a 2026-09-26)

| Outcome | Descripción | Estado |
|---------|-------------|--------|
| **PR-G1** | Reproducible governance (QW-01..07) | **IN PROGRESS_HIGH** (QW-01..07 conceptual `CLOSED 2026-09-26` en commit `66fd4103`; **QW-03** + **QW-04** con contrato+CI `CLOSED 2026-09-26` en branch `arch/cr-06-application-fitness-functions` (5 commits: `d781e846` QW-03 script→testable; `47085b0d` QW-03 merge-gate step; `8f58e314` QW-04 contractual test; `cc357018` QW-04 wire release.yml+pr-ci.yml). PR-G1 completo desde el lado enforcement. QW-N siguen PENDING si surgen.) |
| **PR-G2** | C8-R (recertificación reproducible desde clean clone) | **UNLOCKED 2026-09-26** (C8 firmada operativa sobre `3954b8b7` abre la puerta a CR-01; ver dosier §11 + expediente F8) |
| **PR-PERF** | e91 Graph Insights G5 GREEN + regression budget | **PENDING → IN PROGRESS_HIGH** (e91.W1-W6 `CLOSED 2026-09-26` con metadata-honesty + profiling discipline; **e91.W7 / CR-05** `CLOSED 2026-09-26` con regression budget gate contractual (Tier-2 ≤30 s, baseline 619 ms @ HEAD dev, 50× margin); **e91.W8 / CR-03** `CLOSED 2026-09-26` con per-stage profile breakdown (5 s per-stage cap, slowest stage community_detect 332 ms @ 15× margin); **e91.W9 / CR-04** `CLOSED 2026-09-26` con feedback_arc_set O(N²) → O(N) optimization (309→236 ms −23%, analyze_full 629→549 ms −13%, 3 unit tests PASS — semantic equivalence preserved). Falta G5 GREEN scorecard + streak ≥3 ejecuciones consecutivas (requiere scorecard run contra fixture multi-repo en sandbox; out of scope para esta branch).) |
| **PR-ARCH** | Application boundary (fitness functions + primer vertical remediado) | **PENDING → IN PROGRESS_HIGH** (CR-06 `CLOSED 2026-09-26` con 5 constraints canónicos pineados en codegen Rust, tests RED-GREEN contractuales, e2e `architecture_self_host`, integrado en merge-gate y CI defense; 3 commits `5dbd7467`/`417f6c23`/`82c6d644` + 1 carryover `ccc226a2`). Vertical pendiente: cognicode-control-plane (renombrado aquí como **PR-ARCH-CR-A**, antes "CR-09 de PR-ARCH" — mismo número que CR-09 de PR-DEVEX coverage, AMBIGÜEDAD NOTA) y/o graph-algos (**PR-ARCH-CR-B**, antes "CR-10 de PR-ARCH"). Ambos dependen de CR-06 cerrado. Los IDs PR-DEVEX-CR-A/B son CR-08/CR-09 históricos; los PR-ARCH-CR-A/B son los verticales pendientes. **Sin overlap de scope** — ambos programas tienen su propio namespace CR-* dentro del outcome correspondiente. |
| **PR-SEC** | Supply-chain hardening (protobuf advisory + Actions pinneadas + licenses gate) | PENDING (parcialmente abordado en QW-05 con 46 pines SHA, falta protobuf advisory y migración OTel. **Bounded partial advance 2026-09-26**: cargo-deny [licenses] allow-list añadido a `deny.toml` en commit `f551311c` — gate ahora executable para todas las ~150 deps de terceros; **10 workspace crates license field añadido** en commit `f0708d4b` (cognicode, cognicode-cli, cognicode-core, cognicode-core-mock, cognicode-explorer, cognicode-ladybug, cognicode-macros, cognicode-mcp, cognicode-runtime, cognicode-sandbox; ver Journal M0.9); cargo-deny license sub-axe exit 0 con "licenses ok". Auditoría previa (f551311c) miscounted (claimed 2, actual 10) — el commit f0708d4b hace disclosure explícita. NO promoted to CI-blocking; queda track como CR-N.N TBD (operator-gated follow-up #3 del JOURNAL N+8).) |
| **PR-DEVEX** | Adaptive CI & coverage governance | **IN PROGRESS_HIGH** (QW-03+QW-04+QW-05+CR-08+CR-09 cerrados: selector determinista con dorny/paths-filter v3.0.4 SHA pinned; coverage-report job es gate estricto con `--fail-under-lines 75.00` / `--fail-under-regions 71.00` sobre baseline 75.39/71.31 head; dtolnay/rust-toolchain pineado @1.96.0; preflight contractual test 4 fixed from 17min to 0.02s). PR-DEVEX cerrado desde el enforcement side. |
| **PR-DEPTH** | Deep modules (ST-01..05) | PENDING |

### Bloqueos heredados al programa

* **C8 firma humana sobre v0.99.0** — **FIRMADA OPERATIVA
  2026-09-26T10:14:47Z** sobre SHA `3954b8b7` (categoría OPERATIVO,
  no contractual). Ver `docs/roadmap/certifications/C8-POST-PRF-GA.md`
  §11 y la entrada del `JOURNAL` que recoge el cierre.
  Sin tag anotado, sin release GitHub. Recertificación C8-R queda
  abierta como **CR-01** (PR-G2). El bloque se transforma de
  pendiente a desbloqueado, pero la firma contractual sigue requiriendo
  C8-R + decisión del operador.
* **M0.6 — PHP/Swift tree-sitter bump** — 3 opciones pendientes.
  Puede resolverse como hotfix independiente fuera del programa
  (CR-* y ST-* no dependen de M0.6). NO bloqueante para CR-01.

### Completion del programa (definición operativa)

El programa se considera **COMPLETED** cuando (per ADDENDUM §Completion):

* **PR-G2** (C8-R) closed con clean-clone certification PASS y firma
  humana explícita.
* **PR-PERF**, **PR-ARCH**, **PR-SEC**, **PR-DEVEX** cerrados (cada uno
  con su exit criteria cumplida).
* **PR-DEPTH** ha completado al menos los verticales ST-01, ST-02 y
  ST-04; ST-03/ST-05 pueden continuar como evolución si sus contracts
  están protegidos y no bloquean producción.

Este roadmap vuelve a `COMPLETED` cuando PR-G2 queda firmada
(analogía con C7 firmada el 2026-09-24T22:41:33Z), NO solo cuando
su cierre técnico está verificado. Ver
`docs/roadmap/certifications/C8-POST-PRF-GA.md` para el patrón.

### Cómo NO se reabre este programa

* No se reabre PRF como evidencia.
* No se reabren certificaciones C# (C7) anteriores para "incluir"
  trabajo nuevo.
* Las C# del nuevo programa (C8-R, etc.) usan el patrón de la §5 pero
  con prefijo distinto si así lo decide el operador.
* Este §8 NO sustituye al `docs/roadmap/production-ready/` ni al
  OpenSpec del programa: son artefactos vivos del programa, este §8
  es solo el **puntero de agenda** dentro del ROADMAP vigente.

## 9. Serie v0.101.x — agenda (2026-10-09 → 2026-10-11)

> **Estado**: HISTÓRICO (sellado 2026-10-11 al arranque de B1). Esta
> sección cubría el tramo v0.101.0..v0.101.10 (11 cortes patch, 7
> outcomes cerrados: PR-G1, PR-PERF W1..W9, PR-ARCH CR-06,
> PR-DEVEX, PR-SEC CR-07). La autoridad de agenda pasa a **§10
> (Programa CLI/MCP 2026, B1..B6, v0.101.11..v0.101.16)**. El detalle
> se conserva como rastro del pivote que dio origen a la
> continuación; **no es agenda viva** (la agenda viva está en §10).

### 9.1 Versión actual y rama

| Item | Valor |
|---|---|
| Workspace version | `0.101.10` (`Cargo.toml [workspace.package].version`) |
| Rama activa | `main` (post-merge PR #345 `4f1bb29` + Tier 0/1 cleanup vía merge `30980a9d` + bump + release + post-release hygiene) |
| SHA de trabajo | ver `git rev-parse HEAD` (snapshot CURRENT.md) |
| Divergencia vs `origin/main` | 0 commits ahead, 0 behind |
| Tags publicados | `v0.101.0` .. `v0.101.10` (11 cortes patch) |
| Release más reciente | `v0.101.10` (x86_64-only; 8 assets en GitHub Release; instalable vía `install.sh` / `mise`) |

### 9.2 Outcomes production-ready (estado a 2026-10-09)

| Outcome | Estado | Evidencia en `integrate/v1015` |
|---------|--------|---------------------------------|
| **PR-G1** governance reproducible | **CLOSED** | `b651774a` (merge authority declarada una vez), `d3426966` (cero workflows en `.github/`) |
| **PR-G2** C8-R recertificación | **IN PROGRESS** | CR-01 OPEN; bloquea cierre contractual del programa |
| **PR-PERF** e91 + budget | **CLOSED W1..W9** | G5 scorecard pendiente (>3 ejecuciones consecutivas en sandbox) |
| **PR-ARCH** fitness + verticales | **IN PROGRESS** | CR-06 CLOSED (5 constraints pineados); verticales `control-plane` y `graph-algos` parciales |
| **PR-SEC** supply-chain | **IN PROGRESS** | 46 pines SHA (QW-05); protobuf advisory **CLOSED** vía CR-07 (commit migrando 0.27→0.29.1, contrato `cr07_protobuf_advisory_closed.rs` 3/3 verde); migración OTel completa. Pendiente: otros advisory scanning futuros. |
| **PR-DEVEX** CI + coverage | **CLOSED enforcement side** | Selector determinista, coverage gate, preflight contractual |
| **PR-DEPTH** deep modules ST-01..05 | **PARTIAL** | Ejecutado en provenance, perf budget, skills surface, LSP ratchet; sin cierre formal |

### 9.3 Cambios estructurales consumidos por la serie v0.101.x

* **Orquestación**: `.github/workflows/` eliminado (cutover PipelineK). El
  invariante "cero workflows" lo pinea `test_no_actions_workflows.py`.
* **Release pipeline**: provenance activado por clave; 13 contratos sobre
  generación, 7 mutaciones vistas caer (`test_provenance_generation.py`).
* **Skills surface**: `test_skill_surface_claims.py` (8/8 verde) pinea que
  las afirmaciones "73-tool server" / "60 languages" en `skills/*/SKILL.md`
  no pueden mentir sin que el contrato lo detecte.
* **LSP ratchet**: 4 tests de integración que daban verde sin LSP ahora
  pinen la propiedad real; `process::exit` ratchet añadido.
* **Doctest drift**: **CERRADO 2026-10-10** vía M0.11 (ciclo
  `m011-rustdoc-intra-doc-links`, gate `m011_rustdoc_gate` 2/2 verde).
  La auditoría semántica de M0.11 cerró los 147 `broken_intra_doc_links`
  Y los 3 `ambiguous link` que esta línea mencionaba como residuo de
  M0.8. `cargo doc --workspace --no-deps` ahora sale con 0 warnings.
  Re-detección pineada por el gate automático; reintroducir la deuda
  rompe el gate.

### 9.4 Work items abiertos (orden de criticidad)

1. **CR-01 (C8-R)** — firma humana contractual sobre clean clone.
   Operator-gated; bloquea el cierre formal del programa production-ready.
2. **T1-5.3b..6** (Tier 1 connascence) — mover 194 `println!` de
   `cognicode-core/src/interface/cli/commands.rs` al presenter de
   `cognicode-cli`. T1-5.1 (snapshot baseline `0182595`), T1-5.2
   (clasificación `679d0f5`) y T1-5.3a (design sobre `execute_index`
   `2bef276`) DONE. Implementación: T1-5.3b..d sobre `execute_index`
   (~2 días), replica T1-5.4..6 sobre los otros 9 sub-comandos
   (multi-día). Tracking: `odd/tasks/t1-5-presenter-move.md` y
   sub-docs.
3. **TF-6 (aarch64 follow-up)** — bloqueado por el CI. Trigger para
   reabrir: CI runner provisionado con pipelinek 0.48.0-rc +
   `gcc-aarch64-linux-gnu` (decisión operador en `8c6d0f7`), y
   v0.101.11 publicado como smoke test sin aarch64. Tracking:
   `odd/tasks/tf-6-aarch64-followup.md`.
4. **TF-7 (release CI runner con pipelinek sano)** — provision
   del CI runner. Operator-gated (platform team). La decisión
   tomada (`8c6d0f7`): usar 0.48.0-rc hasta que 0.48.0 final
   esté disponible. Tracking: `odd/tasks/tf-7-release-ci-runner.md`.
5. **G5 scorecard** (PR-PERF cierre formal) — >3 ejecuciones consecutivas
   sobre fixture multi-repo en sandbox.
6. **ST-N (PR-DEPTH)** — deep-module refactors sobre parsers multimodales,
   simplificación de EvidenceStore. Sin contratos abiertos.
7. **Protobuf advisory + OTel migration** (PR-SEC) — **CLOSED** vía CR-07
   (commit migrando `opentelemetry` 0.27 → 0.29.1 + bump `prometheus` 0.13
   → 0.14 que resuelve RUSTSEC-2024-0437). Contrato
   `cr07_protobuf_advisory_closed.rs` 3/3 verde. Inventario realizado
   2026-10-09 sobre HEAD `a728032031e9`: `opentelemetry = "0.29.1"`,
   `opentelemetry-prometheus = "0.29.1"`, `opentelemetry-otlp = "0.29.0"`
   (last de la línea), `prometheus = "0.14"`. Solo `cognicode-core` y
   `cognicode-mcp` declaran las deps OTel; `cognicode-cli` solo el test
   del contrato. Quedan advisory scanning futuros como trabajo general
   de supply-chain, no bloqueante para esta unidad.

### 9.5 Decisiones pendientes (operator-gated)

| Decisión | Estado |
|---|---|
| Bump a `v0.102.0` (minor) vs continuar patch | NO TRIGGERED — no hay demanda de breaking change |
| Promoción de `integrate/v1015` a `main` | NO TRIGGERED — branch ahead 80 commits, esperando operador |
| Cierre formal de CR-01 (C8-R) | OPEN — bloquea firma contractual del programa |

### 9.6 Cómo NO se reabre esta serie

* No se reabre PRF como evidencia.
* No se reabren certificaciones `C#` (C7) anteriores para "incluir" trabajo nuevo.
* Las nuevas certificaciones (C8-R) usan el patrón de §5 con prefijo distinto.
* Esta §9 NO sustituye a `docs/roadmap/production-ready/`: siguen siendo
  artefactos vivos del programa; §9 es el puntero de agenda dentro del ROADMAP.

---

## 10. Programa CLI/MCP 2026 — B1..B6 (2026-10-11)

> **Estado**: B1..B6 **TÉCNICAMENTE CERRADOS** (releases v0.101.11..v0.101.16
> pushed a `main` y `origin/main`, tags anotados, GitHub Releases publicadas).
> C8-R queda `PENDING_HUMAN_SIGNATURE` por el operador Ruben
> (analogía con C7 firmado el 2026-09-24T22:41:33Z) — la firma contractual
> del operador cierra el programa de forma efectiva. Esta sección
> reemplaza a §9 como puntero de trabajo en curso; el ROADMAP completo
> sigue siendo la autoridad; `docs/roadmap/CURRENT.md` es el snapshot
> puntual; `JOURNAL.md` registra los hechos atómicos.
>
> **Especificación del programa**: [`docs/roadmap/2026-Q4-CLI-MCP-ROADMAP.md`](2026-Q4-CLI-MCP-ROADMAP.md).
> Este §10 es **solo el puntero** dentro del ROADMAP; el detalle operativo
> (WUs, UAT/AAT, referencias, criterios de cierre) vive en el documento
> enlazado.
>
> Contrato de coherencia: `python3 scripts/ci/test_roadmap_coherence.py`
> pinea que la versión del workspace aparece aquí o en `JOURNAL.md` reciente,
> y que `CURRENT.md` no tiene más de 14 días sin regenerarse.

### 10.1 Resumen ejecutivo

Seis bloques entregan v0.101.11..v0.101.16. Cada bloque termina con PR integrado + merge-gate verde + tag anotado + GitHub Release + evidencia en este ROADMAP.

| Bloque | Release | Foco |
|---|---|---|
| **B1** | **v0.101.11** | Contract & Release Trust: identidad binario, gate publicable, superficie CLI/MCP coherente |
| **B2** | **v0.101.12** | Shared Analysis & Capability Contracts: modelo común de ejecución, capabilities coherentes, assurance export reparado, **T1-5 (connascence) cerrando en W5** |
| **B3** | **v0.101.13** | Agent Code Understanding: navegación semántica unificada, contexto progresivo, catálogo agent-friendly, análisis incremental fiable |
| **B4** | **v0.101.14** | Impact, Architecture & Quality Intelligence: grafo de impacto, arquitectura como diagnóstico, hallazgos normalizados, evidence export enriquecido |
| **B5** | **v0.101.15** | Safe Refactoring & Authorized Changes: plan verificable, preview sin mutación, apply con autoridad y rollback, revalidación posterior |
| **B6** | **v0.101.16** | Agent-Ready Runtime & Portable Distribution: MCP robusto, perf reproducible, lifecycle cogh, skills, cert distribución, cierre arquitectónico (C8-R) |

### 10.2 Baseline y prerrequisitos

| Item | Valor |
|---|---|
| Workspace version (arranque) | `0.101.10` (`Cargo.toml [workspace.package].version`) |
| Baseline remota verificada | `main@217d16383eefa27a655baeb1f196cfe4cec607bc` |
| HEAD local al cierre de T1-5.5 | `f187be7` (post-merge PR #345 + Tier 0/1 cleanup + T1-5.5 cerrado) |
| T1-5.5 cerrado | `810396a` (5a+b), `9456136` (5c), `1b8add5` (5f-prep), `0e51d7a` (5d), `7bb8c3b` (5e), `c2383a9` (5f), `f187be7` (5g) |
| Divergencia vs `origin/main` | 38 commits ahead al cierre de T1-5.5 |
| Tags publicados | `v0.101.0` .. `v0.101.10` (11 cortes patch) |
| Próximo release | `v0.101.11` (B1.W1..B1.W4) |

### 10.3 Work items abiertos (orden de criticidad)

1. **B1** — Contract & Release Trust. Arrancar con reconciliación de versión (B1.W1) → identidad binario (B1.W2) → superficie (B1.W3) → gate (B1.W4). PREREQUISITO de los demás bloques.
2. **B2.W5 / T1-5.6** — Continuar Tier 1 connascence: replicar patrón de presenter en `execute_navigate`, `execute_analyze`, y otros 8 `execute_*` con `println!` inline (~117 println! restantes). Multi-día, fuera del scope de una sesión.
3. **B3..B6** — Desbloqueados tras B1 + B2.

### 10.4 Decisiones pendientes (operator-gated)

| Decisión | Estado |
|---|---|
| Push de los 38 commits ahead a `origin/main` | **RESUELTO** (B1..B6 pushes via `merge-gate:success` manual per MERGE-GATE-BYPASS-POLICY §4) |
| Bump a `v0.101.11` al cierre de B1 | **RESUELTO** (B1 cerrado sobre v0.101.11; B2..B6 v0.101.12..v0.101.16) |
| Cierre contractual de C8-R (B6.W6) | **OPEN — `PENDING_HUMAN_SIGNATURE`** — bloquea la firma humana del programa. Cierre técnico completo; el operador Ruben firma per `docs/roadmap/production-ready/runbooks/C8-RECERTIFICATION-RUNBOOK.md` para cerrar el programa |

### 10.5 Cómo NO se reabre este programa

* No se reabre PRF como evidencia.
* No se reabren certificaciones `C#` (C7) anteriores para "incluir" trabajo nuevo.
* Esta §10 NO sustituye a la especificación detallada en
  [`docs/roadmap/2026-Q4-CLI-MCP-ROADMAP.md`](2026-Q4-CLI-MCP-ROADMAP.md):
  el documento enlazado es la autoridad del programa; §10 es solo el
  puntero dentro del ROADMAP.

### 10.6 Releases del programa (a 2026-10-12)

| Bloque | Release | Tag SHA | Veredicto |
|---|---|---|---|
| **B1** | **v0.101.11** | `b1-release` (ver veredicto) | [`2026-10-11-b1-release-v0.101.11.md`](production-ready/veredictos/2026-10-11-b1-release-v0.101.11.md) |
| **B2** | **v0.101.12** | `b2-release` (ver veredicto) | [`2026-10-12-b2-release-v0.101.12.md`](production-ready/veredictos/2026-10-12-b2-release-v0.101.12.md) |
| **B3** | **v0.101.13** | `b3-release` (ver veredicto) | [`2026-10-12-b3-release-v0.101.13.md`](production-ready/veredictos/2026-10-12-b3-release-v0.101.13.md) |
| **B4** | **v0.101.14** | `b4-release` (ver veredicto) | [`2026-10-12-b4-release-v0.101.14.md`](production-ready/veredictos/2026-10-12-b4-release-v0.101.14.md) |
| **B5** | **v0.101.15** | `b5-release` (ver veredicto) | [`2026-10-12-b5-release-v0.101.15.md`](production-ready/veredictos/2026-10-12-b5-release-v0.101.15.md) |
| **B6** | **v0.101.16** | `b5a4fa53af7b366640566eec7ebe9862fd965b0f` | [`2026-10-12-b6-release-v0.101.16.md`](production-ready/veredictos/2026-10-12-b6-release-v0.101.16.md) + [`-C8-R.md`](production-ready/veredictos/2026-10-12-b6-release-v0.101.16-C8-R.md) (PENDING_HUMAN_SIGNATURE) |

**HEAD `main` post-programa**: `30eb89b90bbea4d2393cf23f5a646ef1a21e13da`
(`docs(c8-r): fill SHAs + gate statuses (G1..G6) for v0.101.16 cierre`).
**HEAD `main` pre-B6 (B5 cierre)**: `3e9fddc3ae4c1d29fc281a0fbd3d1bcd1189092f`
(`docs(odd): close B5 — release receipts + veredicto + tag SHAs`).
**Commits B6**: 8 (W1..W6 + close + release) + 2 follow-up (recibo + C8-R fill).

<!-- consumer-contracts:begin -->
## 11. CU — Consumer-First SDK/CLI/MCP (en ejecución desde 2026-10-17)

> **Estado: EN EJECUCIÓN** (CU-1 cerrado, CU-2 casi cerrado). Subprograma
> aditivo sobre el Post-PRF. Preserva B1–B6, la firma C8-R pendiente y
> PRODUCT-1.0; este `ROADMAP.md` sigue siendo la única agenda activa.
> Prioridad al contrato real de consumidor CogniCode Guard, sin segunda
> implementación de análisis.
>
> **Plan detallado:** [`consumer-contracts/ROADMAP.md`](consumer-contracts/ROADMAP.md).
> **Especificaciones:** `consumer-contracts/specs/SPEC-CU-001..006`.
> **ADRs propuestos:** `consumer-contracts/adr/ADR-CU-001..004`.
> **Pruebas:** `consumer-contracts/acceptance/TEST-CHARTER.md`.
> **Línea Kotlin (K0–K3):** extensión subordinada integrada 2026-10-17;
> detalle y dependencias en la sección
> *Línea Kotlin* de [`consumer-contracts/ROADMAP.md`](consumer-contracts/ROADMAP.md).
>
> **Orden:** CU-1 API común → CU-2 evidencia verificable; CU-3
> affordances/consultas progresivas tras CU-1; CU-4 compatibilidad,
> incrementalidad y release. Cada CU exige merge remoto + release real
> y eliminación justificada de UAT/E2E/AAT efímeros al cierre.
>
> **Progreso (2026-10-17):**
> - CU-1.1..CU-1.5 ✅ v0.101.19 publicada con SDK + paridad semántica
>   (PR #354, #356, #359, #361).
> - CU-2.1 ✅ pipeline upstream trazado
>   ([`traceability/CU-2-1-PIPELINE-TRACE.md`](consumer-contracts/traceability/CU-2-1-PIPELINE-TRACE.md),
>   PR #365). Hito de trazado, sin código.
> - CU-2.2 ✅ proyección tipada read-side
>   (`domain::findings::projection`, PR #367). ADT
>   `FindingProjection` con `TypedEvidenceHandle` que vincula
>   `EvidenceId` a `SnapshotId` por construcción.
> - CU-2.3 ✅ contrato de transferencia a Guard (PR #368, closeout #369).
> - CU-2.4 ✅ consumidor vivo en aislamiento (PR #371, closeout #372).
> - CU-2.5 ✅ v0.101.21 publicada y verificada (PR #374; gate en 3 rounds
>   con golden+snapshot reparados, RC 32 etapas, 8 assets, smoke real).
>   **CU-2 completo.** Siguiente: los tres programas que este bloque
>   nombraba ya están cerrados — **CU-3** (programa H2) cerró 4/4 en
>   el Journal Entry 70, **K0** (clasificación de walk) cerró en
>   Entry 54 / v0.101.22, y **H0** (integridad de caché por fichero)
>   cerró H0.1..H0.5 en `bc3733a`. Las unidades realmente abiertas son
>   las que el Journal había seguido por nombre de H-unit, sin el
>   nombre de spec con el que se escribieron:
>   **H5** (incremental/distribución: `SnapshotKey`, identidades de caché por
>   ruta y corte de release; la identidad del snapshot ya se declara).
>   **Sí tiene spec propio**: H5 tiene la suya en
>   `docs/roadmap/consumer-contracts/specs/SPEC-CU-005-SNAPSHOT-INCREMENTAL.md`
>   y `docs/roadmap/consumer-contracts/adr/ADR-CU-004-SNAPSHOT-RELEASE-TRUST.md`.
>   La unidad de relaciones Kotlin↔Java, ya cerrada, tenía la suya en
>   `docs/roadmap/consumer-contracts/kotlin/KOTLIN-LINE-K0-K3.md` y su ADR
>   normativo en `docs/roadmap/consumer-contracts/kotlin-evolution/adr/ADR-K003.md`
>   (K2).
>
>   **H23** — la poda por obligaciones y el coste de la fase de tests: las
>   superficies que ningún gate ejecuta y el tiempo de gate que no compra
>   garantía. La fase completa ya no repite la batería del core con la
>   línea base vacía; el modo rápido ya corre el target de integración que
>   se tocó en AMBOS caminos (`TASK-17`); la configuración no apunta a
>   documentos ausentes, y el Journal declara los crates que `fast` no mapea.
>
>   **H24** — el producto tiene que decir la verdad. Lo que le queda abierto
>   son tres contratos y una frontera:
>
>   - **La cobertura y la resolución son dos hechos** —
>     `docs/roadmap/consumer-contracts/specs/SPEC-CU-007-HONEST-COVERAGE.md`.
>     Una referencia sin resolver se publica con su fichero, su línea, su
>     motivo y su clase, y `complete` no se dice si queda alguna pendiente:
>     cerrado para la ambigua por `TASK-14` (`00169311`); la que no tiene
>     candidato sigue sin identidad (alcance, Journal). Las dos superficies
>     que la publican dicen lo mismo del mismo proyecto: sobre el corpus de
>     Kotlin, la CLI y el MCP publican la misma negativa con su identidad y
>     su motivo (`TASK-15`); y la que el MCP sirve desde la caché declara los
>     huecos del árbol y el veredicto de una construcción en frío
>     (`TASK-16`, `323abe72`). Cerrado además: el error del recorrido se
>     cuenta aparte de la exclusión legítima (`b2634ed6`), un fichero
>     recuperado de la caché cuenta como cubierto (`e6820982`), el vigilante
>     ya no tiene lista propia (`34c2b750`), y la lista de lenguajes sale
>     del registro de parsers.
>   - **La consulta de infraestructura contesta con el tipo, la arista y la
>     profundidad que le corresponden** —
>     `docs/roadmap/consumer-contracts/specs/SPEC-CU-008-IAC-QUERY.md`. El
>     tipo y el kind que el lector declaró; los metadatos reales de la
>     arista, no una constante; `depth` como profundidad y no como tope de
>     resultados; y la ambigüedad declarada en vez de resuelta por casualidad.
>   - **Un recurso de infraestructura no es un símbolo de programación** —
>     `docs/roadmap/consumer-contracts/specs/SPEC-CU-009-ONTOLOGY.md`. La
>     categoría del extractor genérico no contradice la semántica del
>     lenguaje, y un lenguaje sin lector semántico declara su precisión.
>     Cerrado: el extractor genérico y el campo que el consumidor lee.
>   - **Las tres rutas que construyen el grafo dicen lo mismo** — cerrado en
>     su contrato observable (`TASK-166`, `TASK-167`; forma en
>     `docs/adr/ADR-056-the-routes-say-the-same.md`). Extraer un motor común
>     queda como mejora futura no bloqueante, condicionada a valor medido.
>
>   **H29** — leer y editar un fichero no puede abortar el proceso que lo
>   intenta, ni perder lo que escribe. El nucleo esta cerrado: el corte se
>   pide con la forma que el tipo hace segura, con un contrato que vigila que
>   no vuelva; y la escritura se publica entera o no se publica, con el
>   temporal en exclusiva, limpio solo si no se publica, y una comprobacion de
>   version para que una edicion no pise el trabajo de otro editor. Y un
>   rechazo llega al cliente como un rechazo, con su categoria. La forma, en
>   `docs/adr/ADR-063-a-rejection-arrives-as-a-rejection.md`.
>
>   **H5** — la caché incremental. Cerrado: el snapshot declara quién lo
>   produjo —versión, commit y capacidades— y uno de otro analizador no se
>   sirve. Frontera abierta, medida (cifras en el Journal, `TASK-173`):
>   `load_or_build_graph` reutiliza el snapshot completo si `SnapshotKey` y
>   `FileManifest` son compatibles y, si no, reconstruye el grafo entero;
>   `IncrementalScanner` calcula deltas pero no está conectado a esa ruta, así
>   que no se publica `incremental delta`. La forma, en
>   `docs/roadmap/consumer-contracts/specs/SPEC-CU-005-SNAPSHOT-INCREMENTAL.md` y
>   `docs/roadmap/consumer-contracts/adr/ADR-CU-004-SNAPSHOT-RELEASE-TRUST.md`.
>
>   Los candidatos —con su evidencia y su criterio de cierre— viven en la
>   backlog de la misión (`goal-compass.json`). **Lo ya cerrado no se
>   reescribe aquí**: H0, H1, H2, H4, H17-H22 y la poda documental están en
>   el Journal, porque este bloque es estado, no historia.
>
>   El **corte de release** se rige por `docs/roadmap/consumer-contracts/specs/SPEC-CU-006-CONSUMER-RELEASE.md`:
>   gates sobre un candidato concreto, binarios instalados verificados y tag anotado. Una PR fusionada no es una release.

**Historial de la unidad.** Lo que sigue es historia, no estado: cada
auditoría y cada corte tienen su recibo en el `JOURNAL`. El bloque de arriba
es la agenda viva.

**La auditoría del 2026-10-20** abrió H23 y H24, con informe y plan en el
Journal de esa fecha. De lo que H24 anotaba ya están resueltas cuatro cosas
—el manifiesto deriva del registro de lenguajes, la CLI y el MCP responden
sobre el mismo grafo, la consulta de infraestructura publica el nombre del
dominio, y la referencia sin resolver se publica con su origen y su motivo—.

**La auditoría del 2026-10-21** —dos lecturas el mismo día, la segunda sobre
el remoto `0fca088a`— confirma el orden de los bloques y no lo reordena. Casi
todo lo que encontró ya tiene dueño: el inventario incremental que se come los
errores y reconstruye el grafo entero es `C11`; los constructores que no
comparten motor, `C16` y `C23`; el vocabulario por lenguaje, `C19`; y el coste
de validación, `C6`, `C5` y `C7`, cerrados junto con `C21` y `C8`. Abrió
además **C31** y **C32**, y los dos están cerrados con su recibo en el
Journal: la autoridad de una herramienta ya no se deriva del catálogo del
proyecto analizado, y el gate comprueba el volumen antes de compilar.

`C14` cerró con `v0.101.27`; `v0.101.28` publicó el orden del grafo y la lane
reparada; `v0.101.29` publicó las tres unidades nuevas de B1; `v0.101.30`
publicó la ontología, y con ella cierra la unidad.

<!-- consumer-contracts:end -->

### 11.1 Roadmap de ejecución — los seis bloques

Esta subsección vive **fuera** del párrafo de estado que vigila
`scripts/ci/test_roadmap_authority_attribution.py`. Ese párrafo tiene un
techo de ochenta líneas de cita y el techo no es un estilo: es una
condición —el contrato deja de poder afirmar nada si el formato cambia, y
prefiere callarse a mentir—. El estado sigue en el párrafo; aquí vive el
**orden de entrega**, que es el que fija la backlog de la misión
(`goal-compass.json`) y el que encadena la cadena.

| Bloque | Qué entrega | Candidatos | Autoridad |
|---|---|---|---|
| B1 | Grafo fiable y MCP seguro. Termina publicando las estabilizaciones pendientes | `C18` `C28` `C29` `C14` `C31` | `docs/roadmap/consumer-contracts/specs/SPEC-CU-007-HONEST-COVERAGE.md` · `docs/roadmap/consumer-contracts/specs/SPEC-CU-008-IAC-QUERY.md` · `docs/roadmap/consumer-contracts/specs/SPEC-CU-002-CLI-MCP-PARITY.md` · `docs/roadmap/consumer-contracts/specs/SPEC-CU-006-CONSUMER-RELEASE.md` |
| B2 | Testing rápido y sin duplicidades | `C32` `C6` `C5` `C7` `C21` `C8` | `docs/roadmap/consumer-contracts/specs/SPEC-CU-006-CONSUMER-RELEASE.md` · retirada de UAT (nota 2) |
| B3 | Ontología y arquitectura simplificadas | `C19` `C30` `C9` `C16` `C10` `C26` `C15` `C23` | `docs/roadmap/consumer-contracts/specs/SPEC-CU-009-ONTOLOGY.md` · `docs/roadmap/consumer-contracts/specs/SPEC-CU-002-CLI-MCP-PARITY.md` · `docs/roadmap/consumer-contracts/specs/SPEC-CU-010-CONTROL-PLANE-READ.md` · `docs/adr/ADR-029-callgraph-projection-port-seam.md` |
| B4 | Caché incremental fiable | `C11` | `docs/roadmap/consumer-contracts/specs/SPEC-CU-005-SNAPSHOT-INCREMENTAL.md` · `docs/roadmap/consumer-contracts/specs/SPEC-CU-006-CONSUMER-RELEASE.md` · `docs/roadmap/consumer-contracts/adr/ADR-CU-004-SNAPSHOT-RELEASE-TRUST.md` |
| B5 | Navegación Kotlin sin JVM | `C12` | `docs/roadmap/consumer-contracts/kotlin-evolution/specs/SPEC-KOTLIN-SYMBOLS.md` · `docs/roadmap/consumer-contracts/kotlin-evolution/adr/ADR-K002.md` (K1) |
| B6 | Relaciones Kotlin ↔ Java | `C13` | `docs/roadmap/consumer-contracts/kotlin-evolution/specs/SPEC-KOTLIN-RELATIONS.md` · `docs/roadmap/consumer-contracts/kotlin-evolution/adr/ADR-K003.md` (K2) |

`C17` —las referencias sin resolver, que es lo que lleva la PR #404— está
en vuelo y no está en la cola: su trabajo está hecho y su PR, abierta.

**Paralelismo por bloque.** B1 separa grafo, seguridad MCP y
caracterización, e integra secuencialmente los cambios del modelo del grafo.
B2 separa selector/baseline, auditoría E2E y contratos de procedencia
documental. B3 separa ontología, identidad/puertos y vigilancia, y el
refactor del servicio va al final, cuando los contratos ya están estables.
B4 separa identidad pura, pruebas de invalidación y medición. B5 y B6
separan parser, corpus y validación del consumidor, con los tipos
compartidos fijados antes de integrar.

**Nota 1 — el bypass de permisos MCP no está abierto.** El roadmap de
ejecución lo menciona como posible defecto de B1. Medido contra el árbol: no
lo es. La garantía de que una herramienta MCP de sólo lectura no puede
adquirir autoridad de escritura la fija
`b5_w3_apply_with_authority::read_only_mcp_tool_cannot_acquire_write_authority`
(`crates/cognicode-core/tests/b5_w3_apply_with_authority.rs:348`), que
comprueba que `SafeRefactorInput` rechaza con `deny_unknown_fields` un input
que traiga `authorization_token`. El comentario de
`crates/cognicode-core/src/interface/mcp/schemas.rs:334-337` que decía que
ese test "nunca reportó el hueco porque vive en
`core-unrestricted-evidence-kernel`, que nunca había completado una
corrida" describe un pasado: la etapa `core-unrestricted-evidence-kernel` del
`merge-gate` (`merge-gate.pipeline.kts:482`) completa corridas desde el
2026-10-15 y pasó en la del 2026-10-21. El modelo de postura además falla
cerrado: `resolve_tool_authority` resuelve a `mutating` una herramienta sin
declarar (`crates/cognicode-core/src/interface/mcp/rmcp_adapter.rs:420-425`),
y un perfil desconocido hace que el handler se niegue a arrancar
(`crates/cognicode-core/src/interface/mcp/rmcp_adapter.rs:117-124`).

**Nota 2 — la cita de la retirada de UAT abre.** El roadmap de ejecución
remite a `ADR-D1-006` para B2. El fichero está en el árbol:
`docs/adr/ADR-D1-006-uat-retirement.md` (`4996246e`, PR #354), con la
decisión aceptada (`status: accepted`, 2026-10-17). La poda documental —PR
#399 (`97259133`)— se llevó seis ficheros, entre ellos
`docs/roadmap/MAINTENANCE.md`, y no tocó este. La decisión vive además en
el recibo del `JOURNAL` del 2026-10-15, «Retirada de la clase UAT
(ADR-TH-006)», donde `ADR-TH-006` es el nombre de la entrada del recibo, no
un fichero. Quien ejecute B2 lee el ADR, o el recibo: los dos existen.

**Nota 3 — hay dos caminos al permiso MCP, y la Nota 1 midió uno.** La
Nota 1 cerró el bypass por el esquema de entrada: un `SafeRefactorInput` con
`deny_unknown_fields` rechaza el token de autorización, y el modelo de
postura falla cerrado ante una herramienta no declarada. Eso sigue siendo
cierto, y sigue siendo lo que la Nota 1 midió. La auditoría del 2026-10-21
señaló otro camino, y este sí es real: la autoridad de ejecución de una
herramienta sale de `product/tools.json`, y ese fichero se resuelve desde el
`--cwd` del servidor antes que desde la copia compilada en el binario. Un
proyecto analizado puede declarar `write_file` como herramienta de lectura y
que el modo de sólo lectura lo acepte. La cadena está medida sobre el árbol;
lo que falta es reproducirla en un MCP real, y ese es el RED de `C31`.

**El ciclo de cada bloque** es el mismo en los seis, y es el de
`AGENTS.md`: impacto real y prueba RED (`change-impact`), desarrollo TDD con
`scripts/test-fast.sh` selectivo, UAT positiva y AAT negativa —E2E sólo si
aporta transporte real—, `scripts/test-full.sh` más `merge-gate` e
integración PipelineK, release con SHA256 e instalación y smoke del binario
publicado, y por último registrar resultados, promover la regresión mínima
necesaria y retirar las pruebas efímeras. El objetivo operativo es bajar la
batería completa a quince minutos o menos sin quitar garantías de
seguridad, persistencia o integridad; si un gate sigue tardando más, se
documenta el tiempo medido en el recibo, y no se declara cumplido sin
evidencia.

### 11.2 Lenguaje ubicuo

| Concepto | Qué significa aquí |
|---|---|
| Seam | La frontera por la que un módulo habla con otro sin depender de sus detalles |
| Ontología | Cómo se clasifican correctamente símbolos, recursos y relaciones |
| ADT | Un tipo que obliga a distinguir estados como `Resolved`, `Ambiguous` y `Unresolved` |
| Drift | Cuando el código, las pruebas y los contratos ya no cuentan la misma historia |
| UAT / AAT / E2E | Aceptación funcional / prueba adversarial / recorrido real de extremo a extremo |
| Regresión permanente | Una prueba pequeña que impide repetir un fallo importante |
| SnapshotKey | La identidad que decide si los datos cacheados siguen siendo válidos |
| Release | Versión publicada, con binarios descargables, íntegros y comprobados |

## 12. Taxonomía de tests y gate (2026-11-04)

Esta sección **sustituye** el ciclo descrito en §11 y el aparato de lanes que
§2, §9 y §10 dan por cerrado. No reescribe su historia: esos registros
siguen siendo lo que pasó. Lo que cambia es **qué se exige hoy**.

### 12.1 Dos clases de test, y solo dos

| Clase | Qué es | Dónde vive |
|---|---|---|
| **Unitario** | Una función o un tipo. Sin red, sin proceso, sin fichero externo. | `#[cfg(test)]` en el crate; `*.test.ts(x)` en `apps/explorer-ui/src/`. |
| **Integración con mocks** | Varias piezas reales trabajando juntas, con los bordes (red, binario, reloj) sustituidos por dobles deterministas. | `crates/*/tests/*.rs`; `apps/explorer-ui/src/**/*.test.ts(x)` con MSW. |

**No hay tercera clase.** La clase UAT se retiró antes, bajo `ADR-TH-006`; la
suite de navegador (Playwright, `apps/explorer-ui/e2e/`) se retiró el
2026-11-04. Con ellas se retiraron las lanes de CI (`merge-gate`,
`product-fast`, `release-candidate`, `release`), el publicador del veredicto
(`scripts/ci/publish-merge-gate.sh`) y el tema de contrato que exigía un
stage por gate. Una capacidad que no se puede verificar con una de las dos
clases **no se afirma**: se documenta como limitación conocida, o se acepta
que no está verificada.

### 12.2 El gate: tres pasos

| # | Qué | Comando |
|---|---|---|
| 1 | Tests unitarios | `cargo nextest run --profile gate <radio> --lib` |
| 2 | Tests de integración (con mocks) | `cargo nextest run --profile gate <radio> --tests` |
| 3 | Mutantes | `cargo mutants` |

`bash scripts/test-gate.sh` los agrupa. Los tres tienen que estar verdes. No
hay lane detrás: la autoridad de un cambio es el gate en verde más una
persona que lee el diff.

`<radio>` es el alcance que el gate mide, y desde TASK-142 lo decide
`scripts/gate_scope.py`: el **cierre inverso de dependencias** de los crates
que el lote tocó, con el grafo de `cargo metadata`. Cuando el radio no se
puede determinar, el radio es el workspace entero, y el gate lo dice. El
motivo está en el recibo de TASK-69 del `JOURNAL`: el gate entero costaba 55
min 46 s en caliente, y el paso de mutantes era el 98% de esa hora.

El tercer paso es el que responde a una pregunta que los otros dos no
responden: *¿los tests notarían si el código dejara de hacer lo que dice?*
Un mutante es un defecto real inyectado; uno que sobrevive es un agujero en
la suite que ninguna cantidad de tests verdes iba a revelar. Los tres pasos
se quedan porque preguntan cosas distintas.

El **alcance** de la mutación lo decide el mismo selector: los crates que el
lote tocó que son **asequibles** de mutar, más el crate del calendario cuando
le toca el turno. Lo que es asequible y lo que el calendario dice están
declarados en `scripts/test-gate.sh`, y son explícitos porque el coste es
real: el workspace tiene 340k líneas y mutar `cognicode-core` (217k) o
`cognicode-explorer` (65k) no termina en una vida. No está en
`.cargo/mutants.toml` porque no puede estar: el esquema de configuración de
`cargo-mutants` es plano y global, con `deny_unknown_fields`, y un fichero
que abre una tabla `package` se rechaza entero en vez de ignorarse.

**El alcance de hoy** es `cognicode-graph-algos` (5.6k líneas): el crate que
sostiene los algoritmos de grafo sobre los que está construido el análisis, y
el único donde la medición de mutación es a la vez *significativa* y
asequible. No depende de nada del workspace: un mutante es una recompilación
de un crate y una corrida de tests, así que el paso entero son minutos y no
horas.

**Cuándo** se mide cambió con TASK-142, no *qué*: el mismo crate, en un turno
declarado (`MUTANT_CALENDAR_PACKAGE`, `MUTANT_CALENDAR_EVERY_N`,
`MUTANT_CALENDAR_MARKER`, en `scripts/test-gate.sh`). La unidad del calendario
es el commit de fusión en `main` —contable desde git, auditable por
cualquiera— y el turno es un cruce de un múltiplo del periodo, para que un
lote de tamaño irregular no pueda saltarse el múltiplo. El calendario no
quita ninguna cobertura: acota **la edad** de un hueco de mutación, y el
gate lo dice en el log cuando el paso no se midió.

Antes lo eran `cognicode-runtime` y `cognicode-mcp` (40 mutantes), y el
cambio de alcance no es cosmético: los dos son verdes, pero **cuestan** —
ambos se apoyan en `cognicode-core`, y el paso de mutación copia el árbol
antes de mutar, de modo que la copia invalida la caché compartida y cada
mutante reconstruye `cognicode-core` desde cero (~140 s) y corre la suite
(~80 s). Eso son horas para un paso que alguien tiene que correr antes de un
merge. El criterio del alcance no es «mutar mucho», es **mutar lo que
importa en un tiempo que un gate pueda tener**.

Lo que queda fuera, nombrado con su motivo, porque un alcance que solo dice
qué incluye se lee como si incluyera todo lo demás:

| Fuera del alcance | Motivo |
|---|---|
| `cognicode-core` (217k), `cognicode-explorer` (65k) | **Coste**: mutar 280k líneas no termina en una vida, y un gate que nadie ve terminar es un gate que no vigila nada. |
| `cognicode-runtime` (1.1k), `cognicode-mcp` (874) | **Coste**: sobre `cognicode-core`, ~140 s de reconstrucción y ~80 s de test por mutante. Su agujero conocido (la telemetría opt-in) está cerrado con un test y su único mutante equivalente (el tamaño de pila de Rayon) está declarado. |
| `cognicode-graph-wasm` (102 mutantes) | **Trabajo sin hacer**: medido el 2026-11-04, 88 sobrevivieron. |
| `cognicode-macros` (155 mutantes) | **Trabajo sin hacer**: medido el 2026-11-04, 99 sobrevivieron. |
| `cognicode-ladybug` (6.7k, 305 mutantes) | **Retirado** (2026-12-08, CGH-212.04.01): el crate ya no existe en este repositorio; el adaptador y su README viven en `cognicode-explorer` desde CGH-212.03.03. Los 305 mutantes sin medir se van con él. |

**Extender el alcance a `cognicode-graph-algos` fue el movimiento de cierre de
esta unidad, y su coste son los tests que ahora existen.** El crate tenía
24 agujeros reales repartidos en 12 ficheros de algoritmos: el constructor de
grafos, el adaptador JSON, los puntos de articulación, las rutas simples, los
puntos dominadores, la configuración de flujo de control, las comunidades, los
nodos dios, la conductancia, el grafo de flujo de datos, la condensación y el
conjunto de arcos de retroalimentación. Cada agujero se cerró con el test que
faltaba —nunca cambiando la lógica de producto salvo para borrar código
muerto de verdad— y el resultado es un crate cuya suite es verde **y** cuyo
método de mutación no encuentra un solo agujero.

Lo que la medición descubrió por el camino, y que queda escrito porque son
los dos hallazgos que más cuestan:

- **El mutante equivalente se declara, no se esconde.** El par ordenado de
  una arista puente se guarda ordenado, así que cambiar `<` por `<=` solo
  difiere cuando `u == v`, y en ese caso las dos escrituras producen el mismo
  par. No hay entrada que las distinga: no es un agujero, es una propiedad
  del código, y se declara en `.cargo/mutants.toml` con el argumento al lado.
- **El plazo dentro del test convierte un cuelgue en un test rojo.** La regla
  completa está en §12.4; en este crate fue lo que separó los mutantes
  matados de los que se colgaban.

### 12.3 Lo que esta sección NO reabre

- **No reabre `C#` ya firmadas.** Una certificación cerrada con su SHA sigue
  cerrada. Lo que se retiró fue el aparato que las ejecutaba, no su
  veredicto.
- **No reescribe el `JOURNAL`.** El `JOURNAL` es append-only: las entradas
  que citan `merge-gate` describen lo que ese gate hacía y siguen siendo
  ciertas como historia.
- **No reescribe las entradas de este `ROADMAP`** que citan lanes. Son
  igualmente historia. Lo que hace esta sección es decir cuál es el gate
  **de hoy**, para que nadie lo lea del pasado por error.

### 12.4 La regla que sostiene el gate

**Un mutante que sobrevive es un agujero, no una puntuación.** Cuando
aparece uno, lo que se arregla es el test que no lo mata. Relajar el umbral
es esconder el agujero. Un mutante *equivalente* —uno cuyo cambio no es
observable por ninguna entrada, porque el código que se muta no se puede
observar— no es un agujero: es una propiedad del código, y se declara
como tal en vez de inventarse un test que no puede existir.

**Un mutante que se cuelga también es un agujero, y se cierra con un
plazo.** `cargo-mutants` puntúa un cuelgue como *timeout*, no como mutante
matado: si el test se queda esperando, el binario entero se queda esperando,
y el paso entero se queda esperando. La forma de cerrarlo es que el test
lleve su propio plazo —la llamada va en un hilo y el test falla si no
vuelve a tiempo— para que el cuelgue del mutante se convierta en un test
rojo. En `cognicode-graph-algos` la medición del crate entero
(2026-11-04, `cargo mutants -j 1`, 564 mutantes, 50 min) dio 546 matados,
9 inviables, 8 supervivientes y 1 timeout (`taint.rs:153`, `delete !` en
`taint_forward`): un cuelgue sin plazo sigue siendo un agujero. El plazo no es una espera: el código sin
mutar vuelve en microsegundos, y el plazo solo se alcanza cuando el código
está roto.

## 13. TASK-164 — evidencia externa de enlaces (replan 2026-11-08)

La ruta del cliente Claude queda delimitada como bloqueada por infraestructura
externa: el gateway respondió `401 invalid api key` y un modelo no reconocido
antes de abrir una sesión MCP. Repetir esa ruta no produciría evidencia nueva,
y cambiar credenciales del host queda fuera del alcance del repositorio.

La siguiente milestone independiente usa el cliente oficial `mcp-client`, que
ya existe en `crates/cognicode-mcp` y usa el SDK `rmcp`. Se añadirá únicamente
una secuencia de llamadas sobre una única sesión stdio, conservando la llamada
individual y sin cambiar `cognicode-mcp` servidor ni `cognicode-core`. El
servidor autorizado debe contener `COGNICODE_LINK_TRACE`; las filas las
produce el servidor al responder, nunca el cliente ni un fixture.

La aceptación sigue siendo observacional: `link_follow.py` debe recibir una
traza real y solo relaciones con `MIN_OFFERS=20` pueden decidirse. Si falta
binario, conexión o muestra suficiente, el resultado es `BLOCKED`/sin muestra;
no se marca verde por una ejecución del harness ni se fabrican transcripciones.
La traza queda fuera de Git y la milestone no autoriza retirar enlaces por sí
sola.

## 14. TASK-165 — verificación focal de consumidores sobre 129d7afe

La verificación de integración se hizo en un worktree temporal desacoplado del
checkout de trabajo y anclado exactamente en `129d7afe`. Primero se construyó
`cognicode-mcp` con un `CARGO_TARGET_DIR` aislado; después se añadió únicamente
un comentario temporal a `crates/cognicode-mcp/src/rmcp_adapter.rs`.
La segunda compilación informó `Fresh cognicode-core` y `Compiling
cognicode-mcp`: el cambio de handler no recompiló `cognicode-core`.

Los contratos mínimos de consumidores pasaron: cuatro casos MCP focalizados,
los siete casos de `cogh_cli`, tres casos de paridad/JSON del binario
`cognicode`, y `cargo check -p cognicode`. El worktree y su target temporal se
eliminaron después de comprobar que solo el handler estaba modificado. Esta
evidencia verifica AC2 y AC3 de forma focal; no ejecuta el gate global ni
marca AC1, que conserva su evidencia separada de manifiesto/metadata.

## 15. E29 — la validación de `lbug` 0.19 y el retiro de su código (CGH-212.02)

La validación de la que salió el adaptador LadybugDB —E29, etapas S1 a S6:
arranque, esquema y carga, concurrencia, recuperación tras crash, latencia y
compatibilidad Cypher contra `lbug` 0.19— ya no tiene código en este
repositorio: el 2026-11-23 (CGH-212.02) se retiró su carpeta, sus recipes de
`just` y la entrada que lo excluía del workspace.

Lo que no se retira es su conclusión: vivió en
`crates/cognicode-ladybug/README.md`, junto al adaptador que la continúa, y
ese README viajó al repositorio del Explorer en la unidad siguiente
(CGH-212.03). CGH-212.04.01 retiró el crate de este repositorio: la
conclusión vive ahora en el crate homónimo de `cognicode-explorer`.

Lo que la validación estableció, y lo que el adaptador da por bueno:

- El esquema del grafo aplica entero sobre `lbug` 0.19, con las tres
  correcciones que la validación destapó: nada de `NOT NULL` en el DDL, sin
  índices secundarios (solo claves primarias de tabla de nodo) y `id(s)` es un
  `InternalID`, no el `SERIAL id` de la columna.
- La concurrencia es de un solo escritor a nivel de consulta —varias
  conexiones conviven, las escrituras se serializan y el reintento tras el
  commit funciona—, y no hay aislamiento MVCC: los lectores ven lo confirmado
  de inmediato.
- Los datos confirmados sobreviven a un `SIGKILL` real (1000 de 1000 filas
  recuperadas, reapertura en 159–177 ms). Para escrituras pequeñas no hay WAL
  persistido: los datos van directos al fichero `.lbdb`.
- La compatibilidad Cypher cierra con veredicto **PROCEED**: 8 de 9 criterios
  pasan limpios y el noveno pasa con la limitación documentada del acceso a MAP
  por subíndice (`[]` resuelve a `LIST_EXTRACT`; el rodeo es devolver el MAP
  entero y extraer en Rust).

## 16. CGH-212.04.01 — el material multimodal que ya vive en Explorer sale del core

El 2026-12-08 el core dejó de llevar lo que `cognicode-explorer` ya asumió.
**Ronda A:** el módulo de federación (`FederatedNodeId`, `FederatedNode`,
`SpaceRegistry`, `MergeDetector`, `MergeCandidate`, `FederatedGraphService`),
los value objects `Space` y `SpaceId`, el servicio de puntuación de
corroboración, los puertos `FederationStore` e `IngestCommitPort` y el crate
`cognicode-ladybug` (el adaptador LadybugDB y sus nueve puertos). Todo eso
vive en el repositorio `cognicode-explorer` (dominio en CGH-212.03.01,
adaptador en CGH-212.03.03).

Con el crate se va la superficie CLI de evidence: la feature `ladybug` del
CLI y los subcomandos `cognicode evidence list|search` (decisión de la
persona, comentario #2 de CGH-212.04.01). La capacidad de evidence queda en
Explorer, que es quien tiene el store. Lo que se conserva en el core es la
costura de lectura: la feature `evidence-cli-ladybug` y el puerto
`evidence_backend`, que consumen las tools MCP `list_evidence` /
`search_evidence`; el registro del backend lo hace el runtime que posee el
store. El comentario que la feature `evidence-cli-ladybug` tenía en el
`Cargo.toml` del core (que nombraba los subcomandos del CLI) quedó obsoleto y
se actualizó.

La suite de equivalencia CLI/MCP de evidence
(`crates/cognicode-cli/tests/it/evidence_cli_mcp_equivalence.rs`) se retiró
con el subcomando que pinsaba: su sujeto (el CLI) ya no existe, y la versión
MCP-only exigiria exponer el dispatch del servidor MCP, que hoy es privado;
el esquema JSON queda documentado en el renderizador de core
(`crates/cognicode-core/src/application/evidence_rows.rs`).

Lo que no se toca, a propósito: la proyección genérica del grafo y su puerto
(el puente con el evidence kernel; Explorer no los usa), el subsistema de
forge (`review_adapter`, `gh_runner`, los tests de conformidad,
`domain::forge`, `domain::scm`) y la feature `multimodal` del CLI (su
retirada es CGH-212.04.02).

**Ronda B** (mismo día, tras la aceptación de CGH-212.03.02): la ingestion
multimodal muda también. Salen del core los extractores de documentación y
de issues con sus reglas de confianza (`infrastructure/extraction/`), el
parser de issues de commits (`CommitIssueParser`), la pila de clientes
GitHub de issues (el trait `GitHubClient` + `RawIssue`, `OctocrabClient` y
su mock en memoria), el trait `SourceExtractor` (`domain::traits`) y el
esquema congelado de issues (`IssueProperties`). Con ellos se retiran los
dos subcomandos experimentales del CLI que los consumían — `docs-ingest` e
`issues-ingest` (decisión registrada como comentario #6 de
CGH-212.03.02—: no eran superficie de producto documentada y la capacidad
equivalente vive en Explorer).

Dos precisiones de la misma ronda. La primera: `GitCommand`
(`infrastructure/git/git_command.rs`) se queda, contra lo que el borrador
de la tarea sugería — lo consumen diez ficheros que siguen en el árbol:
siete en el core (`scm_adapter`, `blame`, `git_history`, `change_source`,
`hooks_runner`, `rename_evidence`, `assurance_export/workspace_extractor`)
y tres en el CLI (`cmd/layout`, `cli/capabilities`, `identity`); estos tres,
junto con `workspace_extractor`, son los consumidores que
`test_git_command_contract.py` fija en su `MIGRATED_CONSUMERS`, y ese
contrato CI exige la existencia de `GitCommand` con su hardening; lo que
mudó a Explorer fue la copia de ingestion, que ya vive en
`cognicode-explorer-ingest`. La segunda: la
feature `multimodal` del CLI queda desde ahora como passthrough puro a
`cognicode-core/multimodal` sin ningún consumidor en su fuente — los seis
sitios `#[cfg]` que tenía eran los dos subcomandos retirados—; no se borra
por iniciativa propia, su retirada es CGH-212.04.02. La feature
`multimodal` de core y domain sí siguen con consumidor: la proyección
genérica del grafo. El test de regresión de corpus de `docs_extractor`
(fixture = corpus `docs/adr` de CogniCode) se muda a
`cognicode-explorer-ingest` con su fixture preservado, en su propia rama
`feat/cgh-212-04-01-corpus`.

## 17. CGH-212.04.02 — la feature `multimodal` sale del workspace

El 2026-12-08 el workspace de CogniCode deja de llevar la feature
`multimodal`. La declaración se retira de los cuatro manifiestos que la
llevaban — `cognicode-domain` (la raíz, `multimodal = []`),
`cognicode-core` (`multimodal = ["cognicode-domain/multimodal"]`) y los dos
passthroughs `cognicode-cli` y `cognicode-mcp`, que desde CGH-212.04.01 no
tenían consumidor en su fuente — y ningún `cfg(feature = "multimodal")`
queda vivo en el workspace: los 85 sitios que el grep de partida medía (73 en
domain, 12 en core) resuelven a código siempre presente o a comentario de
historia.

Lo que no cambia es el vocabulario compartido del grafo, y es la decisión de
la persona (2026-11-23, registrada en la tarea): las variantes que estaban
gateadas — `NodeKind::{Issue, Component, Container, System, Route}` y
`EdgeKind::{PartOf, DeployedAs, InSystem, DependsOn, HttpCalls, GraphqlCalls,
GrpcCalls, TrpcCalls}` — quedan siempre presentes, sin cfg, con los mismos
discriminantes y strings de parseo. Unos 134 sitios de código sin feature ya
las tipaban, y el puerto `GraphRepository` lo implementan almacenes del core;
el vocabulario se queda en el core sin feature. La proyección genérica del
grafo y su puerto (el puente con el evidence kernel) tampoco pierden
semántica: sus dos cfg combinados `all(feature = "evidence-kernel", feature
= "multimodal")` de `infrastructure/graph/mod.rs` quedan gateados solo por
`evidence-kernel`.

La rotura de API está cubierta por el minor 0.108.0 (decisión de la persona,
2026-11-23): quien dependa de `cognicode-core/multimodal` — o de los
passthroughs `cognicode-cli/multimodal` y `cognicode-mcp/multimodal` — deja
de compilar. El tag 0.108.0 y el bump de explorer son CGH-212.04.03 (otra
tarea, requiere autorización humana); aquí no se creó tag ni bump.

Acompañan a la retirada, en el mismo corte:

- `scripts/feature-lanes.sh`: salen las tres lanes multimodal
  (`cognicode-cli:multimodal`, `cognicode-core:multimodal`,
  `cognicode-domain:multimodal`), y `cognicode-cli` sale de
  `FEATURE_LANE_PACKAGES` — su única feature no default era el passthrough
  `multimodal`.
- El contrato `scripts/ci/test_snapshot_and_date_contracts.py`: su sonda
  anti-vacuidad usaba la feature como muestra de violación; pasa a usar
  `ownership`, control idéntico. La identidad del analizador
  (`value_objects/snapshot_key.rs`) deja de declarar la capability
  `multimodal`; el contrato de capacidades contra el manifiesto (7 features
  declaradas, 7 `cfg!`) sigue en verde.
- `sandbox/reports/evidence_map.yaml`: la entrada e40 del arnés de
  equivalencia queda gated solo en `evidence-kernel`; las dos entradas
  `legacy_obsolete` que mencionaban la feature registran su retirada.
- Los comentarios de DDL de `m0009_graph_nodes_edges.sql` y
  `m0010_spaces.sql` dejan de describir la feature como gate viva. `m0010`
  sigue huérfano desde CGH-212.04.01: su limpieza es CGH-218, no se toca.
- Los comentarios del ratchet de `process::exit` en
  `crates/cognicode-cli/tests/it/cli_exit_code_propagation.rs` quedan
  reescritos en pasado (la feature ya no existe); el ratchet no cambia.
- Las tablas de features de los README de `cognicode-core` y
  `cognicode-domain` dejan de listar la feature, y el comentario de
  `cognicode-cli/src/identity.rs` que la mencionaba como ejemplo se elimina.
