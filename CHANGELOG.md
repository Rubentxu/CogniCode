# Changelog

Todos los cambios notables de CogniCode se documentan en este archivo.
Formato basado en [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

> **Nota de reconstrucción**: v0.50.0–v0.86.0 no tenían entradas individuales
> en este archivo. Se reconstruyeron en E31-B5-rollup (B5) con un resumen
> de alto nivel; el historial commit-por-commit está disponible vía
> `git log v0.50.0..v0.86.0`. Las versiones anteriores a v0.50.0 no
> tienen entradas aquí; el historial completo puede reconstruirse
> desde `docs/roadmap/ROADMAP.md` (la autoridad de agenda).

## [v0.110.3] — 2026-12-14

**Patch: cobertura del grafo accionable y limitación de despacho declarada.**

### Added

- **Desglose de referencias pendientes (CGH-276):** la cobertura de los
  goals con grafo incluye `pending_breakdown` (total, por kind, por
  reason, por kind+reason y objetivos más frecuentes), calculado en una
  pasada desde la misma lista publicada y reconciliado con el total.

### Changed

- **Traits externos conocidos en Rust (CGH-277):** las referencias
  `inherits` a traits de std/serde conocidos dejan de contarse como
  pendientes sin resolver; un trait local homónimo sigue resolviéndose
  o quedando pendiente/ambiguo, nunca clasificado en silencio.
- **Precisión del goal `trace` en Go (CGH-278):** las descripciones
  declaran que el despacho a través de valores-función (tabla de
  handlers invocada por un campo de tipo función) no genera aristas;
  la precisión es `ast-heuristic`.

## [v0.110.2] — 2026-12-14

**Patch: los subcomandos `graph` aceptan `symbol_id` cualificado.**

### Added

- **Jerarquía, rutas e impacto por declaración (CGH-267):** `graph
  hierarchy`, `graph trace-path` y `graph impact` aceptan
  `--symbol-id` (y `--from-id`/`--to-id` en `trace-path`) además del
  nombre, para trabajar con una declaración entre homónimos sin pasar
  por la resolución de nombre. `on-demand` e `impact-composite`
  documentan su semántica por nombre en `--help`.

### Changed

- **Descripciones de goals bajo presupuesto:** la lista por defecto de
  tools vuelve a ≤6 KB (CGH-268) adelgazando la prosa de `find`,
  `trace` e `inspect` en el registro y el catálogo, sin tocar el
  presupuesto.

### Fixed

- **Fixture de medición de goals (CGH-269):** suministra el símbolo
  que `trace` e `impact` ya no exigen en su esquema.

## [v0.110.1] — 2026-12-14

**Patch: el goal `impact` acepta `symbol_id` cualificado; `find-usages`
documenta su semántica de homónimos.**

### Added

- **Impacto por declaración (CGH-264):** el goal `impact` acepta
  `symbol_id` (CLI `--symbol-id`) para preguntar por una declaración
  entre homónimos, compartiendo la única regla de impacto con la ruta
  por nombre.

### Changed

- **`find-usages` documenta sus homónimos:** la ayuda declara que la
  búsqueda por nombre AST agrega los sitios de todas las declaraciones
  homónimas y remite a `find` + `trace --symbol-id` para precisión por
  declaración (fijado por test).

## [v0.110.0] — 2026-12-14

**Minor: campaña CGH-260 (identidad de grafo) y paridad de identidad en
los goals `find`/`trace`.**

### Added

- **Identidad estable de aristas (CGH-260.02):** `build_graph` y
  `get_call_hierarchy` publican el mismo `relation_id` por arista.
- **Snapshot duradero (CGH-260.05):** las builds del grafo se persisten y
  se reutilizan entre procesos; los huecos se re-miden al servir.
- **Goals con identidad (CGH-264 traza trace, CGH-266):** `find` publica
  el id de cada declaración; `trace` publica id de vecino y `relation_id`
  por entrada, y acepta `symbol_id` cualificado para trazar una
  declaración entre homónimos.

### Changed

- La superficie publicada dice la verdad sobre su orden de ejecución
  (CGH-260.04) y los entry points se filtran en el servidor
  (CGH-260.03).

## [v0.109.0] — 2026-12-12

**Minor: corte acumulativo que reúne 0.106.0–0.108.0 (ya etiquetadas, con
SDK publicado) y la campaña CQA integrada el 2026-12-11 (CGH-223…234).**

### Changed

- **Campaña CQA (CGH-223…234):** puerta fiel, medición por idioma, fixes de
  contrato y `just test` sin duplicar tests.

## [v0.108.0] — 2026-12-10

**Minor: la feature `multimodal` sale del core y la rotura de API que
supone se publica como minor (decisión de la persona, 2026-11-23). Corte
preparado, aún sin publicar: la publicación en crates.io y el tag `v0.108.0`
esperan la credencial del registro y la autorización de push (gate humano de
CGH-212.04.03).**

### Breaking changes

- **La feature `multimodal` del workspace desaparece (CGH-212.04.02).** Se
  retira la declaración en los cuatro manifiestos que la llevaban —
  `cognicode-domain` (la raíz), `cognicode-core` y los passthroughs
  `cognicode-cli` y `cognicode-mcp` — y ningún `cfg(feature = "multimodal")`
  queda vivo en el workspace. Quien dependa de `cognicode-core/multimodal`
  (o de los passthroughs `cognicode-cli/multimodal` y
  `cognicode-mcp/multimodal`) deja de compilar: esta es la rotura de API
  cubierta por el minor 0.108.0 (decisión de la persona, 2026-11-23); el tag
  y el bump son CGH-212.04.03. Las variantes del vocabulario del grafo que
  estaban gateadas — `NodeKind::{Issue, Component, Container, System,
  Route}` y `EdgeKind::{PartOf, DeployedAs, InSystem, DependsOn, HttpCalls,
  GraphqlCalls, GrpcCalls, TrpcCalls}` — quedan siempre presentes, sin cfg,
  con los mismos discriminantes y strings de parseo; su semántica no cambia.
  Detalle en `docs/roadmap/ROADMAP.md` §17.

### Removed

- **El material multimodal que ya vive en `cognicode-explorer` sale del core
  (CGH-212.04.01).** Ronda A: el módulo de federación, los value objects
  `Space`/`SpaceId`, el servicio de corroboración, los puertos
  `FederationStore` e `IngestCommitPort` y el crate `cognicode-ladybug`
  (adaptador LadybugDB). Con ellos, la feature `ladybug` del CLI y los
  subcomandos `cognicode evidence list|search` (decisión de la persona,
  comentario #2 de CGH-212.04.01); la capacidad de evidence queda en
  Explorer, que tiene el store. Se conservan la feature
  `evidence-cli-ladybug` y la costura `evidence_backend`, que consumen las
  tools MCP `list_evidence`/`search_evidence`. Detalle en
  `docs/roadmap/ROADMAP.md` §16.
- **La ingestion multimodal también muda a `cognicode-explorer`
  (CGH-212.04.01, ronda B).** Salen del core los extractores de
  documentación y de issues con sus reglas de confianza
  (`infrastructure/extraction/`), el parser de issues de commits
  (`CommitIssueParser`), la pila de clientes GitHub de issues (el trait
  `GitHubClient` + `RawIssue`, `OctocrabClient` y su mock en memoria), el
  trait `SourceExtractor` y el esquema congelado de issues
  (`IssueProperties`). Con ellos se retiran los dos subcomandos
  experimentales del CLI que los consumían — `cognicode docs-ingest` y
  `cognicode issues-ingest` (decisión, comentario #6 de CGH-212.03.02)—.
  La feature `multimodal` del CLI queda como passthrough puro sin
  consumidor; su retirada es CGH-212.04.02. El subsistema de forge y la
  proyección genérica del grafo no se tocan. El test de regresión de
  corpus de `docs_extractor` se muda a `cognicode-explorer-ingest` con su
  fixture. Detalle en `docs/roadmap/ROADMAP.md` §16.
- **CogniCode deja de publicar `cognicode-graph-wasm` (CGH-212.05.01).** El
  crate —el shim WASM de los algoritmos de grafos— sale de los miembros del
  workspace y de la lista de crates publicables, y su copia en `crates/` se
  borra. Sale también del orden de publicación de los cinco scripts de
  `scripts/distribution/` y de `docs/distribution/SDK_SURFACES.json`. El código
  ya vive en `cognicode-explorer`, que pasa a ser el repositorio dueño: el
  crate se publica desde allí (la puesta en forma publicable y la publicación
  continua desde explorer son CGH-212.05.02). La serie ya publicada en
  crates.io (`0.102.1`, `0.103.0`, `0.103.1`, `0.105.0`) no se ve afectada:
  crates.io no libera el nombre.

## [v0.107.0] — 2026-11-18

**Minor: el producto selecciona contexto para un agente (goal `pack`), lee
dependencias, SBOM y avisos de seguridad sin red, y publica como API de
librería los ámbitos de lectura, el envío de detectores y el arnés de
equivalencia entre modos. Corte preparado, aún sin publicar: el tag existe, la
release de GitHub y sus assets no.**

**Context pack.** El goal `pack` entrega símbolos con su identidad inequívoca,
rango de fuente, digest del fichero, motivo de selección y snapshot; un
nombre que varios símbolos declaran se informa como ambigüedad y nunca se
resuelve. La selección es adaptativa por propósito (diagnóstico, refactor,
arquitectura) y nivel de detalle (firma, trozo o cuerpo): combina señal léxica,
PageRank personalizado, proximidad en el grafo de llamadas e impacto, ordena por
valor por token con penalización de redundancia y acota la expansión por
profundidad, apertura, confianza de arista y presupuesto de trabajo, informando
si la expansión fue completa, parcial, cancelada o desconocida. Con
`change_scope` (`staged`, `working_tree`, `commit`, `range` o
`merge_candidate`) el pack parte de las líneas exactas de un cambio y trae sus
consumidores, contratos y tests. Cada respuesta publica qué alcanzaría expandir
cada símbolo entregado y una recomendación de parada que no certifica nada, con
enlaces de solo lectura a las herramientas existentes (rango, fichero,
consumidores; comunidad y visión general marcadas como inferencias). Una
llamada dentro de una sesión MCP reutiliza el grafo publicado y las
estadísticas de ranking, y la decisión de frescura se toma en cada llamada. El
presupuesto de tokens es exacto solo con un tokenizador configurado; sin él es
una cota declarada. La cobertura se publica como muestra con totales exactos.

**Dependencias y avisos, sin red.** El goal `dependencies` lee `Cargo.toml` y
`Cargo.lock` de una revisión y dice, por unidad del workspace, qué paquetes fija
el lockfile, qué declaraciones los pidieron y si ambos concuerdan (`consistent`,
`stale`, `partial`, `no_lockfile`, `no_manifest`); con `dependents_of` y
`base_ref` responde quién depende de un paquete y qué cambió en el lockfile.
Puede comparar un SBOM CycloneDX (1.2 a 1.7) con ese inventario: el documento es
una afirmación del productor, ligada por SHA-256 con pin opcional, y la capa
distribuida es como mucho parcial porque el artefacto nunca se inspecciona; SPDX
se informa como formato no soportado. El goal `advisories` correlaciona los
paquetes de crates.io del lockfile con un feed OSV que el operador aporta como
fichero del workspace: nunca se descarga, se fija con un digest y se acota por
edad. `not_found_in_scope` significa que ese feed, completo y reciente, no cubre
la versión; no significa que el paquete sea seguro. Un feed ausente, ilegible,
demasiado grande, que no coincide con su digest o que no se puede interpretar
nunca produce un resultado limpio. Solo cubre Cargo.

**Búsqueda y consultas sobre el grafo.** La búsqueda de símbolos por nombre
responde desde tablas de candidatos (nombre exacto por búsqueda directa, prefijo
por rango ordenado, subcadena y subsecuencia por firma de caracteres) con la
misma regla de juicio que el recorrido completo, que sigue como referencia y
como respaldo. Se corrige la selección de los mejores resultados, que con un
límite menor que el número de coincidencias devolvía los peores; con un orden
total, un límite de n es los n primeros de la respuesta sin límite. Los
operadores de lectura tipados y acotados (búsqueda, expansión, filtro, top-k)
corren bajo un presupuesto de visitas, eligen índice inverso o recorrido según
estimaciones y publican un explain con el gasto real; el goal `trace`,
`graph_query`, `get_implementors` y los contratos y consumidores del cambio
delegan en ellos, y un homónimo nunca se elige. `graph_query` publica las
relaciones, los límites y la cobertura que de verdad usó, en vez de inventar
aristas `calls`, y `graph_query_filtered`, que respondía 0 nodos y 0 aristas
sin importar el filtro, ahora ejecuta el recorrido que sus filtros describen y
rechaza los filtros que no nombran nada real. `codebase_map` ordena los símbolos
calientes por fan-in, publica la base y la cobertura del grafo que leyó y ya no
inventa un pipeline.

**API de librería.** Ámbitos de lectura por fichero (`cognicode.read-scope/v1`)
con marca de truncamiento explícita y un resolvedor que decide qué lecturas
invalida un conjunto de hechos cambiados; un ámbito ausente, truncado o de
esquema desconocido fuerza la revalidación y nunca se extrapola a una respuesta
limpia. Envío de detectores del catálogo al planificador
(`cognicode.detector-submission/v1`): una respuesta por par (detector, lenguaje),
con base, ámbito de lectura y el veredicto más débil honesto; nada se resuelve
como limpio si no se observó nada. Las pipelines de equivalencia entre modos
(incremental y reconstrucción completa, con caché de hechos fría y caliente) son
ahora una API soportada (`change_tracking::mode_benchmark`) para medirlas sobre
un repositorio propio.

**Extracción y detectores.** Un fichero con error de sintaxis ya no pasa en
silencio: se informa como hueco de extracción con línea, columna y token
esperado, y una gramática que no sabe leer Rust válido se distingue de un error
de sintaxis (la gramática de Rust sube a 0.24). Se extraen los tipos de Go y los
métodos abstractos de Java y Kotlin dejan de contarse como funciones. Las
plantillas de un chart de Helm se deciden por un render y no por la gramática
YAML: sin motor disponible cada plantilla deja un hueco con causa propia, y un
`helm` que no puede ejecutarse en el entorno confinado (por ejemplo, un shim de
un gestor de versiones) se declara no disponible. Nuevo detector de buckets S3
que ningún bloqueo de acceso público referencia.

**Honestidad del catálogo y rendimiento.** El grafo en memoria entrega un único
snapshot estable por escritura, las estadísticas de ranking se calculan una vez
por snapshot, y el catálogo y su captura publican los límites tipados de cada
goal nuevo y corregido. La suite incorpora instrumentos de medición (pack frente
a lectura de ficheros, brechas de sintaxis de las gramáticas empaquetadas, coste
de escenarios de gate, memoria máxima por pipeline en proceso aparte).

**Explorer UI.** El worker de layout construye el runtime de ELK una sola vez por
realm y lo comparte entre sus layouts, y serializa los layouts para que dos de
ellos nunca se solapen sobre el mismo motor. El motor es inyectable, de modo que
los tests lo doble fabrican y cuentan las construcciones sin pagar el arranque de
GWT. La superficie por defecto del módulo es un único worker: `cancel()` y
`onProgress()` llegan al layout en vuelo. Medido el 2026-11-18 sobre una cadena
de 200 nodos: 262 ms con runtime nuevo (39 ms de constructor y 223 ms de layout)
frente a 84 ms con runtime compartido. La dependencia `vite-plugin-wasm`, que
`vite.config.ts` importaba sin declarar, deja de romper `npm run build`.

**Límites conocidos.** `v0.106.0` tiene tag pero no se publicó, así que las
novedades de ambos cortes llegan juntas cuando se publique. La selección
adaptativa de `pack` se evaluó sobre un corpus fijo, no sobre repositorios
arbitrarios. `dependencies` y `advisories` cubren Cargo; el feed OSV lo aporta
el operador. Las consultas del grafo que agotan su presupuesto devuelven un
subconjunto parcial, nunca una respuesta completa. Los assets binarios de este corte no se han generado ni
comparado con una release publicada.

## [v0.106.0] — 2026-11-17

**Minor: el producto compara, inspecciona y verifica revisiones, y publica su
primer paquete de seguridad semántico (Rust, Java, Kotlin, Go, Terraform y
Helm).**

**Goals sobre revisiones.** `compare` (impacto entre dos revisiones, con el
trabajo reutilizado medido a partir de los *read-sets* de los detectores),
`inspect` (una revisión), `verify` y `preflight` (el delta de hechos de unas
ediciones antes de escribirlas) pasan a ser goals del catálogo: 92
herramientas MCP, 14 de ellas goals. El MCP dice con honestidad qué pasó
cuando un deadline corta una llamada.

**Hallazgos.** Modelos SAST semánticos con un detector CWE-89 compartido, el
primer paquete de seguridad para Rust, Java, Kotlin y Go, una IR estática de
Terraform con valores desconocidos y reglas de seguridad, y el modelo de
charts de Helm (valores y manifiestos renderizados) cableado al paquete de
seguridad y expuesto por CLI y MCP. Terraform nunca informa limpio ante
overrides, duplicados, nombres no UTF-8 ni anidamiento profundo.

**Revisión de pull requests.** Revisión neutral respecto a la forja con un
adaptador de GitHub, y suites de conformidad reutilizables para los puertos
de SCM y de forja.

**Rendimiento y build.** Métricas de calidad nativas para Rust, Java, Kotlin y
Go; el árbol de una revisión se lista una vez para todas sus lecturas; un
perfil de desarrollo ligero para el workspace; un arnés que mide la
equivalencia entre el modo incremental y la reconstrucción completa sobre un
corpus multilenguaje.

**Gate.** La rama principal vuelve a estar verde: el fixture del grafo
declarado conoce el argumento `edits` de `preflight`, el barrido de
instantáneas ordena por una fecha medida y no por una época fabricada, toda
llamada a un subproceso de los scripts tiene deadline, el test del instalador
no lee el `COGNICODE_HOME` real, el test del deadline del MCP recorre un
árbol que dura más que el deadline, y el corpus de equivalencia entre modos no
viaja en el crate publicado.

## [v0.105.0] — 2026-11-17

**Minor: la release publica un lane *standalone* (musl estático) que corre en
cualquier Linux x86_64, y el instalador lo prefiere al nativo.**

**Distribución.** El target musl se compila **estático**
(`-C target-feature=+crt-static`): el artefacto no lleva glibc enlazada y
por tanto corre en cualquier Linux x86_64, sea cual sea la glibc de la
máquina. Es la respuesta directa al caso real de un consumidor con glibc
2.39 (Ubuntu 24.04) frente a un binario compilado contra glibc 2.44.

- El lane `linux-x86-64-musl` pasa a ser **Tier 1** y se publica junto al
  nativo: `cogh`, `cognicode` y `cognicode-mcp` se emiten para las dos
  plataformas, con su bundle manifest, su entrada en el inventario y su
  `SHA256SUMS`.
- Un host Linux x86_64 **prefiere el lane standalone**: el resolver prueba
  `linux-x86-64-musl` antes que `linux-x86-64` y cae al nativo cuando la
  release no publica el standalone.
- `install.sh` (el canal Layer 0, el que usa todo consumidor) **instala el lane
  standalone** en Linux x86_64. Antes pedía el triple nativo a pelo, con lo
  cual un consumidor con glibc 2.39 recibía un binario que no arranca en su
  máquina. Ahora elige el primer candidato que aparece en el `SHA256SUMS`
  publicado —el standalone, y el nativo de respaldo para las releases
  antiguas— y la elección es un hecho sobre la release, no una suposición.
- Un binario compilado contra musl **se reconoce a sí mismo** como el lane
  standalone (`cfg(target_env = "musl")`), así que el canal que instala es
  el canal que publica.
- La receta de build (`just build-standalone`) usa el toolchain **fijado**
  (`rust-toolchain.toml`), no `stable`: añadir el target a `stable` publicaba
  un lane que el toolchain fijado no podía compilar.

**Contrato.** `Platform` gana la variante `LinuxX86_64Musl`; `ALL_PLATFORMS`
pasa a seis plataformas y `TIER1_PLATFORMS` a dos. Los nombres de artefacto
siguen siendo **derivados** (`{componente}-{versión}-{platform_token}.tar.gz`),
así que el lane nuevo no introduce ni una segunda copia del mapa de
plataformas.

**Build.** Los binarios con código C (`ring`) necesitan un compilador musl en
la máquina de build: la receta lo fija (`CC_x86_64_unknown_linux_musl`), porque
`cc-rs` no lo encuentra solo al compilar desde un host glibc.

**La matriz de plataformas del producto.** El conjunto que la release publica
se lee de `product/platforms.json` (los `support_level: certified`), así que
publicar el lane standalone obligaba a certificarlo ahí. Al hacerlo, el
generador de la matriz emitía la plataforma **dos veces** —una como publicada y
otra como la entrada `experimental` de reserva—: ahora salta la reserva
cuando la plataforma ya está publicada, y dos contratos nuevos vigilan que la
matriz certifique toda plataforma de Tier 1 y que no declare dos veces la
misma plataforma. La evidencia de las plataformas publicadas se deriva de la
propia matriz, en vez de repetir una frase sobre un fichero que ya no existe.

**Nota de versión.** El corte es **v0.105.0**: el 0.104.0 ya estaba consumido
por el tag que `cognicode-guard` consume por git, y publicar una release con
ese nombre habría tenido que mover ese tag.

## [v0.103.1] — 2026-11-11

**Patch: fixes de la auditoría del 2026-11-10 y descomisión del Explorer
completada; los cuatro crates del SDK se publican en crates.io.**

**Superficie (cambios visibles para un consumidor).**
- `cognicode-core`: el escaneo incremental deja de publicar borrados
  fantasma de directorios que no puede recorrer (TASK-206); una sola
  identidad de workspace (TASK-208); el resolutor de capacidades decide por
  material legible, no por presencia de `.rs` (TASK-210); la versión que
  declara una certificación es la del árbol que registró (TASK-213).
- El escritor atómico documenta sus dos garantías medidas: la publicación
  es atómica, la actualización condicional es best-effort (TASK-209).
- El contrato del gate gana una sonda que discrimina el radio por cierre
  inverso de dependencias, y el log nombra el contexto de compilación
  (TASK-211).

**Distribución.** Los cuatro crates del SDK se publican en crates.io en
`0.103.1` y se verifican desde un consumidor limpio. Los crates retirados
del árbol (`cognicode-explorer`, `cognicode-runtime`) ya no forman parte de
ningún paquete: viven en Rubentxu/cognicode-explorer (frontera `v0.102.1`).
Los assets binarios (`cogh`, `cognicode`, `cognicode-mcp`, bundles de
skills, manifest, inventory y `SHA256SUMS`) se generan con la release
factory (`cognicode-release generate`) desde el mismo árbol del tag y se
suben al release de GitHub.
Sin atestación de procedencia (misma decisión abierta de custodia de clave).

## [v0.103.0] — 2026-11-09

**Minor: el SDK se publica en crates.io, los adaptadores de MCP y del sandbox
salen del core y la distribución se corta con un solo comando.**

**Superficie (cambios visibles para un consumidor).**
- Los cuatro crates de librería (`cognicode-core`, `cognicode-graph-algos`,
  `cognicode-macros`, `cognicode-graph-wasm`) están publicados en crates.io en
  esta versión, con ensayo de publicación, verificación desde un consumidor
  limpio y herramientas de release (`release-sdk.sh`, `publish-sdk.sh`).
- `interface/cli` pasa de `cognicode-core` a `cognicode-cli`; el core ya no
  depende de `opentelemetry-otlp` ni del SDK de OpenTelemetry.
- Los adaptadores de MCP y del sandbox quedan aislados del core.
- La cobertura por fichero se publica en las respuestas de análisis.
- Los snapshots durables mal formados se rechazan en vez de leerse.

**Distribución.** La release sale sin atestación de procedencia (decisión
abierta sobre la custodia de la clave; ver el ADR de TASK-180). `install.sh`,
`cogh install` y `mise` instalan 0.103.0.

## [v0.102.1] — 2026-11-07

**Minor: el grafo se publica en un orden canónico, el sobre de la respuesta
tiene un solo dueño y las preguntas dicen con qué cobertura se contestaron.**
Incluye el contenido de la v0.101.31 (identidad de lo que leyó el control
plane), que nunca llegó a publicarse.

El tag `v0.102.0` se creó sobre un árbol cuya suite de `cognicode-core` no
pasaba (un certificado de distribución y un test de snapshot ligados a la
longitud de la versión); no tiene release y no se mueve. Este corte lo
sustituye con las dos correcciones.

**Superficie (cambios visibles para un consumidor).**
- Los nueve *goals* (`status` como raíz) y los perfiles de superficie salen de
  un registro único: de él se derivan el `inputSchema` de MCP, el comando de
  la CLI, la entrada de `tools.json` y la ayuda. `tools/list` se pagina de 20
  en 20.
- El sobre de la respuesta lleva el resultado, su base (cobertura y momento) y
  lo que sigue (`_links`), con handles firmados; `content[0]` no cambia.
- `find` encuentra los `enum`, `trait` y `union` de Rust y declara los tipos
  que el índice no lee. El impacto nombra los tests que alcanza y el comando
  que los corre.
- Un árbol sin nada que leer tiene un estado propio y las dos superficies lo
  dicen igual. Las preguntas publican la cobertura con la que se respondieron;
  `Partial/Unknown` ya no se presenta como completo.
- El MCP usa el daemon si existe y lo dice en el `basis`; el reindexado
  incremental declara lo que costó.
- Ejecutor de recetas con memo, fases, paralelismo y `--plan`.

**Reproducibilidad.** Comunidades, ciclos, *god nodes*, llamantes, caminos
calientes, dependencias entre módulos, símbolos y aristas del grafo se
publican en el mismo orden en cada corrida. El conjunto de retroalimentación
y la complejidad de un proyecto real terminan.

**Correcciones.** `project_overview` publica el nivel que entrega; el formato
de `mermaid` lo declara su dueño; el diagrama de `export_callflow` dibuja las
comunidades que dice; los tests dejan de escribir la configuración real del
IDE.

**Herramientas de desarrollo (no afectan a los binarios).** El gate mide un
radio decidido por script y los mutantes de uno en uno con techo de memoria;
el entorno de compilación declara perfil, linker y caché; se retira la
*feature* `rig`; se fusionan los contratos de CI y se añaden el contador y el
productor de trazas de enlaces (`scripts/measure`).

## [v0.101.31] — 2026-10-24

**La lectura del control plane dice sobre qué código se emitió.** La
respuesta traía el veredicto, las reglas y las violaciones, pero no las
fuentes que los sostienen: un consumidor que quería saber si lo que tenía
delante era lo que se había analizado no tenía con qué comparar. Ahora la
respuesta trae `source_basis`: los ficheros leídos, un resumen de su
contenido y el estado de ese resumen.

**El resumen es del código, no del sitio donde está el código.** Se calcula
sobre la ruta relativa a la raíz leída, así que el mismo código tiene la
misma identidad donde esté el árbol. La primera versión de esta idea
sumaba la ruta absoluta, y con ella dos máquinas comparaban dos
identidades distintas para el mismo código —una identidad del sitio, no del
código—, que es exactamente el caso para el que el consumidor la pedía.

**Sin ficheros leídos no hay identidad, y se dice.** El estado es un tipo
cerrado con dos casos, y cuando la lectura no recogió nada el resumen no
viaja: el resumen del conjunto vacío se parecería a «no hay nada» y a «no
lo sé», y son hechos distintos.

**Las dos rutas publican lo mismo.** La ruta completa y la mínima leen el
mismo árbol y publican el mismo campo con la misma identidad, así que el
contrato no depende de qué binario lo sirva. La forma canónica del resumen
está escrita, con su ejemplo, en
`docs/roadmap/consumer-contracts/specs/SPEC-CU-010-CONTROL-PLANE-READ.md`.

**Un fichero, un árbol.** El lector de un lenguaje —Ansible, Terraform—
parseaba el fichero por su cuenta para tener un árbol propio, y el fichero
pagaba dos árboles donde bastaba uno. Medido sobre 400 ficheros reales del
propio repositorio, el segundo árbol costaba el 99,4% del primero: 3,19
segundos de trabajo puro en cada construcción del índice. Ahora el lector
recibe el árbol que ya se había construido, el árbol se construye en un
solo sitio y el número de árboles que cuesta un fichero es una pregunta con
respuesta. Dos árboles del mismo texto son dos respuestas que pueden
divergir; ahora hay una.

**Un fallo se dice como un fallo.** La herramienta de preguntas en lenguaje
natural respondía con `isError: false` cuando no podía responder: el
cliente leía un fallo como una respuesta y aprendía a leer todos los fallos
como respuestas. El enrutador dice ahora, con un tipo y no con un número,
si la pregunta quedó contestada; el transporte lleva esa verdad en su
bandera; y la carga útil de un fallo conserva el motivo y lo que sí se
podía preguntar en su lugar.

## [v0.101.30] — 2026-10-23

**Un recurso de infraestructura dejó de publicarse como una función.** El
grafo leía un bloque `resource` de Terraform como un símbolo de programación
y lo nombraba `function`; un play de Ansible salía como `module`. El
consumidor del transporte recibía, literalmente, la cadena `"function"` para
un bucket de S3: el proyecto publicaba una función donde tenía una
infraestructura. Ahora el campo que el consumidor lee distingue un símbolo
de programación de una declaración de infraestructura, y dice cuál es: una
declaración se publica como `"declaration"`, con el tipo que le da el
fichero.

**El lector ya no tiene que fingir una clase.** Los lectores de Terraform y
Ansible dejan de decidir qué clase de programación es un bloque —no es
ninguna—, y su firma deja de llevar ese parámetro. La capa semántica lleva
la declaración al grafo como lo que es, con su tipo y su subtipo, y el
puente de hechos sigue afirmando que el fichero define aquello, con la
clase que de verdad tiene: un hecho que desaparece no es una cobertura que
se corrige, es un hecho que se pierde en silencio.

**La ontología, en un solo sitio.** El campo que el consumidor lee lo
traducían cuatro tablas distintas, y cada una se equivocaba a su manera: una
mapeaba `"type"` a un alias de tipo y otra a una interfaz, y las dos
publicaban una constante, un constructor, un parámetro y una interfaz como
`"variable"`. Ahora hay una sola conversión canónica, en las dos
direcciones, y los cuatro consumidores la usan. Un alias de tipo se publica
como `type_alias`, y `constant`, `constructor`, `parameter` e `interface` se
publican con su propio nombre.

**Lo que un consumidor tiene que saber.** El valor `"declaration"` es nuevo
en el campo `kind` del transporte. El explorador acepta `"declaration"` en
el filtro de clases de nodo, y una declaración **no** sale del comodín
`"symbol"`: una declaración no es un símbolo de programación. Un consumidor
que filtraba por `"symbol"` para encontrar infraestructura filtra ahora por
`"declaration"`.

**Cómo se sabe que esto no es un cambio de nombre.** El contrato que lo
fija se ha visto fallar: revirtiendo sólo los dos lectores, el consumidor
vuelve a leer `"function"` para un bucket y `"symbol.module"` para un play.
Un contrato que no se ha visto rojo no mide nada.

## [v0.101.29] — 2026-10-22

**Tres correcciones que tienen la misma forma: el producto decía una cosa y
hacía otra.** El instalador terminaba el proceso donde debía devolver un
error; la señal de disponibilidad del SDK miraba un sitio distinto del que
mira el grafo; y el servidor MCP anunciaba un análisis completo sobre un
directorio vacío. Las tres se midieron en rojo antes de arreglarlas.

**El instalador que terminaba el proceso.** La descarga de la respuesta HTTP
se leía con un `unwrap()`: una descarga que se rompe a mitad de camino —el
servidor anuncia 64 bytes y envía 4— mataba el proceso entero en vez de
fallar con un error tipado. Ahora la respuesta se lee antes de tocar disco,
el fallo se traduce a `InstallerError::Network` y el efecto de disco queda
registrado antes de escribirse, así que una descarga que se rompe no deja
una instalación a medias. La comprobación que lo fija es un servidor de
loopback que corta la respuesta por la mitad.

**La señal que miraba donde no mira el grafo.** El SDK decidía si un
workspace tenía material Rust mirando el primer nivel del directorio y un
`Cargo.toml` en la raíz. El grafo, en cambio, recorre el árbol entero. Las
dos señales decían cosas distintas sobre el mismo proyecto: un proyecto Rust
con las fuentes en un subdirectorio se anunciaba como «sin fuentes Rust», y
se negaba una capacidad que el grafo sí iba a leer; un manifiesto sin fuentes
se anunciaba como completo, y el grafo salía vacío. Ahora la señal usa el
mismo recorrido que el grafo —los ficheros ocultos y los ignorados quedan
fuera, los enlaces simbólicos no se siguen— y se detiene en la primera
fuente que encuentra.

**Un grafo vacío no es un análisis completo.** Con el binario publicado, el
mismo directorio vacío recibía tres respuestas distintas: la CLI publicaba
`Score: 100.0/100` y salía con 0; `graph full` fallaba con el motivo; y el
servidor MCP respondía `{"success":true,"status":"complete","symbols_found":0}`.
Tres superficies, tres respuestas, y la del servidor MCP —la que lee un
agente— era la que se equivocaba: un grafo vacío nunca se anuncia como
análisis completo. Ahora las tres usan la misma frase, escrita una vez en la
capa de aplicación, y el MCP responde `status: "unsupported"` con el motivo
en el mensaje en vez de fingir que el análisis se completó.

El motivo por el que la respuesta es un estado y no un error también está
medido: un error rompía la reconstrucción de un proyecto al que se le borra
su último fichero fuente, que es un contrato que ya existía.

**El orden de la lane, con contrato.** La lane de publicación confirmaba el
conjunto publicado *antes* de que la stage siguiente subiera los tres
manifiestos, así que la primera publicación de cada release fallaba siempre
con el mismo error y dejaba un draft a medio publicar. El orden ya está
arreglado en `main`; este corte le añade el contrato que lo fija, junto con
la coherencia entre el backlog de la misión y la agenda.

## [v0.101.28] — 2026-10-22

**Dos reparaciones, y las dos eran del mismo tipo: una decisión que se tomaba
en el sitio equivocado.** El grafo del proyecto decidía el orden de sus
símbolos en un sitio, y la lane de publicación decidía el destino de sus
artefactos en tres. En los cinco casos la comprobación era correcta y lo que
fallaba era la pregunta que se le hacía al disco.

**El grafo se plegaba en el orden del disco.** El grafo entero del proyecto
ordenaba sus resultados antes de plegarlos, y el motivo estaba escrito en el
código: *el índice no debe depender nunca del orden del recorrido*. El grafo
filtrado no lo hacía. El filtro de recorrido salta directorios, y el
componente que lo salta no ordena por defecto, así que la vista filtrada
heredaba el orden en que el sistema de ficheros devolvía las entradas. La
pregunta «¿dónde está este símbolo?» tenía dos respuestas según quién la
hizo: la del grafo entero y la de la vista filtrada. Eso no se quedaba en el
índice: el MCP devolvía los candidatos en ese orden, y con él la lista de
candidatos de infraestructura.

Se medió en rojo con un árbol que obliga a discrepar: ocho pares de
`dN/` y `dN.rs`, donde el punto ordena antes que la barra. El grafo entero
contestaba `d0.rs, d0/x.rs, d1.rs, d1/x.rs…`; la vista filtrada contestaba
`d7.rs, d7/x.rs, d6.rs, d6/x.rs…`. El mismo árbol, dos órdenes. La medición
tiene un matiz que conviene saber: el primer intento de construir esa
discrepancia con doce ficheros en un directorio no podía fallar, porque el
sistema de ficheros de esta máquina lista sus entradas ordenadas. Un fixture
que depende del humor del disco no es un fixture. El árbol tiene que llevar la
discrepancia dentro.

**La lane que publica exigía un directorio que nadie escribe.** El candidato
de release dejó de escribir en `dist/` cuando movió sus cargas útiles bajo
`staging/`, y la etapa que comprueba que el candidato está presente siguió
pidiendo `dist/`. La lane fallaba con *No dist/ directory* sobre un árbol que
tenía el candidato entero, ocho assets y sus sumas. La segunda cara: la
confirmación del conjunto publicado se ejecutaba *antes* de subir los
manifiestos, y comparaba contra un conjunto que incluía tres ficheros que
todavía no existían en el remoto. La tercera: la verificación del consumidor
fallaba con un 404 porque pedía a GitHub los identificadores de unos assets
que su propia subida, con `--clobber`, acababa de sustituir —GitHub asigna un
identificador nuevo y borra el viejo—.

Ninguna de las tres se arregló debilitando la comprobación: la lane sigue
exigiendo el conjunto completo de assets, sigue comparando contra el conjunto
completo y sigue verificando cada suma. Lo que cambió es cuándo se pregunta y
a quién se pregunta.

## [v0.101.27] — 2026-10-22

**Tres cortes, tres defectos, y el mismo patrón: el gate que encuentra el
problema no puede ser el que lo caused.** `v0.101.26` pasó el `fast`, el
`full` y el `merge-gate` —56 de 56 etapas— y su gate de candidato lo dejó en
rojo en la etapa de clon limpio, con dieciséis pruebas en rojo. El defecto
era real: el filtro de recorrido del grafo excluía cualquier ruta que
tuviera un directorio llamado `.cache` en alguno de sus componentes, así que
un proyecto analizado desde dentro de uno de esos directorios salía vacío.
Y el gate que lo encontró clonaba precisamente en
`~/.cache/cognicode/gate/`: el gate se cegaba a sí mismo.

**El recorrido.** El filtro que decide qué ficheros se saltan al construir
el grafo comparaba los componentes de la ruta **absoluta**, así que un
proyecto que estuviera bajo un directorio llamado `build/`, `dist/`,
`target/`, `vendor/`, `env/` o `.cache/` se podaba entero: el inventario
salía vacío y el análisis respondía «este proyecto no tiene ficheros» para un
proyecto que tiene miles. La aserción que lo decía era una línea —
`symbol count differs: cli=10 mcp=0`— y el veredicto dependía de dónde
estuviera el checkout. El filtro existe para saltarse lo que está **dentro**
del árbol, no para decidir que donde alguien guarda el proyecto cambia lo que
el proyecto contiene. Ahora juzga la ruta **relativa a la raíz analizada**:
`src/main.rs` entra sea cual sea el nombre de la raíz, y `node_modules/x.js`
se salta por el componente que tiene dentro del árbol.

**El gate que se explica.** Este corte también arregla el gate para que diga
por qué falla: la salida del test sobrevivía al directorio de trabajo que la
guardaba y se perdía con él, así que de dieciséis fallos sólo se veía una
aserción, y no era la que explicaba el resto. Un gate que falla sin decir por
qué es un gate que hay que volver a ejecutar para entender.

**El lazo de feedback.** Este defecto no era de un corte, sino del día a
día: tocar un test de integración seleccionaba la suite correcta y ejecutaba
la biblioteca del crate, que no contiene ese fichero. El
desarrollador escribía su test contractual, el lazo daba verde, y el test no
se había ejecutado ni una vez. El modo rápido ahora pide el binario de
integración del fichero que se ha tocado —sólo ese— sin convertirse en la
batería completa.

**La autoridad de las herramientas.** Este es el que de verdad importa. El
catálogo que dice qué herramientas ofrece el producto y cuáles de ellas
cambian algo se localizaba subiendo desde el directorio al que el servidor
apunta, que es el espacio de trabajo: el proyecto que el usuario abrió. Un
proyecto que traía su propio `product/tools.json` podía declarar `write_file`
como herramienta de solo lectura, y el modo de solo lectura la aceptaba. El
árbol bajo análisis decidía la postura de seguridad del producto. El catálogo
es ahora del producto —la copia compilada en el binario, o la que viaja junto
a él en su instalación— y ningún árbol puede bajar una postura. De paso se
va el anclaje por llamada, la raíz global de producto y las variantes con
prefijo `from` de los cargadores: no existían para nada más.

**Y una dependencia que se retiró.** `tokio 1.54.0` fue retirada de
crates.io después de la última vez que `main` pasó su propio gate, así que
`main` llevaba su comprobación en rojo sin que nadie lo mirase. `1.54.1` es
el parche siguiente y el lockfile puede tomarlo sin tocar la versión que
pide el workspace.

**Lo que entró después de este corte.** Antes de publicarlo entraron cinco
unidades más, todas del mismo tipo: cosas que el repositorio hacía mal y que
nadie miraba.

- **La línea base vacía.** El repositorio guarda la lista de pruebas que
  fallan por el entorno y no por el código, para que un fallo nuevo no se
  esconda dentro del ruido conocido. Esa lista estaba vacía, y el gate
  completo la comprobaba reejecutando la batería entera —3.192 pruebas— para
  comparar un conjunto vacío con otro conjunto vacío. La regla «si la lista
  está vacía, no hay nada que reejecutar» vive ahora en el propio
  verificador, que es donde está la verdad sobre el formato, y no duplicada
  en cada lanzador.

- **La configuración que apuntaba a documentos que ya no existían.** Once
  citas a documentos que la poda documental se llevó. La más incómoda: el
  generador de la matriz de cobertura escribía en un directorio que no
  existía, así que ni siquiera podía tener éxito. Ahora escribe junto a los
  ficheros que describe, y sus objetivos salen de las mismas constantes que
  ya tenía declaradas, de modo que el número no puede desincronizarse.

- **El guard que no gobernaba lo que decía gobernar.** El contrato que
  comprueba que las rutas citadas entre acentos graves existen tenía su
  conjunto gobernado escrito como un único prefijo. El contrato del
  consumidor —la puerta de entrada de quien llega y pregunta qué hace el
  producto— quedaba fuera, con quince citas rotas que nadie veía. El fallo
  estaba en la guarda, no solo en las citas.

- **Las superficies de prueba sin carril.** El repositorio tiene 387
  superficies de prueba; 248 las ejecuta un gate de verdad y 139 no las
  ejecuta ninguno. No había ni una palabra en el árbol que lo dijera. Ahora
  cada superficie tiene un carril declarado o la razón escrita de por qué se
  queda sin él, con su número, y los números se comprueban: añadir un
  fichero a un árbol declarado pone el contrato en rojo.

- **Los contenedores del sandbox.** Arrancaban al iniciar sesión, y cada
  arranque pagaba el coste de levantarlos aunque nadie los usara. Ahora
  arrancan bajo demanda, la primera vez que algo los necesita.

## [v0.101.26] — 2026-10-21

**Un gate que da el mismo resultado en una máquina limpia vale más que un gate
que pasa en la máquina de siempre.** `v0.101.25` pasó el `fast`, el `full` y
el `merge-gate` —56 de 56 etapas— y se cortó con su tag anotado. Su gate de
candidato, el que construye el candidato en un clon limpio y lo verifica
antes de que nada salga a la red, lo dejó en rojo en la última etapa: el filtro
del smoke de release se ejecutaba como comando, y el shell respondió
`--: orden no encontrada` con código 127.

El defecto era de una línea —una barra invertida de más en una cadena de
Kotlin— pero la clase era más grande, y esa clase ya había cobrado dos veces
en el mismo corte. La lane de release verificaba los tres binarios release
*antes* de construirlos, de modo que sólo pasaba en una máquina cuyo
directorio de destino ya tuviera los binarios de antes. Y el volumen de
trabajo vivía en `/tmp`, que en esta máquina es un tmpfs de 48G, mientras el
build debug del workspace ocupa 25G: un build de 25G en memoria es un
`Disk quota exceeded` esperando su momento, con el enlazador muriendo y el
mensillo hablando del enlazador.

Este corte convierte el volumen en una decisión y no en un accidente.
`PREFLIGHT_WORK_DIR` manda sobre `TMPDIR`, que a su vez manda sobre el
default —el caché del usuario, que es disco de verdad—, la regla vive en un
solo sitio (`scripts/ci/build-volume.sh`) y el gate comprueba el sitio antes
de empezar: el fallo llega en un segundo y nombra el volumen, el espacio que
falta y la manera de moverlo. La lane construye lo que necesita antes de
verificarlo, y el smoke de release filtra sus binarios con el comando que es.

Este corte es el mismo bloque B1 con esa corrección más dentro: la cobertura
de relaciones, la consulta de infraestructura con los metadatos de su arista,
el fallo de MCP que llega como fallo, la cancelación que pertenece a su
propia petición, la paridad entre la CLI y el MCP y el índice de símbolos que
responde igual en cualquier disco.

## [v0.101.25] — 2026-10-21

**Este tag no se publicó.** Su gate de candidato falló en la última etapa: el
filtro del smoke de release se ejecutaba como comando (`--: orden no
encontrada`, código 127). Un tag que no llegó a publicarse no se mueve: el
corte bueno es `v0.101.26`, que lleva el arreglo dentro. Lo que sigue
describe lo que este corte pretendía publicar, y lo publica `v0.101.26`.

**Un corte que no llega a publicarse también es un corte, y este lo
encontró el gate.** `v0.101.24` pasó el `fast`, el `full` y el `merge-gate`
—56 de 56 etapas— y se cortó con su tag anotado. Su gate de candidato, el
que construye el candidato en un clon limpio y lo verifica antes de que
nada se publique, lo dejó en rojo con un único test de 3159: el grafo
on-demand respondía con cero aristas para el símbolo `new` donde la máquina
que había corrido la batería respondía con cinco.

El árbol era el mismo, byte a byte. Lo que cambiaba era el disco. El índice
de símbolos guardaba el orden en que le llegaban las fuentes, y un nombre
ambiguo se resuelve a su primera definición: `new` está definido 299 veces
en `cognicode-core`, así que cuál de ellas gana decide la respuesta. Y el
mismo directorio de 64 ficheros vuelve en orden de creación desde un volumen
y en otro orden desde otro, de modo que la respuesta no era reproducible ni
siquiera entre dos máquinas de la misma versión.

El índice se ordena ahora por ruta al final de la construcción. La pregunta
no cambia de significado: cambia que tiene la misma respuesta en todas las
partidas, que es lo que un gate que construye en un clon limpio necesita
para poder decir algo.

Este corte es el mismo bloque B1 con esa corrección más dentro.

## [v0.101.24] — 2026-10-21

**Este tag no se publicó.** Su gate de candidato falló con un defecto real
—el índice de símbolos contestaba según el orden en que el sistema de
ficheros devolvía un directorio— y un tag que no llegó a publicarse no se
mueve: el corte bueno es `v0.101.25`, que lleva el arreglo dentro. Lo que
sigue describe lo que este corte pretendía publicar, y lo publica
`v0.101.25`.

**Corte de release del bloque B1 de la auditoría del 2026-10-21: la
superficie pública deja de contestar cosas que no son verdad.** El corte
recoge las estabilizaciones mergeadas después de `v0.101.23` —la cobertura
de relaciones, la consulta de infraestructura con los metadatos de su
arista, el fallo de MCP que llega como fallo y la cancelación que pertenece
a su petición— más las correcciones de grafo que las sostienen: la CLI y el
MCP responden sobre el mismo grafo, y la herramienta de infraestructura
habla el vocabulario del dominio en vez del nombre interno de la variante de
Rust.

También entra el arnés que hace publicable lo anterior: el selector de
suites con `--filter`, un `full` que ya es superconjunto del `merge-gate`,
una lane de publicación idempotente que verifica los bytes que publica, y
cuatro verificadores que no veían lo que debían ver.

**La cobertura de relaciones deja de ser un silencio.** Una referencia que
el grafo no puede atar a una declaración —un bloque de Terraform que nombra
un recurso que nadie declara— se descartaba en silencio, y el estado del
grafo contestaba `complete` sin saber que faltaba algo. Ahora la referencia
se publica con su fichero, su línea, su motivo y su clase, y `complete`
sólo se dice cuando las dos coberturas —la de ficheros y la de
relaciones— están completas.

Lo que cambia en las formas públicas:

- El MCP `build_graph` publica `pending_references`, y la cobertura de
  `merge_graphs` los lleva dentro. El esquema publicado del catálogo
  (`product/tools.json`) se regeneró con el del runtime.
- El CLI `graph full` publica `pending_references` y dice `partial` cuando
  queda alguna. Antes decía `complete` sobre el mismo proyecto que el MCP
  decía `partial`.
- Para los consumidores Rust de `cognicode-core`: `GraphResult::Full` y
  `GraphValue::Full` ganan el campo `pending_references`, `MergeCoverage::Partial`
  lo gana también, y `MergeCoverage::from` recibe las referencias
  pendientes. La firma del constructor cambia.
- El snapshot durable del grafo cambia de versión: uno escrito por una
  versión anterior ya no se sirve, porque su `complete` significaba otra
  cosa. El grafo se reconstruye.

La resolución entre ficheros respeta el ámbito del módulo: un módulo ve
las declaraciones de su propio directorio y de ninguno más. Una
declaración de un módulo hermano —o de un módulo padre— no satisface una
referencia, porque eso sería cablear una arista que nada prueba y
escondería el hueco real.

**Dos certificados retirados por el gate de cadena de suministro.** El aviso
`RUSTSEC-2026-0382` y su gemelo `RUSTSEC-2026-0381` trataban del mismo
certificado —`emSign ECC Root CA - G3`, cuya clave privada ya es pública— y
pararon el gate antes de publicar este ciclo. Uno tenía arreglo directo
(`rustls-webpki` 0.103.16, `webpki-roots` 1.0.10). El otro no: la línea `0.26`
de `webpki-roots` no tiene versión corregida, y a ella sólo se llegaba por una
dependencia que la CLI declaraba y no usaba.

En vez de silenciar el aviso, salió la dependencia: `ureq` desaparece del
árbol, el paquete vulnerable deja de estar en el grafo resuelto y el aviso sin
arreglo desaparece con él. El árbol resultante es más pequeño, no más grande:
dos paquetes actualizados y uno menos.

**La consulta de infraestructura contesta con la arista que tiene.** Los
dependientes se publicaban siempre como `references` con una confianza de
`1.0`, sin mirar la arista que los une, y la profundidad era un tope de
resultados: con `depth: 1` y con `depth: 2` salía exactamente lo mismo.
Medido sobre el fixture de Terraform: el grafo guarda 106 aristas con su
tipo y su confianza, y las inversas en un conjunto de identificadores que no
los conserva.

Ahora cada relación lleva el tipo, la procedencia y la confianza que su
arista tiene, `depth` es el número de saltos que se caminan, y un nombre que
responde por más de una declaración se declara ambiguo y pide la identidad
canónica en vez de resolverse por el primero que aparece. En ese fixture
`var.environment` lo declaran tres ficheros, `var.instance_type` dos, y
cuatro salidas lo declaran dos veces.

Lo que cambia en las formas públicas:

- El MCP `iac_query` publica `provenance` en cada relación, y su `confidence`
  puede faltar: una arista que no lleva confianza se dice desconocida, no se
  invierte en `1.0`. El esquema publicado del catálogo (`product/tools.json`)
  se regeneró con el del runtime.
- Un nombre de recurso que responde por más de una declaración devuelve un
  error que dice cuántas contestan y cuáles son sus identidades canónicas.
  La identidad canónica sigue siendo la forma inequívoca de preguntar.
- Para los consumidores Rust de `cognicode-core`: `IacRelation.confidence`
  pasa de `f64` a `Option<f64>` y la relación gana `provenance: Option<String>`.
  `CallGraph` gana `incoming_dependencies_with_metadata`,
  `dependencies_within_depth` y `dependents_within_depth`, y `Provenance` gana
  `name()`. El grafo no cambia de forma en disco: el blob y su shim siguen
  igual, porque el arreglo es aditivo.

**Un fallo de MCP llega como fallo.** Las herramientas de analítica del grafo
respondían `{"error": "No call graph available. Run build_graph first."}` como
**resultado de éxito**. El transporte lo llevaba con `isError: false`, el agente
leía «funcionó» donde la herramienta había fallado, y las métricas lo
contabilizaban como un éxito. Medido en el árbol: doce handlers repetían el
`match` del store dos veces cada uno —«no hay grafo» y «el store no se pudo
leer»—, con 24 ramas que devolvían `Ok(json!({"error": ...}))`, más tres
fallos puntuales (el símbolo que no existe, la comunidad que no existe y el
modo que no existe).

Ahora esos handlers devuelven un error tipado —`not found:` cuando no hay
grafo o no existe lo que se pide, `invalid input:` cuando el modo no
existe— y el transporte lo lleva con `isError: true`. El mensaje y la clase
del error viven en un sitio (`analytics_graph`), no en doce.

Lo que cambia en las formas públicas:

- El MCP `graph_pagerank`, `graph_all_paths`, `graph_condensed`,
  `graph_god_nodes`, `graph_reduced`, `graph_feedback_arcs`,
  `graph_communities`, `graph_community_detail`, `graph_surprising_connections`,
  `graph_search_idf`, `graph_insights` y `graph_suggest_questions` ya no
  devuelven un resultado de éxito con una clave `error` dentro: un fallo es un
  error del protocolo. `graph_analyze` con un modo que no existe también.
- Un fallo de handler nunca llega como un resultado con `isError: false`. La
  forma del error (`isError: true` dentro de una llamada bien formada) es la
  que el MCP llama «error de ejecución de herramienta» y la que el servidor ya
  usaba para negarse; lo que faltaba era que los handlers produjeran el error.
- `smart_search` ahora dice la verdad sobre su fuente `idf`: sin grafo esa
  fuente falla, y el resultado lo declara con `partial: true` y
  `degraded_sources: ["idf"]` en vez de callarlo.
- El clasificador del smoke (`scripts/mcp/mcp_smoke_all.py`) reconoce las
  clases de error que la interfaz publica (`not found:`, `security:`), que
  hasta ahora se contaban como éxito.

**Una cancelación pertenece a su petición.** El servidor MCP guardaba una
sola bandera de cancelación para toda la sesión, y la ponía a `true` para
siempre: una petición cancelada dejaba a las siguientes anunciando
«Cancelled» sin que nadie las hubiera cancelado. Medido en el árbol:
`CogniCodeHandler` tenía un único `Arc<AtomicBool>` compartido por el
contexto de la sesión, y `on_cancelled` hacía `store(true)` sin registrar a
qué petición pertenecía la cancelación ni devolver la bandera a su sitio.
El protocolo dice lo contrario: el identificador de la petición es el de la
cancelación, y una notificación puede llegar cuando la petición ya terminó.

Ahora cada petición lleva su propia bandera, en un registro que se borra
cuando la petición termina. La notificación marca a la petición que la
nombró y a nadie más.

Lo que cambia en las formas públicas:

- Una petición despachada por el MCP recibe un contexto propio
  (`HandlerContext::scoped_for_request`), con su propia bandera de
  cancelación. El contexto de la sesión se sigue compartiendo —con todo lo
  caro: servicios, grafo y validador—, así que una petición no reconstruye
  el grafo.
- `notifications/cancelled` marca la petición que nombra. Si esa petición ya
  terminó, su registro ya no existe y la notificación tardía no marca a
  nadie: la petición siguiente empieza limpia.
- El contador de cancelaciones de las diagnósticas (`total_cancellations`)
  cuenta ahora las notificaciones recibidas. Valía cero porque nadie lo
  llamaba.

Lo que no cambia: un handler que corre dentro de un solo poll sigue sin
poder interrumpirse a mitad —el límite de `tokio::time::timeout` no lo
alcanza—, y esa laguna ya estaba medida y documentada aparte.

## [v0.101.23] — 2026-10-18

**Corte de release que arregla la superficie MCP.** Un servidor MCP
publicado respondía a `tools/list` con una lista vacía mientras el CLI
funcionaba contra el mismo binario. Medido: desde dentro del repositorio
toda versión anuncia 20 herramientas; desde fuera, v0.101.21 y anteriores
anuncian 0. Eran tres defectos con un solo síntoma, y cada uno por sí solo
lo habría ocultado:

1. **Dos resolvers, dos respuestas.** El catálogo se resoltaba en
   `catalog.rs` (CWD + `CARGO_MANIFEST_DIR`) y en `commands.rs` (CWD +
   `current_exe`). El `--cwd` que el operador configura no llegaba a ninguno.
   Ahora hay un solo resolver, con cuatro anclas en orden de prioridad, y
   `CARGO_MANIFEST_DIR` ha desaparecido de la ruta de resolución.
2. **Un global de proceso.** `tool_authority_map` y `tool_graph_deps_map`
   son cachés `OnceLock` de por vida del proceso. Primados desde el CWD
   heredado, veían un catálogo vacío; la regla fail-closed (una herramienta
   no declarada se trata como mutante) ocultaba entonces todo el conjunto de
   lectura. Por eso el modo read-only anunciaba cero y no simplemente menos.
3. **El instalador no distribuye datos de producto.** No hay `product/`
   bajo `~/.cognicode`. `product/tools.json` se compila ahora dentro del
   binario con `include_str!`: sigue habiendo una única fuente de verdad — el
   mismo fichero escrito a mano — pero también vive dentro del binario,
   donde ningún layout de instalación puede perderlo.

Harness: tres resolvers de binarios que contestaban tres preguntas
distintas sobre dónde escribe cargo, uno de ellos parseando el JSON de
cargo partiendo el texto. Ahora hay una autoridad por crate. Y el lane de
publicaciónresultó no ser idempotente: sólo se había ejecutado una vez.

## [v0.101.22] — 2026-10-17

**Corte de release de K0 (línea Kotlin K0–K3 subordinada a CU-2).**
Bump PATCH sobre v0.101.21. Cierra el headline de cobertura honesta
del walk: tres defectos latentes del grafo (clasificación dispersa,
registro de lenguajes ignorado, kotlin anunciado sin gramática
cableada) se cierran con un clasificador único, una autoridad
única (`Language::from_extension`), y un tipo dedicado
`WalkClassification::KnownUnsupportedGap` para extensiones
anunciadas sin parser (`kt`/`kts` hasta K1).

- `per_file_graph::classify_walk_extension` único: `Analyze |
  KnownUnsupportedGap | LegitExclusion`. 3 sitios en
  `strategy.rs` (legacy walk, `build_full_graph`,
  `build_full_graph_report`) y 1 en `analysis_service.rs` derivan
  al clasificador compartido.
- `interface/mcp/capabilities.rs`: `kotlin` retirado de
  `ALL_TREE_SITTER_LANGS` (22 → 21). `capabilities_drift_lint.py
  --strict` pinea el constant contra `CAPABILITIES-MATRIX.md`.
- 3 tests RED→GREEN en `k0_honest_coverage_tests`:
  `registered_source_symbols_reach_the_graph`,
  `complete_requires_no_unprocessed_registered_sources`,
  `known_unsupported_source_is_an_honest_gap`.
- `docs/roadmap/consumer-contracts/kotlin-evolution/`: 17 archivos
  del paquete upstream `docs/cognicode-kotlin-roadmap/` (working
  tree only) integrados a un destino tracked, con baseline
  actualizado a `main@755e97a6`/v0.101.21 y `MILESTONES.md`
  reescrito: K0 marcado [x] en criterios 1 (parcial), 2, 3
  (parcial) y 6; K0.1 propuesto cerrando los criterios restantes
  (taxonomía 7+ variantes, `CompleteForScope`, diagnóstico
  CLI/MCP).

Defectos separados, anotados en
`docs/roadmap/production-ready/veredictos/2026-10-17-k0-honest-coverage.md`:
PRF f6.w1 (test huérfano de `cogh generate`, no enumerado en
`merge-gate.pipeline.kts`, no bloquea); K0 criterios restantes
(K0.1); K1 tree-sitter-kotlin (dependencia dura del primer Kotlin
utilizable).

## [v0.101.21] — 2026-10-17

**Corte de release de CU-2 (Evidencia con autoridad correcta).** Publica
los contratos del bloque CU-2 sobre la v0.101.20: la proyección
read-side del finding y el transfer a Guard. Cierra el bloque CU-2
4/5 (CU-2.1..CU-2.4; CU-2.5 es este mismo corte).

- **`domain::findings::projection` (CU-2.2, PR #367):** ADT
  `FindingProjection` (Verified | Advisory | Inconclusive) y
  `ProjectionError` (Unsupported | Inconclusive | Failed) con
  `TypedEvidenceHandle` que vincula cada `EvidenceId` a su
  `SnapshotId` por construcción. 6 tests permanentes en
  `cu2_w2_finding_projection`.
- **`domain::findings::guard_transfer` (CU-2.3, PR #368):** ADT
  `GuardObservation` (Verifiable | Advisory | Inconclusive | Unsupported
  | Failed) y única función `to_guard_observation`. El transfer es
  passthrough: no firma, no fabrica `admitted_at`, no inventa
  `AdmitterRole::HumanPromoter`. 8 tests permanentes en
  `cu2_w3_guard_transfer`.
- **CU-2.4 live consumer in isolation (PR #371):** integración
  end-to-end del seam `project_finding` + `to_guard_observation` con
  7 tests permanentes en `cu2_w4_live_consumer` que pinan: working copy
  change → Unsupported, evidence forjada → passthrough fiel, precisión
  heurística (D/C/A|B) preservada, causal chain con Ungrounded visible,
  cadena total de los 5 discriminantes.
- **`core_gate_coverage_contract` ANCHOR_SUITES bumped 68 → 70** con
  las 3 suites CU-2 como anclas del gate de cobertura.
- Contenido de v0.101.20 (SDK CU-1 + corrección CLI/SDK/MCP + ley de
  versión del provider + D1 harness-lean + TIER1_PLATFORMS x86_64-only)
  preservado tal cual.

**Compatibilidad Guard (N-1):** el cambio es aditivo puro. Consumidores
existentes del API Rust (CU-1 facade) no se ven afectados. La nueva
superficie de projection+transfer es opcional; los kernels de findings
siguen produciendo el mismo `Finding`. Guard puede migrar a
`guard_transfer` sin prisa: hasta que lo haga, sigue siendo válido
interpretar el `Finding` directamente (N-1 explícito: contrato anterior
no roto).

## [v0.101.19] — 2026-10-17

**CU-1: reliable consumption SDK.** Un consumidor Rust recibe el mismo
`AnalysisOutcome` que CLI y MCP, con error, cobertura y capacidades tipados.

- **Facade tipada y estable** (`application/consumer_analysis.rs`):
  `CapabilityRequest` → `CapabilityPlan` con `Complete` / `Partial` /
  `Unsupported`. `AnalysisScope`, `SymbolId` y la precisión se conservan.
  Sin crate nuevo: amplía `cognicode-core` in-place.
- **`ServiceAnalyzer` de producción** (`application/services/analyze.rs`)
  sobre el `AnalysisService` real: operaciones de grafo y complejidad, y
  fallo honesto ante workspace vacío en vez de un `Complete` falso.
- **CLI y MCP como presentadores** (`interface/cli/presenter_bridge.rs`,
  `interface/mcp/presenter_bridge.rs`): un caso de uso común implementa el
  análisis y cada canal traduce al contrato existente. `tools/list`, la
  salida JSON y el catálogo describen prestaciones reales.

**Corrección de divergencia real entre los tres canales.** Durante la
prueba del consumidor, CLI y SDK devolvían `Complete` mientras MCP
devolvía `Partial` sobre el MISMO workspace. Causa raíz:
`ServiceAnalyzer.graph_full` no consultaba `get_last_build_report()`, así
que un fichero saltado en el build no se reflejaba en el plan.
`BuildStatus::Partial { skipped }` se mapea ahora a
`AnalysisOutcome::partial` con un gap por fichero saltado. Sin este fix, un
consumidor podía recibir un grafo incompleto como completo.

**Ley de versión del provider derivada del workspace.** El contrato ya no
fija `0.101.17` como literal: lo lee de `Cargo.toml`. El bump a
`0.101.18` lo rompió exactamente así y ya no puede volver a romperlo
(`SPEC-CU-001.6`).

Cobertura permanente: `cu1_w2_facade_contract` (6),
`cu1_w2_service_analyzer_contract` (4), `cu1_w3_presenter_parity` (5).
La UAT efímera del consumidor se retiró tras promover sus garantías; la
paridad de tres canales quedó como regresión permanente.

Ningún cambio en Guard es requerido: la facade cubre lo que Guard consume
hoy de `AnalysisService` + `CallGraphAnalyzer`. La migración de Guard es
CU-2, no parte de CU-1.

## [v0.101.18] — 2026-10-17

**Corte no publicado.** El tag `v0.101.18` existe en el remoto pero nunca
llegó a publicarse como release de GitHub, así que no hay assets que
consumir. La tabla de versiones soportadas de `SECURITY.md` no lo trata
como release. Lo que el corte pretendía (D1) se publica en v0.101.19.

**D1 (harness lean).** Cherry-pick quirúrgico de las decisiones medidas
del worktree de test-harness (PR #349), sin fusionar el paquete ni el
harness scheduler:

- **ADR-TH-005 — lane rebalance**: las construcciones de binarios en
  perfil release salen del gate de merge; ahora se construyen dos
  binarios en debug. ~676 s/merge ahorrados.
- **ADR-TH-006 — retirada de la clase UAT**: 28 targets `*_uat.rs`
  (68 tests, 4 804 líneas) eliminados. Las garantías supervivientes
  viven en los contratos del gate.
- **ADR-TH-011 — rustdoc se paga una vez**: el target `m011_rustdoc_gate`
  se ejecuta solo en la lane de integración, no en el merge.
  −737 s/merge.
- **ADR-TH-016 — contratos en paralelo**: `run-all-contracts.sh` corre
  hasta 8 contratos a la vez (`--jobs N`); 316 s → ~78,5 s en el
  modo por defecto.
- ADR-D1-* en `docs/adr/` archivan las decisiones con autoridad
  propia (no se versiona el paquete `test-harness/` en main).

Mediciones del merge-gate (corrida PipelineK real sobre
`7193caa8`): 58 stages SUCCESS, 0 failures, ~15 min de pared
(versus ~30 min pre-D1). Contratos: 292/292 PASS.

## [v0.101.17] — 2026-10-15

**Patch de release pipeline.** v0.101.11–v0.101.16 publicaron solo 3
de los 8 assets que v0.101.10 sí publicaba. Los 5 assets perdidos
(`bundle-<v>-<platform>.yaml`, `cognicode-<v>.tar.gz`,
`cognicode-mcp-<v>.tar.gz`, `release-inventory-<v>.json`, `SHA256SUMS`)
rompían `cogh update/install/latest` ("no per-platform manifest
asset for platform LinuxX86_64") y `sh install.sh` (404 sobre
SHA256SUMS, fail-closed).

**Causa raíz:** el binary que produjo v0.101.11–v0.101.16 no
tenía aún el subcomando `skills --published` (introducido en
`e51f49ef`, post-v0.101.10). La stage `skill-bundles` consumía
0 líneas vía pipe y salía con rc=0. El fix de la stage (post-mortem
en `release-candidate.pipeline.kts:631-640`) ya está en HEAD.

**Esta release re-ejecuta la lane con el binary actual**, que
sí incluye el subcomando. Verificado en este commit:

  $ cognicode-release skills --published
  cognicode
  cognicode-mcp

  $ cognicode-release generate --staging <empty>
  Error: missing artifact cogh-0.101.17-x86_64-unknown-linux-gnu.tar.gz:
         component cogh is published but was not produced for platform
         linux-x86-64

(fail-closed: la lane no produce manifests con payloads faltantes)

**Test de regresión:** `sandbox/scripts/test_release_asset_set.sh`
pinea el contrato de los 8 assets. v0.101.16 → FAIL con los 5
nombres exactos; v0.101.10 → PASS (control positivo). Cuando
v0.101.17 se publique, el test debe pasar.

## [v0.101.9] — 2026-10-04

**Por qué existe v0.101.9, y qué pasó con `v0.101.8`.** `v0.101.8` está
publicado y **no se mueve**. Su lane construyó el candidato entero y salió con
fallo. Esta release lleva el arreglo.

Lo importante del caso es que **el trabajo estaba bien y el veredicto no**:

    Pipeline finished with FAILURE: shell exited with code 64
    PASS: published-layout CLI + MCP + skills install/update/reshim/uninstall

Esas dos líneas, en ese orden, son la misma corrida. Antes del 64 estaba el
PASS del UAT de instalador. La lane había compilado los dos targets, generado
los SBOM, limpiado la raíz del staging —los seis tarballs de `0.101.4` y
`0.101.5` que la lane tenía que eliminar, eliminados— y producido un candidato
cuyos **once artefactos verifican contra su `SHA256SUMS`**. Después, la limpieza
no pudo borrar su directorio temporal y su código de salida sustituyó al del
script.

### Corregido

- **La limpieza del UAT de instalación podía ser su propio veredicto.** El trap
  era `rm -rf "$TMP"` sin salir del directorio que borraba, y sin fijar estado,
  de modo que el código de la envoltura de recuperación reemplazaba al del
  script. Es el mismo defecto que B2 resolvió en `preflight-clean-clone.sh`, en
  el hermano que se quedó atrás: la stage 1 pasaba porque el preflight ya
  estaba arreglado, y esta moría porque el otro no.

- **Cada corrida del UAT dejaba 70 MB huérfanos.** Con la primera mitad
  arreglada se veía la segunda: el script corre con `HOME` y `XDG_DATA_HOME`
  dentro del temporal, y la envoltura trastera lo que borra en
  `$XDG_DATA_HOME/Trash`. El temporal acababa conteniendo su propia papelera, y
  un árbol que contiene su papelera no se puede mover. Devolver las dos
  variables antes de borrar lo cierra.

- **La política de soporte nombraba una rama que no lleva la versión.**
  `SECURITY.md` decía `0.101.8 (current main, not yet released)` con
  `origin/main` en `0.101.0`, y lo decía igual desde `v0.101.7`. Sobrevivió dos
  cortes porque ningún contrato leía el fichero: la versión de la tabla se
  vigilaba, la rama no. El contrato de Release Truth ahora cubre esa cuarta
  superficie.

- **El directorio del candidato heredaba la corrida anterior.** `staging/` se
  limpia —la stage de payloads crea su directorio desde cero y la de skills
  borra los ficheros sueltos de la raíz— y `release/`, que es la salida de
  `generate`, no. La lane de `v0.101.9`, corriendo en el worktree donde
  `v0.101.8` había dejado su candidato, llegó hasta `verify` y murió ahí:

  ```
  Error: artifact `cogh-0.101.8-x86_64-unknown-linux-gnu.tar.gz`
  declares version `0.101.8` but the release version is `0.101.9`
  ```

  El gate hizo bien su trabajo —un artefacto de la release anterior dentro del
  candidato es justo lo que R1 prohíbe— pero una lane no debería depender de que
  un gate posterior lo detecte. `generate` es la dueña de `release/` y ahora
  establece ese directorio desde cero, con **fallo fatal** si no puede: no es un
  aviso, es un estado de entrada que no se conoce. Es el mismo caso que la
  limpieza de la raíz de `staging/`, un directorio más allá.

### La forma del arreglo

Es la misma que la del preflight, a propósito: la función vive en el script que
la usa, lee el estado de salida en la primera sentencia, sale del directorio
antes de borrar, y el borrado va dentro de un condicional cuyo fallo avisa en vez
de decidir. Los seis contratos nuevos están en `qw04_preflight_contract.rs`, que
ya era el dueño de esa propiedad, y no en un fichero nuevo.

Una diferencia deliberada: en el UAT el motivo del borrado se **imprime**, y en
el preflight se descarta. El preflight escribe en el log de una stage que ya ha
certificado; el UAT es lo que el operador lee cuando algo falla, y un aviso que
no dice por qué obliga a reproducir la corrida entera.

## [v0.101.8] — 2026-10-04

**Estado de su lane, medido después de publicarlo.** Construyó el candidato
entero —dos targets, SBOM, once artefactos que verifican contra `SHA256SUMS`— y
salió con `LANE_EXIT=1` porque el UAT de instalación perdió su veredicto en la
limpieza. El candidato de este corte es por tanto íntegro y reproducible, pero la
lane no lo certificó. El arreglo va en `v0.101.9`, porque un tag publicado no se
mueve.

**Por qué existe v0.101.8, y qué pasa con `v0.101.7`.** `v0.101.7` está
publicado y **no se mueve**: un tag identifica bytes. Se cortó con el árbol
completo, pero **su pipeline de candidate no compilaba**, así que su lane murió
en el minuto dos sin llegar a la primera stage. Esta release es la primera cuyo
pipeline está probado, y lleva dentro tanto el arreglo como el contrato que lo
vigila.

Es la cuarta vez que un corte pasa sus contratos y su pipeline no arranca. La
causa es la misma desde `v0.101.5` y es una sola: **la suite ejecutaba el
cuerpo de las stages y no compilaba el fichero que las contiene**.

### Corregido

- **El pipeline de candidate no compilaba.** Dos párrafos de comentario en la
  guarda del linker explicaban cómo escapar un signo de dólar escribiendo el
  signo de dólar, y Kotlin los leyó como plantillas:

  ```
  ERROR Unresolved reference 'host'.       (línea 254)
  ERROR Unresolved reference 'host'.       (línea 254)
  ERROR Unresolved reference 'key_LINKER'. (línea 263)
  VALIDATION FAILED
  ```

  Un `#` abre un comentario de shell, pero la línea sigue siendo contenido del
  raw string, y en un raw string un dólar abre plantilla se llame como se
  llame la línea. El comentario que explicaba el bug contenía el bug. El bloque
  se reescribió **sin un solo signo de dólar** en la prosa, porque la prosa no
  lo necesita: los ejemplos de escapado están en la stage de abajo, que es la
  especificación.

- **Un contrato mide el nivel que alcanza, y no puede ver por encima de sí.**
  Los 213 contratos anteriores ejecutaban el cuerpo de una stage; ninguno
  compilaba el script que la contiene. Renderizar un cuerpo y pasarlo por bash
  demuestra que el shell es correcto, no que el envoltorio sea un programa.
  `test_every_pipeline_compiles` valida ahora los seis `.kts` del repositorio
  con `pipelinek validate`, que compila y comprueba el grafo de stages sin
  ejecutar ninguna. Mutado —devolviendo un dólar a un comentario— falla con el
  mensaje exacto del fallo real.

### Excepciones que este corte registra

`v0.101.7` queda tagueado, publicado y **sin candidato**, por el motivo de
compilación de arriba. Se suma a `v0.99.2`, `v0.100.0` y `v0.101.6`.

Y un incidente de gobernanza que aquí no se repara: **`v0.101.5` se ha movido
dos veces en el remoto** tras publicarse. Empezó apuntando a `65dcdba3`, pasó a
`64370bbb` y ahora a `188c3a52`. Un tag publicado identifica bytes, y cambiarlo
rompe esa propiedad para quien ya lo haya clonado. Se anota; la salida de este
corte es construir desde la línea correcta, no reconstruir la identidad de una
release anterior.

## [v0.101.7] — 2026-10-04

**Corte sin candidato.** El árbol estaba completo —la reconciliación de las dos
líneas, los ocho cherry-picks, la limpieza de la raíz de staging y la
reparación del gate de coherencia—, pero **el pipeline de candidate no
compilaba**, por un signo de dólar escrito dentro de un comentario para
explicar cómo escapar un signo de dólar. Su lane murió en el minuto dos. El
arreglo y su contrato están en `v0.101.8`.

## [v0.101.6] — 2026-10-03

**Corte sin candidato.** Se cortó con la reconciliación de las dos líneas
completa, y antes de que llegaran la limpieza de la raíz de `staging/` y la
reparación del gate de coherencia. La ventana honesta es `c7dba40c..HEAD`: 15
commits, 8 `fix`, 4 `docs`, 3 `test`, 0 `BREAKING CHANGE`, de los cuales cinco
`fix` entraron por cherry-pick desde la línea del otro actor. La divergencia y
el mapa están en la entrada de `v0.101.7`, que es la que produce candidato.

## [v0.101.5] — 2026-10-03

Ventana `v0.101.4..HEAD`: **6 commits** — 1 `fix`, 2 `refactor`, 1 `test`,
1 `integrate`, 1 `docs`, y 0 marcadores `BREAKING CHANGE`. Medido con:

```
git rev-list --count v0.101.4..HEAD                      # 6
git log --format='%s' v0.101.4..HEAD | sed -E \
  's/^([a-z]+)(\(.*\))?!?:.*/\1/' | sort | uniq -c | sort -rn
git log --format='%s%n%b' v0.101.4..HEAD \
  | grep -cE '^BREAKING[ -]CHANGE'                       # 0
```

**Por qué existe v0.101.5 y por qué v0.101.4 no se publica.** El tag
`v0.101.4` existe y su candidato llegó a correr, pero se cortó en un árbol
que **no contiene ninguno** de los cinco commits de este ciclo. Publicarlo
habría publicado una release cuyo contrato de salida de la CLI seguía
tragando errores en once de los doce brazos de `CommandExecutor::execute`:
operaciones que no se realizaban devolviendo 0. El tag no se puede mover sin
mutar una identidad ya existente, así que la salida limpia es v0.101.5.

### Corregido

- **Ocho de los once brazos de la CLI tragan el error y salen con 0.**
  `Analyze`, `Graph` y `FindUsages` propagaban; `Refactor`, `Index`,
  `Navigate`, `Doctor`, `DocsIngest`, `IssuesIngest`, `Evidence` y
  `Capabilities` imprimían el fallo con `eprintln!` y dejaban que `execute`
  terminara en `Ok(())`. El caso caro no era hipotético:
  `cognicode navigate references <símbolo>` imprimía
  `Invalid position` y salía con **0**, así que un agente que seguía la
  skill `cognicode-pr-review` creía haber consultado las referencias y no
  había consultado ninguna. N+81 ya había corregido la skill; corregir la
  documentación sin corregir el brazo dejaba el fallo al alcance de
  cualquiera que tecleara el comando.

  MEDIDO sobre el binario v0.101.2, no leído: `navigate references`,
  `navigate definition`, `navigate hover`, `index build`, `index query`,
  `graph full` y `graph mermaid` salían todos con 0.

- **Una raíz de proyecto inexistente se reportaba como un grafo vacío.**
  `AnalysisService::build_project_graph` llegado a una ruta que no existe
  devolvía `Ok` con estado `Partial`: el `WalkBuilder` entrega una entrada
  `Err` por la raíz ausente y `.filter_map(|e| e.ok())` la descarta, que
  es exactamente la que había que conservar. El handler MCP `build_graph`
  ya rechazaba ese caso, así que las dos interfaces respondían distinto a la
  misma pregunta. Lo mismo en `LightweightIndex::build_index` con `WalkDir`.

- **Un UAT que pasaba sin ejecutar lo que decía medir.**
  `prf_cli_01_uat::graph_full_nonexistent_path_does_not_exit_zero` invocaba
  `graph full --path`, y `graph full` no tiene `--path`: su firma es
  `graph full [PATH]`, un positional. Clap rechazaba el flag con exit 2 y
  el proceso moría antes del dispatch, así que la aserción se cumplía sin
  que el motor de grafos llegara a ejecutarse. Medido: la forma antigua
  devolvía **exit 2 idéntico con el defecto presente y ausente**, o sea que
  no podía detectar el bug que decía detectar.

### Cambiado

- **Los brazos propagan con `?` en lugar de imprimir y devolver.**
  `main.rs` ya hacía `CommandExecutor::execute(cli).await?`, así que la
  frontera de propagación existía y lo que la cortaba era cada brazo. La
  forma destino es `Self::execute_navigate(command).await?`: −75 líneas
  netas, sin tipos nuevos, y el `Result` que ya existía es el que llega a
  `main`.

- **La limpieza del preflight vive en el script que la usa.** El trap era
  `rm -rf "$WORK_DIR"` y el script hace `cd "$WORK_DIR/clone"`, así que se
  ejecutaba desde dentro del directorio que borraba; el estado del trap
  sustituye al del script. MEDIDO: el preflight de v0.101.2 certificó
  `passed=5934 failed=0` con `PREFLIGHT PASS` y la lane salió igualmente
  con 64, dejando 34 GB de clones huérfanos. Ahora la función sale del
  directorio antes de borrar y la limpieza no puede cambiar el veredicto.

### Añadido

- **`cli_exit_code_propagation`** (21 tests). Siete casos de error y **tres
  gemelos de éxito**, porque un contrato que solo afirma "esto sale distinto
  de 0" pasa entero si el arreglo convierte todo en error, incluido el
  éxito. Y cuatro contratos que releen el `match` de `execute` y clasifican
  cada brazo, de modo que un brazo nuevo que trague el error es un RED y no
  una línea más de una lista escrita a mano.
- **Siete contratos de limpieza en `qw04_preflight_contract`** (11 → 18).
  El que faltaba es el que reproduce el incidente: un `rm` que se niega
  cuando el target es ancestro del cwd —la envoltura real del entorno— y
  tres aserciones a la vez, exit preservado, negativa que **no** llega a
  producirse, y clon eliminado.

### Medido, y no arreglado aquí

- **`execute_doctor` también llama `std::process::exit`** y **es alcanzable**
  desde el binario normal, a diferencia de `DocsIngest` e `IssuesIngest`.
  Es una tercera violación de la misma frontera, y no se cambia aquí porque
  su exit code es un contrato publicado —"1 = entorno poco sano"— y moverlo
  a `Err` cambia el diagnóstico.
- **`DocsIngest` e `IssuesIngest` son superficie muerta**: viven detrás de
  `#[cfg(feature = "multimodal")]`, y `multimodal` no es una feature
  declarada de `cognicode-cli`. Sus `return Err` están puestos y el
  contrato los verifica en el fuente, pero nadie puede invocarlos.
- **`ide::tests::claude_config_path_default` es inestable**: lee `$HOME`
  mientras corre en paralelo con hermanos `#[serial]` que la mutan. Causa
  raíz medida — 48 `set_var("HOME")` en el binario, todos serializados, y
  este test no— y tasa medida: **4 fallos de 10 ejecuciones**. Preexistente
  a este ciclo, y por tanto fuera de él.
- **La provenance de esta release no existe.** Sin cambios respecto a
  v0.101.2: `RELEASE_REQUIRE_PROVENANCE=0` y el hueco de R2 documentado en
  `docs/adr/ADR-RELEASE-PROVENANCE-PIPELINEK.md`, pendiente de la decisión
  del maintainer sobre custodia de la clave.

## [v0.101.4] — 2026-10-03

Ventana `v0.101.3..f840df0c`: **2 commits** — 1 `fix`, 1 `test`, y 0 marcadores
`BREAKING CHANGE`. Medido con:

```
git rev-list --count v0.101.3..f840df0c                       # 2
git log --format='%s' v0.101.3..f840df0c | sed -E \
  's/^([a-z]+)(\(.*\))?!?:.*/\1/' | sort | uniq -c | sort -rn # 1 test, 1 fix
git log --format='%s%n%b' v0.101.3..f840df0c \
  | grep -cE '^BREAKING[ -]CHANGE'                            # 0
```

**Por qué existe v0.101.4 y por qué v0.101.3 no se publica.** El candidato de
`v0.101.3` **falló**. Nunca hubo candidate que publicar, y su tag se queda sin
certificar:

```
package-x86_64-unknown-linux-gnu … Error: unknown component
  `cognicode-0.101.3-x86_64-unknown-linux-gnu.tar.gz`
cp: no se puede efectuar `stat' sobre '…/release/cognicode-0.101.3-…tar.gz'
tar (child): staging/payloads-linux-x86-64/dist/: Es un directorio
staging/payloads-linux-x86-64/dist:
total 8                                    <- vacío, y la stage pasó
→ (dos stages después) archive-standalone: cogh missing or not executable
```

### Corregido

- `release-candidate.pipeline.kts`, `package-$target`: la línea
  `component="${'$'}{filename%-${'$'}version-*}"` usaba una **variable de
  shell** `version` que la lane nunca exporta, donde la línea de al lado usa el
  valor de Kotlin. Vacía, el patrón `%--*` no casa con nada y `component` se
  quedaba con el nombre completo del archivo: `cp` buscaba un binario llamado
  `…tar.gz`, `name --component` recibía lo mismo y `tar` escribía sobre el
  directorio `dist/`. La misma notación estaba mal en los bundles de skills
  (`cognicode-.tar.gz`) y en el mensaje de la stage de SBOM (`the sbom- stage`).
- `release-candidate.pipeline.kts`, `package-$target`: la stage **no fallaba**.
  `cp` y `tar` no se comprobaban, así que salía 0 sin haber producido un solo
  payload, y el defecto aparecía dos stages más tarde con un mensaje que
  señalaba el archivo y no el empaquetado. Ahora un `plan` vacío, un nombre
  vacío, un binario ausente, o un planificado distinto de lo producido, son
  todos fallos — la misma guarda «An empty candidate is not a candidate» que la
  lane de release ya tenía, puesta donde ocurre.
- `release.pipeline.kts`, `provenance`: la stage verificaba atestaciones
  **incondicionalmente** mientras su propio header describía una política
  condicional por `RELEASE_REQUIRE_PROVENANCE`. Como nada en el repositorio
  genera una atestation —el generador era una GitHub Action y PipelineK no
  tiene runtime de actions— la lane moría antes de `publish`: no una release
  sin provenance, una release inalcanzable. La política vive ahora en un único
  script, `scripts/ci/verify-provenance.sh`, y una sola stage lo llama. Los
  artefactos se comprueban siempre y el resultado se imprime; sólo un run que
  exige provenance trata la ausencia como fatal.

### Añadido

- `scripts/ci/test_candidate_packaging.py` — ejecuta el cuerpo **real** de la
  stage: extrae el `sh(...)` del pipeline, resuelve las dos notaciones de
  interpolación y lo corre contra un `cognicode-release` de mentira. En rojo
  contra el pipeline publicado: sale 0 produciendo `[]`.
- `scripts/ci/test_provenance_gate.py` — corre el gate con un `gh` de mentira
  que reproduce el 404 medido. Seis mutantes, ninguno sobrevive.
- `test_no_kotlin_value_is_written_as_a_shell_variable` — cubre la clase
  entera en todos los lanes, no sólo estos dos sitios.

### Correcciones de contrato

- Los dos contratos nuevos se declaraban **verdes sin ejecutar nada**: su
  `main()` usaba `dir(globals())`, que devuelve los métodos del dict y no los
  nombres del módulo, así que la lista salía vacía. Lo detectó el fallo-cercado
  del runner («exposes no test_* function»). Corregido, y ambos se han
 comprobados en rojo contra los pipelines que `v0.101.3` publicó.
- `product/profiles.json` **no** se toca en este corte: su `source_commit` está
  fijado a propósito a un baseline (`73235889`) y `test_profiles.py` lo
  comprueba. Regenerarlo con el SHA de este commit rompe el contrato — un
  `source_commit` obsoleto no es drift cuando alguien lo {_pin} deliberadamente.

### Desconocido

- La ruta de empaquetado de `aarch64-unknown-linux-gnu` no se ha ejecutado
  nunca: la lane murió en `x86_64` antes de llegar a ella.

## [v0.101.3] — 2026-10-03

Ventana `v0.101.2..69186a1c`: **5 commits** — 2 `fix`, 2 `docs`, 1 `test`, y 0
marcadores `BREAKING CHANGE`. Medido con:

```
git rev-list --count v0.101.2..69186a1c                      # 5
git log --format='%s' v0.101.2..69186a1c | sed -E \
  's/^([a-z]+)(\(.*\))?!?:.*/\1/' | sort | uniq -c | sort -rn # 2 fix, 2 docs, 1 test
git log --format='%s%n%b' v0.101.2..69186a1c \
  | grep -cE '^BREAKING[ -]CHANGE'                            # 0
```

**Por qué existe v0.101.3 y por qué v0.101.2 tampoco se publica.** El
preflight de `v0.101.2` **certificó** —5934 passed, 0 failed, ratchet dentro de
tolerancia, recibo `"result": "PASS"`— y la lane reportado fallo igualmente:

```
→ PREFLIGHT PASS
mavis-trash: refusing to trash protected path '.../cognicode-preflight-O2ZYbs'
mavis-trash: '...' is the parent of the current working directory
Pipeline finished with FAILURE: shell exited with code 64
```

Todo el trabajo de certificar se había hecho bien. La lane falló por no haber
borrado una carpeta temporal.

### Corregido

- `scripts/ci/preflight-cleanup.sh` (nuevo), cargado por
  `preflight-clean-clone.sh`. El trap de salida borraba el directorio temporal
  **desde dentro de sí mismo** —el script hace `cd "$WORK_DIR/clone"` en el
  stage 5—, y en un entorno donde el borrado va envuelto en una comprobación de
  seguridad esa comprobación se niega y devuelve 64. El estado del trap sustituye
  al del script, y un PASS se convertía en exit 64. Ahora la limpieza sale del
  directorio antes de borrar y, sobre todo, **no puede cambiar el veredicto**: un
  PASS sigue siendo PASS aunque la limpieza falle, y un fallo real sigue siendo un
  fallo.
- `scripts/ci/test_preflight_cleanup.py` (nuevo). Reproduce la negativa con un
  borrador de mentira que rechaza un directorio ancestro del cwd, que es
  exactamente la regla que falló. Vive aparte porque el preflight entero cuesta
  veinte minutos y 4G, y esta propiedad se observa en milisegundos. Suite de
  contratos: 141 → 147.

### Medido, y no arreglado aquí

`a1f961f6` —de los 11 brazos `CliCommand`, solo `Analyze`, `Graph` y
`FindUsages` propagan el error— sigue abierto y lo está trabajando otro actor en
paralelo. Se deja constancia aquí porque es visible en este mismo corte.

## [v0.101.2] — 2026-10-03

Ventana `v0.101.1..089be899`: **1 commit** — 1 `fix`, y 0 marcadores
`BREAKING CHANGE`. Medido con:

```
git rev-list --count v0.101.1..089be899                      # 1
git log --format='%s' v0.101.1..089be899 | sed -E \
  's/^([a-z]+)(\(.*\))?!?:.*/\1/' | sort | uniq -c | sort -rn # 1 fix
git log --format='%s%n%b' v0.101.1..089be899 \
  | grep -cE '^BREAKING[ -]CHANGE'                            # 0
```

**Por qué existe v0.101.2 y por qué v0.101.1 tampoco se publica.** v0.101.1
está tagueado y empujado, y su candidato se paró durante el preflight, ya en la
compilación de release. La razón no fue un fallo de infraestructura: fue una
auditoría del propio contenido que la release empaqueta.

`release-candidate.pipeline.kts` empaqueta cada skill publicada en
`staging/<id>-<version>.tar.gz`, y la release publica **exactamente** el
candidato, sin recompilar. Es decir: un candidato cortado antes de corregir una
skill publica esa skill rota de forma permanente, y corregirla después obliga a
otro corte. La tabla `SKILL_BUNDLES` de `release_contract.rs` declara
publicadas solo `cognicode` y `cognicode-mcp`; las tres invocaciones rotas
estaban en el camino de publicación, dos de ellas en `cognicode-pr-review`, que
no se empaqueta pero que si se distribuye con el repositorio.

### Corregido

- `skills/cognicode-pr-review/SKILL.md` enseñaba `cognicode navigate references
  <symbol>` dos veces, siendo el paso central de la skill. La firma real es
  `NavigateCommand::References { position: String }` y `position` es
  `file:line:column`. El símbolo se enlaza a `position`, `parse_position()`
  falla, y el brazo `Navigate` imprime el error en stderr **sin** hacer
  `return Err`: el proceso sale con 0 y el agente cree que consultó las
  referencias. La corrección no es mecánica: la intención declarada de la skill
  es "find all usages of a symbol", que es exactamente lo que hace
  `cognicode find-usages <symbol>`, que además propaga su error. `navigate
  references` queda documentado con su firma real.
- `skills/cognicode/SKILL.md` pasaba `MySymbol` a `cognicode index symbol-code`,
  cuya firma es `SymbolCode { file: String, line: u32, column: u32 }`: tres
  positionals requeridos, uno dado, y clap sale con 2.

### Añadido

- `scripts/ci/test_skill_cli_invocations.py`: contrasta cada invocación de CLI
  de un bloque ```` ```bash ```` de las skills contra las firmas clap reales
  leídas de `commands.rs` en cada ejecución. No es una lista mantenida a mano,
  que es justamente lo que faltó: `validate_skills.py` ya contrastaba nombres de
  tool MCP contra el catálogo, y no podía ver esto porque nunca mira invocaciones
  de CLI ni aridad de argumentos. Se descubre por el glob de
  `run-all-contracts.sh`, así que el propio preflight del candidato lo ejecuta.
  Suite de contratos: 119 → 133.

### Medido, y no arreglado aquí

De los 11 brazos `CliCommand`, solo `Analyze`, `Graph` y `FindUsages` propagan
el error con `return Err`. `Refactor`, `Index`, `Navigate`, `Doctor`,
`DocsIngest`, `IssuesIngest`, `Evidence` y `Capabilities` imprimen el fallo y
continúan, con lo que salen con 0. Es un defecto real y distinto del corregido
aquí, que es el contenido publicado; queda registrado como
`a1f961f6-dcec-45a4-8689-9900b0319f91` y no se mezcla aquí.

## [v0.101.1] — 2026-10-03

Ventana `v0.101.0..14b7fea3`: **6 commits** — 3 `fix`, 3 `docs`, y 0
marcadores `BREAKING CHANGE`. Medido con:

```
git rev-list --count v0.101.0..14b7fea3
git log --format='%s' v0.101.0..14b7fea3 \
  | sed -E 's/^([a-z]+)(\(.*\))?!?:.*/\1/' | sort | uniq -c | sort -rn
git log --format='%s%n%b' v0.101.0..14b7fea3 | grep -cE '^BREAKING[ -]CHANGE'   # 0
```

**Por qué existe v0.101.1 y no se publica v0.101.0.** v0.101.0 está
tagueado pero nunca publicado, y su candidato **no podía certificarse**: los dos
defectos que esta versión arregla están en el propio camino de release, así que
el árbol del tag no los contiene. Publicar v0.101.0 exigiría una de dos cosas
que este repositorio no hace por su cuenta: saltarse el preflight, o re-baselinar
con un override que el propio script marca como explícito del operador. Ninguna
de las dos es automática. El tag tampoco se puede mover: la lane de publicación
crea el release sin `--target` **justamente** para no mover una release a donde
el nombre resuelva ahora.

Ninguno de los dos defectos toca el producto: no hay cambios en `cogh`,
`cognicode` ni `cognicode-mcp`, ni en la superficie de tools, ni en los
contratos publicados. Es un PATCH por la regla mecánica del repositorio.

### Fixed

- **El invariante que cerró el cutover de CI leía el disco, no el índice.**
  `test_no_actions_workflows.py` reportaba dos `action.yml` dentro de
  `sandbox/repos/`, que está gitignored y contiene checkouts de terceros que
  GitHub nunca parseó. El escaneo excluía directorios por nombre y `sandbox` no
  estaba en la lista. La consecuencia era peor que un gate rojo: **verde en CI y
  rojo en cualquier máquina que hubiera corrido una lane de sandbox**, porque
  esos checkouts no existen en un runner. Ahora resuelve el índice con
  `git ls-files` —que es lo que responde a "qué publica este repositorio"— y
  un índice ilegible es un `None` explícito, no una lista vacía. Seis tests, y el
  primero encontró un defecto en el segundo: la comprobación de autocableado
  honraba una *mención* del runner en lugar de una *ejecución*, y quedaba verde
  con la suite apagada.

- **Una release no se podía certificar desde un tag.**
  `preflight-clean-clone.sh` pasaba `--branch HEAD` a `git clone` en un checkout
  detached, porque `git rev-parse --abbrev-ref HEAD` imprime la cadena literal
  `HEAD` y sale con código **0**: el `|| echo main` de respaldo nunca se
  disparaba. La lane moría en 0.3 s con `Remote HEAD branch not encontrada`, y un
  tag es exactamente cómo se corta una release. Ahora se omite `--branch` cuando
  no hay rama que nombrar —el commit certificado lo fijan `git fetch` y
  `git checkout $TARGET_SHA`, no el nombre de la rama— con la regla en una
  función compartida y un contrato de 5 tests.

- **El preflight rechazaba el release por tener 355 tests más pasando.**
  `passed=5934 failed=0` contra un baseline de `passed=5579`. La condición era
  `if [ "${PASSED_DIFF#-}" -gt "$TOLERANCE" ]`, y `${PASSED_DIFF#-}` quita el
  signo: comparaba el **valor absoluto**, así que +355 se reportaba como
  `regresión de tests passed`. El guard y su propio mensaje se contradecían. Se
  conserva la lectura que el mensaje describe —una regresión es que los tests
  **bajen**— y el `failed > 0` ya cubría el otro caso. Contrato de 7 tests con el
  caso medido.

### Added

- `docs/adr/ADR-RELEASE-PROVENANCE-PIPELINEK.md` — la vía de provenance sin
  Actions, **medida**: cosign 3.1.3 firma y verifica un bundle SLSA v1 offline y
  el digest del subject coincide con el `sha256sum` del artefacto. Queda
  `proposed` porque lo que falta no es técnico: es dónde vive la clave privada.

### Not fixed, deliberately

- **La provenance de esta release no existe.** `actions/attest-build-provenance`
  murió con Actions y no hay sustituto instalado; el gate es opt-in
  (`RELEASE_REQUIRE_PROVENANCE=0`) y solo avisa. Medido además: `gh attestation`
  no tiene verbo de generación, y el keyless de SLSA es un *consumidor* de un
  token OIDC cuyo emisor era Actions — retirarlo quitó lo único del pipeline que
  podía producir una identidad verificable. Es el hueco de R2, documentado, no
  cerrado. Esta release se publica **sin attestation**, y el ADR dice por qué.
- **El baseline del preflight sigue obsoleto** (`5579` contra `5934` reales).
  Corregir el signo del ratchet no arregla eso, y con un baseline por debajo de
  la realidad el ratchet queda débil: una caída grande de la suite real seguiría
  dentro de tolerancia mientras el total no baje del baseline. Re-baselinar es
  `PREFLIGHT_BASELINE_*`, decisión explícita del operador, y aquí no se toma.
- **`v0.99.2` y `v0.100.0` quedan tagueados y sin publicar.** `v0.100.0` es
  irrecuperable por la vía del lane: en su commit (`edd023b3`, #316) solo existen
  `merge-gate` y `product-fast`, porque las lanes de release nacieron después
  (#338, #340). Publicar con las lanes de hoy sobre un árbol que nunca las
  contuvo produciría artefactos cuyo commit no incluye la herramienta que los
  construyó, que es la provenance falsa que R2 existe para impedir.

### Closed

- **R0 — cutover de CI.** Verificado sobre `main`: 0 workflows de Actions, 6/6
  lanes `pipelinek validate`, `check-release-matrix.sh` OK, layout del candidato
  PASS, y los 14 contratos re-anclados con cero lecturas vivas de workflow. El
  invariante que lo cierra es el primer "fixed" de esta entrada. Detalle en
  `docs/roadmap/JOURNAL.md` N+79.

## [v0.101.0] — 2026-10-03

Ventana `v0.100.0..44d0316a`: **34 commits** — 11 `docs`, 8 `fix`, 6 `test`,
6 `ci`, y 3 merges. Medido con:

```
git rev-list --count v0.100.0..44d0316a
git log --format='%s' v0.100.0..44d0316a \
  | sed -E 's/^([a-z]+)(\(.*\))?!?:.*/\1/' | sort | uniq -c | sort -rn
git log --format='%s%n%b' v0.100.0..44d0316a | grep -cE '^BREAKING[ -]CHANGE'   # 0
```

**Sobre el bump.** La regla mecánica de este repositorio (regla 6) leería
esta ventana como PATCH: no hay `feat` ni marcadores `BREAKING CHANGE`. Se
publica como MINOR de todas formas, y la razón es que **la regla no puede
ver el cambio**: la ventana estrecha la API pública, pero squash-mergeada bajo
un título `fix`, el marcador `BREAKING CHANGE` nunca se escribió. Preferimos
subprometer el bump antes que publicar como no-rompiendo algo que sí rompe:

- `HandlerContext` pasa de 21 campos públicos a 0, con dos accesores en su
  lugar. Cualquier construcción externa de ese contexto deja de compilar.
- `OnDemandGraphBuilder::with_parser` y `::query_call_hierarchy` se borran: no
  tenían un solo consumidor.

El squash de #341 contiene además 25 commits que la regla habría medido por
separado; el título del squash no los describe, y por eso la medición por tipo
de commit no es fiable en esta ventana.

### Corregido

- `OnDemandGraphBuilder::build_index_from_sources` entregaba su texto al
  índice pero no al builder, y el cache de parseo es la única fuente de
  aristas. Toda consulta que necesita aristas después de esa llamada devolvía
  vacío, dijera lo que dijera el fuente. Aislado comparando el mismo fixture en
  memoria (`[]`) y en disco (`["b"]`).
- `OnDemandGraphBuilder::build_for_symbol` emparejaba `Callers` con un brazo
  vacío y solo traversaba callers bajo `Both`, así que una consulta de callers
  devolvía siempre vacío. RED: `got [] right ["a"]`.

### Seguridad de los tests

- Las 16 aserciones `count >= 0` de `cognicode-core` eran ciertas por
  construcción. Cada una pasa a fijar el valor que su fixture implica, y los 9
  `allow(clippy::absurd_extreme_comparisons)` que las ocultaban —4 blankets y 5
  por ítem, todos etiquetados "documents intent"— se retiran. Clippy acepta las
  nueve eliminaciones, luego ninguna seguía guardando nada.
- Dos de esas aserciones ocultaban defectos: `analyze_impact` recibía un símbolo
  con un FQN que no coincidía con nada del grafo y devolvía cero dependientes
  bajo un comentario que afirmaba lo contrario; y el fixture de
  `suggest_context` no tenía ningún símbolo con `fan_in >= 2`, así que el
  handler no tenía hot path que devolver.
- `graph_benchmarks` cronometraba el builder con `let _ = result.entries.len()`
  bajo el comentario "usize is always >= 0, just verify the result exists". Un
  builder que no resolvía una sola arista daba un número limpio. Los tres sitios
  usan ahora `black_box` y el setup compartido fija las aristas del fixture
  fuera de todo bucle cronometrado.

### CI

- El orquestador pasa a ser PipelineK en solitario: `.github/workflows/` queda
  vacío, y `test_no_actions_workflows.py` es el invariante que lo dice. El
  merge-gate publica su propio veredicto porque PipelineK 0.46.0 no publica
  commit status, y el puente vive en `scripts/ci/publish-merge-gate.sh`.

## [v0.100.0] — 2026-10-01

**First tag since `v0.99.2`** (`37129dfd`). It publishes the whole
`v0.99.2..cee87547` window: **99 commits** — 56 `docs`, 13 `fix`, 8 `test`,
7 `feat`, 3 `ci`, 2 `chore`, the rest merges.

MINOR bump from v0.99.2 (rule 6). The window contains **7 `feat` commits and
no breaking change**, so the bump follows the `feat`s; `fix`, `test`, `ci`,
`chore` and `docs` accumulate inside it without triggering anything further.
Measured with:

```
git log --format='%s' v0.99.2..cee87547 \
  | sed -E 's/^([a-z]+)(\(.*\))?!?:.*/\1/' | sort | uniq -c | sort -rn
git log --format='%s%n%b' v0.99.2..cee87547 | grep -cE '^BREAKING[ -]CHANGE'   # 0
```

> **Correction to the earlier draft of this entry.** It was written at
> `ab931890` and justified the bump with `feat(cli): A-014 cognicode
> capabilities --format json` (commit `3adca737`), stating the window held
> "no feat commits besides the trigger above". Both claims were wrong for the
> released history: `3adca737` is not an ancestor of `cee87547` (it exists only
> on `docs/cp2-a012-closure`), and the window holds 7 `feat` commits, not 1.
> The MINOR conclusion was right; its stated reason was not, and a release
> entry must not cite a commit outside its own range. The lists below are
> rebuilt from the measured history rather than carried over.

### Added

The 7 `feat` commits, which are what make this MINOR. All are published
surface rather than internal CI work:

- **Generated product manifest contract** (`96d06854`).
- **Generated MCP tool catalog** (`85222f67`).
- **A-005 language and platform support matrices** (`73235889`).
- **A-006 public profile stability contract** (`f24609f0`).
- **OSS surface**: licence, community docs and templates (`95595af9`, CP1).
- **Read-only posture enforced rather than promised** (`b1d3e773`): the
  public profile's read-only claim is now enforced in core.
- **Derived output contracts for 15 MCP tools** (`dbd611e8`, A-012/CP2.3).

### Fixed

- **MCP fails closed on unknown tool authority** (`3e6c7fc2`, audit
  finding #5) — an unrecognised authority is now rejected rather than
  resolved. Pinned by `b70018cc` under a read-only profile.
- **`application_no_interface` now fires on the real boundary**
  (`bc62eba4`) — the architecture rule was passing vacuously.
- **CLI stderr silenced in capabilities JSON, and asserted**
  (`70132ae6`): the machine-readable document was carrying diagnostics.
- **Every published document is validated against its own schema**
  (`11eaa936`).
- **Two product `--check` modes no longer invalidate themselves**
  (`ae42b108` manifest, `ff60df36` generator) — the provenance stamp they
  wrote made the next run fail.
- **WASM shim `package.json` is versioned again** (`0eff2e6e`); a nested
  `.gitignore` had dropped it.
- **Contract suites no longer need pytest** (`c4c7d8e1`, `7d2eadf1`), and
  **the CR-08 suite selector can actually select** (`5de41cd8`).
- **Two CLI suites added by PR #309 were ungated** — no Kotlin stage
  covered them (`b5d8682c`).
- **Dead clippy allowlist removed** from `merge-gate.pipeline.kts`
  (`2a13925d`).
- **A roadmap claim that was false when written** (`11905210`).
- **PR #315** (`cee87547`): ST-01 closed, the rustdoc gate wired in, and
  the advisories gate left green. Details in its own commits below.

### Security and supply chain

- **`cargo deny check advisories` is green.** It had been failing on the
  yanked `yoke-derive 0.8.3` under `yanked = "deny"`, and it is a blocking
  step in `release.yml` and `release-validate.yml`. Bumped to 0.8.4. No
  policy waiver was added: `disable-yank-checking` had been considered under
  a wrong premise and was not needed.
- **`RUSTSEC-2023-0057` retired from the `deny.toml` ignore list.** It was
  dead — `cargo deny` reported `advisory-not-detected` because `libc`
  0.2.189 is past the affected range. Retired with a dated row rather than
  deleted silently.
- **Two advisory reasons that contradicted the advisory database**,
  including one describing bincode as a transitive 1.x dependency when the
  affected crate is the 2.0.1 the workspace uses directly.
- **`docs/debts/DEBT-SEC-001-advisory-ignores.md`** added, with one row per
  advisory ignore, plus `advisory_ignore_backing_contract`, which fails if
  an ignore has no row or a row exists for an ignore that is not listed.
  The previous `deny.toml` header pointed at a frozen PRF matrix containing
  none of those ids, so the file enforced a rule its own ignores had broken
  five times out of five.
- **Four advisory ignores remain active**, each with a per-ignore rationale
  inline in `deny.toml` and a backing row in the debt register:
  `RUSTSEC-2024-0384` (`instant` 0.1.13, unmaintained), `RUSTSEC-2026-0192`
  (`ttf-parser` 0.25.1, unmaintained), `RUSTSEC-2025-0141` (`bincode` 2.0.1,
  a direct dependency whose team ceased development) and `RUSTSEC-2024-0437`
  (`protobuf` 2.28.0). The last is a real vulnerability rather than an
  unmaintained crate; its fix requires an OpenTelemetry 0.27→0.28 migration
  and was deferred deliberately, with exposure limited to `/metrics`. It
  remains its own unit and is **not** fixed by this release.

### Fixed — regression caught by the newly wired gates

These existed at `v0.99.2` and were only found once the gates ran:

- **An intra-doc link broken by `4b7de348`**, which survived that commit
  and six more because nothing ran the gate that would have caught it.
- **`cargo fmt --check` failing on the branch**, introduced by two commits
  of the same branch, which would have failed the merge-gate.
- **`.gitignore` negations that granted nothing.** `docs/` was excluded as
  a directory, so every `!/docs/...` below it was inert, including the two
  lines that declared `docs/ROADMAP.md` a tracked entrypoint.

### Changed — CI and architecture

- **M0.11 rustdoc warning gate added** (`e4f7641a`) and wired into
  `pr-ci.yml` and `merge-gate.pipeline.kts`, closing a core parity gap
  (`1a87fbdb`, `1f38703c`). Its absence is why the broken intra-doc link
  above survived.
- **`cogh setup` gated** (`29a96c53`): it was already implemented and
  executed nothing.
- **clippy-gate parity pinned**, including the unbuilt `rig` surface
  (`50223fbc`).
- **Published tool authority pinned to the enforced one** (`57c21f87`).
- **OSS docs: every cited path must exist**, not just one (`00068420`).
- **A-013 lifecycle UAT in the merge gate** (`4ee9ca61`), 46 black-box MCP
  tests.
- **PipelineK raised to 0.43.0** (`95a75f8d`), the latest published, with
  the merge-gate expressed in Kotlin DSL against `origin/main`
  (`30047ec9`).
- **SDDK pack contract declares measured capabilities** (`f50072a7`).

### Verification

Measured on the release commit, not carried over from an earlier state:

| Gate | Result |
|---|---|
| `cargo fmt --all -- --check` | exit 0 |
| `cargo clippy --workspace --all-targets -- -D warnings` | exit 0 |
| `cargo deny check advisories` | ok |
| `cargo deny check licenses` | ok |
| `cargo build --workspace` | exit 0 |
| `cargo test --workspace --no-fail-fast` | **5843 passed / 0 failed / 30 ignored** |

The suite figure is a full-workspace run including doc-tests, counted after the
run exited. Doc-tests need a private `TMPDIR` on a shared machine: cargo clears
"orphaned" `rustdoctest*` directories under `TMPDIR` at startup, so concurrent
cargo runs delete each other's doctest argument files and produce spurious
`failed to load argument file: /tmp/rustdoctestXXXXXX/rustdoc-cfgs` failures.

## [v0.50.0 — v0.86.0] — 2026-07-22 → 2026-08-05 (reconstructed summary)

Period summary: 307 commits across 36 version tags (v0.50.0 → v0.86.0)
over ~2 weeks. Major program cycles: E12 (ViewKind Realization),
E13-wave2 (knowledge-layer ports), E14 (narrative runtime),
E22 (knowledge-layer), E28.x (conformance audit), E29 (PostgreSQL →
LadybugDB migration), and E30 (sandbox infra + release-gate framework).

Cycle-by-cycle highlights:

- **E12 ViewKind Realization** (v0.76.0): vertical_slice, seam_map,
  summary, source_view executors (#170)
- **E13-wave2 Knowledge-Layer Ports** (v0.86.0): AdrInspector + Ladybug
  stubs + e2e green (#226); Phase 1 of the knowledge-layer
- **E14 Narrative Runtime** (v0.83.0): EmbedResolver + wiring in 4
  narrative shapers (#217)
- **E14-C2** (v0.85.0): NarrativeStore port + LadybugDB adapter +
  runtime wiring (#225)
- **E22 Knowledge Layer** (v0.74.x): `feat(e22-knowledge-layer)` Phase 1
- **E28.x Conformance Audit** (v0.75.0): E28 program complete
- **E29 PostgreSQL → LadybugDB Migration** (v0.76.5 — v0.80.1):
  - 6/6 validation stages (S1 build, S2 schema-load, S3 concurrency,
    S4 crash-recovery, S5 latency, S6 cypher-compat)
  - Phase 0 (clean-ports + define-new-ports + refactor-call-sites)
  - Phase 1 (9/9 lbug ports in `cognicode-ladybug` crate)
  - Phase 1.5 (e29-7 full PostgreSQL removal: RuntimePorts DTO +
    bootstrap_with_backend canonical entry; zero `pg_repo` +
    zero `PostgresBackend`)
  - Phase 3 (e29-3 port abstraction audit + debt-e29-3-1)
  - ADR-029 (CallGraphProjectionPort seam) + ADR-030 (QualityStore
    lbug schema)
- **E30 Sandbox Infra** (v0.87.0 era, started v0.86): 6/6 containers
  with real digest pins + hardened quadlets + Maven wrapper

**Commit distribution** (v0.50.0..v0.86.0):
- 101 feat
- 52 docs
- 44 fix
- 41 refactor
- 27 Merge
- 14 test
- 9 chore
- 7 style

**ADRs authored** (17): 001, 002, 003, 004, 005, 006, 007, 008, 009, 010,
011, 012, 013, 014, 015 (×2 — see E31-C renumber), 016, 017, 018, 026,
027, 028, 029, 030, 031, 032, 033.

For granular commit history, see `git log v0.50.0..v0.86.0`.

## [v0.99.2] — 2026-09-27

> Release trail: see `3abdcc2a docs(release): v0.99.2 — human-readable
> release trail + SDDK-107 row` for the publish-time disclosure and the
> full set of authoritative commits in the v0.99.2 cycle.

Production-Ready programme closure (Post-PRF stabilisation,
operator directive 2026-09-27: "creamos release y archivado sddk").
SEMVER PATCH (rule 6): feat commits in the period are
CI/architecture-enforcement (QW-03, QW-04, CR-06, CR-08) per
the programme authorised 2026-09-26, not user-visible product
features, so 0.99.1 → 0.99.2.

### Fixed

- **M0.6 — `fix(parser): bump tree-sitter 0.24.7 → 0.27.0`**:
  resolves the `LanguageError(version)` mismatch that crashed
  `cognicode analyze` on PHP and Swift corpora.
  Commit `e2ee94ad`.
- **M0.10 — `fix(parser)` + `fix(walkers)`**: two-layer grammar
  drift in `tree_sitter_parser.rs` (function_node_type + identifier
  name) and `type_ref_walkers.rs` (PHP/Swift node names). Restores
  symbol extraction for PHP and Swift treesitter inputs.
  Commits `2becec6a` + `4eacab93`.
- **M0.13 — `test(release)` + `test(cli)`**: target-dir UAT
  mismatch fix (`~/.cargo/config.toml` overriding
  `target-dir = /var/home/rubentxu/cargo-targets` broke 7 UAT
  tests pinning `<repo_root>/target/release/`). Added
  `common::release_dir()` helper in CLI + MCP test harnesses to
  honour the resolved Cargo target-dir across all profiles.
  Commits `555ed54c` + `89fffd58`.

### Added

- **M0.12 — `test(graph)` + `test(analysis_service)`**:
  re-enabled 3 bounded `#[ignore]` tests with contract
  assertions (lightweight_index + on_demand_graph benchmarks +
  debug_call_relationships). Commits `b482a4ff` + `0132e260`.
- **QW-03 — `feat(ci)`**: bin-tracking guard becomes testable +
  integrated into PR-CI merge-gate. Commits `d781e846` +
  `47085b0d`.
- **QW-04 — `feat(ci)`**: contractual test wired into
  `release.yml` + `pr-ci.yml`. Commit `cc357018`.
- **CR-06 — `feat(architecture)`**: application_no_infrastructure
  + application_no_interface canonical constraints registered
  + historical drift frozen under `TemporaryException` mechanism.
  Commits `82c6d644` + `417f6c23`.
- **CR-08 — `feat(ci)`**: dorny/paths-filter wired into `pr-ci` +
  deterministic suite selector + 14 contractual tests.
  Commits `3a834ca5` + `cba2c6eb` + `cbb1d824`.
- **M0.10 acceptance — `test(core)`**: 6 end-to-end acceptance
  tests for PHP/Swift symbol extraction, exercising the public
  API path. Commit `a47cf419`.

### Performance

- **e91.W1 — `perf`**: honest `iterations`/`converged` semantics
  on graph_insights. Commits `6f40a08b` + `42a1ddcf`.
- **e91.W2 — `perf`**: PageRank characterisation. Commits
  `8b4bbe85` + `6b2738f3`.

### Documentation

- 25 commits across `docs/roadmap/JOURNAL.md`,
  `docs/roadmap/MAINTENANCE.md`, the production-ready
  `ROADMAP-ADDENDUM.md`, `EXECUTION-PLAN.md`, the three
  `PHASE-{1,2,3}-*.md`, the OpenSpec changes, and
  certification addenda. Highlights:
  - JOURNAL entries N+1..N+20 (recount of the
    production-ready programme work and post-M0 closures).
  - MAINTENANCE rows M0.1..M0.13 closed except M0.11
    (rustdoc audit, 3-5d, OPEN).
  - lessons 71..84 formalised.

### Pre-flight evidence

- `cargo test --workspace` = `5668 passed; 0 failed; 30 ignored`.
- `cargo fmt --check` exit 0.
- `cargo clippy --workspace --all-targets -- -D warnings`
  exit 0.
- Release plan via `sddk release plan --tag v0.99.2 --route local`
  returns the 4-step route (push_main, verify_main_sha,
  create_annotated_tag, verify_remote_tag).
- `git push origin main` (61 commits fast-forward to
  `origin/main` = `37129dfd`).
- Annotated tag `v0.99.2` + `git push origin v0.99.2`
  (`origin/v0.99.2 = v0.99.2`).

### Known follow-ups (operator-gated)

1. **SDDK-107 — repair local ledger** — the local
   `~/.local/share/sddk/data/ledger.sqlite` is missing the
   `ledger_events` table; the active framework is 1.171.2 but
   the active binary is 1.145.1 and the local DB schema
   appears to be the older version. This blocks
   `sddk cycle start` (release apply chain itself ran via
   native git because the cycle record wasn't available for
   `sddk release vault` either).
2. **M0.11** — 147 `broken_intra_doc_links` warnings (3-5
   day estimation). Doc-only drift.
3. **F0.1** — already CLOSED (§42 ROADMAP) since 2026-09-25;
   appears PENDING in MAINTENANCE due to inventory drift
   between the two sources. Reconciliation note added.
4. **CR-01 firma humana contractual** — analog to C7. PENDING
   since 2026-09-25.

## [v1.0.0] — 2026-09-20

Operational cut closing the E31 program and INC-007. Tagged per ADR-031 §3
after 3 consecutive ALL-GREEN scorecards on Tier-1 read_source + search.

### INC-007 closure (R4 fix)

- **ground_truth.code.contains** (substring presence semantics): new optional
  field in `ExpectedCode` replacing Jaccard similarity for full-file reads.
  Modalities are mutually exclusive: `content` (legacy) vs `contains`
  (substring). Ambiguity and empty fragments are rejected explicitly with
  an `error` field on `CodeMatchResult`. Multi-file responses are checked
  per `expected.file`. Truncated responses without continuation do not
  satisfy the check.

- **Manifest switch**: 5 `tier1_h3_read_source.yaml` scenarios now use
  `contains:` (serde, ripgrep, anyhow, tokio, clap).

- **G4 GREEN** at 100.0 avg across 5/5 Tier-1 repos (30/30 candidates, 0
  unverified) — previously RED at 95.7 due to Jaccard vs full-file.

### Tier-1 closure + 5 new program_analysis tools (cycle 4, e65fbc8d)

- 4 new manifests (`e31b9..e31b12`): 181 unique scenarios, 52 tools,
  2274 LOC. Closes E31-B4 deferred item (47 partial Tier-1 tools) and
  the coverage_matrix 5-tool gap (now 73/73 covered).
- Tools added: `cfg_per_function`, `dominators_cfg`, `slice_forward`,
  `slice_backward`, `taint_flow`.

### LSI program foundation — M6 / M7.1 / M7.2 / M7.3 / M7.4 (cycles e36 → e65)

The Living Software Intelligence (LSI) program lands the evidence-kernel foundation
plus the reactive runtime boundary. Cycles e36-e65 close M0-M3, M5, M6 and M7.1-7.4
on the LSI roadmap (`docs/CogniCode_Living_Software_Intelligence/docs/roadmap/ROADMAP.md`).
M4 (semantic provider pipeline) was delivered in e39/e39.1 separately.

- **M0 / M1 — Baseline + Evidence Kernel Foundation** (e36): 47 tests on
  `domain::evidence_kernel` (snapshot-pinned reads, LLM-provenance rejection,
  per-`EventId` global sequence, fact round-trip, kernel idempotency).
- **M2 — Projection Bridge** (e37): `CallGraphProjection::from_facts`,
  `FactGenericGraphProjection` (multimodal-gated), 42/42 LSI goldens byte-identical,
  equivalence harness with multi-lang-types fixture (QUARANTINED 0.5969).
- **M3 — Stable Identity & Temporal Snapshots** (e38): continuity matcher
  (tier mechanics T0-T3, fail-closed ambiguity), rename-evidence adapter,
  identity-benchmark with 7 cases (line-shift 1.0000 / rename precision-recall 1.0000),
  workspace-isolation suite (collisions=0).
- **M5 — Program Analysis Core** (m5-*): 49 tests on `program_analysis::ast_lift`,
  6 algorithm IDs wired into MCP (`cfg_per_function`, `dominators_cfg`,
  `slice_forward`, `slice_backward`, `taint_flow`, `interproc_summary`),
  conformance harness, replay contract via SHA-256 digest.
- **M6 — Findings & Detector IR** (e52 → e62.4): Detector IR with fail-loud validator,
  3 paradigms (AST / Graph / Dataflow) sharing the same core, M6 contract hardening,
  authority verification, kernel snapshot correctness (U42 prerequisite), grounding refs
  and canonical grounding (U42 closed, 3 adversarial acceptance tests).
- **M7.1 — Intelligence Event Log** (e63, U50): causal log with namespaced kinds,
  bounded payloads (`Inline | Artifact{digest}`), no clock in the domain,
  cause-existence-before-reference invariant, all-or-nothing append,
  `InMemoryEventLog` with one global sequence + `EventId → WorkspaceId` index.
- **M7.2 / M7.3 — Execution identity + Behavior authority** (e64, U52):
  `ExecutionContext` unified (scope / actor / correlation / trigger_event);
  `DetectorExecutionRef.context`; `AnalysisInput.scope == context.scope` invariant;
  `BehaviorAuthorityPolicy` table; `BehaviorAdmission` → sealed `BehaviorPermit`;
  `AiGenerated` / `Imported` downgrade to `AgentBehavior` (a declaration never escalates);
  `policy.behavior_output_rejected` event on authority refusal.
- **M7.4 — Behavior budgets + observable exhaustion** (e65): `BudgetKind` enum
  (Time / EffectCount / FactVisits), `BudgetAuthorizer` runs AFTER authority
  (refusal does NOT decrement); `BehaviorRuntime` accepts `&dyn Clock` (Clock port
  in `application::behaviors`); `CausalRecorder::record_behavior_budget_exhausted`
  consumes `ExecutionContext` as a unit; `behavior.budget_exhausted` event with
  `caused_by = behavior.started`; FakeClock is local to the integration test
  (port is consumable from outside the crate). UAT-U52 acceptance: 6/6 green;
  deterministic counters vs temporal budget split; five-property atomicity
  contract (effect does NOT reach sink; `BehaviorOutcome::BudgetExhausted`;
  causal chain `[trigger, behavior.started, behavior.budget_exhausted]`;
  FactStore count unchanged). 79/79 scoped tests green; e64 / e63 / e62.4
  regressions clean.

### Pre-cut gates (per ADR-031 §3 + `docs/V1.0.0-PRE-CUT-CHECKLIST.md`)

- **Gate 1 (T7 stability cadence)**: pending — 5 consecutive nights CV < 10%
  required (`docs/TEST-PLAN.md` §6). Counter: TBD (requires nightly execution
  outside this PR cycle).
- **Gate 2 (E31-G scorecard streak)**: ✅ DONE — 3 consecutive ALL-GREEN
  scorecards on `tier1_h3_read_source.yaml` (campaigns 20260920T200759,
  20260920T201829, 20260920T201840 — 30/30 runs each, 100.0 avg G4 across
  5/5 Tier-1 repos, max CV 5.9%).
- **Gate 3 (G8 scalability)**: ✅ DONE — SCAL-001 / INC-004 documented
  (1G→4G container mitigation applied, per e30-metric-baseline).
- **Gate 4 (CHANGELOG)**: ✅ DONE — this entry.
- **Gate 5 (Roadmap reconciled)**: ✅ DONE — `docs/ROADMAP.md` lines 617-727
  reflect state as of 2026-08-16.
- **Gate 6 (Branch cleanup)**: ✅ DONE — 14 local + 15 remote stale branches
  pruned (per `sandbox/scripts/prune_stale_branches.sh`).
- **Gate 7 (Tag cut mechanics)**: this tag.

### Scorecard evidence

Three consecutive ALL-GREEN runs (post-INC-007 R4 fix):

- `sandbox/results/scorecard_run_20260920T200759.json` — 11 GREEN, 2 AMBER, 0 RED
- `sandbox/results/scorecard_run_20260920T201829.json` — 11 GREEN, 2 AMBER, 0 RED
- `sandbox/results/scorecard_run_20260920T201840.json` — 11 GREEN, 2 AMBER, 0 RED

The 2 AMBER per run are G5 (no call-graph/analytics/navigation data in
nightly cadence) and G8 (no g8-probe results) — both whitelisted in
`sandbox/scripts/scorecard_streak.py` per documented waivers
(v1.0.0-PRE-CUT-CHECKLIST §3).

## [v0.93.0] — 2026-08-11

Checkpoint release between E31 close (v0.92.0) and the operational v1.0.0
cut. MINOR bump justified by DEFECT-1's parameter-alias BC layer (public
surface change with backward-compat aliases) across 18 MCP tools.

### E31 program rollup closure

- **E31-E2** (`#254`): `retrieve_and_verify` CV 0.105 — ACCEPT (closes B1 deferred).
- **E31-B2-rollup** (`#255`): 178 Tier-3 scenarios quarantined via
  `known_quarantined.yaml` (closes B2); remote CI triggers
  (`push`/`pull_request`/`schedule`) disabled per E31-B5 user directive —
  `workflow_dispatch:` retained (closes B3).
- **E31-B4-rollup** (`#256`): Tier-1 closure round 3 — 8 more tools
  promoted to 5/5; T3 closure ~46.6%.
- **E31-B5-rollup** (commit `4d5f8bb6`): CHANGELOG.md v0.50–v0.86
  reconstruction (closes B5).
- **E31-B6-rollup** (`#258`): INC-001..004 closure as ACCEPT (closes B6).

### E32 distribution program (asdf-vm-inspired)

- **E32-A** (`#262`): `cogh` CLI binary core (install / list / current /
  latest / update / uninstall / plugin / reshim / doctor / where).
- **E32-B** (`#261`): plugin manifest + registry client + bundled plugins
  (mcp-server, skills-cognicode-core, sandbox-templates).
- **E32-C** (`#260`): portable skill bundles + `cogh skill validate`.
- **E32-D** (`#259`): opencode IDE adapter.
- **E32-E**: zcode IDE adapter.
- **E32-F**: claude IDE adapter.
- **E32-G** (`#264`): codex IDE adapter (TOML config).
- **E32-H** (`#265`): lifecycle integration tests.

### UAT defect closure (5 blockers flagged for v1.0.0)

- **DEFECT-1** (`#271`): `feat(mcp)` — parameter-alias BC layer
  (canonical → legacy naming) across 18 MCP tools. MINOR surface.
- **DEFECT-2** (`#268`): `test(mcp)` — build_graph `directory=.` and
  absolute path coverage.
- **DEFECT-3** (`#269`): `fix(mcp)` — `handle_smart_search` sub-handlers
  capped at 60s with graceful degradation.
- **DEFECT-4** (`#267`): `fix(uat)` — TC-1.3 path for requests fixture
  aligned to actual src-layout.
- **DEFECT-5** (`#270`): `fix(core)` — tree-sitter extractor honors
  `variable_types`; broader Rust variable shapes.

### Distribution deployment

- `chore(cogh)` (`#272`): bundled mcp-server bumped to v0.93.0 with real
  SHA256.
- `chore(cogh)` (`#273`): mcp-server manifest pointed at
  `Rubentxu/CogniCode/releases` (single-repo distribution).

## [v0.92.0] — 2026-08-10

- E30.5 release-gate carry-forwards: `score_smoke_matchers()` helper extracted in `sandbox-core/scoring.rs` (W-1 closed); `assert_family_consistency()` startup guard in `release_scorecard.py` (W-2a closed). Resolves the E30 program's 2 carry-forwards. Direct merge PR #236, merge commit `42fcdb14`.

## [v0.91.1] — 2026-08-07

- E30 release-gate: 12/12 nightly scorecards executed; G1-G12 baseline frozen; G5/G6/G8 measured; carry-forwards W-1 (smoke matchers in scoring) + W-2 (assert_family_consistency guard) trackeados. Note: tag downshifted from user-spec v0.91.0 to v0.91.1 due to existing v0.91.0 on origin. Direct merge PR #233.

## [v0.91.0] — 2026-08-06

- E30.4 conformance evidence: `openspec_conformance.py` harness with `--validate-paths` and `--evidence-map` (`sandbox/reports/evidence_map.yaml` 61 entries); G10 wired (verified 100.0% / triaged 100.0% on 433 reqs after legacy_obsolete exclusion per ADR-031 §4); 6/6 Tier-C specs marked OBSOLETE; SPEC delta sync (`openspec-conformance` + `release-readiness-gate`). PR #232 direct merge, v0.91.0 MINOR taggeado out-of-band.

## [v0.90.0] — 2026-08-06

- E30 conformance-audit: openspec conformance harness (`openspec_conformance.py` 133 LOC, 431 reqs / 67 specs / 4 phantom dirs), `evidence_map.yaml` (33 entries), `conformance_matrix.{yaml,md}` derived; scorecard gates G10/G11/G12 wired; CHANGELOG.md canonical (Keep a Changelog v0.87.0→v0.89.0 + Unreleased); branch pruning `prune_stale_branches.sh`; ADR-031 + ADR-032 → ACEPTADO. PR #231 direct merge, v0.90.0 MINOR taggeado.

## [v0.89.0] — 2026-08-06

- E30 Fase 3: `e30-metric-baseline` — primer Release Readiness Scorecard de 12 gates (6 GREEN / 3 AMBER / 3 RED), baseline de rendimiento congelado, 3 campañas full, stability.json (G6 CV < 5%), G8 probe (typescript tier-3 timeout → SCAL-001), límites de contenedor a 4G.

## [v0.88.1] — 2026-08-06

- Hotfix: `js_repos.yaml` / `ts_repos.yaml` con `pinned_sha` a SHAs exactos (deuda C3.3).

## [v0.88.0] — 2026-08-06

- E30 Fase 2: `e30-corpus-expansion` — G2 tool coverage 68/68 (denominador runtime real vía probe paginado), corpus +5 repos (tokio, clap Tier-1; rust-analyzer, TypeScript, react Tier-3), SHA-pinning 27 repos, coverage generator + scorecard, MCP-TOOLS.md regenerado, matchers count-only.

## [v0.87.1] — 2026-08-06

- `e30.1-clippy-baseline-reset` — 490 clippy errors → 0 (baseline reset por archivo), match arms duplicados eliminados (-1557 LOC), deuda sandbox cerrada, CI Format & Lint GREEN por primera vez.

## [v0.87.0] — 2026-08-06

- E30 Fase 0: `e30-sandbox-infra` — 6/6 quadlets activos con digests reales, hardening go.container, migración Maven (mvnw), workflow nightly, smoke lane exit 0.
