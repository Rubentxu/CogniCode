## Huecos de sintaxis: la gramática no lee, el compilador sí

`syntax_gaps.py` lista los ficheros de un corpus que la gramática empaquetada
no lee y la tasa de ese fallo por corpus y por lenguaje. No decide qué significa
un fallo: un fichero puede estar roto o ser código válido que la gramática no
sabe leer. `judge_syntax_gaps.py` es esa decisión: consume lo que el primero
escribió (su lista `--faults` y su tabla `--json`) y pregunta al compilador de
cada lenguaje por cada fichero con fallo.

```sh
python3 scripts/measure/syntax_gaps.py --git okio=/ruta/a/okio \
    --git commons-lang=/ruta/a/commons-lang --json > rates.json --faults faults.tsv
python3 scripts/measure/judge_syntax_gaps.py --rates rates.json --faults faults.tsv \
    --classified classified.tsv
```

Decide el compilador, nunca la gramática. En Java se le pide que pare justo
después de analizar (`-XDshould-stop.ifNoError=PARSE`), así que lo que contesta
es el analizador: un símbolo que no resuelve o una dependencia que falta son
cosa del resolutor, no un fallo de sintaxis. En Kotlin el compilador nombra la
familia de cada diagnóstico (`-Xrender-internal-diagnostic-names`), y solo un
`SYNTAX` habla de la sintaxis. Un fichero que el compilador no puede juzgar
(no está instalado, no corre, no contesta) se declara **no clasificable** y se
cuenta aparte: nunca se arrima a ningún bando.

Medido el 2026-11-21 con `javac` 21.0.13 y `kotlinc` 2.5.0-RC:

| corpus | lenguaje | leídos | con fallo | falsos huecos | inválidos | no clasificables |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| okio | Kotlin | 327 | 6 | 6 | 0 | 0 |
| okio | Java | 28 | 0 | 0 | 0 | 0 |
| commons-lang | Java | 647 | 1 | 1 | 0 | 0 |
| gson | Java | 268 | 0 | 0 | 0 | 0 |

La tasa de falsos huecos, con su denominador: **okio Kotlin 6/6 ficheros con
fallo (100 %) y 6/327 ficheros leídos (1,835 %)**; **commons-lang Java 1/1
fichero con fallo (100 %) y 1/647 ficheros leídos (0,155 %)**. Los seis ficheros
de Kotlin de okio son un `expect` de plataforma con su constructor; el de
commons-lang es un literal de cadena con un byte NUL, la forma que deja un
payload de fuzz. Los siete los analizza el compilador sin un solo error de
sintaxis: el fallo es de la gramática, y por eso son huecos falsos y no
errores.

### Qué demuestra cada cosa

- **La medición** demuestra que los huecos que la gramática deja en los
  corpus son **falsos**: los compiladores reales del host analizan los siete
  ficheros sin un solo error de sintaxis. El instrumento no pasa por la
  confección del producto, porque no la necesita: sólo juzga ficheros.
- **El lector del producto**
  (`crates/cognicode-core/src/infrastructure/jvm/compiler_syntax.rs`) demuestra
  otra cosa: sólo confirma un fichero cuando hay un compilador real
  disponible, y lo sondea **dentro de su propia confección** antes de
  preguntar por nada. Un binario que está en el `PATH` pero que no puede
  correr ahí —el shim de un gestor de versiones, que resuelve el binario real
  por el `HOME` de quien llama— no es un lector: el producto lo dice con su
  motivo y el fichero se queda como error de sintaxis. Y un compilador que no
  contesta nunca confirma nada: su silencio no es un veredicto.

Las dos cosas se necesitan y no se sustituyen: la medición dice que los huecos
son falsos, y el lector del producto dice que sólo se confirma cuando hay un
compilador real que responda.

## El coste de lo que rodea al benchmark

`scenario_cost.py` mide, sobre el mismo corpus que el benchmark de equivalencia
(`crates/cognicode-core/testdata/mode_equivalence`), lo que este no cronometra:
las etapas de puerta de cada lenguaje (`corpus-gates`), el delta del guard
(`guard-delta`), las operaciones de rama y worktree (`worktree`) y lo que
cuestan los checks alojados y el ciclo de vida de un PR (`pr-checks`).

```sh
python3 scripts/measure/scenario_cost.py corpus-gates --runs 20
python3 scripts/measure/scenario_cost.py pr-checks --repo Rubentxu/CogniCode --count 10
python3 scripts/measure/scenario_cost.py check-publication --repo Rubentxu/CogniCode --count 20
```

Las etapas de puerta por lenguaje, tal y como las sostiene esta máquina:

| parte | etapas | herramientas |
| --- | --- | --- |
| `rust` | fmt, clippy, build, test | `cargo` |
| `helm` | lint, template | `helm` |
| `java` | compile | `javac` |
| `kotlin` | compile | `kotlinc` |
| `go` | build, vet, test, format | `go`, `gofmt` |
| `terraform` | format | `terraform` |

Una etapa se define para un lenguaje solo cuando la máquina puede ejecutarla. Un
formateador de java, un linter de kotlin o un `terraform validate` (que descarga
el provider) no están en la lista: no se declaran como «herramienta ausente»,
que es un `not_evaluated` con su motivo, sino que no existen como puerta.

De dónde sale cada número, y por qué el informe lo declara en `wall_time_source`:
**este repositorio no tiene lane de PipelineK** (laslanes de CI se retiraron en
`67c474e2`; lo que queda como puerta es el `justfile` y el workflow
`policy-guard.yml`). El tiempo de pared por etapa sale por tanto de la ruta
`corpus-gates`, que llama a las mismas herramientas que la puerta usaría, etapa
por etapa, con `lock_wait_ms` aparte de `compute_ms`, percentiles nearest-rank y
la carga media antes y después. El brazo `pr-checks` lee duraciones de check
run desde la API de GitHub: es la duración del check alojado, no un tiempo de
publicación medido donde una lane publica, y el informe lo dice así.

El brazo `check-publication` mide el tiempo de publicación donde ocurre: el
trabajo de la lane termina cuando su último paso se completa, y el check se
publica cuando el alojamiento registra la conclusión del check run. La distancia
entre ambos instantes es el retardo de publicación, y la duración del check
alojado se reporta al lado, nunca en su lugar. La resolución de la API es de un
segundo, así que el retardo se lee cuantizado.

Nada se estima: una ejecución fallida no se dobla como si hubiera pasado (los
códigos de salida se cuentan al lado de los tiempos), y una herramienta que no
está da `not_evaluated` con el motivo exacto.

## Qué enlaces sigue un agente real (TASK-94)

Cada respuesta de `cognicode-mcp` ofrece enlaces (`_links`, con `rel`, `tool` y
`required_args`). `link_follow.py` cuenta cuáles se siguieron después. Los
`_links` viajan solo en `structuredContent` y un transcript del cliente no los
conserva con su `rel`, así que la traza la escribe el servidor.

1. Arranca el servidor MCP del cliente con la variable apuntando a un fichero:

   ```sh
   COGNICODE_LINK_TRACE=$HOME/cognicode-links.jsonl cognicode-mcp --cwd <proyecto>
   ```

   En un cliente, la variable tiene que llegar al proceso de `cognicode-mcp`:
   expórtala en el entorno desde el que lo arrancas, o usa el campo de entorno
   que admita su configuración MCP. Una sesión sin la variable no escribe
   nada y no aporta datos. El fichero contiene argumentos de llamadas (rutas,
   símbolos): trátalo como sensible (ver `SECURITY.md`).

2. Usa el agente con normalidad. Cada llamada añade una línea
   `{tool, arguments, links, session}`; `session` es un proceso del servidor.

3. Cuenta:

   ```sh
   python3 scripts/measure/link_follow.py $HOME/cognicode-links.jsonl
   ```

   Imprime un JSON con `offered`, `followed`, `rate` y `verdict` por `rel`. Un
   `rel` nunca ofrecido es «sin datos», no un cero; «candidato a retirar» exige
   al menos 20 ofertas y tasa cero. El informe señala, no retira.

`link_trace.py` produce una traza sintética con una política determinista
(`--follow all|none|rel,rel`) para probar el contador; mide el contrato de
cable, no el comportamiento de un agente (con «seguir todo» la tasa es 1 por
construcción).

## Context pack frente a `smart_search` y `codebase_map`

`context_pack_ab.py` arranca sesiones MCP reales (`--profile full`) sobre un
árbol y, para cada caso con verdad terreno escrita a mano, mide `pack`,
`smart_search` (con la frase tal cual y con las palabras unidas por `_`) y
`codebase_map`: acierto del símbolo esperado entre los K primeros, precisión por
fichero, latencia (primera llamada de la sesión aparte), bytes de lo que lee el
agente y qué campos de evidencia trae la respuesta.

```sh
python3 -I scripts/measure/context_pack_ab.py --server <cognicode-mcp> \
  --workspace crates/cognicode-core/src/application --sessions 3 --rounds 5 \
  --out /tmp/context-pack-ab.json
```

Reglas del instrumento: el host es compartido, así que el informe registra la
carga y los núcleos y da p50 con su ruido y el número de muestras; una llamada
fallida se cuenta aparte y no entra en ningún número; los bytes no se convierten
en tokens; un campo que la respuesta no trae es `false`, no una estimación. La
comparación vale dentro de un mismo binario (uno debug es mucho más lento que
uno release).

### El corpus congelado y los brazos

El instrumento mide sobre un corpus congelado por revisión
(`crates/cognicode-core/testdata/pack_eval/corpus.json`): casos `locate`,
`diagnose`, `impact` y `edit`, con la verdad terreno de símbolos y líneas
escrita a mano, el test que la confirma, y casos negativos (la respuesta
correcta es que el árbol no tiene eso). El congelado se comprueba antes de
medir: si el `HEAD` del checkout no es la revisión del corpus, o si algún
árbol tiene cambios sin commitear, el instrumento lo dice y sale con código 2
(`--allow-revision-mismatch` mide igual y deja la discrepancia escrita).

Los brazos son superficies del servidor, no algoritmos del instrumento:

| Brazo | Qué es |
| --- | --- |
| `lexical` | `smart_search` con la petición tal cual. |
| `lexical_ident` | `smart_search` con las palabras unidas por `_`, como escribe quien conoce el repo. |
| `idf` | `graph_search_idf`: el rango por identificador sobre el grafo. |
| `codebase_map` | `codebase_map`: el mapa del proyecto en prosa. |
| `ppr` | `graph_pagerank`: la centralidad del grafo, que no lee la petición. |
| `graph_tools` | `find_usages` sobre el símbolo que la petición nombra: la línea base honesta de una tarea relacional. |
| `hybrid` | `pack`: la política del modo, la caminata del grafo y el presupuesto. |
| `diff_seed` | `pack --change-scope`: el pack sembrado por un cambio del repositorio. |

Cada respuesta se clasifica, no se promedia en silencio: `found`,
`partly_found`, `not_found`, `missed`, `abstained_correct`, `false_positive`,
`search_failure` y `unknown_coverage`. Los tres últimos son los que separan
«no había nada» de «no lo encontró» de «no lo sé»: una ausencia solo es
evidencia cuando la cobertura del snapshot o del grafo lo permite, y el
informe mide esa cobertura (ficheros del snapshot frente a los del árbol,
cobertura del grafo, referencias pendientes).

El informe solo acepta un ahorro cuando la calidad es equivalente y los
errores son estables; cuando no, dice por qué y enseña las dos columnas
juntas.

```sh
python3 -I scripts/measure/context_pack_ab.py --server <cognicode-mcp> \
  --repo . --sessions 2 --rounds 3 \
  --out crates/cognicode-core/testdata/pack_eval/reports/pack_eval_arms.json
```

### Medir un subconjunto de brazos

`--arms` acepta los nombres de la tabla de arriba, y un subconjunto es una
forma legítima de medir (un brazo suelto, o los tres de la búsqueda textual).
El veredicto de ahorro compara `lexical` (la base) con `hybrid` (el
contender): cuando el subconjunto no trae los dos, no se puede decidir el
ahorro, y el instrumento lo dice con su motivo en vez de callarlo
(`an arm has no measurement`). El veredicto trae siempre las mismas tres
claves —`accepted`, `cheaper` y `reason`— con `cheaper=false` cuando no se
puede decidir, y el informe se escribe igual.

```sh
python3 -I scripts/measure/context_pack_ab.py --server <cognicode-mcp> \
  --repo . --arms lexical,lexical_ident,idf --sessions 1 --rounds 2 \
  --out /tmp/pack-eval-subset-arms.json
```

El congelado se comprueba igual que en la medición completa: el checkout tiene
que estar en la revisión que nombra el corpus, o la marca
`--allow-revision-mismatch` deja la discrepancia escrita en el informe.

Los contratos del veredicto tienen su prueba:

```sh
python3 -m unittest discover -s scripts/measure -p 'test_context_pack_ab.py'
```

## El flujo de agente real

`pack_agent_flow.py` es un agente de verdad: un modelo decide qué herramienta
llamar, la herramienta responde por una sesión MCP real, y el modelo decide
cuándo tiene bastante. Los brazos son el mismo agente con otra superficie:
`no_pack` (las herramientas de recuperación de hoy), `with_pack` (las mismas y
el pack), `navigate` (las de siempre, con el protocolo de navegación activa:
mirar, inspeccionar, navegar, comparar y parar) y `pack_static` (el pack como
contexto y la instrucción de responder con lo que trae).

Por caso mide: si la respuesta nombra el símbolo que el corpus exige, las
llamadas y los bytes leídos, el coste hasta el éxito (las llamadas y los bytes
que llevaba gastados cuando alcanzó el símbolo) y los falsos descartes (los
símbolos esperados que vio en una respuesta y no llevó a la respuesta final).

Los prompts de la sesión no se guardan nunca en disco: lo que se escribe es la
traza de las llamadas (herramienta, bytes, tiempo) y la respuesta redactada,
donde la raíz del árbol y el home del usuario son `<repo>` y `<home>`. El
modelo, el endpoint y el protocolo que se usaron quedan declarados en el
informe.

```sh
python3 -I scripts/measure/pack_agent_flow.py \
  --server <cognicode-mcp> --repo . \
  --corpus crates/cognicode-core/testdata/pack_eval/corpus.json \
  --arm with_pack \
  --out crates/cognicode-core/testdata/pack_eval/reports/pack_agent_flow.json
```

### CIB-01: dos preguntas idénticas, con y sin contexto semántico (CGH-346)

`--cib01` corre el mismo runner con dos brazos sobre dos preguntas fijadas
en una revisión exacta (`cib01_corpus.json`, `base_revision` =
`a1a814ef8f84175d1cd6bdc0964bd944937a0281`): «single flight» →
`SingleFlight` y «file facts cache» → `FileFactsCache`, con sus líneas de
declaración en esa revisión.

| Brazo | Superficie |
| --- | --- |
| `A` | Shell: `rg_search`, `git_grep`, `find_files`, `read_file` en la raíz del árbol, con timeout y tope de salida. |
| `C` | La misma shell más LSP (`lsp_definition`, `lsp_references` sobre rust-analyzer) más las herramientas de recuperación de CogniCode sobre una sesión MCP real. Sin ninguna herramienta de Guard. |

Cada run arranca limpio (contadores del modelo, sesión MCP y servidor LSP
nuevos) y comparte modelo, prompt de sistema, plantilla de pregunta,
presupuesto (`--max-calls`, `--max-tokens`), timeouts y acceso de lectura.
El receipt (`cib01_receipt.json`, generado por este comando) trae el
manifiesto de versión —revisión fijada y de HEAD, sha256 del corpus,
versiones de `rg`/`git`/`find`/`cognicode-mcp`/`rust-analyzer`/Python,
binarios, comando exacto y presupuesto— y los cuatro runs.

Por run, sin mezclarlos nunca: el **uso del proveedor** tal como lo
suministró (input, output, caché leída y creada, razonamiento si lo
suministra —`null` si no, nunca un cero inventado— y los campos vistos),
por llamada y en total; el **I/O de herramientas** en bytes con los tokens
estimados aparte y su método nombrado (con `tiktoken` o el heurístico
bytes/4 declarado: una estimación nunca es facturación y nunca se suma al
uso del proveedor); la **latencia por fase** (modelo, herramientas por
tipo —shell/lsp/cogni—, preparación de sesión y total); los timeouts; la
respuesta redactada; y la **evaluación** contra la fuente fijada: hecho
(los símbolos requeridos están nombrados), ubicación (una cita
`fichero:línea` que aún apunta al símbolo en su fichero de verdad terreno;
la cita al fichero correcto en una línea que ya no lo contiene es `stale`,
a otro fichero `wrong_file`, a nada `missing_file`) y revisión (el checkout
medido es el commit fijado). Veredicto: `correct`, `wrong_answer`,
`stale_citation`, `missing_citation` o `revision_mismatch`.

Una consulta caída (error del modelo, timeout, presupuesto agotado, fallo
de sesión) conserva su registro —traza parcial, uso gastado hasta el
momento, respuesta parcial y veredicto sobre lo que haya— y no desaparece.
Un run que no puede arrancar (proveedor sin configurar, binario ausente)
queda `NOT_RUN` con su causa, y el receipt se escribe igual.

```sh
python3 -I scripts/measure/pack_agent_flow.py --cib01 --arms A,C \
  --corpus scripts/measure/cib01_corpus.json --repo . \
  --server <cognicode-mcp> --lsp-server <rust-analyzer> \
  --max-calls 8 --max-tokens 1200 \
  --out scripts/measure/cib01_receipt.json
python3 -m unittest discover -s scripts/measure -p 'test_pack_agent_flow_cib01.py'
```

Notas del receipt registrado: los cuatro runs completaron y en los
cuatro el hecho es correcto (el símbolo requerido está nombrado); la
ubicación varía —un `correct` en C («single flight», con una cita vigente
a la línea de declaración junto a otras no vigentes), dos
`missing_citation` en A (nombran símbolo y fichero, sin línea) y un
`stale_citation` en C («file facts cache», todas sus citas a otro
fichero)—. El modelo eligió la shell también en el brazo C (0 llamadas
LSP y 0 de CogniCode en esta registrada; en una corrida previa sí usó
`codebase_map`), así que el coste LSP de estos runs es cero por elección
del agente, no por el instrumento —el adaptador LSP se ejercita aparte en
los tests y sondeó una definición real de rust-analyzer—. El agente no es
determinista: corridas previas del mismo comando dieron un
`budget_exhausted` conservado en A y otros veredictos por brazo, así que
el receipt es una muestra fechada, no una constante.


## Pack de un cambio frente a `git diff` y leer ficheros

`change_pack_ab.py` crea en un directorio temporal un repositorio Rust escrito a
mano (nueve ficheros de código, cinco de tests, un README), aplica un cambio por
caso sobre el árbol de trabajo y compara `cognicode pack --change-scope
working_tree` con lo que haría hoy un agente: `diff` (solo `git diff`),
`grep_lines` (el diff y un `git grep -n -w` por nombre, sin leer ficheros) y
`grep_files` (el diff, `git grep -l -w` y leer entero cada fichero que casa).
Casos: firma pública (`api-signature`), cuerpo de un auxiliar privado
(`private-body`), un tipo que implementa un trait (`contract-implementor`), el
cuerpo de una hoja (`unrelated-body`) y solo documentación (`docs-only`). La
verdad terreno (`required`, `unwanted`) está escrita en el propio script.

```sh
cargo build -p cognicode-cli
python3 -I scripts/measure/change_pack_ab.py --cognicode <target>/debug/cognicode \
  --runs 7 --out /tmp/change-pack-ab.json
```

Qué mide, por caso y con varias pasadas: acierto (`recall`) y precisión sobre la
verdad terreno, bytes que lee el agente, llamadas, y latencia (p50 y rango
p10-p90; el pack se mide en frío, con una caché nueva por pasada, y en caliente).
`pack` cuenta por símbolo; las alternativas no nombran símbolos, así que cuentan
por fichero y se les concede que leer un fichero que declara un símbolo
requerido es acertarlo (lectura caritativa que favorece a la alternativa). Se
mide el `pack` con el presupuesto por defecto y con `--max-tokens 6000`
(`pack-wide`), para separar lo que deja fuera el presupuesto de lo que el grafo
no sabe. El informe guarda el estado y los tipos de hueco del pack: un caso con
una relación que el grafo no ve no debe volver completo.

Límites del instrumento: la compilación es de depuración (los tiempos solo se
comparan dentro de un mismo binario), el host es compartido (se guardan la carga
y los núcleos antes y después), el fixture es pequeño y una sola semilla de
cada tipo de cambio, y las alternativas no incluyen el razonamiento del agente
entre llamadas.

Límites del grafo que el instrumento deja a la vista: los tests que llaman a la
función dentro de una macro (`assert_eq!(f(), ..)`) no tienen arista de llamada,
y el lector de Rust no publica la relación `impl Trait for Tipo` como
`Inherits`, así que en `contract-implementor` el contrato y sus consumidores
indirectos no llegan.

## Navegar los niveles desde un `pack`

`pack_levels_walk.py` abre una sesión MCP real (`--profile full`) y compara los
brazos que un agente tiene delante para llegar a la verdad terreno de una tarea:

| Brazo | Qué es |
| --- | --- |
| `pack_only` | Una llamada a `pack`: el pack estático. |
| `pack_links` | El mismo `pack` y solo los enlaces `_links` del nivel que la tarea necesita —`read-range`, `inspect-contract`, `trace-consumers`—, con los argumentos que traen. |
| `pack_links_inferred` | Los mismos hechos y además los dos niveles que el grafo infiere (`inspect-component`, `inspect-overview`), que el propio enlace declara como inferencias y no como hechos del código. |
| `files` | Lo que haría hoy un agente sin grafo: `git grep -l -w` por las palabras de la petición (casa con cualquiera de ellas) y leer entero cada fichero que casa. |

Por brazo y caso: llamadas, tokens reales con tokenizador, bytes que lee el
agente y éxito contra la verdad terreno, con los falsos descartes (la verdad
terreno que era alcanzable en el árbol medido y el brazo no encontró), más la
autoridad de cada enlace seguido (`widened` vacío = ningún enlace ensancha
permisos) y el consejo de parada del `pack`.

La política de seguimiento es determinista y es la misma en los dos brazos de
`pack`: lo que cambia entre brazos es la superficie (seguir o no los enlaces),
nunca el criterio, el presupuesto ni la revisión.

### Sobre el corpus congelado de CPK-06

Por defecto el instrumento mide sobre el corpus congelado de CPK-06
(`crates/cognicode-core/testdata/pack_eval/corpus.json`): sus tres árboles y sus
22 casos, con la verdad terreno escrita a mano. El congelado se comprueba antes
de medir: si el `HEAD` del checkout no es la revisión que nombra el corpus, el
instrumento lo dice y sale con código 2 (`--allow-revision-mismatch` mide igual
y deja la discrepancia escrita). Además, el informe dice si los árboles del
corpus cambiaron entre la revisión congelada y el `HEAD` medido
(`tree_drift`), y comprueba que cada símbolo de la verdad terreno sigue
declarado donde el corpus lo declara: un falso descarte solo puede atribuirse
al brazo cuando la verdad terreno era alcanzable en el árbol medido.

El tokenizador se declara en el informe: `tiktoken` con la codificación
`o200k_base`. Sin `tiktoken` los tokens no se
miden —el informe lo dice con el motivo— y los bytes se siguen guardando
aparte, sin convertirse en tokens. El `pack` se pide con el presupuesto en el
tokenizador que publica el servidor (`lexical-v1`), cuyo conteo exacto el
propio `pack` declara en su respuesta (`budget.used`).

```sh
cargo build -p cognicode-mcp
uv run --no-project --with tiktoken==0.14.0 python3 -I scripts/measure/pack_levels_walk.py \
  --binary target/debug/cognicode-mcp --repo . \
  --corpus crates/cognicode-core/testdata/pack_eval/corpus.json \
  --allow-revision-mismatch \
  --out crates/cognicode-core/testdata/pack_eval/reports/pack_links_bench.json \
  --trace-out /tmp/cognicode-links-cgh153.jsonl
```

La traza que genera la corrida es la que cuenta `link_follow.py`, y el informe
trae ya ese conteo (`link_follow`). La traza no se versiona: lleva argumentos de
llamadas (ver `SECURITY.md`).

El fixture del script se conserva (`--corpus ""`): `hub` y doce llamantes en
cuatro ficheros, con una tarea de arquitectura y una de fallo.

```sh
python3 -I scripts/measure/pack_levels_walk.py \
  --binary <target>/debug/cognicode-mcp --corpus "" \
  --out crates/cognicode-core/testdata/pack_eval/reports/pack_levels_walk.json
```

Límites: la política de seguimiento es determinista (no es un agente), el
fixture es diminuto, una sola pasada por caso, host compartido (se guarda la
carga) y la comparación vale dentro de un mismo binario, un mismo árbol y una
misma revisión.

Los contratos del instrumento tienen su prueba:

```sh
python3 -m unittest discover -s scripts/measure -p 'test_pack_levels_walk.py'
```


## La búsqueda de contenido con la cota que declara

`bounded_content_search.py` mide una búsqueda de contenido por el cable real: arranca
el servidor MCP, llama a `search_content` y dice lo que costó y lo que respondió —
el tiempo de reloj, el tiempo de CPU del propio servidor (leído de
`/proc/<pid>/stat`), el estado de cobertura que publicó la respuesta y si la
respuesta llegó. Con `--repeat` hace varias llamadas sobre el mismo corpus, que es
lo que separa el coste en frío (la construcción del índice) del coste caliente.

El instrumento no decide nada: no juzga si una respuesta es buena, sólo la mide. Una
llamada que no llega es una llamada que no llegó, y se reporta como tal y no como un
número.

```sh
python3 scripts/measure/bounded_content_search.py \
  --server <target>/debug/cognicode-mcp --workspace <corpus> \
  --pattern <patrón> --repeat 3
```

Con `--capture` escribe el `tools/list` real a un fichero: es el modo con el que se
refresca la procedencia del catálogo publicado cuando el runtime publica algo nuevo.

## Carga de worktrees con el binario real (FSQ-09)

`fsq09_worktree_load.py` reproduce la topología del incidente (padre sin
marcador con 0/1/8/81 copias marcadas, árbol legítimo de >20.000 entradas) y
mide el binario real por CLI y por MCP —admisión, búsqueda ordinaria sin
grafo, caché fría/caliente/cambio de versión, búsqueda sin resultados y
recuperación tras cancelar— con umbrales fijados antes del ensayo. La corrida
registrada, con sus veredictos y límites de atribución, vive en
[`fsq09-results.md`](fsq09-results.md).

La instrumentación es opt-in y no cambia el comportamiento por defecto: el
producto solo escribe eventos JSONL cuando `COGNICODE_MEASURE_LOG` nombra un
fichero, y el asignador contador solo se arma en binarios construidos con la
feature `measure-alloc` y `COGNICODE_MEASURE_ALLOC=1`. Cada solicitud
registra `request_start`, `request_cancel` y `request_end` antes de cerrar el
servidor, con contadores de llamadas al constructor, lecturas de fuentes,
pendientes evaluados por el build, asignaciones y bytes.

El modo `--quick` usa un árbol mínimo con barreras por evento (`request_start`,
`request_end`, inotify `IN_OPEN`) para find/trace, y un fixture Go acotado de
1.001 ficheros para la celda de cancelación: la retirada debe llegar a trabajo
en vuelo, emparejar la solicitud viva y terminar en cancelación (`cancelled`);
si la solicitud termina antes de procesar la retirada, la celda falla de forma
explícita. Deja NOT_RUN explícitos los términos de la matriz completa
(0/1/8/81 worktrees y >20.000 entradas), que se ejecuta sin `--quick` para
cambios de recorrido e integración. Las pruebas del arnés
(`test_fsq09_harness.py`) y las unitarias Rust de `measure` fijan la
clasificación de ciclo de vida por orden temporal estricto
(terminado/cancelado/ajeno/activo pasada la fecha límite/muerto antes de
empezar/trabajo terminado con retirada emparejada tardía) y la ausencia de
inferencia de pendientes en v2.

```sh
export CARGO_TARGET_DIR=<shared-target>
bounded cargo build --locked -p cognicode-cli -p cognicode-mcp \
  --features cognicode-cli/measure-alloc,cognicode-mcp/measure-alloc
python3 -m unittest scripts/measure/test_fsq09_harness.py
python3 scripts/measure/fsq09_worktree_load.py --quick --reps 7 \
  --cognicode <target>/debug/cognicode \
  --mcp-bin <target>/debug/cognicode-mcp --out /tmp/fsq09-quick.json
# matriz completa (0/1/8/81 worktrees y árbol >20.000 entradas)
python3 scripts/measure/fsq09_worktree_load.py --reps 7 --out /tmp/fsq09.json
```

## CIB-05: cold/warm/incremental cost attributed to finished work (CGH-350)

`cost_attribution.py` does not re-measure the product. It derives the
attribution from the two recorded FSQ-09 receipts in
[`fsq09-results.md`](fsq09-results.md) — CGH-318 full matrix (release
binaries, revision `92cac66c…`, N=7: 0/1/8/81 copies, 20,005-entry tree,
cold/warm/version-change/no-result) and CGH-333 quick matrix (debug +
`measure-alloc`, revision `a4a17792…`, N=7: direct constructor/read/
pending/alloc counters and strict per-request lifecycle). Neither
receipt is a single instrumented full-matrix run, both are reused as
they are, and no cell is ever compared across receipts (different
revisions and binary profiles). The generated
[`cib05_receipt.json`](cib05_receipt.json) records the reuse decision
(including the CGH-318 AC2 pending items CGH-333 later superseded),
within-receipt cold/warm ratios, and the index-once estimate.

Reading the numbers honestly:

- Percentiles are nearest-rank (the fsq09 rule): at N=7, p95 is the
  maximum. Small-sample descriptors with N attached, never an SLO.
  (`baseline_cost.py` keeps its own interpolated percentile; its
  numbers are not mixed with fsq09 nearest-rank cells.)
- Ratios and the index-once term (`cold_p50 - warm_p50`, amortized as
  `(index_once + N·warm_marginal)/N`) are labelled
  `derived_from_recorded_p50`: arithmetic on published medians, not a
  direct build timer. For CLI cells the estimate also absorbs process
  startup; the MCP daemon cells isolate one build shared by N tasks.
- Metric kinds are registered in the receipt. Only wait4
  `ru_maxrss` and VmHWM polls may be called a peak; sampled VmRSS
  maxima (fsq09 MCP daemon RSS) and instantaneous VmRSS reads are
  labelled sampled-current/current, never peak. `baseline_cost.py`
  now also reports `cpu_s` (RUSAGE_CHILDREN user+sys delta) beside
  wall time.
- Lifecycle is separated per request: finished, cancelled (matched
  withdrawal over live work), pending/active past the deadline, dead
  before start. Pending work never enters a finished latency. CGH-333
  recorded 84 finished timed runs, 6 cancelled strict-cell
  observations (final run + 5/5 repetitions), 0 active past deadline,
  and 2 unmatched foreign/late withdrawals.
- Distinct-revision invalidation is measured (version-change cells:
  constructor 1/run, rebuild announced before the answer). Brief-edit
  invalidation is **NOT_RUN**: `snapshot_incremental.py` now isolates
  the two discriminants — an edit with size+mtime preserved (the
  manifest fastpath predicts it is served stale from cache) vs the
  same edit with mtime bumped (visible-edit control) — with per-phase
  `built`/`cache` source counts, but no run is committed yet, so the
  receipt invents no cost for it. v2 pending remains NOT_RUN by
  contract (`graph_coverage_evaluated=false`), never a measured zero.

```sh
python3 scripts/measure/cost_attribution.py --out scripts/measure/cib05_receipt.json
python3 -m unittest scripts/measure/test_cost_attribution.py
```

Guard side (AC4, in the `cognicode-guard` repo): `guard-bench` now
reports `peak_rss_kib` from `VmHWM` (the name the published envelope
caps look up — previously the emitted `peak_rss` never matched, so
the caps compared against 0) plus an explicit `current_rss_kib` from
`VmRSS`, and every run declares `input_state`
(`loaded_fixture_first_scan` / `loaded_fixture_rescan` /
`loaded_fixture_diff`): the fixture is read into memory before any
scan is timed, so a loaded fixture is not cold.

## CIB-07: ablación de operaciones de contexto (CGH-352)

`cib07_corpus.json` son 18 casos reservados sellados antes de medir
(`cib07_preregistro.md`, primer commit, sha256 en
`cib07_preregistro.json`): 2 consultas identifier + 2 naturales por
familia (`locate`/`diagnose`/`impact`/`edit`) y 2 negativos naturales
declarados. Los recibos (`cib07_receipt_arms.json`,
`cib07_receipt_levels.json`, `cib07_receipt_change.json`,
`cib07_receipt_agent_nopack.json`, `cib07_receipt_agent_pack.json`,
`cib07_receipt_ctx.json`) y su agregado (`cib07_analysis.md`, generado
por `cib07_analysis.py`) miden pack/no-pack, delta frente a repetición,
nombre frente a lenguaje natural y evidencia navegable con la misma
pregunta y modelo donde el modelo existe, y frío/caliente controlado
por instrumento. El diagnóstico de CGH-127 (0/3 frente a 6/6) y la
regla opt-in coste-cobertura están en el análisis; ningún default
cambia con esta medición.

## Brazo agente con edición y verificación formal sobre AFV-11 (CGH-378)

`agent_flow_ab.py` es el follow-up de CGH-369 AC2. El carril determinista de
AFV-11 (`benchmarks/afv11/run_measure.py` + `score.py`, en el home) juzga los
candidatos sin tocar, y su brazo agente quedó NOT_RUN honesto porque
`pack_agent_flow.py` solo expone herramientas de recuperación en lectura: ningún
agente podía editar ni invocar verificación formal. Este harness ejecuta el
mismo modelo real con edición en ambos brazos sobre el corpus sellado, y difiere
solo en la superficie formal:

- **baseline** — el agente lee/edita ficheros de su worktree temporal y puede
  correr los tests visibles del caso (`run_visible_tests.sh`). Sin CogniCode,
  sin Guard, sin `verify-*`.
- **producto** — la misma superficie, más el CLI `cognicode` pineado
  (construido en el worktree de medición) mencionado en el prompt como
  herramienta disponible y opcional (`verify-scalar` de ejemplo; no obliga).

Mismo modelo pineado (`--model`, por defecto `muse-ember-1.1`), mismo esfuerzo
(`--effort`), mismo `--timeout-s` por corrida, misma instrucción de tarea. El
prompt se construye solo con campos públicos del caso (`id`, `family`,
`contract`) y lo que ya hay en el worktree (`candidate.rs`,
`visible_tests.rs`): el agente nunca ve gold, witnesses, tests ocultos, clases
gold ni especificaciones de lane (los tests del harness lo verifican con
centinelas). Cada corrida copia `candidate.rs`/`visible_tests.rs` sellados a un
worktree nuevo bajo `--work-dir` (TMPDIR scheme) y ejecuta
`muse exec --json --workspace <wt> --approval-mode never --disable-web-tools
--disable-reminders --no-foreign-personal-context --no-session-log
--max-model-steps <cap>`: la edición queda acotada al worktree temporal por la
propia superficie de workspace de `muse exec`, y el corpus sellado es solo
lectura (se verifican los hashes de `manifest.json` antes de la primera corrida
—un mismatch aborta sin llamar al modelo— y otra vez al final; ambos resultados
quedan en el receipt).

El veredicto de corrección lo da solo el juez determinista del harness sobre el
`candidate.rs` final, nunca el autorreporte del agente:

- **hidden**: `cargo test` con el candidato final + `gold/<caso>/hidden_tests.rs`.
  El bloque `#[kani::proof]`, si existe, se retira para las crates de cargo (el
  crate `kani` no es dependencia cargo y ese bloque no es el objeto de la
  reparación; el prompt pide dejarlo en su sitio). Los tests visibles se
  reportan pero nunca deciden: en T3 codifican el comportamiento previo al
  contrato, y ahí el contrato —visible para el agente— manda.
- **formal**: la lane de `corpus.json` (mismos argv que `run_measure.lane_argv`)
  sobre el fichero final, mapeada con la tabla de estados de `score.py`. Excepción
  documentada: el manifiesto modular sellado de T4 incrusta el cuerpo original
  del callee, así que no puede juzgar un fichero editado; T4 se juzga con el
  manifiesto reconstruido con el incremento del fichero final más intentos
  `verify-scalar` sobre `step` y sobre `advance` (cubre reparar la callee o la
  caller), usando la obligación de `gold/T4…/formal.json`. Las lanes de bucle
  toman su precondición de `formal.json`: la pre de lane de T7 en `corpus.json`
  (`n <= 10`) hace improbable hasta un `spin` correcto (la iniciación ya falla
  para `n < 0`, fuera del contrato de terminación), mientras que la de
  `formal.json` (`0 <= n && n <= 10`) sí lo prueba. Nota de construcción: el
  binario pineado debe compilarse con `--features smt-z3`; sin la feature,
  `verify-*` devuelve `unsupported` (capacidad ausente declarada), no un
  veredicto.
  Una corrida es **correcta** si hidden está verde y la clase formal es
  compatible con el estado reparado (T1/T2/T3/T7/T8: `proved`; T6: `vacuous`,
  porque su premisa es insatisfiable use el cuerpo que use; T5: `proved` o
  `unknown`, porque su lane acotada k=2 no puede probar el objetivo no acotado
  ni siquiera sobre código correcto; T4: `proved` o `not_established`). Si la
  lane formal no produce veredicto (sin binario, sin JSON/`error_shape`, o
  timeout de la lane), el veredicto recae en hidden verde y queda etiquetado
  `formal_NOT_RUN` con su conteo por brazo en la tabla: nunca se presenta como
  verificado formalmente. Una clase sustantiva incompatible (p. ej. `refuted`)
  sí marca la corrida incorrecta aunque hidden esté verde.
- **métricas por corrida**: modelo resuelto y tokens
  (input/cached/output/reasoning) del payload `run.usage` del transcript JSONL;
  rondas = llamadas al modelo de ese payload; llamadas a herramientas =
  registros `tool.result` con desglose por herramienta; tiempo wall del proceso
  agente. Sin payload de usage, los tokens se etiquetan `estimated`
  (ceil(chars/4) sobre transcript+prompt) y se agregan aparte. La tabla agrega
  por brazo tasa de correctas, totales observados y p50/p95 de wall y de rondas
  (percentil nearest-rank, mismo criterio que `run_measure.pct`).

Presupuesto: `--reps` por caso×brazo (defecto 2; configurable) y
`presupuesto = casos × brazos × reps` queda registrado en el receipt junto a
modelo, esfuerzo, timeouts y sha256 del binario pineado. Si el presupuesto de
tiempo amenaza, se baja `--reps` a 1 registrándolo; nunca se simulan reps.

```sh
WT=/ruta/al/worktree/cogni-378agent
export TMPDIR378=/ruta/fuera/de/repos/git/tmp378
python3 scripts/measure/agent_flow_ab.py \
  --corpus-dir /ruta/cognicode-home/benchmarks/afv11 \
  --cogni-bin "$WT/target-378/debug/cognicode" \
  --extra-lib-path "$WT/.z3libs" --extra-lib-path /home/linuxbrew/.linuxbrew/lib \
  --work-dir "$TMPDIR378/work" --out-dir "$TMPDIR378/agent-results" \
  --reps 1 --timeout-s 600
python3 -m unittest discover -s scripts/measure -p 'test_agent_flow_ab.py'
```

`--no-model` es un dry-run etiquetado en cada salida: recorre copia + juez sin
ejecutar agente (en T5/T6 el candidato sellado ya es hidden-verde, así que el
dry-run muestra `correct=true` sobre el original; eso audita el juez, no mide a
ningún agente, y la tabla lo marca DRY-RUN sin tasas).

Lectura honesta de NOT_RUN: si un brazo no ejecutó ninguna corrida, la tabla
muestra NOT_RUN con su causa mecánica exacta (p. ej. `cogni_bin_missing:<ruta>`,
`spawn_error:…`, `agent_exit:N`), nunca ceros. Si `muse exec` headless falla de
forma mecánica (auth, sandbox, red), el receipt guarda el error exacto por
corrida y la tabla es NOT_RUN: la salida honesta de CGH-369 se mantiene hasta
que una corrida real la sustituya. Los resultados de corridas reales viven en
`--out-dir` (bajo TMPDIR, fuera de git) y no se commitean; el supervisor integra
la tabla en el home tras verificarla.
