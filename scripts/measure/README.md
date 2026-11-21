# scripts/measure

Instrumentos de medición. Ninguno forma parte del core ni del gate.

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

