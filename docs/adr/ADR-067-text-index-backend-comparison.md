# ADR-067 — El índice de texto se queda en trigramas: un motor de búsqueda real, medido y descartado

**Estado**: EXECUTED (medido y decidido el 2026-11-22)
**Fecha**: 2026-11-22
**Decisores**: Maintainer
**Contexto**: el índice de texto del producto es un índice de trigramas en
memoria (`crates/cognicode-core/src/application/services/text_index.rs`), y la
pregunta abierta era si debe dejar de serlo: un índice invertido real
(Tantivy, con BM25) que viva en disco, con persistencia entre procesos y
reindexado incremental por diff.

---

## Contexto

### La pregunta

El índice de texto no es un buscador. La búsqueda de contenido devuelve las
coincidencias que el matcher encuentra **en el fichero**, ordenadas por
`(fichero, línea, columna)`, y el índice solo decide **qué ficheros hay que
leer** para no leerlos todos. El índice nunca responde.

Un motor de búsqueda real (Tantivy) tiene tres cosas que este índice no tiene:
un índice invertido con diccionario de términos y posting lists, persistencia en disco
que sobrevive al proceso, y un ranking (BM25) que ordena por relevancia. La
pregunta era si esas tres cosas compensan lo que cuesta: una dependencia de
~200 crates, un formato en disco que mantener, y la segmentación de los commits
que publica los cambios.

### La regla que decide

El repo tiene una postura explícita sobre las dependencias: **una dependencia
que no aporta valor no se añade**. Esa regla es la que decide aquí, y solo
puede decidirse con cifras: el coste (memoria, tiempo de construcción, coste
incremental) y la calidad (qué respuestas da y si son las mismas).

### Qué se midió, y con qué bench

El bench `crates/cognicode-core/benches/text_search.rs` ya mide las cuatro
cosas que importan, sobre el mismo corpus y con las mismas consultas por
clase (una palabra que aparece en pocos ficheros, en algunos, en muchos, y
una que no aparece en ninguno, para que las clases signifiquen lo mismo en
cualquier corpus):

| eje | fila del bench |
|---|---|
| cold (coste de construir el índice) | `cold`: la primera búsqueda con el índice vacío, que lee e indexa todo |
| RAM (lo que el índice retiene) | `heap retained` de la fila `cold` |
| incremental | `one file changed` (la búsqueda tras un cambio) y `one file changed, re-indexed` (la búsqueda que además reindexa) |
| p95 | `plain p95` / `indexed p95` por clase de consulta |

El comando fue el mismo para los dos backends, con el mismo corpus y las
mismas consultas:

```
SEARCH_BACKEND=<trigram|tantivy> cargo bench -p cognicode-core --bench text_search -- <corpus>
```

### Por qué la alternativa tenía que ser una puerta, y no un motor

Dos hechos del contrato acotan lo que se puede comparar:

1. **Las respuestas tienen que ser las mismas.** El bench compara cada
   respuesta del servicio indexado con la del servicio plano y **para** si
   una difiere. Un backend que devuelve las mismas coincidencias pero ordenadas
   por relevancia no es una alternativa: es otro producto, y la comparación
   dejaría de ser de rendimiento.
2. **La puerta tiene que ser *sound*.** Una búsqueda literal casa **dentro**
   de una palabra (`ab` casa en `xabz`). Un índice por palabras —el que
   BM25 necesita— no puede decidir si un fichero puede tener la coincidencia:
   la perdería. Solo una representación por n-gramas (aquí, trigramas) puede
   ser la puerta sin perder coincidencias.

Por eso la alternativa se midió **con los mismos trigramas que el índice
actual**, detrás del mismo contrato de puerta. Lo que se comparó es el motor
—cómo guarda, publica y reindexa la misma información—, no una representación
distinta. Y por eso el ranking de BM25 quedó fuera de la comparación por
contrato, no por conveniencia: incompatible con el punto 1.

## La medición

### Host, ruido y cómo se comparan las cifras

Host: PORTÁTIL, 12 núcleos, 15 GB de RAM, un disco. El host está compartido
con otros builds, así que la carga se imprimió al empezar cada corrida
(`load at start`): 0.97 / 1.82 / 3.38 / 4.89 de media de 1 minuto. Dos
rondas por backend, alternando (trigram, tantivy, trigram, tantivy), para que
los dos se midieran con el mismo ruido.

Corpus: el árbol de `crates/` del repo, 1471 ficheros / 18.1 MiB en la copia
medida (el mismo corpus y tamaño que el medido en `text_index_policy.rs`: 1473
ficheros / 18.1 MiB). Se midió con una copia del árbol fuera del repo, y el
motivo fue del bench, no del corpus: **cargo ejecuta un bench con el
directorio actual en el paquete**, así que un token relativo (`crates`) no
existía donde el bench lo busca y el corpus salía vacío. El bench ahora
resuelve un token que no
existe en el directorio actual contra la raíz del workspace, y el comando
documentado (`cargo bench -p cognicode-core --bench text_search -- crates
docs`) mide el árbol del repo: 1476 ficheros / 18.2 MiB, el mismo conjunto con
cinco ficheros más (los que viven bajo un directorio `target/`). Las salidas
crudas de las cuatro corridas están en
[`ADR-067-text-index-backend-comparison.txt`](./ADR-067-text-index-backend-comparison.txt).

### Los cuatro ejes (corpus `crates`, 1471 ficheros / 18.1 MiB)

| eje | trigramas (lo que hay) | Tantivy (la alternativa) | quién gana |
|---|---|---|---|
| **cold** (construir el índice) | 0.307–0.330 s (ronda 1), 0.336–0.480 s (ronda 2) | 0.534–1.205 s (ronda 1), 0.668–1.301 s (ronda 2) | trigramas, 1.7–2.8× |
| **RAM** (lo que retiene) | heap 16.0 MiB (11 384 B/fichero), rss +16.4 MiB | heap 2.8 MiB, rss +14.5 MiB, **2.2 MiB en disco** | empate: ~16 MiB en total, repartidos distinto |
| **incremental** (búsqueda tras un cambio) | indexada p50 44 ms / 91 ms (control plano: 86 ms / 184 ms) | indexada p50 64 ms / 104 ms (control plano: 107 ms / 167 ms) | dentro del ruido: el control plano se movió con el número |
| **incremental** (reindexando) | p50 112 ms / 68 ms, p95 123 ms / 120 ms | p50 146 ms / 171 ms, p95 155 ms / 888 ms | trigramas, 1.3–2.5× (3 muestras) |
| **p95** (el valor del índice) | ratio indexada/plano p95 0.70 / 0.77 | ratio indexada/plano p95 0.78 / 0.67 | sin diferencia medible |
| **calidad** (paridad) | respuestas idénticas a las del plano | respuestas idénticas a las del plano; **los mismos ficheros saltados y los mismos candidatos** | empate exacto |

Sobre el p95: el número absoluto de un host compartido no es comparable entre
corridas, pero **el ratio indexada/plano sí lo es**, porque las dos filas
miden el mismo corpus en la misma corrida. Medido así (mediana de las 8 clases
donde el índice se usó), el índice deja la búsqueda en 0.60–0.64 del tiempo
plano con trigramas y en 0.65–0.74 con Tantivy (p95: 0.70–0.77 y 0.67–0.78):
**la diferencia está dentro del ruido de la corrida**. Los dos motores dan el
mismo valor al índice.

### La paridad de las respuestas

**Coinciden.** En las cuatro corridas de Tantivy el harness comparó cada
respuesta indexada con la plana y no abortó: las respuestas son las mismas. Y
no es casualidad: los contadores del bench por clase (usado / saltados /
candidatos / leídos ahora) son **idénticos** entre los dos backends (por
ejemplo, `lit rare`: 1437 saltados y 34 candidatos en los dos), o sea que los
dos backends eligen **los mismos ficheros** para leer y saltarse. La
representación es la misma (los trigramas que calcula el producto), y por eso
el conjunto de candidatos coincide por construcción.

### Lo que el motor añade, y lo que no puede

Lo que Tantivy añade sobre el índice actual es **persistencia**: el índice
sobrevive al proceso, y un arranque posterior no lo reconstruye. Lo que no
puede es el ranking: el contrato de la búsqueda (respuestas idénticas a las
de la búsqueda sin índice) lo descarta.

## Decisión

**La dependencia no se añade.** El índice de texto se queda siendo el índice
de trigramas en memoria, y Tantivy no entra en el repo.

Por qué, con las cifras delante:

1. **No mejora el coste.** Cold 1.7–2.8× más caro, RAM igual (repartido
   distinto), reindexado 1.3–2.5× más caro.
2. **No mejora la calidad.** Las respuestas son las mismas y los ficheros
   leídos son los mismos: la selectividad es idéntica.
3. **No mejora el p95.** Dentro del ruido, con el ratio indexada/plano como
   control.
4. **Lo único que aporta es la persistencia**, y lo que compra es el cold:
   0.31–0.48 s por proceso y 18 MiB de corpus (≈ 17–27 ms por MiB). El
   índice es derivado y se reconstruye cuando toca; pagar 200 crates de
   dependencia, un formato en disco que mantener y una maquinaria de
   segmentos y merges por ahorrar décimas de segundo al arrancar no sale.

Alternativas consideradas:

- **Un índice por palabras (BM25) como puerta**: descartado por contrato,
  no por medida. La búsqueda literal casa dentro de las palabras, así que un
  índice por palabras perdería coincidencias que la búsqueda sin índice
  encuentra: dejaría de ser una puerta sound. Medido como puerta, sería el
  caso "sin trigramas" del punto 2 de la sección anterior.
- **Adoptar Tantivy solo como motor de ranking** (BM25 por encima de la
  búsqueda literal): incompatible con el contrato de respuestas idénticas.
- **Un índice en disco propio, escrito a mano** (no un motor): no se midió;
  es la misma pregunta que esta con menos dependencias, y el cold y el
  reindexado seguirían siendo los de un índice en disco.

## Consecuencias

- El producto no cambia: ni una línea de `crates/cognicode-core/src/`, ni una
  dependencia nueva.
- El bench `text_search` queda con tres cosas que antes no medía, y con una
  que estaba mal:
  - el **rss** retenido junto al heap (un índice en disco retiene páginas que
    el contador de heap no ve);
  - la fila **`one file changed, re-indexed`**, que mide el coste de reindexar
    un fichero que vuelve a estar callado (la fila anterior solo medía la
    búsqueda, porque un fichero recién escrito se lee y no se indexa);
  - la resolución del **corpus**: un token que no existe en el directorio
    actual se busca en la raíz del workspace, porque cargo ejecuta el bench
    con el directorio actual en el paquete y el comando documentado medía un
    corpus vacío;
  - un corpus vacío ya no divide entre cero: dice que no hay nada que tocar.
- El instrumento queda en el repo como parche
  ([`ADR-067-text-index-backend-comparison.patch`](./ADR-067-text-index-backend-comparison.patch)),
  para que la comparación se pueda repetir cuando cambien el corpus, el motor
  o la política del índice.

## Cómo repetir la medición

```bash
# 1. el instrumento (parche sobre la base 092a8277)
git checkout 092a8277
git apply docs/adr/ADR-067-text-index-backend-comparison.patch

# 2. las dos corridas, alternadas (el corpus se puede dar en absoluto o
#    relativo: el bench lo resuelve contra la raíz del workspace)
SEARCH_BACKEND=trigram cargo bench -p cognicode-core --bench text_search -- crates docs
SEARCH_BACKEND=tantivy cargo bench -p cognicode-core --bench text_search -- crates docs
```

El parche añade `tantivy` como **dependencia de desarrollo** de
`cognicode-core` (nunca de un artefacto publicado), un puerto
`CandidateIndex` en la aplicación para poder enchufar el backend alternativo,
y el backend de Tantivy en el bench. Nada de eso se queda en el repo.

## Limitaciones

- El host estaba compartido con otros builds: las cifras absolutas de las
  filas de la tabla son las de un host con carga; el ratio indexada/plano es
  el control que hace comparables las dos rondas. Las diferencias de cold,
  RAM y reindexado son de un factor ≥ 1.3 y no cambian de signo entre rondas.
- La fila de reindexado tiene 3 muestras por corrida (esperar el periodo de
  calma entre la escritura y la búsqueda cuesta 2,1 s por muestra): es la
  cifra con más ruido de la tabla.
- Se midió un corpus (18.1 MiB, 1471 ficheros). La política del índice solo
  activa el índice a partir de 2 MiB, así que el rango relevante está
  cubierto, pero un corpus de otro tamaño podría mover el cold.
- La medición de la tabla se hizo sobre una copia del árbol de `crates/`
  fuera del repo (1471 ficheros). Repetida con el comando documentado sobre el
  árbol del repo (1476 ficheros), la fila `cold` dio 0.426–0.767 s con una
  carga de 6.43 (más ruidosa que las rondas de la tabla) y 16.0 MiB de heap:
  la misma lectura.
- La alternativa se midió **como puerta**, que es el único papel que puede
  tener sin cambiar el contrato de la búsqueda. Como motor de ranking
  completo no se midió, y no es una comparación que se pueda hacer con este
  bench.

## Referencias

- `crates/cognicode-core/benches/text_search.rs` — el instrumento.
- `crates/cognicode-core/src/application/services/text_index_policy.rs` — la
  decisión de *cuándo* indexar, con sus propias cifras medidas.
- `crates/cognicode-core/src/application/services/text_index.rs` — el índice de
  trigramas que se queda.
- Salidas crudas:
  [`ADR-067-text-index-backend-comparison.txt`](./ADR-067-text-index-backend-comparison.txt).
