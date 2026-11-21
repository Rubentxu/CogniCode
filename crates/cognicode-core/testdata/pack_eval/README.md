# Corpus de evaluación de la recuperación del Context Pack

Este directorio es el corpus congelado de la evaluación de recuperación
contextual: los casos, la verdad terreno escrita a mano y los informes de las
mediciones que se Dijeron sobre ellos.

## Qué hay aquí

| Fichero | Qué es |
| --- | --- |
| `corpus.json` | El corpus: los árboles, los casos, la verdad terreno y el test que la confirma. |
| `reports/pack_eval_arms.json` | La comparación de brazos (búsqueda léxica, mapa, PPR, herramientas de grafo, pack, pack sembrado por un cambio). |
| `reports/pack_agent_flow.json` | El flujo de agente real: con pack y sin pack, mismo modelo, mismo presupuesto. |
| `reports/pack_agent_navigate.json` | El brazo de navegación activa frente al pack estático, mismo modelo. |
| `reports/pack_links_bench.json` | La navegación por enlaces de un pack frente al pack estático, sobre este mismo corpus: llamadas, tokens con tokenizador, éxito, falsos descartes y la autoridad de cada enlace seguido. |
| `reports/pack_levels_walk.json` | El mismo instrumento sobre su fixture (`hub` y doce llamantes), sin corpus. |

## El congelado

El corpus declara la revisión contra la que se escribió
(`base_revision`). El instrumento comprueba, antes de medir nada, que:

1. el `HEAD` del checkout es esa revisión, y
2. ningún árbol del corpus tiene cambios sin commitear.

Un corpus que no describe el árbol sobre el que se mediría no se puntúa: el
instrumento lo dice y sale con código 2. La marca `--allow-revision-mismatch`
mide igualmente y deja la discrepancia escrita en el informe; no borra el
hecho.

La verdad terreno de cada caso son símbolos con su fichero y las líneas que
declaran en esa revisión. Las líneas no son decorativas: el brazo
`graph_tools` (las ubicaciones de `find_usages`) reconoce un símbolo esperado
por el rango que declara, y el instrumento verifica el rango contra el árbol
antes de medir.

## Las reglas del corpus

- **`style`**: `identifier` cuando la petición nombra las palabras del
  símbolo, como escribe quien conoce el dominio; `natural` cuando la petición
  es una frase que solo comparte el vocabulario del dominio. El informe
  desglosa las métricas por estilo: es la diferencia entre «el recuperador no
  encuentra lo que se le pide» y «el recuperador no puede encontrarlo».
- **`anchor`**: el símbolo que la petición nombra, cuando lo nombra. Se le da
  al pack como el símbolo del que trata el pack, y **nunca** forma parte de la
  verdad terreno: la verdad terreno es lo que la respuesta tiene que traer y la
  petición no nombró.
- **`negative`**: el caso cuya respuesta correcta es que el árbol no tiene
  eso. Son parte del corpus, no un aparte: sin ellos se mediría un recuperador
  que siempre dice que sí.
- **`change`**: el caso sembrado por un cambio del repositorio. El commit
  nombrado es un ancestro de la revisión congelada, así que el árbol ya
  contiene lo que el commit introdujo y el pack se siembra con el cambio.

## Reproducir

```sh
cargo build -p cognicode-mcp
python3 -I scripts/measure/context_pack_ab.py \
  --server target/debug/cognicode-mcp --repo . \
  --sessions 2 --rounds 3 --out crates/cognicode-core/testdata/pack_eval/reports/pack_eval_arms.json

python3 -I scripts/measure/pack_agent_flow.py \
  --server target/debug/cognicode-mcp --repo . \
  --corpus crates/cognicode-core/testdata/pack_eval/corpus.json \
  --arm with_pack --out crates/cognicode-core/testdata/pack_eval/reports/pack_agent_flow.json
```

La navegación por enlaces del pack, sobre este mismo corpus:

```sh
cargo build -p cognicode-mcp
uv run --no-project --with tiktoken==0.14.0 python3 -I scripts/measure/pack_levels_walk.py \
  --binary target/debug/cognicode-mcp --repo . \
  --corpus crates/cognicode-core/testdata/pack_eval/corpus.json \
  --allow-revision-mismatch \
  --out crates/cognicode-core/testdata/pack_eval/reports/pack_links_bench.json \
  --trace-out /tmp/cognicode-links-cgh153.jsonl
```

El corpus se congeló en `092a8277` y el checkout que se mide es posterior: por
eso la marca `--allow-revision-mismatch`, que no borra la discrepancia sino que
la deja escrita en el informe. El informe demuestra que la discrepancia no
toca los árboles medidos (`tree_drift`: vacío en los tres) y que cada símbolo
de la verdad terreno sigue declarado donde el corpus lo declara.

Lo que mide, por brazo y sobre los 22 casos:

| Brazo | Llamadas por caso | Tokens por caso | Éxito | Falsos descartes |
| --- | --- | --- | --- | --- |
| `pack_only` | 1 | 9.546 | 15/22 | 3 |
| `pack_links` | 3 | 54.866 | 16/22 | 2 |
| `pack_links_inferred` | 5 | 651.434 | 16/22 | 2 |
| `files` | 67,1 | 355.819 | 17/22 | 1 |

Los tokens se cuentan con `tiktoken` (`o200k_base`); el `pack` se pide con el
presupuesto en `lexical-v1`, el
tokenizador que publica el servidor, cuyo conteo exacto va en la respuesta del
propio `pack`. La política de seguimiento de los enlaces es determinista y la
comparten los dos brazos: lo que cambia entre ellos es la superficie, no el
criterio, el presupuesto ni la revisión.

El flujo de agente llama al modelo configurado en la máquina. El modelo, el
endpoint y el protocolo se declaran en el informe.

## Lo que este corpus no afirma

- El binario es el que hay: uno de depuración es mucho más lento que uno de
  publicación, y la comparación vale dentro de un mismo binario.
- Los bytes que lee el agente son una cota superior de los tokens, no tokens.
- El corpus es de un repositorio y de tres de sus árboles: mide lo que pasa
  en código real, no en un mundo sintético, y no mide ninguna otra
  arquitectura.
- La navegación por enlaces se midió con una política determinista, no con un
  agente real: los dos brazos comparten política, presupuesto y revisión, y lo
  que cambia entre ellos es la superficie.
- Los tokens son de un tokenizador nombrado (`o200k_base`), no del modelo que
  usaría un agente real: es una unidad común a los dos brazos.
- Los cuatro casos negativos los responde todo: el pack entrega candidatos en
  vez de negarse y el `grep` casa con cualquiera de las palabras de la
  petición. Ningún brazo se abstiene, y eso es un dato del corpus, no un caso
  excluido.
