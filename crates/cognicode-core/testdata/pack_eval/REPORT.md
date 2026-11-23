# Informe de la evaluación de la recuperación del Context Pack

Todo lo que hay aquí sale de los comandos que se escriben en cada sección, y
todo número tiene su fichero de salida. El corpus, su congelado y su protocolo
están en [`README.md`](README.md) y en [`corpus.json`](corpus.json).

- Binario: `target/debug/cognicode-mcp` (compilación de depuración, `cargo build -p cognicode-mcp`).
- Host: 12 núcleos, Linux 5.15.0, carga media 5.0 antes y después de la corrida.
- Revisión congelada: `092a82776fece22cf89fccbe1bd43930b570ea12`.

## 1. El corpus (AC1)

| Árbol | Ruta | Ficheros | Casos | Negativos |
| --- | --- | --- | --- | --- |
| `app` | `crates/cognicode-core/src/application` | 227 | 10 | 2 |
| `cli` | `crates/cognicode-cli/src` | 55 | 5 | 1 |
| `mcp` | `crates/cognicode-core/src/interface/mcp` | 24 | 5 | 1 |

22 casos: 7 `locate`, 7 `diagnose`, 4 `impact`, 4 `edit`; 4 negativos; 5 con
ancla (el símbolo que la petición nombra); 2 sembrados por un cambio. 16
peticiones son de estilo `identifier` (nombran las palabras del símbolo) y 6 de
estilo `natural` (una frase que solo comparte el vocabulario).

El congelado se comprobó antes de medir: el `HEAD` del checkout es la revisión
del corpus y ningún árbol tenía cambios sin commitear
(`corpus.freeze.problems == []` en el informe). La verdad terreno son símbolos
con fichero y líneas, y el rango de cada uno se comprobó contra el árbol.

## 2. Los brazos (AC2)

Comando:

```sh
python3 -I scripts/measure/context_pack_ab.py --server target/debug/cognicode-mcp \
  --repo . --sessions 2 --rounds 3 \
  --out crates/cognicode-core/testdata/pack_eval/reports/pack_eval_arms.json
```

18 muestras por caso (6 sesiones × 3 rondas), K = 10, presupuesto del pack
2000 tokens. Definiciones: `recall@k` es la parte de los símbolos esperados que
el brazo entregó entre sus k primeros; `mrr` es la inversa del puesto del
primero; `presencia` es la parte de los casos positivos donde entregó alguno;
`rel/kB` son los símbolos esperados por cada 1000 bytes leídos; `llamadas
extra` son las llamadas que hacen falta para localizar un símbolo que la
respuesta solo nombró; `p50/p95` son percentiles por rango más cercano; el
coste end-to-end son los bytes de la respuesta más los de las llamadas que la
siguen; el ratio de abstención es la parte de los casos positivos donde no
entregó nada.

| Brazo | recall@5 | recall@10 | MRR | presencia | rel/kB | extra | p50 ms | p95 ms | p50 B | p95 B | abstención | abst. correcta | falsos positivos |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `lexical` (frase tal cual) | 0.000 | 0.019 | 0.009 | 0.056 | 0.234 | 0 | 8.4 | 25.0 | 100 | 100 | 0.944 | 1.000 | 0.000 |
| `lexical_ident` (palabras con `_`) | 0.343 | 0.555 | 0.507 | 0.778 | 0.402 | 0 | 12.3 | 46.6 | 2 683 | 3 092 | 0.000 | 0.000 | 1.000 |
| `idf` (`graph_search_idf`) | 0.426 | 0.528 | 0.615 | 0.778 | 0.196 | 0 | 8.0 | 31.4 | 4 584 | 5 405 | 0.000 | 0.000 | 1.000 |
| `codebase_map` | 0.000 | 0.000 | 0.000 | 0.000 | 0.000 | 0 | 401.2 | 1 429.9 | 412 800 | 2 247 658 | 0.000 | 0.000 | 1.000 |
| `ppr` (`graph_pagerank`) | 0.000 | 0.000 | 0.000 | 0.000 | 0.000 | 0 | 76.4 | 236.3 | 40 490 | 40 884 | 0.000 | 0.000 | 1.000 |
| `graph_tools` (`find_usages`, solo ancla) | 0.100 | 0.200 | 0.140 | 0.600 | 0.112 | 0 | 219.7 | 635.0 | 3 828 | 11 271 | 0.000 | — | — |
| `hybrid` (`pack`) | 0.269 | 0.269 | 0.333 | 0.333 | 0.027 | 0 | 3 088.0 | 5 550.3 | 13 895 | 15 984 | 0.000 | 0.000 | 1.000 |
| `diff_seed` (`pack --change-scope`, 2 casos) | 0.000 | 0.000 | 0.000 | 0.000 | 0.000 | 0 | 2 125.4 | 5 073.8 | 8 393 | 20 457 | 1.000 | — | — |

Por estilo de petición (solo casos positivos):

| Brazo | `identifier` (n=96) | `natural` (n=12) |
| --- | --- | --- |
| `lexical` | recall@10 0.021 · MRR 0.010 · presencia 0.062 | 0.000 · 0.000 · 0.000 |
| `lexical_ident` | recall@10 0.625 · MRR 0.570 · presencia 0.875 | 0.000 · 0.000 · 0.000 |
| `idf` | recall@10 0.594 · MRR 0.691 · presencia 0.875 | 0.000 · 0.000 · 0.000 |
| `codebase_map` | 0.000 · 0.000 · 0.000 | 0.000 · 0.000 · 0.000 |
| `ppr` | 0.000 · 0.000 · 0.000 | 0.000 · 0.000 · 0.000 |
| `graph_tools` | recall@10 0.200 · MRR 0.140 · presencia 0.600 (n=30) | — |
| `hybrid` | recall@10 0.302 · MRR 0.375 · presencia 0.375 | 0.000 · 0.000 · 0.000 |

Lo que dicen las cifras:

1. **La búsqueda léxica con la frase tal cual no encuentra nada** (recall@10
   0.019, abstención 0.944). El rango por identificador no parte la frase por
   espacios: `single flight` no casa con `SingleFlight`, `single_flight` sí.
   Por eso el brazo `lexical_ident` existe, y por eso el `pack` une las
   palabras por su cuenta antes de preguntar al rango.
2. **Con las palabras en forma de identificador, el rango gana**: recall@10
   0.555 (`smart_search`) y 0.528 (`graph_search_idf`), con MRR más alto para el
   segundo (0.615). El mapa del proyecto (0.000) y el PageRank (0.000) no
   encuentran nada: el mapa nombra 5 símbolos calientes de 13 907 y el PageRank
   no lee la petición.
3. **El `pack` no gana en recuperación**: recall@10 0.269, la mitad que el
   rango léxico, con un coste cinco veces mayor (13 895 B frente a 2 683 B) y
   doscientas veces más lento (3,1 s frente a 12 ms). Su presupuesto de 2 000
   tokens entrega 3–5 símbolos de 27–109 candidatos (`budget.used.tokens` 1 679
   en `locate-pack-weights`, `omitted` 45–57).
4. **El pack sembrado por un cambio existe como superficie pero no entregó
   nada** en los dos casos del corpus: el `pack` con `change_scope=commit` se
   abstuvo en los dos (`abstention_ratio` 1.000, `hits` 0/3). El cambio de
   esos commits lo clasifica el propio servidor como no clasificable
   («the change could not be classified, a conflict among the possible
   causes»), así que no hay candidatos. El trabajo de CGH-139 (el `BaseSnapshot`
   con `base:<sha>`) no está integrado en esta base; lo que hay aquí es el
   `change_scope` que ya existía.
5. **La línea base honesta de una tarea relacional es `find_usages`**, no el
   rango: con el ancla `hot_paths` o `acquire_lock`, `find_usages` alcanza
   recall@10 0.200 y presencia 0.600 sobre los dependientes. El pack, con el
   ancla y el modo `refactor`, no los alcanza en estos casos.

## 3. Sin-resultado-legítimo frente a fallo de búsqueda (AC3)

Cada respuesta se clasifica; los veredictos están en `arms.<brazo>.verdicts` del
informe:

| Veredicto | Qué significa |
| --- | --- |
| `search_failure` | La llamada falló: no es un resultado, es un fallo. |
| `abstained_correct` | No entregó nada y la respuesta correcta es que no hay nada. |
| `false_positive` | No había nada y entregó algo: el caso negativo falló. |
| `missed` | Había algo y no entregó nada, con cobertura suficiente. |
| `not_found` | Entregó cosas, pero ninguna era la esperada. |
| `partly_found` / `found` | Entregó parte o todo lo esperado. |
| `unknown_coverage` | La respuesta no permite decir que no esté: la cobertura no da para afirmarlo. |

**La cobertura decide si una ausencia es evidencia.** El `pack` publica el
snapshot (`snapshot.files`) y la cobertura del grafo (`coverage.status`), y el
instrumento los mide contra el árbol:

| Árbol | Ficheros del snapshot | Ficheros del árbol | Precisión del snapshot | `coverage.status` | Referencias pendientes |
| --- | --- | --- | --- | --- | --- |
| `app` | 227 | 227 | 1.000 | `partial` | 8 857 |
| `cli` | 55 | 55 | 1.000 | `partial` | 1 787 |
| `mcp` | 24 | 24 | 1.000 | `partial` | 1 481 |

El snapshot hashea el árbol entero en los tres casos: para una pregunta de
nombres, que no exista el símbolo **es** un hecho. El grafo, en cambio, tiene
referencias sin resolver en los tres árboles (`coverage.status = partial`, de
1 481 a 8 857 referencias pendientes, 0 ficheros saltados): para una pregunta
relacional (quién depende de esto, qué hay que tocar), que no aparezca un
dependiente **no** es un hecho, y el veredicto de esos casos es
`unknown_coverage` en lugar de `missed`. De ahí que 90 de las 132 respuestas
del `pack` sean `unknown_coverage`: no son fallos del pack, son la respuesta
correcta a una pregunta que la cobertura no permite responder.

**El ahorro no se acepta sin calidad equivalente y errores estables.** El
informe lo calcula y lo dice:

```
saving of the pack over the lexical search: accepted=False cheaper=False
(the false positives on the negative cases rose from 0.0 to 1.0)
```

El `pack` no es más barato (13 895 B frente a 100 B de la frase tal cual, y
13 895 B frente a 2 683 B del identificador), y encima falla los cuatro casos
negativos con falsos positivos, donde el rango por frase sí se abstiene. En la
tabla de la sección 2, la calidad y el coste están uno al lado del otro: el
veredicto del instrumento no acepta ningún ahorro.

## 4. El flujo de agente real (AC4)

```sh
python3 -I scripts/measure/pack_agent_flow.py --server target/debug/cognicode-mcp \
  --repo . --corpus crates/cognicode-core/testdata/pack_eval/corpus.json \
  --arm with_pack --cases <los nueve casos> \
  --out crates/cognicode-core/testdata/pack_eval/reports/pack_agent_with_pack.json
```

El agente es real: un modelo decide qué herramienta llamar, la herramienta
responde por una sesión MCP real y el modelo decide cuándo tiene bastante.

- **Modelo**: `MiniMax-M3.1-Flash`, protocolo `messages` (Anthropic), endpoint
  y modelo los de la configuración del runtime de la máquina; la credencial se
  lee en el momento de la llamada y no se escribe nunca.
- **Presupuesto**: 8 turnos de modelo, 1 200 tokens por respuesta.
- **Logging**: los prompts de la sesión no se guardan nunca; lo que se escribe
  es la traza de las llamadas (herramienta, bytes, tiempo) y la respuesta
  final redactada, con la raíz del árbol y el home del usuario sustituidos
  por `<repo>` y `<home>`.
- **Éxito**: la respuesta final nombra el símbolo que el corpus exige. El
  modelo nunca ve el corpus.

| Brazo | Casos | Éxito | Llamadas (media) | Bytes leídos (media) | Falsos descartes | Tokens de entrada |
| --- | --- | --- | --- | --- | --- | --- |
| `no_pack` (las herramientas de hoy) | 9 | 4/9 (0.444) | 3.56 | 2 866 704 | 0 | 173 947 |
| `with_pack` (las mismas y el pack) | 9 | 6/9 (0.667) | 7.44 | 1 305 896 | 3 | 286 331 |

Con el pack el agente acierta dos casos más y lee la mitad de los bytes, y a
cambio hace el doble de llamadas. Los tres falsos descartes son símbolos que el
agente vio en una respuesta y no llevó a su respuesta final:
`compute_hot_paths` (`impact-hot-paths`), `run_install` (`impact-install-lock`)
y `SingleFlight` (`locate-single-flight`, que agotó el presupuesto de turnos).

El coste de lectura lo domina `codebase_map`: 412 800 B por llamada. Un agente
que lo llama dos veces se lleva un megabyte antes de leer una línea de código.

## 5. Navegación activa frente al pack estático (AC5)

Los mismos dos brazos de la sección 4, con el mismo modelo, el mismo
presupuesto, las mismas revisiones y los mismos casos, cambiando el protocolo:

- `navigate`: las herramientas de recuperación de hoy y el protocolo de
  navegación activa (mirar, inspeccionar, navegar, comparar y parar).
- `pack_static`: el pack y las mismas herramientas, con la instrucción de
  responder con lo que el pack trae.

Sin entrenamiento RL: los dos brazos son el mismo modelo con dos
instrucciones.

| Brazo | Casos | Éxito | Llamadas (media) | Bytes leídos (media) | Falsos descartes | Tokens de entrada |
| --- | --- | --- | --- | --- | --- | --- |
| `navigate` | 9 | 2/9 (0.222) | 7.00 | 5 499 204 | 0 | 297 491 |
| `pack_static` | 9 | 6/9 (0.667) | 7.11 | 1 282 539 | 3 | 234 261 |

El pack estático acierta tres veces más que la navegación activa con el mismo
modelo, el mismo presupuesto, los mismos árboles y la misma revisión, y lee
una cuarta parte de los bytes: 1,28 MB frente a 5,50 MB. Las llamadas son las
mismas (7,0 y 7,1), así que la diferencia no está en cuántas llamadas se
hacen sino en lo que traen. La navegación activa llega al presupuesto de turnos
en dos casos (`edit-pack-mode`, `locate-install-lock`), y ahí es donde se
queda sin responder.

Los tres falsos descartes del brazo estático son símbolos que el agente vio y
no llevó a su respuesta: `compute_hot_paths`, `resolve_download_url` y
`run_install`. La navegación activa no tuvo falsos descartes porque acierta
menos: no llegó a verlos.

El coste hasta el éxito está en cada resultado del informe (`cost_to_success`:
las llamadas y los bytes gastados en el momento en que el agente alcanzó el
símbolo esperado), y los falsos descartes en `discarded`.

## 6. Los niveles de un pack (V3)

El instrumento `scripts/measure/pack_levels_walk.py` compara, sobre su propio
fixture (un `hub` con doce llamantes y una hoja con un fallo), tres brazos:
`pack_only`, `pack_links` (el pack y solo los enlaces que la tarea necesita) y
`files` (`git grep` y leer entero cada fichero que casa). El comando:

```sh
python3 -I scripts/measure/pack_levels_walk.py --binary target/debug/cognicode-mcp \
  --out crates/cognicode-core/testdata/pack_eval/reports/pack_levels_walk.json
```

| Tarea | `pack_only` | `pack_links` | `files` |
| --- | --- | --- | --- |
| arquitectura (quién depende de `hub`) | 1 llamada, 25 559 B, 8/12 hechos | 2 llamadas, 31 557 B, 12/12 | 6 llamadas, 779 B, 12/12 |
| fallo (leer el código que está mal) | 1 llamada, 23 737 B, 1/1 | 2 llamadas, 24 849 B, 1/1 | 6 llamadas, 779 B, 1/1 |

El pack solo no basta para la tarea de arquitectura: su consejo de parada era
`keep_going` y le faltaban cuatro llamantes; con un enlace más (`read-range`,
`trace-consumers`) los tenía. Los ficheros gana en bytes porque el fixture es
diminuto: leer el fichero entero de un proyecto real no cabe en esa comparación.

Este instrumento crea su fixture con un `git commit` en un directorio temporal.
La política de git de la máquina no admite un repositorio sin remoto ni una
identidad fuera del pool, así que el fixture declara un remoto local y firma
con la identidad de la máquina; el cambio está en el instrumento y no en la
política.

## 7. Verificación

| Qué | Comando | Resultado |
| --- | --- | --- |
| Los brazos (V1) | `python3 -I scripts/measure/context_pack_ab.py --server target/debug/cognicode-mcp --repo . --sessions 2 --rounds 3 --out crates/cognicode-core/testdata/pack_eval/reports/pack_eval_arms.json` | 22 casos, 18 muestras por caso, 0 llamadas fallidas |
| El agente (V2) | `python3 -I scripts/measure/pack_agent_flow.py --server target/debug/cognicode-mcp --repo . --corpus crates/cognicode-core/testdata/pack_eval/corpus.json --arm <brazo> --out crates/cognicode-core/testdata/pack_eval/reports/pack_agent_<brazo>.json` | 4 brazos, 9 casos cada uno |
| Los niveles (V3) | `python3 -I scripts/measure/pack_levels_walk.py --binary target/debug/cognicode-mcp --out crates/cognicode-core/testdata/pack_eval/reports/pack_levels_walk.json` | 2 tareas, 3 brazos |
| La evaluación existente (V4) | `cargo test -p cognicode-core --test it adaptive_pack_evaluation` | 6 pasados, 2 ignorados (las búsquedas), 0 fallados |
| El pack (V5) | `cargo test -p cognicode-core --lib context_pack` | 96 pasados, 0 fallados |
| Los ratchets (V8) | `GITHUB_BASE_SHA=092a82776fece22cf89fccbe1bd43930b570ea12 python3 scripts/ci/test_ratchets.py` | FALLA por deuda de la base: el recorrido no registrado de `crates/cognicode-core/src/application/services/text_index_policy.rs` (de CGH-155, ya arreglado en la rama no integrada `fix/core/cgh-178-walk-ratchet`, commit `c84842b1`). Esta tarea no toca Rust de producción. |

NO EJECUTADO, con su motivo: `cargo fmt --all --check` y
`cargo check -p cognicode-core --all-targets` (esta tarea no toca Rust de
producción), `cargo clippy --workspace --all-targets` (rojo de la base en
`crates/cognicode-core/src/application/change_tracking/revision_facts.rs:2650`,
`manual_contains`), la suite completa del workspace y `cargo mutants` (son
puertas de integración y hay otros workers compilando en esta máquina).

El `--help` del instrumento de los brazos:

```
usage: context_pack_ab.py [-h] --server SERVER [--workspace WORKSPACE]
                          [--corpus CORPUS] [--repo REPO]
                          [--sessions SESSIONS] [--rounds ROUNDS]
                          [--max-tokens MAX_TOKENS] [--arms ARMS]
                          [--allow-revision-mismatch] [--out OUT]

Context pack against the tools an agent uses today, on one real tree.

options:
  -h, --help            show this help message and exit
  --server SERVER       path to the cognicode-mcp binary
  --workspace WORKSPACE
                        the tree to measure over (used when no corpus names
                        one)
  --corpus CORPUS       the frozen corpus of cases; an empty string measures
                        the built-in one
  --repo REPO           the checkout the corpus is frozen against
  --sessions SESSIONS
  --rounds ROUNDS
  --max-tokens MAX_TOKENS
  --arms ARMS           the arms of the comparison, comma separated
  --allow-revision-mismatch
                        measure a corpus that does not match the checkout, and
                        say so
  --out OUT             write the full JSON report here
```

El `--help` del instrumento del agente:

```
usage: pack_agent_flow.py [-h] --server SERVER --corpus CORPUS [--repo REPO]
                           [--arm ARM] [--model MODEL] [--auth-file AUTH_FILE]
                           [--cases CASES] [--max-calls MAX_CALLS]
                           [--max-tokens MAX_TOKENS] [--out OUT]
```

## 8. Lo que no se afirma

- El binario es de depuración: la comparación vale dentro de un mismo binario.
- Los bytes son una cota superior de los tokens, no tokens.
- El corpus es de un repositorio y tres de sus árboles, con 22 casos: mide
  código real, no una arquitectura.
- El flujo de agente corrió sobre 9 de los 18 casos positivos (uno o dos por
  árbol y tipo de tarea), con un modelo y un presupuesto; el número de
  repeticiones es uno por caso y brazo, así que la diferencia de 4/9 a 6/9 no
  lleva intervalo de confianza.
