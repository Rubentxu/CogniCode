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

El flujo de agente llama al modelo configurado en la máquina. El modelo, el
endpoint y el protocolo se declaran en el informe.

## Lo que este corpus no afirma

- El binario es el que hay: uno de depuración es mucho más lento que uno de
  publicación, y la comparación vale dentro de un mismo binario.
- Los bytes que lee el agente son una cota superior de los tokens, no tokens.
- El corpus es de un repositorio y de tres de sus árboles: mide lo que pasa
  en código real, no en un mundo sintético, y no mide ninguna otra
  arquitectura.
