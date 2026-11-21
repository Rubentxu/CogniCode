# CURRENT — Snapshot operativo (deriva de `docs/roadmap/ROADMAP.md`)

> **Autoridad**: `docs/roadmap/ROADMAP.md` es la **única autoridad de agenda**
> de CogniCode. Este fichero es un **snapshot puntual**, no una segunda fuente
> de estado: donde este documento y el ROADMAP diverjan, manda el ROADMAP y
> este snapshot se considera obsoleto hasta su próxima regeneración.
>
> **Snapshot**: 2026-11-21, sobre `092a82776fece22cf89fccbe1bd43930b570ea12` (desde el corte anterior el árbol trae la reutilización de una
> respuesta derivada —con la identidad de lo que dice y con el ámbito que el
> producto declara—, el borde de lectura de confianza con el que se juzga una
> adición, los padres que declaran PHP, Swift, Ruby y Go, la llamada escrita
> dentro de una macro, el camino más corto que el grafo sostiene, el índice
> textual conectado a las dos superficies y el cursor de continuación atado a
> la revisión; el corte v0.107.0 entrega el context pack —el goal `pack` elige
> los símbolos que una tarea necesita y publica por qué los eligió, con su
> presupuesto y la cobertura que de verdad midió—, los goals que leen el
> árbol sin red —el inventario de dependencias del lockfile, la correlación
> con un feed OSV fijado por digest y edad, y la comparación de un SBOM con
> ese inventario—, y tres APIs de librería que antes eran internas: el
> ámbito de lectura por fichero, el envío de detectores al planificador y las
> pipelines de equivalencia entre modos; la evidencia SCIP se importa bajo
> demanda y la evolución de un contrato se consulta por revisión; el lane
> standalone ya está publicado: la release v0.105.0 declara el target
> musl enlazado estáticamente como lane de Tier 1 junto al nativo, y el canal
> que instala —`install.sh`— lo prefiere porque su artefacto no lleva glibc
> enlazada y corre en cualquier Linux x86_64 sea cual sea la glibc de la
> máquina; la
> incrementalidad ya está integrada: el grafo se reconstruye sólo donde cambió,
> el servicio dice cuánto conservó, y el escaneo declara los ficheros que no
> puede fechar ni los que no puede leer; los recuentos que el producto
> publica están medidos: la línea base es el grafo, y lo que no se pudo medir
> se declara en vez de publicar un cero; un nombre que lleva varios
> símbolos ya no se resuelve en silencio: la ambigüedad se publica con sus
> candidatos; una relación que el almacén rechazó ya no se descarta: se
> nombra, y el número de relaciones que se publica es el que el grafo
> realmente tiene; y el catálogo publicado dice de su runtime la versión que
> ese runtime reporta: el `runtime_metadata` del maestro es el espejo de lo
> que el runtime publica, y las claves que el runtime no publica siguen
> curadas a mano; y la suite E2E de navegador de Explorer **ya no existe**: se
> retiró el 2026-11-04 junto con las puertas de merge y las lanes de CI
> —medido en `67c474e2`—; lo que queda son dos clases de test y solo dos:
> unitario, e integración con mocks (MSW); y las relaciones
> Kotlin↔Java ya no se publican por coincidencia de nombre: un corpus
> versionado declara los homónimos y los overloads que NO se pueden probar, y
> un contrato comprueba que de esos nombres ambiguos no nace ninguna arista,
> que las cuatro relaciones que sí se pueden probar sí se publican —de Kotlin
> a Java, de Java a Kotlin, de Kotlin a Kotlin y de fichero a fichero—, y que
> la forma de `TargetResolution` queda fijada: tres variantes, no cuatro, y
> con la razón escrita de por qué la cuarta no existe; y una referencia que el
> grafo no puede resolver ya no desaparece sin decirse: una llamada ambigua —
> el proyecto declara ese nombre varias veces y la llamada no dice cuál— se
> publica con su identidad —qué llamada, en qué fichero y en qué línea— y con
> su motivo —cuántos candidatos tiene el nombre—, y el build deja de declarar
> `Complete` cuando no pudo atarla: `Complete` pasa a significar «no quedó nada
> sin atar», ni un fichero sin leer ni una referencia sin atar a una
> declaración; las dos estrategias de build publican la misma pérdida, porque
> las dos resuelven contra el mismo índice del proyecto; y la forma del
> dominio no cambia: `TargetResolution` sigue con tres variantes y la negativa
> se modela donde ya había forma para ella —`PendingClass` y
> `PendingReference`—, con un valor de dominio nuevo que transporta la línea
> donde la llamada está escrita; y las dos superficies ya no se comparan por
> separado: la equivalencia entre la CLI y el MCP se mide sobre el corpus de
> Kotlin y se sostiene —son adaptadores sobre un mismo servicio, así que tienen
> que decir lo mismo del mismo proyecto—, y la medición es del CONTENIDO de la
> negativa y no de su recuento: el corpus de Terraform sólo pierde una
> referencia que nadie declara, así que un número basta, pero el de Kotlin
> pierde además las referencias AMBIGUAS —el nombre está declarado varias
> veces y la llamada no dice cuál—, y la negativa tiene una identidad —qué
> llamada, en qué fichero y en qué línea— y un motivo —cuántos candidatos
> llevan el nombre— que las dos superficies tienen que publicar IGUALES;
> medido: las dos publican las mismas dos negativas
> —`demo/gamma/Caller.kt:3 → run [calls, ambiguous, 3]` y
> `demo/gamma/UseHandler.kt:6 → invoke [calls, ambiguous, 2]`—, el mismo veredicto
> (`partial`) y el mismo grafo no vacío —29 símbolos y 4 relaciones—; la
> equivalencia SOSTENÍA, así que el residuo era la MEDICIÓN y no un defecto:
> esta unidad no toca el código de producción; y la respuesta que el MCP publica
> cuando sirve el grafo desde la caché ya no es un veredicto hueco: el manifiesto
> sólo cubre los ficheros de los que se construye el grafo, de modo que una
> entrada que el recorrido DECLINA —un enlace simbólico que no sigue— era
> invisible para la comprobación de frescura, y la caché respondía `complete`
> sobre un árbol que una construcción en frío del MISMO árbol declara `partial`;
> medido: el grafo era el mismo —3 símbolos y 0 relaciones— y lo que mentía era
> el veredicto; ahora la respuesta servida de la caché declara los huecos del
> árbol TAL COMO ESTÁ AHORA y lleva el veredicto que una construcción en frío
> daría —`partial`, con `src/link.rs` declarado como `symlink`—, y los huecos
> tienen un solo dueño: `SourceInventory::coverage_holes`); y el lazo de
> feedback ya no puede dar verde sin mirar el test que se acaba de escribir:
> el modo rápido que existía tenía DOS caminos —`changed`, que corría la
> biblioteca del crate y el target de integración que los paths tocaban, y
> `fallback`, al que se entraba cuando el selector no clasificaba el cambio—,
> y el segundo se saltaba el primero entero, de modo que corría
> `cargo test --workspace --lib`, que son SÓLO pruebas unitarias; ese modo
> rápido **ya no existe**: se retiró con las puertas de merge, y lo que queda
> es un gate de tres pasos —unitarios, integración con mocks y mutantes— que
> se corre entero y no por subconjunto;
> y la línea publicada es una: el grafo contaba desde cero y el producto desde
> uno, y cada superficie publicaba la suya; la conversión vive ahora en un
> sitio —`published_line()`— y el esquema lo dice en cada propiedad que publica
> una línea; el `navigate` de la CLI pedía al backend la línea de encima de la
> que la persona nombraba, y ahora la posición viaja tal como se escribió; y el
> core no imprime: devuelve el resultado y el presentador lo escribe, así que
> `--format json` produce un documento y nada más, y el doctor sale con 1 sin
> que la biblioteca mate el proceso;
> y el MCP contesta donde el contrato lo puso: una tool que publica un
> `outputSchema` entrega su respuesta en `structuredContent` y su resumen en el
> segundo bloque de texto, el protocolo declarado es `2025-11-25`, las tools
> publican sus pistas de comportamiento y el JSON ya no lleva saltos de línea;
> y el MCP dice por qué se reporta un hallazgo: `explain_finding` publica el
> mensaje, la cadena causal, el detector y el veredicto de grounding de cada
> hallazgo, y una lista vacía sin desenlace ya no es indistinguible de «no hay
> hallazgos»;
> y la paginación se compara con el catálogo maestro: el oráculo del recorrido
> es la declaración del producto —la que el servidor lleva dentro del binario— y
> no un catálogo calculado en otro build, que es lo que tenía el gate entero en
> rojo;
> y el análisis del grafo es reproducible bit a bit: la detección de
> comunidades, los ciclos, los god nodes, los llamantes, los caminos calientes,
> las dependencias entre módulos, los símbolos del grafo y las aristas del
> grafo publican el mismo orden en cada corrida del mismo proyecto; el sitio
> del orden se decidió con la cifra —si la lectura se repite en cada
> publicación, el orden va en la escritura (`BTreeSet`/`BTreeMap`)—, y hay un
> dato que sorprende: con claves largas (`fichero:nombre:línea`) el `BTreeMap`
> busca MÁS RÁPIDO que el `HashMap`, porque SipHash recorre la clave entera;
> y el grafo de un proyecto real termina: la complejidad y el conjunto de
> retroalimentación ya no se quedan sin acabar sobre código de verdad, y el
> arreglo —cada grupo entra una sola vez— se midió en 46,5 MB; y el lazo más
> largo mide el orden topológico, que era un agujero real del crate de
> algoritmos de grafo;
> y el valor del daemon es el hash de frescura: un daemon vivo dice que su
> índice está fresco y el cliente lo sirve sin releer el árbol; un árbol sin
> nada que leer tiene un estado, y las dos superficies lo dicen igual;
> y el paso de mutantes del gate mide de uno en uno, porque su veredicto es
> por mutante: en paralelo, siete mutantes de un mismo fichero parecían
> supervivientes y de uno en uno los diez son atrapados; el veredicto ya no
> confunde un mutante atrapado con un tiempo agotado; y toda corrida de
> mutación lleva techo de memoria, con un dueño del presupuesto y dos rutas
> que lo leen;
> y los tests del CLI ya no escriben la configuración real del IDE: la
> escritura atómica es la del core —temporal exclusivo— y cada test apunta el
> HOME y las variables del IDE a su propio directorio; la contención que
> cubría la carrera vieja se retiró con medición, y el gate no se abreviaba
> con ella: los binarios del CLI no están en su camino crítico;
> y el vocabulario publicado tiene dueño: el formato del diagrama lo declara
> el dominio, la estrategia del índice la declara la fábrica, el nivel que
> publica `project_overview` es el que entrega, y el diagrama de
> `export_callflow` dibuja las comunidades que dice;
> y los argumentos de una tool se declaran una vez —la forma se deriva del
> tipo— y la columna publicada es una, como la línea;
> y el gate del lote de diez pasó, medido en serie: 4701 unitarios, 6794 de
> integración y 627 mutantes —618 atrapados, 9 inviables, 0 supervivientes—;
> y desde entonces: la complejidad y el conteo de parámetros tienen una sola
> medición; `reparse_on_edit` distingue un fichero borrado de uno ilegible; y el
> servidor real exige el token en `/mcp` y `/watch`;
> y el snapshot operativo se regenera sobre la punta: el ratchet acepta veinte
> commits de deriva contra la base con `main` —la ventana se calibró al bloque
> y no a la fusión (`7de0fe20`)—, y el SHA declarado se había quedado atrás; la
> cabecera declara la punta real, la prosa acumula lo que llegó con el commit
> que lo midió, y la tabla cuenta los commits de distancia con una fila por
> unidad;
> y la cobertura tiene un dueño: la decisión de qué estado se publica estaba
> escrita dos veces —la CLI y el MCP—, y el presenter del MCP la escribía una
> tercera: un outcome completo servido de la caché se publicaba como «unknown»
> mientras el handler vivo publicaba «complete» para esa misma respuesta; ahora
> la decide `coverage_verdict`, en la capa de aplicación, y las dos superficies
> la piden a la misma función;
> y las preguntas dicen la cobertura con la que se respondieron: `analyze_impact`
> y `graph impact` / `graph hierarchy` publican, junto a la respuesta, la
> palabra de la cobertura y los tres hechos que la sostienen —los ficheros que
> no se pudieron leer, las referencias que no se pudieron atar a una
> declaración y las relaciones que el repositorio rechazó—; una respuesta que
> no dice su cobertura dice que lo cubre todo, y un cero publicado sobre un
> grafo parcial se lee como un hallazgo; la cobertura se calcula una vez, al
> cargar el grafo, y el servicio la recuerda para que una segunda pregunta de
> la misma sesión publique la misma cobertura;
> y el reindex incremental dice lo que costó: `reparse_on_edit` publicaba
> cuántos ficheros tocó y cuántos símbolos cambiaron, y el trabajo se repartía
> entre cinco fases —leer el estado, establecer la identidad de cada fichero,
> reinterpretar, escribir en el índice, reconstruir el grafo— con una sola
> suma publicada; ahora publica las fases que corrieron y cuánto tardó cada
> una, los ficheros que tocó y los que consideró, la memoria alta y los
> percentiles de la sesión cuando hay observaciones suficientes; la palabra
> del rebuild la decide el producto y no una etiqueta escrita junto a la
> llamada —`cache_hit`, `full`, `partial`, `error`—, y con ella sale un
> defecto latente: el manifiesto decide por el contenido y el reloj es sólo
> una pista, pero el handler decidía por el reloj solo, así que un fichero
> cuyo contenido había cambiado bajo un reloj intacto se saltaba en
> silencio; y el benchmark que mide el coste no lo corre el gate —un
> benchmark se pide a propósito—, sino que se pide con sus tres formas y sus
> dos tamaños, y comprueba antes de medir que el rebuild que va a medir es el
> que dice medir;
> y el gate mide un radio, y el radio lo decide un script: el gate entero costaba
> 55 m 46 s en caliente y el paso de mutantes era el 98,8% de esa hora —medido
> en el recibo de TASK-69—, así que un gate cuyo coste no depende de lo que
> cambió es un gate que no se puede correr seguido; ahora `scripts/gate_scope.py`
> decide qué se mide y el gate lo corre: el radio de los tests es el cierre
> inverso de dependencias de los crates que el lote tocó, con el grafo de
> `cargo metadata`, y el radio de los mutantes son los crates que el lote tocó
> que son asequibles de mutar más el crate del calendario cuando le toca el
> turno; el radio falla cerrado —si no se puede determinar, el gate corre entero
> y lo dice— y el calendario acota la edad de un hueco de mutación a un número
> declarado de fusiones, porque el crate que lleva la lógica de grafo no se deja
> de medir: se mide en su turno;
> y el entorno de compilación está declarado, y su declaración vive en la máquina
> porque en el repositorio no puede: un `[profile.test]` en el workspace
> invalidaría la caché compartida de `/var/home/rubentxu/cargo-targets/`, que es
> de todos los proyectos de la máquina —regla 4 de «Estrategia de tests»—, así
> que el perfil, el linker y la caché de compilación viven en
> `~/.cargo/config.toml`; lo que el repositorio declara es el instrumento que
> los mide y el contrato que vigila que sigan declarados: el trabajo del
> compilador baja a la mitad con `debug = "line-tables-only"` en vez de
> `debug = 1` ("limited", que lleva **más** información de depuración), medido
> en el recibo de TASK-76 sobre series alternadas antes/después, con el tiempo
> de CPU —el trabajo, no la competencia por la máquina— como cifra robusta: el
> build en frío pasa de 746,75 s a 370,40 s y la reconstrucción del core de
> 482,15 s a 300,99 s; el linker del host es `mold`, declarado y no heredado
> (con `gcc` como driver porque rustc le pasa un `-m64` que `mold` no
> entiende), y `sccache` queda activo con su tasa de aciertos visible, aunque
> aquí su beneficio es limitado: no cachea los binarios, y su clave incluye el
> *fingerprint* de cargo, que cambia con el mtime de las fuentes;
> y el impacto nombra los tests que alcanza, y el comando que los corre: la
> pregunta «qué depende de este nombre» ya tenía un dueño y respondía con los
> símbolos que dependen y con el riesgo, y le faltaba la mitad que el
> consumidor pide —qué tests hay que correr antes de tocar el cambio—; ahora la
> respuesta trae la faceta `affected_tests` con el nombre del test, el
> fichero, la línea y el comando exacto que lo corre, en el MCP, en el CLI y en
> la sesión de workspace; el que decide qué es un test es el LECTOR, porque es
> el único que puede ver la marca —`#[test]`, `@Test`, `[Fact]`—, y una regla
> por nombre no serviría: aquí los tests de integración se llaman
> `the_answer_is_ordered` y los unitarios viven en `#[cfg(test)] mod tests`
> dentro de `src/**`; donde el lenguaje no decide su runner —Java, C#, Kotlin—
> no hay comando, y la respuesta lo dice en vez de inventar uno; y la recall de
> esa selección se mide con un comando que se pide a propósito, fuera de la
> suite y del gate, contra la ejecución completa del paquete: **70,0 %** y
> **28,6 %** en dos símbolos, con las faltas nombradas una a una, así que la
> selección **ordena** y no se promueve a filtro;
> y el ROADMAP ya no declara retirado lo que sigue en el árbol: la nota 2 de §11.1
> mandaba a leer el recibo del JOURNAL porque la poda documental se había llevado
> `docs/adr/ADR-D1-006-uat-retirement.md`, y ese fichero está en el árbol, con la
> decisión aceptada dentro; medido: `git log --all --diff-filter=D` no registra su
> baja, PR #399 (`97259133`) borró seis ficheros y ninguno era este, y los dos SHAs
> que la nota citaba no viven en `main` —el que vive es `4996246e`—, así que la nota
> mandaba a un sitio que ya no era el único y escondía el fichero que sí tenía la
> decisión; ahora la nota cita el ADR que existe y un contrato vigila la clase: una
> ruta que el ROADMAP declara retirada no puede seguir en el árbol, y el RED se midió
> sobre la nota vieja (1 rojo) y el GREEN sobre la nueva, con cinco controles que
> lo sostienen —el ruido del contrato medido antes de escribirlo: 31 casos a nivel de párrafo,
> 14 a nivel de frase con tablas, y **1** a nivel de frase sin ellas—;
> y el goal ya es un concepto con un dueño: el registro
> (`interface::goals::GoalSpec`) declara **una vez** el nombre, el título, la
> descripción con ejemplos, la autoridad, la fase mínima, el dueño y los
> argumentos de un goal, y de esa declaración salen las cuatro superficies por
> las que un consumidor lo ve —el `inputSchema` que el MCP publica, el comando
> clap, la entrada del maestro y la ayuda—; el primero montado es `status`,
> que dice qué ofrece el build y qué se ve del workspace, y los argumentos los
> declara el struct que los lee, así que el flag de la terminal y el campo del
> cable son el mismo argumento con dos nombres; medido: el catálogo pasa de 78
> a 79 tools **sin retirar ninguna**, y la captura del runtime —regenerada con
> el binario de tres features— coincide byte a byte con la que ya lo traía; y
> AC2 —los 78 nombres antiguos registrados como alias con aviso de
> deprecación— **queda cerrado**: los 78 nombres se publican en el perfil
> `legacy` con su aviso, y los 13 que un goal sustituye nombran al goal que
> contesta la misma pregunta —los otros 65 dicen la verdad: que la
> superficie de goals todavía no contesta esa pregunta y que la tool la
> calcula—;
> y la respuesta ya es un **sobre**: cada respuesta dice QUÉ encontró, SOBRE QUÉ
> se apoya, QUÉ dejó fuera y QUÉ se puede hacer ahora; el sobre tiene un solo
> dueño (`interface/hateoas.rs`) y las dos superficies lo adaptan sin decir
> cosas distintas —el MCP lo publica en `structuredContent`, con el resultado
> dentro, la base, el presupuesto y los enlaces, y el CLI lo imprime como
> órdenes copiables—; los enlaces se calculan del resultado (ambigüedad,
> recorte, fan-in alto, cobertura parcial, riesgo y plan de cambio), cada uno
> nombra una tool del catálogo con sus argumentos rellenos y su motivo, y los
> que llevan handle van firmados y anclados al árbol y a la instantánea que
> los acuñó, con un tag de integridad del payload: un handle cuyo payload se
> reescribe no vuelve a pasar, y el adaptador resuelve los handles ANTES del
> despacho, de modo que uno caducado devuelve un error tipado y la tool no
> corre; medido: la cláusula de compatibilidad se mantiene —`content[0]`
> sigue llevando el payload byte a byte—, el `output_schema` publicado pasa a
> ser el del sobre con el contrato de cada tool debajo de `result`, y el
> catálogo no pierde ninguna tool; y la terminal dice la verdad: el
> reindexado se imprime como `cognicode graph full --rebuild` —que reconstruye
> el grafo, no el índice de símbolos—, la dirección de la jerarquía se lee
> del enlace en vez de estar escrita, y el motivo de un enlace cuenta en
> palabras («1 file», no «1 files»);
> y los nueve goals ya son un vocabulario con un dueño: un goal es lo que un
> consumidor **pide** y una tool es lo que el producto **calcula**, así que el
> registro (`interface::goals::GoalSpec`) declara una vez cada goal —nombre,
> título, descripción con ejemplos, autoridad, fase mínima, dueño, argumentos
> y los nombres legados que sustituye— y de ahí salen las cuatro superficies;
> los nueve —`status`, `context`, `find`, `inspect`, `trace`, `impact`,
> `overview`, `audit` y `change`— se montan sobre los dueños que ya
> calculaban eso, sin recalcular nada; y la superficie que el servidor
> anuncia la decide un perfil —`default`, `full`, `legacy`—, con una regla
> que tiene un solo dueño: la fase mínima del goal, de modo que un goal
> nuevo que declara su fase sabe si sale por defecto; medido: el perfil por
> defecto anuncia **cinco goals** y la lista pesa **4.350 bytes** por el
> cable —el presupuesto es de 6 KB—, porque los goals no publican
> `outputSchema`: con el esquema del sobre bajo cada uno, la lista pesaría
> entre 26.420 y 65.890 bytes; el perfil `legacy` publica las 78 tools con
> el aviso que nombra al goal que las sustituye, y ese aviso lo declara el
> goal, no el perfil; y `cognicode` sin argumentos ya es el goal `status`: la
> raíz del producto; medido en vivo: el sobre que imprime la terminal y el
> que publica el cable son **idénticos** —las mismas seis claves con los
> mismos valores—, y un servidor de sólo lectura **no anuncia** `change`
> (83 entradas en vez de 87);
> y una receta es una pregunta compuesta con un dueño: el goal `recipe` —el
> décimo— corre una secuencia de goals en el orden de sus fases, memoiza cada
> paso por `(goal, args, hash del árbol)`, corre en paralelo lo que es
> independiente, y dice lo que costaría **antes** de correrlo; el hash del árbol
> es el mismo que decide si el snapshot está fresco —la autoridad es el
> contenido, no la mtime—, y la fase de cada paso la decide la fase mínima del
> goal, que ya era un hecho publicado; medido: la superficie por defecto **no
> cambia** —siguen siendo cinco goals y **4.350 bytes** por el cable, los
> mismos de la unidad anterior—, porque el goal `recipe` declara la fase
> `Analyze` y el perfil sólo anuncia los goals anteriores; el perfil `full`
> publica **88** entradas y el de sólo lectura **84**, y `change` no está entre
> ellas; el producto trae **cinco recetas** compiladas en el binario
> (`context`, `onboard`, `pre-change`, `post-change` y `review`) y un workspace
> puede añadir las suyas en `.cognicode/goals.toml`: sólo con goals de lectura,
> y una receta que invoque `change` se rechaza **entera** con su motivo; un
> paso que falla deja la receta en `partial`, con el motivo y un enlace
> `retry` —el séptimo caso del sobre— que lleva los argumentos que el reintento
> necesita; y en vivo: el plan de la receta `context` dice **2 pasos y 60 ms**
> sin correr nada, la primera corrida computa 2 pasos en 15 ms, la segunda los
> sirve de la memo en 0 ms, un cambio del árbol los vuelve a computar, y el
> sobre que imprime la terminal y el que publica el cable son **idénticos** —
> con `params` como **objeto** en los dos, que es donde se ve que las dos
> superficies leen lo mismo; y el harness de medición ya sabe contar qué
> enlaces de `_links` se siguen —un contador puro sobre una traza— y producirla
> desde una sesión real de `cognicode-mcp` encadenada, con una política de
> seguimiento declarada: mide el contrato de cable, no a un agente; y toda
> llamada a `subprocess` de los contratos de `scripts/ci/` y del harness de
> `scripts/measure/` lleva plazo (regla dura 7), vigilado por un contrato por
> `ast`, y el SKIP de mutantes del gate dice a cuántas fusiones llega el
> siguiente turno del calendario; y el plazo alcanza también a `scripts/` y
> `scripts/product/`, al recorrido recursivo de `sandbox/scripts` y a todo `curl`
> de los scripts de shell; y la release `v0.102.1` está publicada e instalada
> (la `v0.102.0` no pasó su suite, no tiene release y no se mueve); y
> la interfaz CLI vive ya en `cognicode-cli` y el core no importa
> `interface::cli` ni arrastra `opentelemetry-otlp` (TASK-165), y los
> contratos dejan un informe con salida y entorno en su primer fallo (TASK-158);
> los adaptadores MCP y sandbox salen del core (`efa36360`); la cobertura por
> fichero y las tres rutas del grafo dicen lo mismo (TASK-166, TASK-167, H24); un
> snapshot durable malformado se rechaza (`150e16f9`); la frontera de H5 está
> medida: el scanner sigue desconectado de la ruta real (TASK-170, TASK-173); los
> crates del SDK están listos para el registro con ensayo de publicación (sin
> publicar); el host de contenedor del Explorer entra (TASK-191..202); y los README
> sólo afirman lo que el producto hace: búsqueda difusa de símbolos y los
> binarios del workspace con cuáles se publican (TASK-179); y el SDK se
> publica con un solo comando, `release-sdk.sh`, que prepara el bump y el PR y,
> tras la fusión, publica y etiqueta; no hay temporizador (TASK-178); y la
> `v0.103.0` del SDK está publicada en crates.io y en GitHub Releases, y las
> referencias de versión vigentes ya la citan (TASK-180); y los nueve hallazgos
> de la auditoría del 2026-11-10 están cerrados (TASK-206..214), el Explorer y
> el runtime en árbol están dados de baja con su copia viva en el repositorio
> externo y su tag de frontera `v0.102.1` (TASK-177), y la `v0.103.1` del SDK
> está publicada en crates.io y en GitHub Releases, verificada desde consumidor
> limpio, con las referencias de versión ya volteadas (TASK-180).
> Lo que las rutas reciben está confinado: las tools de índice y los goals
> `inspect`/`change` pasan por `AuthorisedPath` (`ebb1e503`), la guarda de
> symlinks de preview y apply usa una sola implementación de la frontera,
> `PathRules` (`01af0750`), y el apply del CLI compara el plan con el estado
> que vio el preview, no con uno recalculado (`7eefae5c`). El transporte HTTP
> lee el cuerpo bajo un techo de 4 MiB y un plazo de 30 s, acepta
> `Host: 0.0.0.0` sólo si está enlazado a esa dirección y tiene `--read-only`
> (`9ce1a294`); la descarga de releases decide cada redirección y el token
> sólo viaja a GitHub (`1c27db8a`). Cada palabra y cada cuenta tiene un
> dueño: sólo `coverage_verdict` publica `Complete` (`5fa63f24`), hay un solo
> digest de contenido, SHA-256 (`7dfa7371`), un solo cálculo de SCC,
> iterativo (`e9b442a8`), un solo criterio de error, el tipo (`ad279860`), y
> el refactor y `impact` miden sobre el grafo del análisis y rechazan un
> nombre que varios símbolos llevan (`8013f430`, `a6148e5b`). El índice de
> símbolos sigue al grafo y al directorio consultado (`ca1b339e`) y a los
> ficheros: lo que un fichero ya no declara y lo que declaraba un fichero
> borrado dejan de buscarse (`a6fd6b18`); un fichero editado se lee una vez
> (`7e8b65ec`) y las construcciones del grafo se coalescen y salen del
> runtime (`d9425391`). El gate reparte una sola selección por tipo de
> objetivo, cada test una vez (`d9ce82f8`); el bucle de TDD y el gate
> compilan el core con una sola variante de features (`3b7b561b`), un commit
> ya no recompila el core (`7b7b8180`) y ningún test lanza cargo
> (`f9e55dbc`). El hosting también guarda la política del mensaje de squash
> (`f0066655`).
> Los recorridos del árbol pasan por un solo dueño del conjunto de ficheros
> (`781362b7`) y el índice de búsqueda lee un fichero como lo lee el grafo,
> también en Terraform y Ansible (`524b5c09`); los lectores que conservan
> recorrido propio dicen qué ficheros leen y la muestra de complejidad del
> CLI es determinista (`d35642b0`), y la poda de `WalkFilter` por nombre de
> directorio está fijada con tests y decidida: se mantiene (`49d69c0e`).
> `find_usages` publica los ficheros que no pudo leer en vez de volverlos un
> cero (`a0af5a30`, `21ec37c5`). `sandbox_core` sale del core a
> `cognicode-sandbox` y un validador de entrada que perdía sus reglas al
> moverse ya no falla abierto (`ab3bab63`). Ningún test escribe en el árbol
> y un chivato lo vigila (`8ea4f46b`); el paso de mutantes compila de forma
> incremental y el lote mide sólo su diff (`48276ae0`); y el trabajo va en
> bloques de diez tareas, con prueba focal por tarea y verificación completa
> por bloque (`ba0ccad2`, `f62dd0aa`). El primer bloque cerró su gate en
> verde y dejó dos desfases de documentación que los contratos vieron y se
> corrigieron hacia delante (`5d2dd880`, `f74ff490`); su recibo está en el
> Journal (`54b9787f`). El segundo bloque lleva once tareas de código y siete
> documentales: la búsqueda de contenido, el listado de directorio y
> `retrieve_and_verify` publican los ficheros que no pudieron leer en vez de
> callarlos (`94f21d0b`, `55aba4f5`), y la poda de directorios por nombre es una
> limitación documentada en el README y no un silencio (`5843fce6`); un import
> agrupado de infraestructura en `application/` había puesto rojos tres tests de
> autoalojamiento, y el arreglo importa por hoja (`d4db3c10`); el proveedor de
> respaldo de LSP dice los ficheros que no pudo leer en vez de «no hay
> definición» (`555e496e`); `safe_refactor` confina al workspace cada ruta que
> abre (`828b8452`); la búsqueda de contenido y el listado de directorio
> declinan los enlaces simbólicos (`03a88a02`); los goals `audit` y `find`
> publican su cobertura y su base (`ee2eec36`); el paso de mutantes omite su
> turno del calendario cuando el crate no cambió, y sólo con prueba
> (`a1933bed`); la gramática de Haskell pasa a 0.24.1 y con ella se van los
> abortos de heap (`fb6ebbbd`); un calificador de tipo que el proyecto no
> declara ya no se une a su símbolo (`a42fb659`): `Duration::from_millis` deja
> de publicarse como el `from_millis` del proyecto, y lo medido son 19.761 →
> 19.323 aristas y 76.860 → 77.924 referencias sin resolver; y la ventana que
> mide la deriva de este snapshot pasa a medir un bloque y no una fusión
> (`7de0fe20`), porque la que había se calibró para un ciclo de dos commits y
> el ritmo medido es uno y medio commits por tarea de código. Documental: la
> API de lectura del árbol tiene un consumidor externo y se conserva
> (`e98696ab`), el snapshot se regenera sobre los commits del bloque
> (`239d32ec`), el README español vuelve a la versión publicada (`4c44e75e`),
> los doce pares de CR-06 que no estaban aprobados por un mantenedor nombrado
> lo están (`34254ba8`) y el ADR de la procedencia de las releases pasa a
> `accepted` con la custodia de la clave ya decidida (`f400088a`). El segundo
> bloque cierra su gate en verde —4.006 unitarios, 1.630 de integración (2
> omitidos) y el crate del calendario medido entero: 627 mutantes, 618
> atrapados, 9 inviables y 0 supervivientes—; el único desfase que dejaron los
> contratos fue de documentación, la deriva de este snapshot, y su corrección
> va en este mismo cierre; su recibo está en el Journal.
> El tercer bloque cerró en verde sobre `57916a3a` —4.041 unitarios, 1.657 de
> integración (2 omitidos) y el crate del calendario medido entero: 627
> mutantes, 618 atrapados, 9 inviables y 0 supervivientes—, y su recibo está en
> el Journal (`2f063322`); lo dejó en rojo el clippy del workspace, con dos
> lints que el propio lote había introducido, y la corrección hacia delante
> (`57916a3a`, TASK-291) volvió a dejarlo verde sobre la misma base.
> Y el cuarto bloque, sobre la base `57916a3a`, lleva diez tareas de código con
> un hilo: el runtime que sirve el MCP deja de quedarse bloqueado por el
> trabajo de una herramienta —la búsqueda de usos (`70f32659`) y los
> recorridos del workspace (`739e7c7e`)—, y la ventana de despacho pasa a
> decidirse por lo que la herramienta declara y no sólo por su categoría:
> `query_symbol_index` construye el grafo dentro de la llamada y con los
> 500 ms de su categoría moría (`6ca67fde`); un nombre que sólo difiere en la
> grafía deja de ser un homónimo (`1367bb1d`) y `find` compara los nombres
> como los lee el lenguaje (`eae50faa`); la definición de un símbolo es el
> sitio donde se declara (`2ad23efb`); `impact` y `trace` dicen qué cubren y
> de cuándo es su respuesta (`275bf8fd`); un enlace que se queda dentro del
> workspace ya no es un agujero (`81885e0c`); la búsqueda de usos tiene
> presupuesto y dice lo que no cubrió (`abcb47fa`); y el aviso de una
> construcción parcial es un resumen acotado a 4 KiB, no un volcado de una
> línea por agujero (`4cf1bd72`).
> Y el quinto bloque, sobre la base `c6285a4a`, lleva otro hilo con la misma
> raíz: el runtime que sirve el MCP no se queda bloqueado por el trabajo de una
> herramienta —la población del índice semántico sale del runtime
> (`0076a700`), la verificación de `retrieve_and_verify` también y con
> presupuesto de 45 s que publica (`225115c4`, `0848f18d`), y las rutas
> públicas de `WorkspaceSession` ya no ocupan el runtime que las sirve
> (`ee73aa08`)—; y la ventana de despacho corta la llamada y dice qué pasó con
> el trabajo que se quedó fuera (`d1009b48`): el rechazo ya no calla que el
> trabajo sigue corriendo y que su resultado se tira. El camino de análisis
> comparte el grafo en vez de copiarlo (`804c02a2`): el almacén clonaba el
> grafo entero —su propio comentario decía «5-10 MB for 29K symbols»— en el
> hilo del runtime. La búsqueda que se corta en `max_results` publica el
> hueco y la cobertura deja de decir `complete` (`af1857f4`). Cada goal
> declara el grafo que construye (`d7edd2e4`) y el que necesita (`c92fcda9`),
> con el maestro como espejo del registro y un contrato que compara los dos
> textos. El contrato mide lo que mide el ratchet (`61b76d9c`), los tests
> dejan de dormir para que cambie el `mtime` (`b95dd50b`): trece tests
> esperaban al reloj —4 × 1100 ms y 9 × 20 ms, 4,58 s por corrida—, y el
> oráculo de la paridad de la superficie lee el despacho a su dueño
> (`2960249e`): TASK-311 movió el despacho a su propio módulo y el oráculo
> seguía leyendo el fichero viejo, así que medía nada.
> El gate de ese bloque salió rojo en tres contratos de la paridad de
> la superficie MCP, y la causa era el instrumento, no el producto; lo
> corrigió TASK-314 (`2960249e`); repetido entero sobre la punta corregida:
> verde, con 4 073 unitarios, 1 714 de integración (2 omitidos), 39 suites de
> contrato con 485 casos y 950 tests de la UI; los mutantes no se midieron,
> con el motivo escrito en su recibo: el radio quedó vacío y el crate del
> calendario no estaba en su turno, así que no se escribe línea de ancla; su
> recibo está en el Journal (`a07f2bff`).
> Y el sexto bloque, sobre la base `2960249e`, lleva quince tareas con un
> hilo: lo que el producto publica se lee como lo que es. El prefijo de
> categoría del limitador no aislaba nada —el limitador cuenta por clave y el
> despacho nunca consultaba el cubo global— y se borra (`523c641c`): cada
> herramienta tiene su propio presupuesto. El volcado de detalle por stderr
> se acota y dice lo que deja fuera (`68490568`): 4 285 666 → 33 456 bytes,
> con el número exacto de lo omitido —«Omitted: 44821 of 44905 pending
> references were not listed»—. Los contratos que no medían lo que prometen
> se renombran (`105cca7a`), el `.gitignore` de un proyecto que no es
> repositorio se honra (`d303cab7`), un manifiesto que no se pudo juzgar es un
> agujero de la cobertura (`04a133cd`) y una construcción parcial conserva su
> manifiesto (`fe9c1232`): `basis.freshness` pasa de nulo a un digest,
> conservando `state: partial` y los 135 ficheros saltados y las 45 006
> referencias sueltas. La auditoría de aliasing estricto de las gramáticas
> mide lo que el aviso no dice (`9dc7fc04`): el control —tree-sitter-haskell
> 0.23.1— aborta 10 de 10 con `-O3` y 0 de 10 con `-fno-strict-aliasing`, y
> ruby, bash, yaml y python abortan 0 de 10 en las dos compilaciones.
> El hilo del grafo: el fichero que implementa un nombre es dueño de sus
> llamadas (`51ff54f6`), medido sobre las 15 497 llamadas con calificador de
> este repositorio —la ruta del índice no pierde ninguna arista por un alias
> de otro fichero, la ruta sin índice pierde 1 937 candidatas de las que 7 son
> aristas reales, y el mismo juicio evita 1 526 aristas falsas—; el dueño de
> un `impl` conserva el camino del módulo (`6681979e`), que se lee por
> ámbitos, y el mapa de dueños dice lo que el código escribe (`665fc694`);
> y el hueco de la ruta sin índice se ve en la cobertura (`e6e2140e`): una
> llamada que el fichero declara y no puede atar deja una referencia detrás
> con la clase `Unresolved`, y el hueco se cuenta. Los goals que leen el
> árbol lo fechan sin construir el grafo (`5a8246e5`): el recorrido son 80 ms,
> el manifiesto 155 ms y el grafo 11,1 s, así que la frescura sin grafo es el
> 1,4% de lo que cuesta el grafo —y los dos digests son la misma cadena,
> byte a byte—, con el contrato de esa frescura actualizado a la garantía
> nueva (`a55d0c4e`). Y la latencia que el catálogo publica es un techo, no
> un coste (`b9776403`): el catálogo declaraba 40 ms para `search_content` y
> 20 ms para `list_files`, y las dos hacen el mismo recorrido del árbol, que
> sobre este repositorio lee 3 057 ficheros y tarda 645 ms; ahora las dos
> publican 1 000 ms, y el campo `latency_basis` dice de dónde sale el número.
> Los fixtures del contrato de superficies no dependen de la máquina
> (`566702d7`): 52 de 52, donde antes cinco estaban en rojo por la
> configuración de git de la máquina. El gate de este bloque salió rojo en un
> test —el contrato que fijaba la frescura de los goals que leen el árbol, que
> la unidad anterior cambió a propósito— y lo corrigió TASK-321 (`a55d0c4e`);
> el recibo del bloque lo escribe su cierre.
> Versión del workspace: `0.107.0` (tag `v0.107.0` en `a48113cd`, 36 commits
> antes de esta punta; la release de GitHub y sus assets no están publicados).
> Última release publicada: `v0.105.0` (2026-11-17, 12 assets).
>
> **La historia vive en el Journal**; aquí sólo vive el estado.

## Qué cambió desde el snapshot anterior (`dcdf91718138f9b950f43d9f736133114c2be0d6` → `092a82776fece22cf89fccbe1bd43930b570ea12`)

Entre una punta y otra entraron **46 commits** (`git rev-list --count dcdf91718138f9b950f43d9f736133114c2be0d6..092a82776fece22cf89fccbe1bd43930b570ea12`).

La base de esta comparación es el corte anterior (`dcdf9171`), que sí existe en
la historia. Lo que sigue no es una lista de intenciones: cada fila dice qué se
movió y en qué commits está; la medición de cada unidad está en su tarea de
Backlog y, cuando la hay, en su recibo del `JOURNAL`. La tabla lleva las
unidades que entraron desde el corte anterior; las del corte anterior se
conservan debajo, con su propia base y su propio corte, porque son la historia
de lo que el corte anterior traía.

| Qué cambió | Commit | Lo que se midió |
|---|---|---|
| La procedencia se re-firma después del rebase | `b067379d` | El rebase movió todos los commits del corte, así que lo que los nombraba nombraba un commit que ya no está en la historia: los manifiestos de producto sellaban el commit viejo y el snapshot declaraba un SHA que ya no existía. Los sellos nombran los commits que existen ahora: los manifiestos nombran el commit que sube la versión y el snapshot declara la punta del corte y lo que entró desde el anterior. La medición del seam se regenera y sólo se mueve su línea HEAD: la medición del árbol es la misma porque el árbol es el mismo. |
| El recibo del bloque 7 se cierra en verde en la segunda corrida | `1c608ae1`, `70effea1` | Primera corrida (2026-11-18, base `2960249e`, sobre `3d195e71`): rc=1 con cinco rojos en el paso de integración —tres del fixture del pack, que la política de git de la máquina no deja commitear en un repositorio sin remoto, y dos derivas del catálogo maestro—. Segunda corrida (2026-11-19, sobre `a48113cd`): los cinco pasos en verde —5.046 unitarios, 2.225 de integración, 520 casos de contrato, `cargo fmt` y `cargo clippy` sin avisos—. Los mutantes no se midieron en la segunda corrida porque el calendario omitió su turno; el ancla sigue siendo la medición real de la primera: 627 mutantes medidos, 618 atrapados, 9 inviables, 0 supervivientes. El recibo está en el `JOURNAL`. |
| El runtime de ELK se construye una vez por realm y lo comparten sus workers | `5541748f` | El worker de layout construía un runtime de ELK nuevo para cada layout, así que cada llamada pagaba el arranque de GWT, y el export por defecto construía un worker por llamada: `cancel()` y `onProgress()` hablaban con instancias que nadie esperaba. El runtime se construye una vez por realm de JavaScript y lo comparten los workers de ese realm; los layouts de un worker corren uno tras otro, así que dos de ellos nunca se solapan sobre el mismo motor. Medido el 2026-11-18 sobre una cadena de 200 nodos con `npm run bench:layout`: 185 ms en el layout que construye el runtime frente a 66 ms en los que lo reutilizan —razón 0,36—. El presupuesto de pared del layout sale de la suite: un umbral sobre el reloj no es un test determinista, y la suite certifica la causa del coste, que se mide a propósito con el bench. |
| El fixture del pack declara un remoto local para que su commit sea admitido | `aa2b8f2a` | La política de git de la máquina juzga cada commit por los remotos del repositorio que lo recibe: un repositorio sin remoto no está clasificado y su commit se rechaza, así que los tres tests del pack fallaban antes de decir nada del producto. Un fixture es un repositorio como cualquier otro, así que declara el remoto local que la propia política declara para los repositorios de prueba —nunca se contacta—. Los tres tests que fallaban pasan: `the_pack_of_a_change_is_one_answer_on_both_surfaces` (4 passed). |
| El catálogo maestro publica las limitaciones y el contrato que el runtime deriva | `e10aeb26` | El master llevaba una limitación menos que la que declara el goal `compare` —la de la evolución de la arquitectura— y una copia a mano del esquema derivado de `graph_explain`, que había perdido la definición de `CoverageInfo` y la descripción de `ExplainNeighbor`. El master sigue escrito a mano —no es un artefacto generado— y las nueve claves curadas no tienen origen en la captura; lo que cambia es que los dos documentos que describen la misma forma la describen igual. Verificado: `cargo test -p cognicode-cli --test it a_goal_is_declared_once` 16 passed; `cargo test -p cognicode-mcp --test it b2_w3_output_schema_contract` 13 passed; `python3 scripts/product/test_product_tool_catalog.py` PASS; `python3 scripts/product/validate_schemas.py` PASS; `cargo fmt --all --check` OK. |
| El banco de escenarios de Guard mide con fixtures admitidos | `f4371aec` | El script `scripts/measure/scenario_cost.py`, que mide los deltas de Guard, crece con los fixtures que la máquina admite —un fixture sin remoto no llega a commitear y su caso mide nada— y con su propio test, `scripts/measure/test_scenario_cost.py`. El commit no registra ninguna medición en su mensaje, así que aquí no se cita ninguna. |
| El índice textual se conecta a la CLI y al MCP detrás de una política de umbral y presupuesto | `12945c90` | Una política pura mide el corpus con el mismo recorrido que construye una búsqueda de contenido y activa el índice de trigramas sólo por encima de 2 MiB y por debajo de un presupuesto de heap proyectado de 256 MiB. Medido con `benches/text_search.rs` el 2026-11-19: corpus de 18,1 MiB, consultas selectivas en caliente -25..40 % de p50, 0,9 s en frío, heap ~0,9 B por byte de corpus; un corpus de 1,2 MiB no gana nada. El rechazo es tipado y queda registrado con su motivo, nunca silencio, y una sesión sin indexar publica `text_index: None` como antes. La CLI construye su sesión por `default_capabilities` y el adaptador del MCP pide la misma configuración al mismo raíz, así que las dos superficies responden a un corpus igual. |
| El corte de `graph_query` publica un cursor atado a la revisión | `61fa1314` | El recorrido y la página se separan: el recorrido genera la secuencia canónica, el presupuesto la recorta y el recorrido se detiene en el primer elemento pasado la ventana, de modo que el corte se demuestra sin recorrer el grafo entero. Una página cortada publica `has_more` y un cursor firmado (`cursor::encode_signed`) atado a este workspace y a la revisión del grafo —un hash de contenido sobre símbolos y aristas en el orden canónico—, así que el cursor reanuda donde se paró la página, una reconstrucción que no cambió nada sigue funcionando, y un cursor de otra revisión, otra pregunta, otra profundidad o un payload reescrito se rechaza con su error tipado en vez de reanudar un recorrido equivocado. `hateoas::continuation_of` construye el enlace de continuación con el mecanismo común, sin cambiarlo. |
| La búsqueda de contenido se pagina con cursores atados a la revisión | `76432bff` | El mismo cursor atado a la revisión llega a la búsqueda de contenido, con su propio contrato (`the_search_says_what_it_did_not_cover.rs`) y el catálogo runtime actualizado. El commit no registra ninguna medición en su mensaje, así que aquí no se cita ninguna. |
| El camino que publica el grafo es el más corto que el grafo sostiene | `3f81eed7` | La búsqueda de camino del grafo de llamadas devolvía caminos que el grafo no tiene: la frontera era una pila, así que encontraba el destino a una profundidad que no era la menor, y la reconstrucción leía el mapa de predecesores del padre del nodo en el que estaba —ese nodo se caía y el origen se empujaba dos veces—. Para el grafo a → b → c devolvía [a, a, c]. El agregado recorre la frontera en anchura y reconstruye el camino desde el recorrido, así que el camino es el más corto, cada par consecutivo está unido por una arista del grafo y ningún símbolo aparece dos veces. El pack del cambio deja de llevar su propio recorrido —preguntaba al grafo con una segunda implementación— y pregunta cuál es el camino. |
| Una llamada escrita dentro de una macro es una llamada | `bfbfe481` | La gramática de Rust no parsea el cuerpo de una macro como expresiones —se lo entrega como árbol de tokens—, así que una llamada escrita dentro no tenía arista, y un test que sólo llamaba a la función cambiada dentro de `assert_eq!` dejaba el pack del cambio sin arista que seguir (`no_test_found`). La regla que lee el cuerpo de una macro vive ahora en un módulo al que llaman los dos lectores. Una llamada en un cuerpo es un nombre cuyo hermano siguiente es la lista de argumentos; una macro invocada dentro del cuerpo pone `!` entre su nombre y el suyo, así que no se confunde con una llamada; y el cuerpo de una definición de macro no es un sitio de llamada. Los tipos de nodo que lo dicen se declaran por lenguaje, y un test de contrato los comprueba contra la gramática que tiene que producirlos. El lector que publica hechos dice que una llamada reconocida por forma es más débil que una llamada leída del código: la publica como inferida, con una confianza menor que uno. |
| Los padres que declaran PHP, Swift, Ruby y Go se publican como aristas `Inherits` | `2853ed48` | El lector de PHP escribía `extends` e `implements` como vínculo, el de Swift escribía su `inheritance_specifier` como vínculo, el de Ruby buscaba un campo `parent` que la gramática no emite —así que no decía nada, contra lo que afirmaba el mensaje anterior— y el de Go leía un campo embebido, que es el struct que hereda sus métodos, como dato plano. Los cuatro nombran ahora un padre como padre, y las dos rutas del grafo lo llevan como arista `Inherits`. Ruby necesita una cosa más: su `class` se nombra con un `constant`, un tipo que el lector de declaraciones no reconocía, así que el lector pregunta primero por el campo `name` de la gramática, que es donde la gramática pone el nombre. Medido sobre fixtures escritos a mano con el binario construido: preguntar qué alcanza un cambio del padre pasa de nada —PHP, Swift y Go respondían el conjunto vacío y Ruby que `Animal` no está en el grafo del proyecto— al hijo `Dog` en los cuatro lenguajes. |
| Los padres que declaran Rust, Python, TypeScript y Java se publican como aristas `Inherits` | `2a6b79be` | Ninguna ruta publicaba los contratos de un símbolo cambiado en esos cuatro lenguajes: el lector de Rust leía el tipo de un `impl` como vínculo y nunca el trait, y los otros tres leían una clase base como vínculo también. Sólo los lectores de C#, Kotlin, Groovy y Ruby publicaban un padre, así que un proyecto con una jerarquía describía un conjunto plano de declaraciones sin relación entre sí. Un padre no es una referencia: la declaración que lo nombra puede vivir en otro módulo del proyecto, así que se encuentra por la regla de todo el proyecto, la que usa la ruta por fichero. Medido con `scripts/measure/change_pack_ab.py` sobre su fixture escrito a mano, el caso del implementor de contrato pasa de un recall de 0,25 a 1,0 —el pack entrega el trait como contrato, la función que construye el tipo como su consumidor y el test que lo ejerce como su test—; la precisión se queda en 1,0 y ningún otro caso se mueve. |
| El dueño de un `impl` se resuelve también entre ficheros | `778ca9d0` | Cuando el dueño nombrado de un supertipo es un nombre que el fichero no lleva, la ruta por fichero soltaba la relación, y una relación sin declaración no es una arista. Ahora la resuelve el índice global del proyecto cuando lo hay, y la relación se queda; el contrato vive en `the_graph_says_who_inherits_from_whom.rs`. El commit no registra ninguna medición en su mensaje, así que aquí no se cita ninguna. |
| El recorrido de la búsqueda de contenido se registra por separado en el contrato de ratchets | `d5821c2d` | El contrato `scripts/ci/test_ratchets.py` describía el recorrido de la búsqueda de contenido y el del listado de directorio como uno solo, con la justificación del listado. Ahora cada recorrido tiene su entrada y su motivo: la búsqueda camina las rutas que el llamante elige, para cualquier tipo de fichero, con su propia política de ignorados y su cursor atado a la revisión, y el conjunto de resultados no es el conjunto de nombres de fichero que poda el inventario del grafo. |
| El borde de lectura de confianza de cada detector llega al planificador | `ebcc4b5c`, `3f9c8593`, `b2b6e127`, `fa2eb80d`, `c32bf615` | El planificador lleva ámbitos de lectura opcionales y el borde de lectura de confianza de cada detector se persiste, así que una adición se puede clasificar contra él: un hecho añadido fuera del borde de confianza de un detector no puede probar que ese detector lo leyera, y su trabajo queda sin veredicto en vez de confirmado. Cada detector publica su veredicto por separado —el de funciones, el de tipos, el de buckets y el de Helm—, y las aserciones nombran la disposición de cada detector, para que un cambio futuro en cuál se excluye se nombre a sí mismo y no sólo el recuento. Los commits no registran mediciones en sus mensajes, así que aquí no se cita ninguna. |
| El detector de Helm produce hechos de revisión y declara los valores sin usar | `727e8397`, `eca286cd`, `28cd2746` | El detector de Helm entra en la producción de hechos de revisión y su valor sin usar se declara, con sus fixtures de equivalencia de modo; la proyección legacy deja de contarlo, y una instantánea completa respeta la reutilización del borde de confianza. Los commits no registran mediciones en sus mensajes, así que aquí no se cita ninguna. |
| Una respuesta derivada conserva su identidad y se reutiliza según el ámbito que declara | `e9cd55f6`, `fb76c08c`, `92ec8c50` | Una respuesta derivada lleva un digest sobre lo que dice, con la línea de cada símbolo separada de él: el hecho `core:defines` de un símbolo lleva su línea, así que editar el código de encima de una función cambiaba el hecho que lo nombraba y el trabajo que leyó el símbolo se programaba otra vez para una respuesta que salía igual. El ámbito de una respuesta cubre los hechos que leyó y las definiciones de los nombres que menciona, y una ausencia es una dependencia como cualquier otra; un camino cambiado, un nombre que apareció donde la respuesta miró y no encontró nada, una dependencia que se movió, una ruta nueva que una colección puede ver, otro productor u otra clase de cobertura prohíben la reutilización y se nombran. La clase de una cosa es lo único que el diff de hechos no ve, así que la vista de la instantánea nueva es la autoridad: un símbolo que deja de ser función y pasa a ser struct prohíbe la reutilización en vez de reutilizarse bajo una identidad que dice otra cosa. El almacén de respuestas está acotado y olvida la base más antigua; lo olvidado es una respuesta que no está. La medición es una razón y no un umbral —qué cuesta revalidar contra lo que cuesta recomputar—, y vive fuera de la suite: `cargo bench -p cognicode-core --bench derived_reuse_benchmarks`. |
| El corte sube el workspace a la v0.107.0 y no publica nada todavía | `cfd8788f`, `2e2835be` (corte v0.107.0) | 284 commits entre el corte v0.105.0 (`3c96a90d`) y éste (`git rev-list --count 3c96a90d..dcdf9171`); el catálogo publica 95 herramientas MCP, 17 de ellas goals. El corte se prepara sin publicar: `v0.106.0` tiene tag y nunca se publicó, y este tampoco trae release de GitHub, assets ni crates.io. El recibo del corte está en el `JOURNAL`. |
| El goal `pack` entrega símbolos con identidad inequívoca, motivo y snapshot | `89af27f3`, `7813ec47`, `7553f266` (CGH-086, #973) | Medido con `scripts/measure/context_pack_ab.py` (9 casos, 15 muestras por caso): la recuperación por nombre de identificador en los 10 primeros es pack 6/6, smart_search en forma de identificador 6/6, smart_search por frase 0/6 y codebase_map 2/9. p50 en caliente: smart_search 41-73 ms, codebase_map 0,39-0,44 s y pack 3,6-4,4 s, porque el pack reconstruye el grafo por llamada. Texto leído: pack 9,6-10,7 KB, smart_search 1,3-2,5 KB, codebase_map 1,05 MB. No se afirma mejora de relevancia ni de latencia: el pack añade evidencia e identidad inequívoca. |
| La selección del pack se adapta al propósito y al nivel de detalle | `23d1b6b5`, `092e01cf`, `32e3b40a` (CGH-087, #981) | Evaluado sobre un corpus fijo y determinista con presupuesto 1500: el híbrido gana en recall y precisión a IDF solo, a PPR solo y al pack plano, con 0 redundancia. Los pesos se buscaron sólo para `diagnose` (check sobre tenido fuera); `refactor` y `architecture` quedan declarados y la proximidad no muestra efecto medido. La superficie del goal no puede alcanzar `cancelled` (el plazo es sólo `time_ms`): CGH-149. |
| El pack de un cambio parte de las líneas exactas y trae sus consumidores | `0afef8f5`, `880d71e4` (CGH-088, #976) | Medido con `change_pack_ab.py` sobre una verdad construida a mano: firma de API, pack 1863 B y 1 llamada, recall 0,667 (0,889 con `--max-tokens 6000`) y precisión 1,0, frente a `git diff` 394 B con recall 0,125 y a grep más lectura de ficheros 1978 B en 9 llamadas con recall 0,75 y precisión 0,857; cuerpo privado, pack 1621 B, recall 0,667 (0,833 con presupuesto ancho) y precisión 1,0 frente a 2106 B en 14 llamadas con 2 no deseados. p50 en caliente 55-110 ms y en frío 60-190 ms: más lento que diff o grep (3-25 ms) porque cada ejecución construye el grafo. |
| La búsqueda de símbolos responde desde tablas de candidatos | `2be7cfbf`, `120091f7` (CGH-089, #983) | Medido (perfil bench, 3 corridas, host compartido): p50 de la búsqueda exacta 3,9-7,7 ms → 12-19 µs con 10k símbolos y 26-55 ms → 0,11-0,19 ms con 100k; la búsqueda por contenido sigue lineal en nombres distintos pero 5-50x más rápida (100k: 25-53 ms → 1-4 ms; 1M: ~300-440 ms → 21-27 ms). Memoria por símbolo 502/1017/472/567 B → 323/415/272/237 B. Se corrige además un defecto previo: con límite la respuesta devolvía las peores coincidencias (recall 0,03-0,79 entre 10k y 100k), y ahora un límite de n son los n primeros de la respuesta sin límite. Recall 1,0 en las cuatro clases (209/209, 196/196, 206/206, 69/69). |
| La búsqueda textual se indexa por trigramas y verifica cada candidato en el código | `457cbfcf` (CGH-090, #988) | Medido con `bench text_search` (3 ejecuciones, corpus de 1433 ficheros y 17,4 MiB): literal raro 102k-177k µs → 13k-29k µs, regex de prefijo 68k-139k → 21k-45k, sufijo 25k-47k → 10k-25k y fallo 81k-138k → 11k-35k; sin ganancia en literal común ni en documentación (67 ficheros). El índice es opt-in, en memoria, con heap 15,5 MiB (~0,9x el corpus), y 13 tests diferenciales comparan la ruta indexada con la simple. |
| Los recorridos se sirven de una adyacencia compacta compartida por la proyección | `7f3e9a16`, `9af9b635`, `3ce86072`, `b8f3991e` (CGH-091, #994) | Medido con 9 muestras a 10k/100k/1M: a 1M la adyacencia CSR retiene 67,71 MiB frente a 106,81 MiB de petgraph (0,63x), el recorrido sin límite baja de 429,7 a 80,7 ms p50 y PageRank de 547,8 a 289,7 ms p50; las asignaciones por consulta de profundidad 3 caen de 13/14/15 a 9/9/10. A cambio, el rendimiento concurrente acotado queda 12-36% por debajo del de petgraph, y se registra como intercambio residual, no como mejora universal. |
| Las consultas se componen con operadores de lectura tipados y acotados | `668121d9` (CGH-092, #982) | El plan publica operadores e índice, la ruta rechazada, la estimación frente al gasto real, la cobertura y las razones; el agotamiento del presupuesto devuelve un subconjunto parcial, los ciclos terminan y un homónimo nunca se elige. Verificado con 18 tests unitarios nuevos de los operadores, 8 de integración del goal `trace` y 1 del resumen de implementadores ambiguos (6 622 pasan y 12 fallan por el conjunto ambiental conocido). Límites: `find` no delega, `graph_query` conserva su propio presupuesto y el planificador elige siempre el índice por construcción. |
| Un pack explica cómo seguir y ofrece enlaces de solo lectura | `1dc55570` (CGH-093, #984) | Medido con `pack_levels_walk.py` (sesión MCP real, 12 llamantes en 4 ficheros): el pack solo entrega 8/12 llamantes en 1 llamada y 25 559 B, el pack más el enlace de consumidores llega a 12/12 en 2 llamadas y 30 241 B, y leer los ficheros cuesta 6 llamadas y 779 B para los mismos 12/12. El consejo de parada es consultivo: `keep_going` con 3 candidatos pendientes, nunca `may_stop` sin huecos certificados. Los niveles de componente y de visión general son inferencias del grafo, no hechos. |
| Los candidatos de investigación se guardan, se revisan y caducan con la revisión | `3f4eb767` (CGH-094, #993) | La bitácora es de ámbito de sesión: un cambio de revisión vuelve caducos los candidatos y los reabre sin autoconfirmar, y confirmar o descartar exige una acción explícita. TDD reprodujo un defecto real —un candidato podía sobrescribir un artefacto del usuario— y ahora el servicio lo rechaza: 5 tests de integración y 12 unitarios. No hay `InvestigationStore` de producción ni consumidor CLI/MCP en el repositorio: los adaptadores deben derivar el ámbito del llamante admitido, porque es una clave de partición, no una credencial. |
| La evolución de la arquitectura se consulta por revisión | `0ffd6136`, `520b2a08`, `e1f44ed9` (CGH-095, #995) | Verificado con 4/4 tests de integración de `architecture_evolution` y 7/7 unitarios, y 2/2 del consumidor en Guard; el plazo de lectura de fuentes es determinista y de cinco segundos, con presupuestos de 256 ficheros Rust, 256 KiB por fichero, lotes de 16 ficheros y 16 MiB por revisión. La evidencia incompleta o discordante devuelve `Unknown` en vez de un delta inventado, y la historia se etiqueta como correlación, no como causalidad. El plazo es cooperativo: una llamada en vuelo debe volver antes de que se exponga el vencimiento. |
| La evidencia SCIP se responde bajo demanda, sin ejecutar nada | `8b92760e` (CGH-096, #997) | Un índice sólo sirve cuando su envelope (repositorio, revisión, configuración de build, indexador, versión, scope y digest) coincide con el esperado: un índice ajeno o caduco se rechaza y la tubería sigue con los niveles inferiores. 8 tests unitarios del decodificador, 7 del cargador y 5 de integración. La comparación de referencias contra el oráculo da precisión y exhaustividad 1,0 —el oráculo es la fuente del fixture, no el compilador— y el coste del índice real (1073 B) queda por debajo de 2 s para decodificar y 1 s para responder, con techo de 64 MiB y 4 M de ocurrencias. |
| El inventario de dependencias Cargo se resuelve offline por revisión | `14527b76`, `ed6e94cd`, `d07052da`, `de7e517d` (CGH-101, #972) | El inventario se compara con el golden de `cargo metadata --locked --offline` producido por un script fuera de la suite: 66 tests de dominio, 4 del goal y 8 de comparación contra el golden, más la paridad CLI/MCP probada por test. La identidad es PURL (identidad, no digest ni procedencia) y cada unidad se ancla a la revisión y al digest del lockfile; las capas observada y distribuida se declaran `not_collected` con su motivo, y `reachable_via` es una cota superior porque el lockfile no declara el tipo de la arista. Sólo Cargo. |
| Los avisos OSV se correlacionan con el inventario sin red | `6fc16451`, `4c5ea7de`, `1960837e`, `9493118a` (CGH-102, #974) | El goal `advisories` distingue `affected`, `not_found_in_scope`, `unknown` y `not_evaluated`: un feed ausente, ilegible, con digest distinto, no interpretable, viejo o sin fecha nunca produce un resultado limpio, y `not_found_in_scope` no significa que el paquete sea seguro. El feed lo aporta el operador como fichero del workspace, con tamaño acotado y sin ruta de red, y cada unidad queda anclada al digest del feed, al del lockfile y al del paquete resuelto: 260 tests de biblioteca y 1442 de integración. |
| Un SBOM se lee como afirmación del productor y se compara con el inventario | `2c968357`, `ded27492`, `e55d6468` (CGH-103, #980) | Medido sobre tres fixtures: la exportación de cargo-cyclonedx da 8 de 9 paquetes listados, sin hallazgos y con la vinculación del artefacto `not_stated_by_sbom`; la exportación de Guard da 9 de 9 y dos hallazgos `non_shipping_listed` (build y dev), sin hashes; la imagen externa escrita a mano queda sin resolver sin `sbom_member` y, con miembro y digest, la vinculación concuerda pero el digest no coincide, y eso se informa. La capa distribuida es como mucho parcial porque el artefacto nunca se inspecciona; SPDX se informa como formato no soportado. |
| `codebase_map` no inventa los símbolos calientes ni el mapa de pipeline | `1f511c76`, `986e0da5` (CGH-083, #968) | Los símbolos calientes salen del fan-in existente con umbral de 2 llamantes y salen vacíos y declarados cuando nadie califica; el texto fijo del pipeline desaparece del mapa y del contexto del resumen de proyecto, y la cobertura se publica como la del grafo que se mapeó (desconocida si el grafo no se midió). Los casos nuevos cubren el símbolo más llamado ordenado al final por id, la lista acotada y ordenada, el grafo sin aristas, el grafo ausente y la cobertura medida para otro grafo. El `len()/4` de tokens queda documentado como aproximado. |
| `graph_query_filtered` ejecuta la consulta que sus filtros describen | `31a4923e` (CGH-111, #979) | Antes respondía 0 nodos y 0 aristas para cualquier filtro mientras su resumen los declaraba aplicados. 13 tests de integración nuevos sobre el manejador real fallan 13/13 contra el stub anterior y pasan 13/13 ahora; la respuesta publica límites, truncamiento, motivo, cobertura y base del grafo leído, además de lo que los filtros dejaron fuera, y un filtro que no nombra nada real se rechaza en vez de responder vacío. |
| La cobertura se vuelve a medir en cada ruta que sustituye el grafo en mano | `f2ab42b8` (CGH-112, #991) | Las construcciones síncrona, por fichero y asíncrona registran la cobertura medida contra la revisión del grafo publicado; las sustituciones por índice ligero o almacén persistido declaran cobertura desconocida y la inyección directa de caché se documenta como no medida. `graph_query` rechaza una medida que no pertenezca a la instancia exacta del grafo compartido. Verificado: 16 tests de `graph_query_says_what_it_traversed`, 6 de conteo de símbolos y 5 de cobertura cacheada. |
| `graph_explain` publica la evidencia de cada relación | `c1acdd50` (CGH-113, #990) | Cada relación sale con su tipo, sus extremos, el lado, la procedencia y la confianza; la respuesta publica además la cobertura medida (desconocida cuando no la hay) y el límite de 20 elementos, con banderas de truncamiento separadas para llamantes y llamados y un aviso en el resumen. 1 test de integración del manejador real y 15 de `graph_query_says_what_it_traversed`. |
| `codebase_map` publica de dónde salió el grafo que mapea | `e042ddbc` (CGH-115, #971) | La base (workspace, origen del grafo y digest del manifiesto de fuentes) se construye con un único constructor del tipo existente y se lee por la misma lectura que usa `graph_query`; el campo se omite cuando la lectura no trae medida o la medida no trae su digest. 5 tests de integración nuevos —medido, sesión, sin medir, sustituido después de la medida y sustituido entre la lectura y la medida—, 44 tests de integración del core de las áreas afectadas y 195/196 de integración MCP (el que falta necesita binario release). |
| `god_nodes` no rotula símbolos de un grafo sin aristas de llamada | `eac5661c` (CGH-116, #992) | La lista vacía se conserva cuando hay varios símbolos y ninguna relación, donde elegir uno sería arbitrario, y el resumen dice que no hay señal de ranking; con un solo símbolo, ese símbolo es la respuesta. 2 tests de integración del manejador (uno con un grafo sin aristas y otro con un centro muy conectado cuyo id ordena el último) más 6 de la vista de proyecto. |
| El goal `compare` nombra el veredicto de cada detector | `f222854e` (CGH-117, #970) | El cable, la CLI y los unitarios contaban dos detectores con conjunto de lectura y hay tres (definiciones de función, de tipo y buckets S3 sin bloqueo de acceso público): para una función renombrada el detector de función queda afectado y los de tipo y bucket quedan desconocidos, porque el planificador no puede probar que no leyeron un hecho añadido desde la base. Las aserciones nombran ahora el veredicto de cada trabajo: 88 tests de `compare`, 5 de cable y 16 de goal en CLI. |
| Cada almacén de grafos entrega un snapshot estable entre escrituras | `2eb5ceec` (CGH-118, #975) | Medido con un binario de depuración (3 corridas x 15 llamadas): con 10k símbolos `load_graph_shared` pasa de 58-63 ms a 0,00 ms de p50 tras la primera llamada y `graph_search_idf` de 154-160 ms a 5,8-5,9 ms; con 50k, de 315-492 ms a 0,00 ms y de 882-1180 ms a 37-41 ms. 16 hilos a la vez comparten un puntero, 8 lectores contra un escritor que publica 30 versiones nunca ven una versión antigua, y `current_checkpoint_id` ya no entra en pánico: es `None` sin grafo. La primera llamada de un snapshot cuesta lo mismo que antes. |
| El catálogo de detectores se puede enviar al planificador | `711a90b6` (CGH-121, #987) | Una respuesta por par (detector, lenguaje), y cada par como unidad de trabajo del `Coordinator` y el `SecurityPack` existentes: 9 tests de integración y 5 unitarios del módulo. Un detector que el paquete no publica, una versión de paquete caduca, un lenguaje sin nombrar o un par marcado como no soportado se responden `unsupported` con la razón del núcleo; un par sin nada observado es `unknown`, el trabajo que el planificador rechaza es `inconclusive` si es obligatorio y `deferred` si es opcional, y varias entradas se combinan en el resumen honesto más débil. Cada respuesta lleva su base y su ámbito de lectura bajo `cognicode.read-scope/v1`. La mitad de Guard queda pendiente del release. |
| Los ámbitos de lectura por fichero se publican y se resuelven | `6a984821` (CGH-125, #985) | El ámbito publicado (`cognicode.read-scope/v1`) nombra los ficheros y símbolos leídos, con marca de truncamiento explícita y cuenta de lecturas no atribuidas, y el resolvedor decide qué lecturas invalida un conjunto de hechos cambiados: un ámbito ausente, truncado, no resuelto o de esquema desconocido fuerza revalidar y nunca se extrapola a una respuesta limpia. El cable es aditivo y el lector tolera campos desconocidos. La tarea de Backlog CGH-125 lleva la verificación de AC1 y AC2 y no registra una medición de rendimiento; la mitad de Guard (fijar el release y consumir el resolvedor) queda pendiente. |
| Las pipelines de equivalencia entre modos pasan a ser API soportada | `9eaf4c3b` (CGH-110, #986) | Las cuatro pipelines cronometradas del banco de equivalencia (incremental y reconstrucción completa, con caché de hechos fría y caliente) se mueven del árbol de tests a `change_tracking::mode_benchmark`, con resumen versionado (`cognicode.mode-benchmark/v1`), percentiles y captura de huecos; el arnés de tests consume ya las entradas publicadas y el sink de evidencia lo aporta el llamante, sin análisis nuevo. La tarea de Backlog CGH-110 no registra una medición: su resumen dice que ningún AC está comprobado porque AC1-3 dependen de la medición del lado de Guard contra el release. |
| El pack reutiliza el grafo publicado y sus estadísticas de ranking | `b7be85e0` (CGH-126, #978) | Medido con `context_pack_ab.py` (3 sesiones x 5 rondas, 15 muestras por caso, 9 casos): p50 en caliente del pack 3,4 s → 0,3 s (mediana de las p50 por caso: 3428 ms → 315 ms), con `smart_search` en ~47 ms en ambos casos. La sesión reutiliza el grafo del servidor y una sola construcción de estadísticas por snapshot, y la decisión de frescura sigue tomándose en cada llamada. La corrección que encontró la medición: la sesión publicaba la cobertura de un recorrido del árbol (completo, 0 pendientes) en vez de la medida de la construcción (5450 pendientes). |
| Las estadísticas de ranking se calculan una vez por snapshot | `88f17e6f`, `18a1ddf3` (CGH-085, #969) | Medido con 3 corridas x 9 filas cronometradas: con 10k símbolos la consulta p50 pasa de 38-94 ms (ruta previa) a 22-47 ms en frío y 0,45-1,65 ms caliente; con 100k, de 550-690 ms a 325-360 ms en frío y 4,4-12 ms caliente; con 1M sólo se midió la caché (construcción 4,4 s, caliente 44-52 ms). En concurrencia x4 con 100k, 363-392 consultas/s frente a ~4 antes. La memoria de las estadísticas es ~320 B por símbolo (30 MiB con 100k). Un test diferencial compara los patrones de bits de las puntuaciones con el algoritmo anterior sobre 40 grafos aleatorios. |
| La cobertura que se publica es la que se midió para ese grafo | `d5ade4b6` (CGH-157, #998) | Tres tests unitarios fallaban en `main` (2 de cobertura y 1 de `god_nodes` con un solo símbolo) y ahora pasan: `cargo test -p cognicode-core --lib` deja 4062 en verde donde antes fallaban 3, y los dos tests gemelos de `codebase_map` pasan 5 donde antes fallaban 2. El nodo único vuelve a ser la respuesta de `god_nodes`, y un grafo sustituido entre la medida y la lectura no se publica. El atado por puntero de la medida se queda: lo que estaba mal era el fixture. |
| La arquitectura self-host deja de estar roja | `78f5e580` (CGH-158, #999) | La capa `application` ya no importa `interface` ni `infrastructure`: el proxy LSP recibe su proveedor por inyección, las identidades de proveedor viven en el puerto y la proyección de arquitectura mide por su propio puerto. El allowlist de CR-06 baja de 51 a 48 entradas sin crecer. `cargo test -p cognicode-core` deja 4062 unitarios y 1557 de integración en verde (en `main` fallaban 1 y 5) y `run-all-contracts.sh` pasa 11 de 11. |
| Toda llamada a subproceso de los scripts de medida lleva su plazo | `9c7bd07b` (CGH-159, #1000) | El contrato `scripts/ci/test_subprocess_deadlines.py` estaba rojo en `main` desde `1dc55570`: dos llamadas de `scripts/measure/pack_levels_walk.py` (la que arma el fixture con `git init/add/commit` y la que hace `git grep` del brazo de ficheros) no pasaban `timeout=`. Con `timeout=GIT_DEADLINE_SECONDS` (120 s) el contrato pasa entero: 8 pasan y 0 fallan, donde antes pasaban 7 y fallaba 1. |
| Una gramática que no sabe leer Rust válido no es un error de sintaxis | `07ee6bf9`, `df117034` (CGH-078, #963) | Medido sobre 12 219 ficheros Rust: 115 fallos (0,94%) antes de subir tree-sitter-rust de 0.23.3 a 0.24.2 y 61 (0,50%) después; `rustc` y `syn` coinciden en los 115 (111 ficheros válidos que la gramática no leía, 4 realmente rotos). El nuevo `GapReason::GrammarLimit` lo decide `syn` como lector independiente, y ni él ni `SyntaxError` producen hechos parciales ni `Pass`; `FACTS_PRODUCER_VERSION` sube a v4. Una regresión: `zerocopy-derive repr.rs` sigue siendo hueco. |
| Un fichero con error de sintaxis ya no pasa en silencio | `1962bea5` (CGH-070, #959) | Tree-sitter se recupera de lo que no parsea, así que un fichero dañado producía las declaraciones que sobrevivieron y ningún hueco: IncrementalComplete y FullRebuild coincidían en `Pass` con definiciones perdidas. El extractor reporta ahora el primer nodo ERROR o MISSING visible como hueco `SyntaxError` con línea, columna y token esperado, y los tokens MISSING ocultos que inserta el escáner no son fallos. `MALFORMED_EDITS_THAT_STILL_PASS` desaparece en favor de `no_malformed_edit_receives_pass`: 10 tests de equivalencia y 3471 unitarios en verde, con `FACTS_PRODUCER_VERSION` en v2. |
| Las plantillas de Helm se deciden por un render, no por la gramática YAML | `ca916d70` (CGH-071, #961) | El texto Go de una plantilla no es YAML: unas fallaban como error de sintaxis y otras parseaban un fragmento afortunado en hechos sobre un documento que no existe, así que un chart nunca llegaba a `Pass`. Ahora la plantilla no se extrae: se decide por chart con un `ChartRenderCheck` inyectado, un render fiel y completo deja el chart sin hueco, y un chart no renderizado deja un hueco `TemplateNotRendered` por plantilla, nunca `Pass`. Se retira el rodeo `WithoutHelmTemplates` del arnés: la lane de Helm pasa 19 tests y `test_helm_lane.py` 11. |
| Go extrae sus tipos y las firmas sin cuerpo no cuentan como funciones | `06841492` (CGH-074, #960) | En Go el nombre lo lleva `type_spec`, así que ningún struct ni interface se extraía; ahora se leen y se clasifican, y un callable sin cuerpo es método en el extractor del grafo, el índice de símbolos y el esquema. El test `the_extraction_matches_the_oracle_in_every_well_formed_scenario` puntúa el corpus con cero falsos positivos y cero falsos negativos (rojo en la base, verde después), y `FACTS_PRODUCER_VERSION` sube a v3. Límite: los alias de tipo de Go (`type X = Y`) siguen sin extraerse. |
| Un `helm` que no puede correr en su entorno confinado no se declara disponible | `7dfba67f` (CGH-077, #962) | El shim de asdf que se encuentra en el PATH ejecutaba `helm version` con código 127 (asdf no estaba en el PATH del proceso confinado) y los 4 tests de motor real entraban en pánico con `EngineFailed` en vez de saltarse. Ahora la disponibilidad es lo que el subproceso puede ejecutar: `helm version` bajo la misma confinamiento que un render, y un binario que no corre es `Unavailable` con su motivo (ruta, diagnóstico y la pista de que debe ser un binario real), nunca un fallo de motor de un binario encontrado. Con el shim real los 4 tests se saltan con el motivo, y con `COGNICODE_REQUIRE_HELM=1` fallan con ese mismo motivo. |
| Un detector de producción lee los hechos de Terraform | `d5189625` (CGH-073, #966) | El detector `infrastructure.unprotected_s3_bucket` lee sólo las declaraciones y referencias de buckets y de bloques de acceso público, así que el índice de reutilización lo vuelve a ejecutar exactamente cuando esos hechos cambian; un módulo con algún `.tf` que no produjo hechos no se juzga como bloque ausente. El corpus gana un bucket sin protección y los 6 escenarios de Terraform dan hallazgos dentro de la parte editada, con IncrementalComplete igual a FullRebuild: 22 tests de equivalencia. La mutación que descarta resultados del detector rompe la certificación en los 3 escenarios de Terraform. La mitad de Helm no se entregó: los charts no producen hechos. |
| El árbol de una revisión se lista una vez para todas sus lecturas | `95edd60a` (CGH-060, #953) | `contents()` ejecutaba `git ls-tree -r` de todo el árbol en cada llamada y `revision_facts` la invocaba por bloques de 256 rutas: con 600 ficheros en bloques de 256 se contaban 4 listados (resolución más 3 bloques), y `produce_revision_facts` sobre 600 ficheros, 5. Ahora se cuenta exactamente 1 en ambos casos. Sólo se cachean identificadores de objeto inmutables; `HEAD` y los listados fallidos se releen siempre, y la caché vive en el adaptador. |
| La release publica un lane *standalone* que corre en cualquier Linux x86_64 | `3c96a90dca9b93778898f701420f1c7d34cccd54` (corte v0.105.0) | El target musl se compila estático (`-C target-feature=+crt-static`), así que el artefacto no lleva glibc enlazada: los binarios construidos aquí (glibc 2.44) corren sin recompilar en un Ubuntu 24.04 con glibc 2.39. `install.sh` instala el lane standalone en Linux x86_64, y el resolver lo prueba antes que el nativo. |
| El volcado de detalle por stderr se acota y dice lo que deja fuera | `68490568` (TASK-305, #895) | `cognicode --format json graph full .` escribía 4 285 666 bytes de stderr: una línea por cada referencia que nadie declaró (44 905) y otra por cada fichero que no se pudo leer. Medido sobre este repositorio con el binario debug: stderr 4 285 666 → 33 456 bytes, con los 135 ficheros listados y el documento JSON con las listas completas (135 / 44 905 / 0); lo que no cabe se cuenta con el número exacto y se dice: «Omitted: 44821 of 44905 pending references were not listed». |
| El prefijo de categoría del limitador no aísla nada y se borra | `523c641c` (TASK-299, #896) | El limitador cuenta por clave y el despacho nunca consultaba el cubo global: el namespace `strict:` no separaba nada de nada. Se borra el mecanismo y se dice la verdad: cada herramienta tiene su propio presupuesto. |
| Los contratos que no miden lo que prometen se renombran | `105cca7a` (TASK-307, #897) | Los restos de la revisión de TASK-297: un doc que describía `list_files` como si leyera ficheros y dos contratos cuyos nombres prometen una duración que no miden. Los tres contratos se renombran para decir lo que comprueban, y se mide que tienen dientes; un test nuevo fija que el listado del árbol no lee los ficheros que lista. |
| El `.gitignore` de un proyecto que no es repositorio se honra | `d303cab7` (TASK-296, #898) | `list_files` y `search_content` caminaban el árbol con las reglas de git por defecto, que solo se aplican dentro de un repositorio: un proyecto que todavía no es repositorio veía sus árboles ignorados recorridos y leídos. La aplicación no puede nombrar el módulo de infraestructura que posee la ley (CR-06), así que el ajuste se replica en el recorrido con su motivo escrito. |
| Un manifiesto que no se pudo juzgar es un agujero de la cobertura | `04a133cd` (TASK-288, #899) | Un manifiesto ilegible respondía exactamente lo que responde un manifiesto que no declara nada: ninguna crate de fuera, y el resto del análisis se presentaba como completo. Ahora el manifiesto ilegible se cuenta como un agujero más de la cobertura, con un motivo propio que nombra el paquete al que pertenece, y la palabra del motivo la publica el dominio, con un solo dueño. |
| Una construcción parcial conserva su manifiesto | `fe9c1232` (TASK-293, #900) | La carga del grafo conservaba el manifiesto sólo cuando la construcción era completa, y una parcial perdía el digest: la base de la respuesta salía sin frescura. Medido sobre este repositorio con el mismo comando: `cognicode overview --format json` pasa de `basis.freshness: null` a un digest, conservando `state: partial` y la cobertura que nombra los 135 ficheros saltados y las 45 006 referencias sueltas. RED: 2 de los 5 tests nuevos; el control y las dos guardas pasan antes y después. |
| La auditoría de aliasing estricto de las gramáticas | `9dc7fc04` (TASK-273, #901) | Medido (200 parseos × 10 corridas × 2 compilaciones): el control —tree-sitter-haskell 0.23.1— aborta 10/10 con `-O3` y 0/10 con `-fno-strict-aliasing`; ruby, bash, yaml y python abortan 0/10 en las dos compilaciones, con el mismo digest del árbol en cada par. Una segunda corrida con otro corpus por gramática dio el mismo veredicto. Ninguna reproduce: queda registrada como no reproducido, con las cifras, y no como sana. |
| El fichero que implementa un nombre es dueño de sus llamadas | `51ff54f6` (TASK-280, #902) | Medido sobre las 15 497 llamadas con calificador de este repositorio: la ruta del índice no pierde ninguna arista por un alias de otro fichero, y la ruta sin índice pierde 1 937 candidatas de las que 7 son aristas reales; el mismo juicio evita 1 526 aristas falsas. La regla y su ámbito se mudan a su propio módulo, `call_ownership.rs`: `per_file_graph.rs` baja de 2 017 a 1 809 líneas de producción y el ratchet de tamaño queda verde. |
| Los fixtures del contrato de superficies no dependen de la máquina | `566702d7` (TASK-316, #903) | En `main` (9dc7fc04) `python3 scripts/ci/test_sdk_surfaces.py` fallaba 5 de 52 tests, y el fallo no era de este árbol: era la máquina —el wrapper de git, los hooks y la política de identidades—. El fixture neutraliza ahora la configuración global y de sistema: 52/52, donde antes 5/52 estaban en rojo, y los mismos 5 en rojo en `main`. |
| Los goals que leen el árbol lo fechan sin construir el grafo | `5a8246e5` (TASK-317, #904) | La frescura no es un dato del grafo: es el digest del manifiesto de las fuentes, y el manifiesto describe el árbol. Medido sobre este repositorio (release, 2 668 ficheros con lenguaje, 20,3 MiB): el recorrido son 80 ms, el manifiesto son 155 ms y el grafo son 11,1 s —la frescura sin grafo es el 1,4% de lo que cuesta el grafo, y de esos 155 ms sólo 28 ms son el disco—. Los dos digests son la misma cadena, byte a byte; lo que se publica sin grafo es `graph_source: null`, y `state_of` —la cobertura— no se toca. |
| El contrato de la frescura de los goals que leen el árbol se actualiza | `a55d0c4e` (TASK-321, #905) | El gate del bloque salió rojo en `a_goal_that_does_not_load_the_graph_publishes_no_freshness`, que fijaba el contrato anterior —`status` y `context` no cargan el grafo, así que no publicaban frescura—. Lo que se retira es la afirmación vieja, no la garantía que la sostenía: ahora la afirma algo más fuerte —el digest que publica un goal sin grafo es el mismo que publica el goal que sí carga el grafo—, y ese contrato tiene un solo dueño. |
| El dueño de un `impl` conserva el camino del módulo | `6681979e` (TASK-318, #906) | El dueño de un `impl` se reducía a su último segmento y el calificador de la llamada también es un nombre desnudo: dos tipos homónimos en dos módulos colisionaban, y la ruta sin índice unía la llamada `b::Widget::new(7)` al método de `a::Widget`. Ahora el dueño conserva el camino con el que está escrito, la llamada lleva el camino de su calificador y los dos se comparan por segmentos, con el mapa de dueños leído por ámbito. GREEN: `an_impl_owner_keeps_the_path_of_its_type` → 6/6; el contrato de TASK-280 → 21/21; los unitarios de `naming` → 57/57 (4 nuevos). |
| El mapa de dueños de `impl` dice lo que el código escribe | `665fc694` (TASK-320, #907) | El defecto D6 —un `impl` anidado en un cuerpo de función concedía propiedad a todo el fichero— quedó resuelto por el recorrido por ámbitos de TASK-318, y este commit lo pina con un test de integración y con el motivo escrito. RED con el recorrido antiguo (`left: ["call_it"], right: []`); GREEN: 2/2; el contrato de TASK-318 → 6/6; los unitarios de `naming` → 58/58. El defecto D5 queda DECIDIDO, no implementado, y el doc lo dice con esas palabras. |
| El hueco de la ruta sin índice se ve en la cobertura | `e6e2140e` (TASK-319, #908) | La ruta sin índice rechazaba llamadas que la ruta con índice publica, y lo peor no era el rechazo: era que no dejaba rastro. RED: las referencias pendientes del fichero eran `[]`; el control —una llamada que el fichero no nombra— y la ruta con índice pasaban antes y después. GREEN: `the_hole_of_the_file_route_is_visible` → 3/3; el contrato de TASK-280 → 21/21; los unitarios de `pending_reference` → 5/5 (tres nuevos). |
| La latencia que el catálogo publica es un techo, no un coste | `b9776403` (TASK-300, #909) | `estimated_latency_ms` no decía qué era: el catálogo declaraba 40 ms para `search_content` y 20 ms para `list_files`, y las dos herramientas hacen el MISMO recorrido del árbol, que sobre este repositorio lee 3 057 ficheros y tarda 645 ms. El número es el techo que el producto concede al trabajo de la herramienta, y ahora significa lo mismo para todas; las dos publican 1 000 ms y `latency_basis` dice de dónde sale el número. RED: los tres tests nuevos fallaban; GREEN: `the_latency_the_catalog_publishes_is_a_ceiling` → 3/3, el contrato del plazo del despacho → verde, la paridad del catálogo → 5/5, el esquema del hilo → 11/11. |
## Release: la última publicada es la v0.103.1

| Tag | Estado | Por qué |
|---|---|---|
| `v0.101.23` | publicada (2026-10-18) | la anterior |
| `v0.101.24` | tag, sin release | su gate de candidato encontró un defecto real del índice de símbolos |
| `v0.101.25` | tag, sin release | su gate de candidato murió en la última etapa por un comando de shell mal escrito |
| `v0.101.26` | tag, sin release | su gate de candidato murió en `clean-clone` por un defecto real del filtro de recorrido |
| `v0.101.27` | publicada (2026-10-22, 8 assets) | lleva los tres defectos que los gates anteriores encontraron |
| `v0.101.28` | publicada (2026-10-22, 8 assets) | lleva el orden del grafo filtrado y la lane de publicación reparada |
| `v0.101.29` | **publicada** (2026-10-22, 8 assets) | lleva las tres unidades nuevas del bloque B1 |
| `v0.101.30` | publicada (2026-10-23, 8 assets) | lleva la ontología: el campo que el consumidor lee |
| `v0.102.0` | tag, sin release | su suite de candidato encontró dos defectos reales (un cert y un test de snapshot) |
| `v0.102.1` | publicada (2026-11-07, 8 assets) | lleva los dos arreglos; instalada en local |
| `v0.103.0` | publicada (2026-11-09, 8 assets) | la anterior |
| `v0.103.1` | **publicada** (2026-11-11, 8 assets) | SDK en crates.io y GitHub Releases; lleva la baja del Explorer en árbol y los nueve arreglos de la auditoría |

Un tag que no llegó a publicarse no se mueve. `v0.101.27` sí se publicó, tras
pasar su gate de candidato sobre el clon limpio —**6507 pruebas, 0 en rojo**—
y la lane de publicación, que tuvo que arreglar tres checks que no podían
pasar antes de llegar a publicar. Lo que se puede instalar es, por fin, el
corte que lleva el filtro de recorrido arreglado.

**`v0.101.30` era la vigente en su momento**, y no movió `v0.101.29`: un tag publicado no
se mueve. Lleva la última de la ontología: un recurso de Terraform y un
play de Ansible dejan de publicarse como una función y como un módulo, y el
campo que el consumidor lee dice qué son. La prueba no se hizo sobre el
árbol del repositorio: se bajaron los assets publicados, sus siete sumas
coincidieron con los bytes descargados, y el servidor MCP publicado
respondió **19 declaraciones y 0 funciones** a un directorio con un `main.tf`.

**`v0.101.29` sigue publicada** y no se movió: el instalador que no
termina el proceso, la señal de material Rust que mira donde mira el grafo y
el grafo vacío que ya no se presenta como un análisis completo.

## La regla que este ciclo destapó

Un gate que muere por cuota de disco **no** dice nada del código que quiere
probar, y confundirse cuesta un ciclo entero:

1. **Cuota de disco.** `/tmp` es un tmpfs con cuota de usuario. Cuando se
   llena, `cargo test` devuelve `os error 122` y **379 pruebas fallan a la vez**
   con un error que no menciona la cuota. El arreglo es mover los temporales a
   un volumen con espacio: `TMPDIR=/var/home/rubentxu/cognicode-tmp`. El
   volumen de compilación ya se movió; los temporales de las pruebas, no.
2. **Defecto real.** El filtro de recorrido excluía cualquier ruta que tuviera
   un directorio llamado `.cache` en cualquiera de sus componentes. El gate de
   candidato clona en `~/.cache/cognicode/gate/`, así que el clon se ciega a
   sí mismo y el proyecto sale vacío. **Arreglado y fusionado**: el filtro ya
   no ciega al clon.
3. **Carriles que se invalidan entre sí.** Dos gates de merge corriendo a la
   vez sobre el mismo repositorio comparten el puntero de la última corrida, y
   se invalidan mutuamente. El síntoma —«cookie file not created» con la
   etapaunderlying en verde— no dice nada del código. Los gates pesados van
   **en serie**, uno detrás de otro.
4. **La máquina decidía el veredicto.** Un repositorio de laboratorio que una
   prueba construye hereda la configuración de git de quien la ejecuta. En una
   máquina con una política de identidad, los commits del laboratorio se
   deniegan, el repositorio se queda sin historia, y las pruebas leen «0
   commits» donde había dos. Affected: nueve pruebas de Rust y cuatro
   contratos. Ninguna fallaba por el producto.
5. **`crates.io` retiró `tokio 1.54.0`** después de la última vez que `main`
   pasó su propio gate, así que `main` llevaba su comprobación en rojo sin que
   nadie lo mirase.

Y tres que encontró la propia lane de publicación, al publicar de verdad:

6. **Un gate que exige un directorio que nadie escribe.** La lane pedía un
   `dist/` que el candidato dejó de escribir en octubre. Pasaba en los
   worktrees viejos, porque el directorio viejo seguía ahí, y rechazaba
   cualquier árbol limpio con un candidato completo. Medía el worktree.
7. **El momento de la comparación es parte del contrato.** La comprobación del
   conjunto publicado corría *antes* de que se subieran los manifiestos, y
   comparaba contra un conjunto que los incluía. No era una comprobación más
   estricta: era otra comprobación, y siempre fallaba.
8. **Un 404 justo después de escribir suele ser tu propia escritura.** La
   prueba de consumidor descargaba los assets segundos después de sustituirlos;
   GitHub da id nuevo a cada asset re-subido, y el id que pedía la descarga
   ya no existía.

Y una que encontró el propio squash de este ciclo:

9. **La cabecera de una fusión la compone la forja, y no pasa por los hooks.**
   El squash crea un commit cuyo mensaje es el título del pull request más la
   referencia del pull request, y ese commit lo crea el servidor: nunca pasa
   por los hooks que juzgan los commits que hace esta máquina. La política lo
   veía por primera vez cuando el clon intentaba seguir a `main`, y lo que
   quedaba era un commit que **ningún** clon podía atravesar con un `git
   pull`. Ahora el título se juzga antes de la fusión, y el publicador del
   gate consulta el juez antes de gastar sus minutos.

Y otra que encontró la ontología, que es de la misma familia:

10. **Un contrato que no se ha visto rojo no mide nada.** Las seis pruebas
    del contrato de la ontología pasaron en verde el día que se escribieron,
    y eso no decía nada: un contrato que no puede fallar puede estar
    midiendo una cosa que no es la que dice medir. La demostración es un
    experimento reversible —revertir sólo los dos lectores y volver a
    leer— y lo que entonces se leyó fue `"function"` para un bucket de S3 y
    `"symbol.module"` para un play de Ansible. Es el mismo cuidado que se
    tuvo con la autoridad de mentira del juez de la cabecera, aplicado al
    otro lado: no basta con que el contrato pase, hay que haberlo visto
    fallar.

11. **Un gate que no empieza no es un gate en rojo.** El `merge-gate` de
    este ciclo se negó a arrancar con el código 2 y un motivo que sí dice
    algo: el volumen de compilación no tenía sitio. El volumen por defecto
    —compartido con los demás checkouts de la máquina— estaba al 99%, y la
    regla que lo vigila pide 30 GiB antes de empezar. La salida ya estaba
    escrita y no es liberar cachés ajenas: `PREFLIGHT_WORK_DIR` mueve el
    trabajo a un volumen con sitio, y este repositorio vive en otro
    volumen con espacio de sobra. Dos cosas se midieron para no elegir a
    ciegas: un fichero de 2 GiB escrito y borrado **no devolvió** el
    espacio, lo que distingue «no se libera» de «otro proceso lo está
    tomando»; y la papelera del sistema acumulaba casi 400 GiB de caché de
    build ya descartada de este proyecto, regenerable por construcción.
    La regla de `build-volume.sh` no es burocracia: es la que convierte una
    muerte por cuota en un motivo que dice la causa y la salida.

12. **Un guard que compara dos listas escritas a mano no vigila la
    verdad, vigila que las dos se parezcan.** La lista de lenguajes que
    el producto declara y la lista de un documento se comparaban entre
    sí, y por eso el guard daba verde mientras las dos mentían: el
    registro —lo único que decide qué puede leer el producto— no estaba
    en la comparación. La regla que sale de ahí es general: un guard
    tiene que medir contra **la autoridad**, no contra otra copia. Y
    cuando la autoridad ya existe y es viva, lo correcto es derivar de
    ella y dejar de mantener la copia.

Un rojo de gate se lee primero: qué etapa, qué error, y si el error es del
código o de la máquina.

13. **Un gate que depende de la red no es un gate.** La etapa `contracts` del
    gate se puso en rojo sin que cambiara una línea del código que certificaba:
    entre la corrida verde y la roja solo había un párrafo del Journal. La
    causa era que un contrato aísla el `HOME` para no heredar nada de quien lo
    ejecuta, y al aislarlo deja a `rustup` sin toolchain, que la descarga desde
    la red: 117,7 s por llamada, con el `timeout=120` del contrato al borde. La
    red decidía el veredicto, y dos corridas del gate de esa misma mañana
    habían fallado igual. La regla: una comprobación que necesita un dato de la
    máquina —el host, la toolchain, la versión— lo recibe como dato, y si no
    puede obtenerlo **falla cerrado y lo dice**, en vez de inventar un valor y
    sacar de ahí un veredicto sobre otra cosa.

14. **Lo que no cambió se conserva, y lo que decide qué se rehace es la
    identidad, no el nombre.** Rehacer el grafo entero por tocar un fichero
    no es lentitud: es trabajo que se tira. Y la pregunta de qué hay que
    rehacer tiene una respuesta que no es «el nombre de la función», sino
    «la identidad de la declaración»: un nombre puede seguir existiendo y
    ser otra cosa —movida de línea, con otra declaración al lado—, y en ese
    caso la respuesta que se guardó ya no vale aunque el nombre sea el
    mismo. La regla que sale de ahí: cuando se decide qué se invalida, se
    compara **lo que identifica**, no lo que se nombra; y lo que se conserva
    se escribe en el libro mayor, porque una respuesta conservada sigue
    siendo una respuesta —un libro que sólo guarda lo nuevo se vacía en
    cada construcción y rehace el proyecto entero sin querer—.

15. **El mensaje de una fusión lo compone la forja, y el juez que lo juzga
    llega tarde.** La lección 9 dijo que el squash no pasa por los hooks; esta
    ventana lo midió: el título del pull request se juzga antes de la fusión
    **si la fusión la pide el publicador del gate**, y no si la pide la CLI de
    GitHub. Medido el 2026-11-05: un squash cuya cabecera llevaba una línea de
    crédito entró en `main` sin que nadie la juzgara, y el primer juez que la
    vio fue el hook local, cuando el clon intentaba seguir a `main` —que es
    decir, cuando el daño ya estaba hecho y el commit ya era la historia. El
    arreglo no es del lado del hook: es que **la fusión se juzga antes de
    ocurrir**, en el mismo sitio que se pide. Y el arreglo del daño ya hecho no
    es reescribir `main` —que está protegido y no se reescribe—: es que el
    crédito que la política prohibe tenga una casa donde sí quepa. La política
    dice cuál: `AUTHORS.md` —que este repositorio aún no tiene— y, mientras
    no exista, el `JOURNAL`. El mensaje del commit no es esa casa: es el sitio
    donde el crédito no puede ir.

## Unidades abiertas

| Unidad | Qué es | Detalle |
|---|---|---|
| **B3** (`C23`) | ontología y arquitectura simplificadas | `docs/adr/ADR-056-the-routes-say-the-same.md` |

La fila de la tabla es lo único que este árbol deja abierto: `C23` —que la
construcción del grafo, la caché, la resolución y las métricas dejen de vivir
en un mismo archivo— es el único candidato de la cola de la misión
(`goal-compass.json`), y ni el bloque 5 ni el bloque 6 lo cerraron. Lo que
cerraron es una parte del camino que `C23` promete: la ruta sin índice ya no
se traga el hueco que deja (`e6e2140e`). El resto de su criterio **no está
verificado en este árbol**: que las tres rutas publiquen la misma cobertura, las
mismas relaciones y los mismos huecos sobre el mismo corpus, con un test que lo
compruebe, sigue pendiente, y el servicio de análisis continúa siendo un módulo
—3 914 líneas, de las 4 369 que la auditoría del 2026-10-24 midió— sin
partirse por responsabilidad.

**El snapshot dice quién lo produjo, está cerrada.** El producto persiste un snapshot del grafo y lo vuelve a servir cuando las fuentes no han cambiado. Lo que guardaba era el grafo y el manifiesto de contenido; lo que no guardaba era quién lo había calculado. La decisión de servirlo comparaba el manifiesto con el disco y nada más, así que un binario distinto —otra versión, otro commit, otras capacidades— servía el snapshot como si fuera suyo: el consumidor recibía un grafo que había calculado otro analizador, con otra ontología y otras reglas, y nada en la respuesta lo decía. La base publicada declaraba el workspace, la configuración y las fuentes con `complete: true`: una identidad a medias.
La identidad vive ahora en el dominio, en un valor con constructor puro: `SnapshotKey` dice qué se miró (el workspace), quién lo miró (el analizador: su versión, su commit y sus capacidades) y con qué forma se escribió (el esquema). El snapshot la guarda y se decide con ella, y la primera pregunta al cargar es sobre el productor, que no cuesta nada porque se responde sin leer el árbol. Si lo produjo otro analizador, no se sirve: el producto reconstruye y el motivo queda en el log. La base publicada gana cuatro campos que salen de la misma clave con la que se escribe el snapshot, y el catálogo publicado declara los mismos.
El RED está medido sobre el camino malo: los tests nuevos fallaban 3 de 4 y el contrato de CI encontraba 16 hallazgos contra el código anterior. Con el binario real por stdio, un snapshot al que se le cambia la versión declarada no se sirve. Lo que queda de esta unidad —que un cambio no rehaga el grafo entero, y la medición de frío, tibio y edición— está medido y encolado como `C47`.

**Una fecha se publica solo si se midió, está cerrada.** El producto publicaba la marca de tiempo de un fichero como un número de segundos desde la época, y ese número decía siempre algo: cuando la fecha no se podía leer publicaba `0`, que dice «1 de enero de 1970»; y el grafo por fichero, que convertía la distancia a la época en vez del instante, publicaba 1980 para un fichero de 1960. Once sitios de producción medían la fecha por su cuenta. La caché nunca sirvió un grafo viejo —la invalidación compara también el hash del contenido—, así que el defecto no era de estabilidad: era que el producto publicaba una fecha que no había medido.
La causa eran tres hechos distintos —una fecha medida, la época exacta y la ausencia de fecha— vestidos del mismo número. Ahora el tipo publicado distingue los tres: `Some(0)` es un fichero escrito en la época, `Some(-60)` uno escrito antes, y `None` uno del que no se sabe cuándo se escribió. El signo no es decorativo: un fichero puede traer una fecha anterior a la época, y un contador sin signo no la puede representar. La medida tiene un dueño único en el dominio, y la caché sigue invalidando por contenido: un fichero sin reloj no invalida el snapshot por su cuenta.
El RED está medido sobre el camino malo: los tests nuevos fallaban 2 de 3 y el contrato de CI encontraba 24 hallazgos contra el código anterior. Con el binario real por stdio, un fichero de 1960 devuelve `modified: -60`.
**Un rechazo llega al cliente como un rechazo, está cerrada.** El servicio de ficheros puede rechazar una petición —un camino fuera del workspace, un patrón que no es una expresión regular— y eso es una decisión del producto, no una caída. Pero los cinco handlers que pasan por el contador de métricas reconstruían el error como fallo interno, de modo que el cliente recibía "application: Internal error: Invalid parameter: …" donde debía recibir "application: Invalid parameter: …".
La causa no era el aplanado sino su por qué: el contador exigía su propio tipo de error, así que el llamante tenía que convertir el suyo y reconstruirlo después, y esa reconstrucción perdía la categoría. Ahora el contador es genérico sobre el error y lo devuelve intacto; pide una etiqueta, que es lo único que la telemetría necesita saber. La etiqueta es la categoría del error, con un match exhaustivo que el compilador mantiene al día.
El defecto era invisible a la suite entera por una razón concreta: el servidor MCP inicializa el colector de métricas y los tests no, de modo que la suite probaba siempre el camino que ya funcionaba. El RED está medido sobre el camino malo: los dos tests nuevos fallaban y nombraban los cinco handlers, y el contrato de CI fallaba dos de cuatro contra el código anterior. Con el binario real por stdio, el servidor —que sí cuenta— entrega la categoría.

**El consumidor declara la versión sobre la que escribe, está cerrada.** La
escritura condicional existía en la capa de aplicación, pero el borde la perdía: el
campo se fijaba a `None` en la conversión, el esquema del protocolo no lo declaraba,
y `read_file` no publicaba ningún digest. Es decir, la capacidad existía y era
inaccesible: el consumidor no tenía forma de nombrar la versión que leyó. Ahora
`read_file` publica el digest del fichero entero, y sale de la misma lectura que
cuenta las líneas —sin una segunda pasada por el fichero, y con el orden seguro,
porque el digest se calcula antes de leer el contenido—. `write_file` y `edit_file`
aceptan el hash declarado y la conversión lo lleva. El documento publicado declara
el campo, y la captura del runtime se refrescó desde un `tools/list` real: su
`tool_version` decía `0.101.17` y el gate, que sólo comparaba el conjunto de
nombres, no se enteraba.
La demostración está hecha: seis de los siete tests nuevos se vieron fallar antes,
el contrato fallaba dos de seis, y el UAT con el binario real por stdio leyó,
escribió declarando la versión y fue rechazado cuando la versión ya no era la.

**La escritura se publica entera, o no se publica, está cerrada.** El servicio
de ficheros abría el temporal con `File::create`, que no exige creación exclusiva,
de modo que un temporal preexistente se trunca; la limpieza estaba sólo en el error
del cambio de nombre, así que un fallo de escritura dejaba el temporal en disco; y
no había comprobación de versión, de modo que una edición pisaba el trabajo de otro
editor entre la lectura y la escritura sin que nadie se enterara. Ahora hay un
adaptador único: el temporal se crea en exclusiva, el contenido se sincroniza antes
de que el destino exista, el directorio se sincroniza después del cambio de nombre,
y la limpieza está en `Drop`, de modo que lo que no se publica se borra porque el
escritor se suelta y no porque alguien se acuerde de borrar en cada camino de
error. El llamante puede declarar la versión que leyó, y la escritura se niega si
el destino ya no la tiene: la versión se comprueba antes de crear nada —para que
una petición rechazada no deje ni el fichero ni los directorios que pidió— y otra
vez justo antes de publicar. El digest es el del producto, no una tercera forma de
hashar. La demostración está hecha: tres de los cinco tests nuevos se vieron fallar
antes, y el contrato que vigila que no vuelva comprueba que cada detector nota un
texto que la viola.

**Un corte por byte no parte un caracter está cerrada.** El servicio de ficheros
recortaba el texto por índice de byte, y con texto multibyte un índice dentro
de un carácter abortaba el proceso: el desplazamiento lo elegía el llamante —
el token de continuación no está firmado— y el tamaño del trozo también. El
corte se pide ahora con la forma que el tipo hace segura: los tramos se toman
con `get`, que devuelve `None` cuando el rango no cae en fronteras, y el
tamaño del trozo se ajusta al último carácter entero que cabe. Un módulo
nuevo de fronteras sustituye a los recortes sueltos, y hay un contrato que
vigila que no vuelva: no lista los cortes prohibidos uno a uno, sino que mira
cualquier corte por índice sobre texto en los ficheros que recortan. La
demostración está hecha: los cuatro tests nuevos se vieron abortar antes, en
las líneas 986, 1003 (dos veces) y 1376.

**Lo que se rechaza no deja rastro, y las ediciones se aplican al original está
cerrada.** Dos controles llegaban tarde o no llegaban. El límite de tamaño de
`write_file` se comprobaba después de crear el árbol de directorios, así que una
escritura rechazada dejaba en el disco lo que había pedido: el límite es el único
control que depende sólo de la petición, así que es el único que no puede llegar
después del efecto. Y las ediciones se comprobaban sobre el contenido original pero
se aplicaban sobre el resultado de la anterior: sobre `A B`, `A→B` y `B→C`
producian `C C`, y sobre `abc`, `ab→X` y `bc→Y` la segunda edición desaparecía en
silencio con `applied: true` y sin motivo — una petición declarada aplicada cuando
la mitad de lo que pedía no se hizo. Ahora el tamaño se comprueba antes de crear
nada, y las ediciones se aplican a la vez sobre el original: las posiciones se
calculan sobre el original, los cambios se aplican desde el final, y dos ediciones
que se solapan se rechazan con el motivo `overlapping_edits` en vez de perder la
segunda en silencio. La garantía que el servicio ya publicaba —cada edición
encuentra exactamente una ocurrencia— pasa a ser lo que el código hace.

**Una etapa que no puede hacer caer la puerta dice qué observa, y la que dice
que instala instala.** Trece etapas se ejecutaban sin poder bloquear, y
ninguna declaraba qué valen: su motivo vivía en la prosa de un pipeline y
citaba un `ci.yml` que ya no está en el repositorio, porque la casa migró de
GitHub Actions a PipelineK y el nombre del workflow viejo se quedó en el
comentario. Ahora las trece que tragan un fallo están declaradas con su motivo
y su recuento comprobado, en un contrato que pone en rojo la etapa nueva que
se marca advisory sin declararse, y la etapa nueva que traga un fallo sin
decirlo. Y la que se llamaba instalación en HOME limpio sólo planificaba:
`cogh install` es un dry-run que imprime el destino y sale con cero. Ahora
instala de verdad, con la opción de aplicar, y fija la raíz dentro de su
propio HOME — porque sin esa fijación la raíz la decide el `CARGO_HOME` del
entorno, y en un runner de CI eso es fuera del sandbox que la etapa declara.

**El grafo deja de tener una segunda manera de responder está cerrada.** Una
instantánea de un grafo dice cómo lucía una vez; no puede decir que el grafo
*siga* al código, porque un grafo que conteste lo mismo antes y después de un
renombrado pasa todas las instantáneas tomadas antes y falla todas las
tomadas después. Ahora hay un solo escenario que cambia el código y hace dos
preguntas a la vez: qué se movió —la identidad renombrada ya no se publica, la
nueva sí, y la relación sigue al nombre nuevo— y qué se quedó —cada otra
identidad y cada otra relación donde estaba—. Y la caché de ficheros olvidó
el fichero que cambió, y sólo ese: se relee uno y se reutilizan los otros
dos. La identidad se compara por nombre y fichero **relativo**, porque lo que
se compara es el código y no dónde está el código. La demostración está
hecha: anulada la huella de la caché, el contrato se puso rojo diciendo que
la identidad renombrada ya no se publicaba, es decir, que el grafo
respondía lo mismo de todo.

**C16 está cerrado.** El grafo del proyecto tenía una segunda puerta, en las
estrategias, que nadie usaba pero que seguía abierta: sus constructores se
comían los errores del recorrido y su método por defecto declaraba
`Complete` sobre un grafo que no había medido. La puerta del índice era la
peor: el MCP ofrecía una estrategia que **no indexaba nada** y contestaba
"tu proyecto no declara ningún símbolo", con un mensaje de éxito y 0 ms.
Y la ruta que camina el proyecto completo declaraba `Complete` sobre un
proyecto con una fuente rota, mientras la ruta por fichero la declaraba
`Partial`. Ahora el trait de estrategias queda con lo que todas pueden
cumplir sin mentir —indexar— y el grafo se construye en un solo sitio: el
servicio. El lector examina el árbol antes de publicar sus símbolos, y como
el árbol se analiza una vez y se lee dos veces, el cuidado sale más barato
que antes. La ruta filtrada usa el mismo inventario y el mismo informe que
la completa. La demostración está hecha: revirtiendo sólo las dos
correcciones, cinco contratos se pusieron rojos.

**La lectura declara la identidad de lo que leyó está cerrada.** El control
plane respondía con el veredicto, las reglas y las violaciones, pero no
decía **sobre qué código** se emitieron: el producto publicaba el veredicto
sin publicar las fuentes que lo sostienen, y un consumidor no tenía con qué
comparar. La primera versión de esa identidad tenía un defecto que la
invalidaba entera —el resumen se calculaba sobre la ruta **absoluta**, así
que el mismo código leído en dos sitios daba dos identidades distintas, y
la identidad era del sitio y no del código—. Ahora la identidad se calcula
en la **misma pasada** que recorre el árbol, sobre el mismo conjunto de
ficheros que el evaluador examina, y sobre la ruta **relativa** a la raíz
leída: el mismo código tiene la misma identidad donde esté el árbol. El
estado es un tipo cerrado —hay identidad o no la hay— y cuando no la hay el
resumen no viaja, porque el resumen del conjunto vacío se parecería a «no
hay nada» y a «no lo sé». Las dos rutas publican el mismo campo con la misma
identidad, y la forma canónica está escrita en
`docs/roadmap/consumer-contracts/specs/SPEC-CU-010-CONTROL-PLANE-READ.md`.
La demostración está hecha: el contrato de portabilidad se vio fallar antes
de la corrección y otra vez al revertir sólo la elección de la ruta.

**C26 está cerrado.** El lector de un lenguaje contestaba lo mismo a tres
hechos distintos: que declaraba algo, que no aplicaba a aquel fichero, y que
fallaba — y el fallo real, que es un lector que revienta, se lo tragaba el
`catch_unwind` y acababa pareciendo un fichero que no declara nada. La
posición tampoco era real: las declaraciones se construían con
`Location::new(fichero, 0, 0)`, así que el producto publicaba la línea 1 de
cualquier fichero. Y un fichero con un error de sintaxis lo publicaba el
lector de Terraform mientras el lector genérico lo rechazaba: los dos
caminos no podían estar en desacuerdo sobre lo que es un fichero roto. Ahora
el desenlace está tipado —declaró, no aplica, o falló con su causa—, el
consumidor que recibe un fallo lo dice en vez de caer al lector genérico, y la
declaración se publica donde está escrita. La demostración está hecha:
revirtiendo el tratamiento del fallo, la posición o el rechazo del fichero
roto, los contratos correspondientes se pusieron rojos.

**C15 está cerrado.** El producto llevaba cuatro listas distintas de
extensiones y cada una contestaba a una pregunta distinta: el vigilante miraba
la extensión y nada más, el inventario clasificaba con una tabla propia y el
endpoint publicaba una lista que no describía lo que el servidor vigilaba. Lo
que el vigilante vigilaba no era el proyecto: en este repositorio miraba
**248.757 ficheros** frente a los **3.122** que recorre el inventario, y cada
instalación de dependencias era un lote de cambios que reconstruía el grafo
entero. Ahora hay una regla, en un sitio: el producto observa un fichero
cuando puede decir qué es y cuando vive donde el producto mira. La
clasificación sale del registro de lenguajes, el inventario y el vigilante
aplican las mismas reglas —los directorios ruidosos y lo que el repositorio
excluye—, y el endpoint publica la lista del núcleo en vez de la suya. El
vigilante vigila ahora **2.870 ficheros**, exactamente los que el inventario
recorre y que el producto puede nombrar, y el endpoint anuncia 60 extensiones
en vez de 21. La demostración está hecha: revirtiendo cada mitad de la regla
por separado, los contratos correspondientes se pusieron rojos.

**C10 está cerrado.** El producto publicaba un trozo de la identidad de una
cosa como si fuera su nombre. Para un símbolo pasaba por casualidad —el nombre
está en el medio de la identidad—, pero para una declaración que un lector de
infraestructura nombra, un recurso de Terraform o un play de Ansible, el trozo
que sobrevivía era el fichero donde la cosa vive: el producto llegaba a decir
que "main.tf" era el símbolo del que más depende el proyecto, y lo preguntaba
en voz alta en las preguntas sugeridas. En el camino de hechos, cada lector
respondía de otra manera: el hecho se descartaba, el fichero quedaba vacío, o
el nombre salía como el fichero. Ahora el dominio declara la gramática de la
identidad y la lee en un solo sitio, y los publicadores toman el nombre del
símbolo que lo lleva. La identidad de una declaración no cambia de bytes: el
recurso sigue siendo `tf:main.tf:aws_s3_bucket.app_bucket`. La demostración
está hecha: revirtiendo el lector, o revirtiendo los publicadores, los
contratos correspondientes se pusieron rojos.

**C9 está cerrado.** El dominio construía su propio adaptador: el puerto de
proyección montaba la implementación concreta de infraestructura en una
función libre. La costura se invirtió —el puerto declara la fábrica, la
infraestructura la implementa, la raíz de composición la inyecta y los
algoritmos la reciben hecha— y el guard arquitectónico aprendió a ver la
dependencia escrita donde se usa, no solo la importada. Ese era el agujero:
el guard daba verde sobre el defecto que dice impedir, porque solo leía
sentencias `use`. La demostración está hecha: reintroducir la construcción en
el dominio volvió a poner el guard en rojo con el motivo exacto.

**C30 está cerrado.** La lista de lenguajes que el producto declara sale
del registro de parsers, y el documento de la matriz ya no declara lista
propia. Antes esa lista la escribía a mano y se había separado de la
verdad en las dos direcciones: anunciaba tres extensiones como si fueran
lenguajes —`jsx`, `tsx`, `luau`— y callaba doce que el producto sí lee.
Un guard que comparaba dos listas escritas a mano daba verde sobre esa
mentira; ahora mide la derivación contra el catálogo publicado.

**C6, C31, C5, C21, C8, C7, C32, C14 y C19 están cerrados.** El lazo de feedback ejecutaba la
biblioteca del crate y nunca el test de integración que se acababa de
escribir: ahora pide el binario que produce ese fichero —y sólo ese— sin
convertir el modo rápido en la batería completa. La autoridad de una
herramienta dejó de derivarse del catálogo del proyecto analizado. La línea
base vacía dejó de obligar a reejecutar la suite entera. La configuración
ejecutable dejó de apuntar a documentos que no existen, el guard de
procedencia pasó a gobernar el contrato del consumidor, y cada superficie de
prueba tiene ahora un carril declarado o la razón escrita de por qué se
queda sin él. Y el gate da el mismo resultado en cualquier máquina: los
laboratorios de git ya no heredan las reglas de quien los ejecuta.

**C14 se cerró con `v0.101.27`**: una PR fusionada no es una release, y esta
sí se publicó, verificada desde sus propios bytes y con los binarios
instalados arrancados fuera de cualquier repositorio.

**La guarda del toolchain no depende de la red, está cerrada.** Una comprobación
del gate que necesita un dato de la máquina —el triple del host— lo pedía
justo donde no lo había: dentro de un entorno aislado que deja a `rustup` sin
toolchain, con lo que el shim la descarga desde la red. Medido: 117,7 s por
llamada, con el `timeout=120` del contrato al borde. El resultado era que la red
decidía el veredicto del gate, y dos corridas de esa misma mañana ya habían
fallado con la misma firma. El defecto de fondo era del mismo origen: cuando
`rustc -vV` fallaba, el host quedaba vacío y el target **nativo** se rechazaba
como si fuera cruzado, con el motivo de que faltaba un compilador que nadie
había preguntado.
Ahora la guarda recibe el host como dato y no ejecuta `rustc` cuando se le da;
cuando no lo recibe, lo resuelve como antes y **falla cerrado** si no puede,
nombrando esa causa en vez de sacar un veredicto sobre el target. El contrato
resuelve el host una sola vez, en el proceso padre y con el entorno real, y la
hermeticidad es estructural: la función que ejercita la guarda rechaza una
llamada sin host salvo que se pida explícitamente la ruta de resolución. El RED
está medido sobre el camino malo: dos de los tres tests nuevos fallaban con el
veredicto falso, siendo el target nativo. El GREEN está medido: el contrato
completo, 11 de 11, en 0,64 s —antes, 117,7 s por llamada—, y la suite entera
de contratos, 438 comprobaciones verdes y 0 rojas.

**El grafo se reconstruye sólo donde cambió, está cerrada.** Tocar un fichero
rehacía el grafo entero: la fase de resolución —la que mira 34 779 relaciones
en un proyecto de 400 ficheros— se repetía completa en cada construcción, y el
consumidor no tenía forma de saber cuánto de su grafo anterior seguía en pie.
Ahora un módulo nuevo, `infrastructure/graph/reuse.rs`, es el dueño único de
esa decisión: lleva un libro mayor entre construcciones con lo que la última
sabía de cada fichero —su hash y la identidad de cada declaración que hace— y
lo que resolvió para cada par (fichero llamante, nombre llamado). La regla es
la de la **identidad**: un nombre se invalida cuando algún fichero —cambiado,
nuevo o borrado— añadió su declaración, la eliminó, o le dio otra identidad;
y el fichero de quien llama invalida sus propias relaciones, porque las
llamadas que dice se leen otra vez en cada construcción. Lo que el cambio no
toca se conserva.
Antes de escribir la regla se midió que esa identidad es estable —sobre el
corpus de 400 ficheros, el conjunto completo de ids de la construcción en frío
y el de la caliente son idénticos: 18 011 ids, 0 aristas colgantes—, porque una
regla de identidad sobre identidades inestables no sería sound. El primer
sondeo decía lo contrario (1 299 pares con id distinto) y era un artefacto del
propio sondeo: el mapa colapsaba homónimos y guardaba el último según el
orden de iteración.
El GREEN está medido sobre el camino malo, con mutación focal: se rompieron
tres veces la regla a propósito y cada mutante murió sólo por los tests
escritos para él —la regla vieja por nombre, la regla vieja con guarda de
ámbito, y la regla sin la cláusula de identidad—, y los tres se revirtieron.
La suite de caracterización queda en 10 de 10, y la medición (CU-005.6) sobre
400 ficheros en 61 directorios: frío 3,371 s; tibio 766,7 ms de p50 y 771,3
ms de p95; edición al final 820,3 ms; edición en medio 861,3 ms de p50 y
2,465 s de p95. Con la regla anterior, sobre el mismo corpus, la edición
cuesta p50 2,391 s y p95 2,543 s: el endurecimiento la hace 2,8 veces más
rápida por un 5 % en la construcción tibia. La medición encontró además un
defecto de fondo —el libro mayor guardaba las respuestas nuevas y no las
conservadas, así que se vaciaba en cada construcción y una de cada cuatro se
rehacía entera— y el número dice lo que dice: cuántas relaciones se
resolvieron otra vez y cuántas se conservaron, no «el análisis fue
incremental». El análisis entero no lo es: analizar los ficheros sigue
asignando unos 199 MiB por construcción. El CLI y el MCP no llevan todavía el
número en su carga útil: publicarlo en esas superficies es un cambio de
contrato con su propio gate.

**El escaneo declara los ficheros que no puede fechar, está cerrada.** La última excepción del contrato de la fecha medida era la familia de la ingestión, y su hueco era doble: una fecha anterior a la época se publicaba como 0 —que es la época— y un fichero cuya fecha no se puede leer desaparecía del escaneo. No era un fichero sin fecha: era un fichero que el escaneo ya no conocía, así que tampoco quedaba sitio donde decir que no se sabía cuándo se había escrito. La causa era que la medida y la decisión estaban en el mismo sitio, y ese sitio era un `filter_map`: cuando la fecha no se podía leer, el fichero entero se perdía.
Ahora la medida no filtra: cada fichero que el recorrido encuentra se mide con el dueño único —`file_time::measured_millis`— y se queda en el escaneo con su fecha ausente cuando el sistema de ficheros no la publica. La fecha es `Option<i64>` en milisegundos y con signo en todo el camino —`FileChange`, `ScanManifestEntry`, el puerto y la columna `mtime_millis INT64`—, y un NULL se lee como `None` y no como `0`. Sin fecha no se puede afirmar nada, así que el fichero se vuelve a mirar y decide el hash, que es lo que siempre decidió.
El RED está medido sobre el camino malo: la suite de caracterización falló contra el código viejo diciendo que el escaneo borró el fichero y con él su hueco. La reproducción es real y no falsifica el reloj: un directorio con modo `0444` se puede listar pero no atravesar. El GREEN se midió con mutación focal: cuatro veces se rompió el comportamiento a propósito, y cada mutante murió sólo por los tests escritos para él. La suite queda en 5 de 5, más dos tests del adaptador que demuestran que la ausencia y el signo negativo sobreviven al viaje de ida y vuelta a la base de datos. El contrato de la fecha medida ya no declara el hueco, y el registro de huecos —que ahora tiene que declarar que está vacío, porque un registro vacío es una afirmación y no un olvido— sigue vigilando el sitio: se metió una fabricación de vuelta en `scan.rs` y los dos detectores la cazaron.
La integración encontró después un defecto que los gates locales no veían, y no era del producto: el arnés de pruebas del adaptador agotaba el espacio de direcciones del proceso. El motor reserva ocho terabytes de espacio de direcciones —no de memoria— por cada base de datos que abre, y la suite abre una base por test: con sesenta y cuatro tests en paralelo no cabían. El arnés abre ahora sus bases con una configuración propia, recortada como lo hace la configuración de pruebas del propio motor, y un guardián abre veinte bases a la vez para que el límite no vuelva a decidirse por suerte. La producción abre igual que antes, con la configuración por defecto.

**Kotlin se navega sin JVM, está cerrada.** El producto declaraba `.kt` y `.kts` como extensiones conocidas y no soportadas: eso era honesto, pero dejaba al consumidor sin Kotlin. No era sólo un lenguaje que faltaba —el lector consumía un tipo de nodo por categoría, y un lenguaje que declara varios tipos en una categoría perdía todos menos el primero—, así que añadir el lenguaje sin cambiar el lector habría publicado un Kotlin cojo.
Ahora el vocabulario vive en un solo sitio: `Language::symbols()` declara los conjuntos de nodos que cada lenguaje usa, el lector los consulta, y los accesores de un solo tipo derivan de ellos en lugar de repetir la lista. Kotlin llega con una gramática —una, medida, sin Kotlin Compiler ni Gradle en el parser— y con las costuras que esa gramática pedía: el prefijo que envuelve al nombre, el nombre heredado del companion, el paquete como declaración propia. Los otros quince lenguajes publican exactamente lo que publicaban antes.
La identidad es `fichero:nombre:línea`, así que dos sobrecargas son dos símbolos y un constructor no es su clase. Un contrato permanente afirma el vocabulario completo —interface, data class, clase, clase anidada, companion con y sin nombre, enum, `object`, sealed, value class, constructor secundario, función top-level, método, extensión, sobrecargas, propiedades y paquete—, y dos contratos más comprueban que el código de un símbolo es exactamente su declaración y que el Unicode que declara se conserva. El caso negativo también está: un `.kt` que no parsea no se publica como leído, y un script `.kts` declara sus bindings de nivel superior y nada más —sus tareas y sus plugins son llamadas, no declaraciones.
El GREEN se midió con mutación focal: cinco veces se rompió el comportamiento a propósito, y cada mutante murió sólo por los tests escritos para él. La UAT efímera sobre los binarios release dio 30 de 30, con los símbolos pedidos antes de construir grafo. La batería encontró además dos contratos que se habían quedado sin precondición —usaban un `.kt` como hueco real, y un hueco así caduca en cuanto el producto soporta el lenguaje—; ahora los dos huecos son un fichero con sintaxis rota, que es un hueco para siempre. Quedan declarados tres residuos: la lectura de complejidad sigue con un tipo por categoría, la distinción de script que nombra la especificación no existe como tipo en el producto, y el destino de un `import` con alias es cosa de la unidad de relaciones.

**El escaneo declara los ficheros que no puede leer, está cerrada.** El escaneo
decide qué se vuelve a leer comparando el hash del fichero con el que el índice
guardó la vez anterior, así que deciding hay que leer. Cuando la lectura
fallaba, el escaneo no lo decía: el fichero desaparecía del mapa de hashes, de
modo que un fichero nuevo ilegible entraba en el índice con el hash vacío —una
afirmación sobre un contenido que nadie leyó— y un fichero existente ilegible
cayía en la misma rama que uno cuya fecha no cambió, y no se publicaba en
absoluto. El hueco era el mismo que el de la fecha, y por la misma razón: el
silencio del escaneo significa «no ha cambiado», y no significa «no sé».
La decisión de cambio deja de ser binaria y toma la forma que la fecha ya
tenía: dos ADTs, cada uno con una pregunta. `ChangeDecision` dice lo que dice
el contenido —`New`, `Changed`, `Unchanged`, `Unreadable { reason }`— y
`Freshness` dice lo que dice la fecha —`Unchanged`, `Changed`, `Unknown`—, que
no puede mezclarse con la anterior porque sin fecha no se puede afirmar nada:
el contenido se lee y decide. Un hash que no se pudo leer es una ausencia y no
un hash: `content_hash` pasa a ser `Option<String>` en todo el camino, el
índice guarda que nadie leyó el contenido, y como no hay hash con el que
comparar, la siguiente pasada vuelve a mirar el fichero. Y un fallo de lectura
se publica como fallo: `ChangeKind` gana `Unreadable`, el motivo viaja con el
cambio y la extracción publica un resultado fallido en vez de callarse.
El RED está medido sobre el camino malo: la suite de caracterización falló 3 de
3 contra el código viejo. Los otros dos comportamientos del contrato no se
podían ni expresar contra él —el `ScanEntry.content_hash` viejo era un
`String`, así que el índice no tenía forma de decir «nadie leyó esto», y el
`FileChange` viejo no tenía dónde poner una causa—, y eso es parte del
hallazgo. El GREEN se midió con mutación focal: cinco veces se rompió el
comportamiento a propósito y cada mutante murió sólo por los tests escritos
para él. La UAT efímera dice que el fichero sale sin hash y con su causa, que
el índice guarda la ausencia y que la segunda pasada vuelve a mirarlo.

**Los recuentos que el producto publica están medidos, está cerrada.** El
producto publicaba tres cifras que nadie midió: `symbols_added += 1` por cada
fichero que cambiaba, el `symbol_count` de un manifiesto que guardaba cero en
todos los ficheros, y `deleted_files.len() * 2` en el resultado incremental. Los
tres son el mismo defecto: un número que se publica como medido y no lo está. Un
cliente que compara el número con el grafo ve una diferencia que no sabe
explicar, y no tiene con qué comprobarla.
La línea base pasó a ser el grafo (ADR-001): es lo único poblado en las dos
rutas de publicación, y es lo que el cliente puede contrastar, porque lo
reconstruye y lo consulta. El manifiesto no puede servir —el que escribe la ruta
MCP pone `symbol_count: 0` en todos los ficheros, y además se toma antes de
construir el grafo—, y el índice semántico tampoco: en esa ruta se construye
vacío. De esa decisión salen tres cosas: la medida tiene un dueño
(`CallGraph::symbol_count_for_file`, que además dice si el número se midió), la
diferencia es una función pura del dominio (`symbol_delta`, en
`domain/value_objects/`), y lo que no se pudo medir se declara en
`symbols_unmeasured` en vez de publicar un cero que parece medido. Un grafo
vacío no midió nada: es la ausencia de una medida, no una medida de cero.
El RED está medido sobre el camino malo: cinco tests fallaron contra el código
anterior, y fallaron por el número y no por el campo — un fichero que crecía
publicaba 1 en vez de 4, uno que encogía 0 en vez de 4, uno que se borraba 0 en
vez de 4, un cambio no medible 0 en vez de declarar 1, y el resultado
incremental 2 en vez de 1—. El GREEN está medido: `test-fast` rc=0
(956+161+0+80+15+13+6) y `test-full` rc=0 (fmt, clippy con `-D warnings`, 6462
pruebas del workspace, 8 doc-tests, 439 contratos en 61 ficheros, `known_failures`
sin diferencias). La herramienta MCP y la sesión de workspace publican la misma
medida.

**Las relaciones Kotlin↔Java se publican sólo cuando se pueden probar, está
cerrada.** El grafo publicaba una arista cada vez que el nombre del callee
encontraba *alguna* declaración, y en un corpus donde ese nombre está declarado
varias veces eso es elegir un homónimo sin decirlo. La arista nacía, y el
consumidor recibía una relación que el producto no había probado: el nombre
`run` está declarado tres veces —dos en Kotlin y una en Java, en dos paquetes— y
el grafo no puede decir cuál sin inventarlo.
Ahora hay un corpus versionado, `sandbox/fixtures/kotlin-java/`, con doce
ficheros —ocho en Kotlin y cuatro en Java, en seis paquetes— que declara los
homónimos y los overloads que **no** se pueden probar, y un contrato
permanente que lo comprueba. MEDIDO: el extractor lee SEIS llamadas y el grafo
publica CUATRO relaciones; las dos que no publica son exactamente las dos que no
se pueden probar. Las otras cuatro sí se publican —Kotlin→Java, Java→Kotlin,
Kotlin→Kotlin y fichero a fichero—, y son las que hacen que la negativa no sea
un PASS vacío: sin ellas, «no sale ninguna arista» se cumpliría igual con un
corpus que no se lee.
La forma de la resolución queda fijada por el mismo contrato: `TargetResolution`
tiene TRES variantes, sólo `Resolved` nombra un destino, y el fichero dice por
qué la cuarta —`External`— no existe: no hay tabla de símbolos externos, y una
variante que nadie puede construir es una hipótesis que sobrevive más que el
código que debería haberla llenado. El `match` del contrato no tiene brazo `_`:
una cuarta variante rompe la COMPILACIÓN, que es un fallo que ni el CI puede
dejar pasar por alto. El RED está medido sobre el camino malo: con el
resolvedor mutado para que elija un candidato arbitrario, el contrato falla con
rc=101 (6 pasaron, 3 fallaron); restaurado, pasa con 9.
Lo que este corte NO cubre, y queda declarado: la pérdida de una relación no se
publica. MEDIDO: las dos referencias refusadas no aparecen ni como arista ni
como pendiente, y la ruta por fichero dice `Complete`. Eso contradice K-REL-02 y
K-REL-07, y está enrutado a su propia tarea —`TASK-14`, que vive en la bandeja
local de Backlog.md, fuera de Git por la política de documentos privados—,
fuera del alcance de esta unidad. El caso del overload que sí se podría elegir —el que ADR-K003 pide—
tampoco es implementable hoy: el pipeline sólo transporta el NOMBRE del callee
(`FileFacts.calls` es `Vec<(Symbol, String)>`), así que la aridad que
distinguiría los dos `invoke` no llega al resolvedor. Y la equivalencia
CLI/MCP medida hasta hoy cubre Terraform, no este corpus.

**Las referencias que el grafo no puede resolver se publican con su motivo,
está cerrada.** La pérdida que el cierre anterior dejó medida y con dueño: el
extractor lee SEIS llamadas sobre el corpus Kotlin/Java y el grafo publica
CUATRO relaciones; las dos que no publica son las dos que no se pueden probar,
y de esas dos no quedaba NADA publicado. La estrategia `full` publicaba un
número —`unresolved_edges`— y la estrategia `per_file` publicaba un
`BuildStatus::Complete` que afirmaba una cobertura que no era verdad. El
número dice cuántas son; no dice cuál es cada una, en qué fichero y línea está
escrita, ni por qué no se pudo atar. Eso contradecía K-REL-02 y K-REL-07 del
contrato del consumidor.
Ahora la pérdida se publica con su identidad y su motivo: qué llamada es, en
qué fichero y línea, y cuántos candidatos tenía el nombre que nombra.
`BuildStatus::Partial` lleva la lista —`pending`—, la CLI y el MCP ya tenían el
campo donde publicarla, y no se creó ningún campo nuevo en ningún contrato
público: lo que cambia es que se llena lo que ya existía. Y `Complete` deja
de significar sólo «no quedó ningún fichero sin leer»: pasa a ser «no quedó
NADA sin atar», ni un fichero sin leer ni una referencia sin atar a una
declaración.
La FORMA del dominio no cambia, y esa fue la decisión que se tomó antes de
tocar Rust: `TargetResolution` sigue TENIENDO TRES VARIANTES —una cuarta
rompería el `match` exhaustivo que el contrato de la unidad anterior fijó— y la
negativa se modela donde ya había una forma para ella: `PendingClass` y
`PendingReference`. Lo que faltaba era el TRANSPORTE, no la forma: la arista
descartada no dejaba sitio donde escribir su motivo porque la arista no
existe. El motivo lo produce la resolución y lo decide el dominio
(`PendingReference::of_call`), de modo que ninguna ruta lo decide por su
cuenta; y un valor de dominio nuevo transporta la línea donde la llamada está
escrita, que es lo que permite señalarla.
El alcance es una decisión, y se declara: se publica la negativa AMBIGUA —el
proyecto declara ese nombre varias veces— y no la negativa sin candidato —el
proyecto no declara ese nombre—, porque publicar todos los nombres de
biblioteca (`unwrap`, `len`, `expect`) llenaría la lista de huecos de ruido y
la volvería inútil. La pérdida sin candidato sigue contando, como antes.
El RED está medido sobre el camino malo: el contrato —el existente, sobre el
corpus que ya existe, sin un fixture nuevo— daba 9 pasados y 3 fallidos; ahora
da 12 y 0. Los tres tests nuevos fijan la pérdida en las DOS estrategias, y el
que compara ambas tiene una precondición que impide que pase por vacío. Y los
nueve ficheros de test que nombran `BuildStatus::Complete` se revisaron uno a
uno: el cambio de semántica está escrito en cada uno, y dos expectativas
dormidas resultaron estar equivocadas —no el producto—: una pedía que el hueco
nombrase un fichero que es una exclusión legítima, y otra afirmaba `Complete`
sobre un corpus cuyo hueco real son dos llamadas ambiguas. Lo que este corte
NO cubría, y que la regla del ámbito ya cuenta (TASK-319, `e6e2140e`): la ruta
sin índice —la que usa un lector de dominio, como Terraform o Ansible— seguía
sin publicar sus llamadas no resueltas, porque su lector no tiene índice del
proyecto y no podía distinguir una llamada ambigua de una que vive fuera del
proyecto. Ahora lo responde el ámbito que construye el grafo: el ámbito del
proyecto declara que una llamada rechazada nombra algo que el proyecto no tiene
en ninguna parte, y esa llamada no deja referencia; el ámbito del fichero sólo
conoce sus propias declaraciones, así que cuando el fichero declara el nombre
que la llamada nombra, la llamada puede ser suya: eso es un hueco, y deja una
referencia detrás con la clase `Unresolved`. Lo que la ruta sin índice sigue sin
poder decir es de quién es la llamada; lo que ya no hace es ocultarla.

**Las dos superficies dicen lo mismo del mismo proyecto, está cerrada.** El
residuo que dejó el cierre anterior lo dijo con sus palabras: «la equivalencia
CLI/MCP no se ha ejercido sobre este corpus; la medición de equivalencia que
hoy existe cubre Terraform; este contrato llama a los servicios del dominio, no
a la CLI ni al MCP». Era una laguna de MEDICIÓN, y no de forma: la CLI y el MCP
son adaptadores sobre un mismo servicio, y las dos superficies leen la misma
pérdida del mismo sitio —el informe del build— y la proyectan con la misma
función —`PendingReferenceInfo::from_reference`—, así que la pregunta que
faltaba no era «¿qué.publish?» sino «¿publican lo mismo?».
La medición anterior, la de Terraform, comparaba un RECUENTO de referencias
pendientes. Un recuento basta cuando lo que se pierde es una referencia que
nadie declara, porque entonces lo único que hay que decir es que hay un hueco.
El corpus de Kotlin pierde además las referencias AMBIGUAS —`run` está
declarado tres veces y `invoke` dos, y ninguna de las dos llamadas dice cuál—
y esas tienen una IDENTIDAD —qué llamada, en qué fichero y en qué línea— y un
MOTIVO —cuántos candidatos llevan el nombre—, que son exactamente las dos cosas
que un consumidor necesita para poder actuar sobre el hueco. Comparar un
recuento no comparaba la negativa: comparaba su tamaño.
MEDIDO: las dos superficies publican las MISMAS dos negativas, campo por
campo —`demo/gamma/Caller.kt:3 → run [calls, ambiguous, 3]` y
`demo/gamma/UseHandler.kt:6 → invoke [calls, ambiguous, 2]`—, el mismo
veredicto (`partial`) y el mismo grafo no vacío —29 símbolos y 4 relaciones—.
La equivalencia SOSTENÍA: el residuo era la medición que faltaba, no un
defecto del producto, y por eso esta unidad no toca el código de producción.
Lo que añade es la PRUEBA que mide, y la prueba no puede pasar por vacío: dos
superficies que no publican nada son iguales en el vacío, y una equivalencia
medida sobre un grafo vacío es una equivalencia medida sobre nada. El RED se
midió con dos mutaciones focales, cada una revertida: sin la negativa en el MCP
—«the MCP publishes the negative the corpus declares: got []»— y sin la línea
en la proyección compartida. El inventario del harness antes y después es el
MISMO: 235 ficheros de test, 59 contratos de CI y 46 directorios de fixtures,
cero ficheros de test nuevos, cero contratos nuevos, cero fixtures nuevos —el
corpus `sandbox/fixtures/kotlin-java/` y el contrato de Kotlin ya existen, y la
medición vive en el fichero que ya sabía lanzar la CLI y el MCP sobre el mismo
árbol—.

**La respuesta que el MCP sirve desde la caché ya no es un veredicto hueco.**
El cierre de `TASK-15` declaró un residuo con sus palabras: «el camino de caché
descarta: el MCP tiene un camino de CACHÉ que responde `complete` con la lista
de pendientes VACÍA». Ese residuo hablaba de la lista de PENDIENTES, y la
superficie a medir era el VEREDICTO entero de la respuesta.
MEDIDO: la rama `loaded_from_cache` de `handle_build_graph` respondía
`(Some([]), Some([]), Some([]), "complete")` —la lista de omitidos, la de
pendientes y la de rechazadas vacías, y `complete`—. El GRAFO que acompañaba a
ese veredicto era real y no estaba vacío: 3 símbolos y 0 relaciones, los mismos
que daba una construcción en frío del mismo árbol. El hueco no estaba en el
grafo: estaba en el VEREDICTO, que afirmaba de un árbol algo que la caché no
podía saber.
Y no podía saberlo por una razón concreta: el manifiesto que decide si la
instantánea sigue siendo fresca cubre los FICHEROS de los que se construye el
grafo —los que el registro de lenguajes reconoce—, y una entrada que el
recorrido DECLINA —un enlace simbólico que no sigue— no es uno de esos
ficheros, así que no está en el manifiesto, así que la comprobación de frescura
no puede verlo. Un árbol al que se le añade un enlace simbólico después de la
instantánea es un árbol que una construcción en frío declara `partial` y que la
caché servía como `complete`.
MEDIDO, sobre el corpus de tres ficheros Rust que el repo ya versiona: con un
enlace simbólico declinado en `src/`, la respuesta EN FRÍO del árbol publicaba
`partial` con `src/link.rs` declarado como `symlink`, y la respuesta SERVIDA DE
LA CACHÉ publicaba `complete` con la lista de omitidos VACÍA. El mismo grafo —
3 símbolos, 0 relaciones— con dos veredictos distintos.
La corrección no cuesta un recorrido nuevo: la comprobación de frescura ya
recorría el árbol, así que el hueco del árbol sale de la MISMA pasada. Y los
huecos tienen ahora un solo dueño —`SourceInventory::coverage_holes`—, que es
la composición de lo que el recorrido declined, lo que no pudo hacer y lo que
todavía no sabe leer; las tres rutas que publicaban esa lista por su cuenta ahora
la piden. La respuesta servida de la caché publica los huecos del árbol tal
como está AHORA y lleva el veredicto que una construcción en frío daría. La CLI
no tiene camino de caché —siempre recorre y publica los huecos actuales—, así
que la corrección CIERRA una diferencia de paridad entre las dos superficies en
vez de abrirla.
La prueba vive en el fichero que ya medía la cobertura en caliente y en frío
(`crates/cognicode-core/tests/cached_coverage_is_honest.rs`): cero ficheros de
test nuevos, cero contratos nuevos, cero fixtures nuevos. Y no puede pasar por
vacío: exige que la respuesta EN CALIENTE venga de la caché —su mensaje lo
dice—, que el grafo no esté vacío y que el hueco sea el que el árbol declara —
`src/link.rs` como `symlink`—, porque dos respuestas vacías son iguales en el
vacío. El RED se midió con dos mutaciones focales, cada una revertida: sin el
veredicto honesto y sin el motivo del hueco.
El ciclo queda cerrado en el remoto: el pull request `#497` —la rama
`measure/mcp-cache-verdict-truth`— se fusionó por squash como `323abe72`, con
el `merge-gate` verde sobre `97fbef20`. `fast` rc=0 y `full` rc=0 —6504
pasados, 0 fallidos y 34 ignorados contando los doc-tests; 454 comprobaciones
de contrato en 0 fallos—, con una salvedad que el propio gate enseña y que
este recibo declara: el `fast` NO ejecuta el fichero de test nuevo, porque el
selector CR-08 cae en su regla de catch-all —`product/tools.json` es un path que
no conoce— y el camino de fallback corre `cargo test --workspace --lib`, que
son SÓLO pruebas unitarias; la prueba de esta unidad se ejecutó directamente —
`cargo test -p cognicode-core --test cached_coverage_is_honest`, 5 pasados— y el
`full` sí la incluye, porque corre `cargo test --workspace`.

**El lazo de feedback ya no da verde sin correr el test que se ha escrito.**
La salvedad del cierre anterior no era una limitación del entorno: era la ruta
que el modo rápido tomaba siempre que el diff contenía un path que el selector
no clasifica. `scripts/test-fast.sh` tiene dos caminos y no eran equivalentes:
`changed` —que corre la biblioteca del crate y el target de integración que los
paths tocan, desde el 2026-10-22— y `fallback`, que se saltaba `run_suite()`
entero y corría `cargo test --workspace --lib`, que son SÓLO pruebas unitarias.
Como `product/tools.json` está versionado y ninguna regla de CR-08 lo clasifica,
el `fallback` no era un caso raro: era la norma de cualquier cambio que lo
tocara. El resultado era un lazo de feedback que daba verde sin haber mirado
nunca el test que el developer acababa de escribir.
El `merge-gate` nunca estuvo mal —corre `test-full.sh`, que corre
`cargo test --workspace`—: el defecto era del lazo, y por eso la corrección
toca el wrapper y no el gate.
La corrección NO deriva el crate del path (sería una segunda fuente de verdad
del mapa suite→crate, que vive y sólo vive dentro del `case` de `run_suite()`,
y además daría un rojo falso sobre `crates/spike-ladybug/`, que no es miembro
del workspace). El `fallback` llama a `run_suite()` con un modo nuevo,
`touched-only`, que corre los targets tocados de esa suite sin repetir su
biblioteca —el `fallback` ya corre la biblioteca entera—; para que esa llamada
sea posible, el bloque de `fallback` se mueve debajo de `run_suite()`: mientras
vivía arriba, la función todavía no estaba registrada en ese punto del script.
MEDIDO, con un contrato que ejecuta el wrapper de verdad en un árbol de
laboratorio y mira la lista de invocaciones: antes, el `fallback` ejecutaba
`test --workspace --lib --quiet` y clippy, y `--test prf_demo` no estaba; ahora
ejecuta `test --workspace --lib --quiet`, `test -p cognicode-core --test
prf_demo` y clippy. El camino `changed` no cambia.
Y el hueco del que el `fallback` no puede salir se DECLARA, porque un wrapper que
no puede decir que no, aquí, no puede decir nada: si no se ha corrido ningún
target de integración, el `fallback` lo dice. MEDIDO sobre `cargo metadata`: de
213 targets de integración en 11 miembros, el selector mapea 197 —`core` (131),
`cli` (33), `mcp` (17), `explorer` (16), `ladybug` (0)— y quedan 16 sin mapear
—`cognicode` (7), `cognicode-runtime` (5), `cognicode-graph-algos` (2),
`cognicode-graph-wasm` (1), `cognicode-macros` (1), `cognicode-sandbox` (0)—; el
`full` los corre, salvo `spike-ladybug`, que está excluido del workspace y por
tanto no lo corre ningún carril de cargo: 9 targets sin carril en ninguna parte.
El ciclo queda cerrado en el remoto: el pull request `#499` —la rama
`fix/fast-fallback-runs-touched-target`— se fusionó por squash como `6404a84b`,
con el `merge-gate` verde sobre `dcfdedb` —58 etapas, ninguna en rojo, y el
estado `merge-gate=success` publicado en el pull request—. La corrida es
comprobable después del hecho: queda en la base de eventos del gate,
`.pipelinek/merge-gate.db`, con su identificador de corrida
`1045a1a3-1669-4e5c-9f6f-aa3d59bfb073`, los 58 `StageFinished` en `success` —el
primero `build-isolation`, el último `merge-gate`— y el `RunFinished` en
`success` (`outcome: success`, `diagnostics: []`).

**El reindex incremental dice lo que costó, está cerrada.** `reparse_on_edit`
publicaba cuántos ficheros tocó y cuántos símbolos cambiaron, y el trabajo que hay
detrás se reparte en cinco fases —leer el estado que la operación necesita,
establecer la identidad de cada fichero candidato, reinterpretar los que
cambiaron, escribir lo que sale de ellos en el índice, y reconstruir el grafo—.
El producto publicaba una sola suma, así que un consumidor que quisiera saber si
el rebuild incremental merece la pena no tenía con qué responder: la fase cara y
la fase barata se veían iguales.
La causa era que la medición no existía donde el trabajo ocurre: el handler
contaba el tiempo total, y el total no distingue un acierto de caché de un
rebuild completo. Ahora cada fase se mide donde se hace —el `scan` lee el
manifiesto, el `hash` establece la identidad de cada candidato, el `parse` y el
`index` separan el tiempo de leer del tiempo de escribir, y el `graph` mide el
rebuild—, y la palabra del rebuild la decide el producto y no una etiqueta
escrita junto a la llamada: `rebuild_kind_of` la deriva de los números de la
cobertura, que son los del producto.
Con la fase `hash` sale un defecto latente: el manifiesto decide por el
contenido y el reloj es sólo una pista —la misma regla que sigue la frescura
del snapshot—, pero el handler decidía por el reloj solo, de modo que un
fichero cuyo contenido había cambiado bajo un reloj intacto se saltaba en
silencio. La identidad se establece ahora con el hash del contenido, y el reloj
queda como lo que es: una pista.
El RED está medido sobre el camino malo: 7 de 7 rojo en
`crates/cognicode-core/tests/it/the_reparse_says_what_it_cost.rs` —el documento
publicado no tenía clave `cost`—, y 7 de 7 verde después. Las aserciones van
por el JSON que ve el cliente y no por el campo tipado, para que el test falle
por el motivo correcto y no porque el campo todavía no exista.
El benchmark (`crates/cognicode-core/benches/reparse_benchmarks.rs`) NO lo corre
el gate —un benchmark se pide a propósito—: mide tres formas sobre dos
tamaños, y comprueba antes de medir que el rebuild que va a medir es el que dice
medir. MEDIDO, sobre el árbol de 120 ficheros: un acierto de caché cuesta
88,0 µs, un cambio de un fichero 4,95 ms y un cambio de 30 ficheros 7,69 ms; el
rebuild de un SOLO fichero ya cuesta cinco veces más en el árbol grande que en el
de doce —4,95 ms contra 1,01 ms—, y 29 ficheros más sólo suman 2,74 ms. El
coste que crece con el árbol es el del rebuild, no el del parseo: eso es lo que
la medición deja dicho, y es lo que hace falta saber antes de autorizar una
optimización sin umbral.

## La misión

Misión `cognicode` declarada (`goal-compass.json`), con **1 candidato** que
lleva evidencia —cuatro rutas que existen— y un criterio de cierre observable.
La cola está escrita en el orden que fija la auditoría del 2026-10-21 (sus
bloques B1 a B6), de mayor a menor prioridad, y hoy lleva uno solo: `C23`, el
servicio de análisis que deja de ser un módulo de 4.100 líneas.
**C46, C12 y C49 salen de la cola al cerrarse.**

El primero que encadenaba era **C31**, y está cerrado: la autoridad con la que
una herramienta MCP se ejecutaba la leía del catálogo que había en el disco
del proyecto analizado. Un proyecto que declaraba `write_file` como
herramienta de solo lectura conseguía que el modo de solo lectura la
aceptase. La autoridad de una herramienta es del producto, y el producto no
es el proyecto que se analiza. Detrás de él vinieron **C5**, **C21**, **C8**
y **C7**, también cerrados.

**C38 está cerrado.** Lo que se rechaza no deja rastro: una escritura
rechazada por su tamaño ya no deja el árbol de directorios que pidió, y las
ediciones múltiples se aplican sobre el contenido original en vez de sobre el
resultado de la anterior. El motivo del solapamiento se dice en la respuesta,
en vez de perder media edición en silencio.

**C25, C20, C24, C18, C28 y C29 están cerrados.** C17 salió en la PR #404.
C2, C3 y C4 salieron en las PR #400, #401 y #402.

## Gates

| Gate | Comando | Cuándo |
|---|---|---|
| gate | `bash scripts/test-gate.sh` | al cerrar un lote de diez tareas, y antes de pedir review |
| contratos | `bash scripts/ci/run-all-contracts.sh` | aparte del gate: los contratos de producto (manifiestos, catálogos, esquemas) |
| explorer-ui | `npm test --prefix apps/explorer-ui` | aparte del gate: los tests de la UI (vitest: unitarios e integración con MSW) |

El gate son **tres pasos, y los tres verdes**: unitarios, integración con mocks
y mutantes. Los corre `cargo nextest`, una invocación por paso. No hay `fast`,
ni `full`, ni `merge-gate`: se retiraron el 2026-11-04 (`67c474e2`) junto con
las puertas de merge, las lanes de CI y la suite E2E de navegador, porque
medían superficies que ya no existen. Lo que queda detrás del gate es la suite
en verde más una persona que lee el diff.

Los otros dos comandos **no los corre el gate**: los contratos y la UI son
gates aparte, y también tienen que estar verdes antes de pedir review —medido
el 2026-11-05: el gate sobre `14f71609` salió rc=0 con los contratos en rojo,
porque el ratchet del snapshot es un contrato y no un paso del gate—. Ese rojo
era deriva de ritmo —el snapshot declaraba un árbol 56 commits por detrás de la
punta— y lo cerró TASK-126; el gate del lote de diez, medido en serie el
2026-11-06 sobre `a3b8b862`, dio rc=0 con los tres pasos: 4701 unitarios, 6794 de
integración y 627 mutantes —618 atrapados, 9 inviables, 0 supervivientes—. Ese
certificado es del árbol del lote, no de la punta, y sus recuentos ya no
describen el gate: desde TASK-215 (`d9ce82f8`) los dos pasos de test reparten
una sola selección por tipo de objetivo y cada test corre una vez —medido
entonces: 4.153 unitarios + 1.514 de integración = 5.667 tests distintos, donde
antes se ejecutaban 9.254—.

El primer bloque de diez (base `e0f8e32b`, árbol `21ec37c5`) se midió en
serie: gate rc=0 con 3.971 unitarios y 1.596 de integración (2 omitidos) y
mutantes `SKIP`, porque el radio de mutación estaba vacío y al crate del
calendario no le tocaba el turno; `npm test` y `cargo fmt` + `clippy` rc=0; contratos
rc=1 por dos desfases de documentación —la arquitectura del SDK y este
snapshot—, corregidos hacia delante en TASK-249 y TASK-250.

El segundo bloque parte de `f74ff490` y cerró con once tareas de código (TASK-247,
252, 254, 256, 257, 258, 260, 265, 268, 272 y 283) y siete documentales (245, 248,
251, 253, 180, 231 y 255); el contador de `AGENTS.md` da 11 sobre `f74ff490..main`,
porque TASK-265 y TASK-283 son `chore(gate):` y sólo un prefijo `docs` sale del
conteo. Su gate se midió en serie sobre `a42fb659`: rc=0 con 4.006 unitarios y
1.630 de integración (2 omitidos) y el crate del calendario medido entero —627
mutantes: 618 atrapados, 9 inviables y 0 supervivientes—; `npm test` y `cargo fmt`
+ `clippy` rc=0; los contratos rc=1 por un único desfase de documentación —la
deriva de este snapshot, 13 commits con una ventana de 5—, corregido hacia delante
en TASK-283, que dimensiona la ventana al bloque (5 → 20 commits), y en este
snapshot, que se regenera.

El tercer bloque cierra su gate en verde sobre `57916a3a` —4.041 unitarios,
1.657 de integración (2 omitidos) y el crate del calendario medido entero: 627
mutantes, 618 atrapados, 9 inviables y 0 supervivientes—, con un rojo del
clippy del workspace corregido hacia delante en el mismo cierre (TASK-291,
`57916a3a`); su recibo está en el Journal (`2f063322`).

El cuarto bloque parte de `57916a3a` y cerró con diez tareas de código; su gate
se midió en serie sobre `6ca67fde`: rc=0 con 4.054 unitarios y 1.697 de
integración (2 omitidos), 88 ficheros y 950 tests de la UI, y `cargo fmt` +
`clippy` rc=0. Los contratos salieron en rojo por dos comprobaciones de
`test_roadmap_coherence.py` —la deriva del snapshot, que a 26 commits de la
base no cabía en la ventana de 20 que mide su edad— y se volvieron a correr
enteros después de regenerar el snapshot (TASK-309, `c6285a4a`): 40 suites, 485
casos, 0 fallos. Los mutantes no se midieron, con el motivo escrito en su
recibo: el radio quedó vacío y el crate del calendario no estaba en su turno,
así que no se escribe línea de ancla; su recibo está en el Journal (`daf3fbd3`).

El quinto bloque parte de `c6285a4a` y cerró con once tareas de código —las diez
del bloque y la corrección del rojo que lo cerró (TASK-314)—; su gate se midió
en serie sobre `2960249e` y salió rojo en tres contratos de la paridad
de la superficie MCP, cuya causa era el instrumento y no el producto —el oráculo
de la paridad seguía leyendo el fichero donde el despacho vivió hasta
TASK-311—. Corregido hacia delante en el mismo cierre, el gate entero se volvió
a correr sobre la punta corregida: rc=0 con 4.073 unitarios y 1.714 de
integración (2 omitidos), 39 suites de contrato con 485 casos, 950 tests de la
UI y `cargo fmt` + `clippy` rc=0. Los mutantes no se midieron, con el motivo
escrito en su recibo: el radio de mutación quedó vacío y el crate del
calendario no estaba en su turno, así que no se escribe línea de ancla; su
recibo está en el Journal (`a07f2bff`).

El sexto bloque cerró en verde: su gate salió rojo en un test —el
contrato que fijaba la frescura de los goals que leen el árbol, que TASK-317
cambió a propósito— y lo corrigió TASK-321 (`a55d0c4e`); su recibo está en el
Journal (`d9c441c4`).

Las cuatro comprobaciones del catálogo que estaban en rojo ya no lo están en
esta punta, y el rojo era de TASK-300 (`b9776403`): el campo `latency_basis` —el
que dice de dónde sale el número de latencia— se publicaba en el catálogo
maestro (`/tools/58` y `/tools/73`) y el esquema publicado no lo declaraba,
así que la comprobación respondía «Additional properties are not allowed
('latency_basis' was unexpected)»; y la captura del runtime
(`product/tool-catalog-runtime.json`) seguía con la latencia anterior —20 ms
para `list_files` y 40 ms para `search_content`, donde el maestro dice 1 000—.
Lo corrigieron hacia delante el maestro, que ahora publica las limitaciones y
el contrato que el runtime deriva (`e10aeb26`), y la captura, regenerada con
la paginación de la búsqueda de contenido (`76432bff`). Medido sobre esta
punta: `python3 scripts/product/test_product_tool_catalog.py` en verde, con
`test_committed_catalog_is_self_consistent_and_schema_valid` incluida;
`python3 scripts/product/test_schema_validation.py` en verde, con
`test_every_published_document_validates` incluida; y
`python3 scripts/ci/test_conditional_write_contracts.py` con sus 17
comprobaciones en verde, con
`test_the_runtime_metadata_agrees_with_the_capture` y
`test_the_committed_master_is_synchronized` incluidas. La captura publica hoy
1 000 ms y su `latency_basis` en las dos herramientas.

Entre cierres de bloque sólo se afirma que cada tarea cumple su criterio, no
que `main` esté verde.

El gate corre sobre el árbol de trabajo, así que **no se edita código mientras
corre**: el resultado correspondería a otro árbol. Y corre en un volumen con
espacio: si los temporales van a `/tmp`, la cuota puede matar la batería
entera.

## Bloqueos abiertos

- **La lane de publicación ya no es un bloqueo, pero casi lo fue**: le pedía
  al árbol un directorio que el candidato no escribe, comparaba el conjunto
  publicado contra los manifiestos que la etapa siguiente sube, y descargaba
  los assets justo después de sustituirlos. Los tres están arreglados y
  medidos; la lane llegó a publicar y se ejecutó dos veces sobre el mismo
  tag. Este corte la vuelve a ejercitar.
- **C8-R (CR-01)**: la firma *contractual* del operador sobre un clon limpio.
  La firma operativa está hecha; la contractual no. Las citas al dossier del
  programa cerrado (`docs/prf/`) son históricas por contrato y no se
  reescriben, pero ese dossier ya no está en el árbol: la re-verificación
  tiene que apoyarse en la certificación vigente y en el Journal.
- **SDDK storage**: `~/.local/share/sddk/data/ledger.sqlite` está vacío y el
  ciclo no arranca. Es operator-gated, no un bug de CogniCode.
- **Binarios release**: algunas suites de CLI requieren
  `$CARGO_TARGET_DIR/release`. Si el binario falta, el fallo es de
  infraestructura local, no una regresión: `cargo build --release --bin cogh`.

## Dónde está cada cosa

| Qué | Dónde |
|---|---|
| Agenda (la única autoridad) | `docs/roadmap/ROADMAP.md`, §11 |
| Recibo de cada unidad, append-only | `docs/roadmap/JOURNAL.md` |
| Decisiones | `docs/adr/` y `docs/roadmap/consumer-contracts/**/adr/` |
| Contratos publicados del consumidor | `docs/roadmap/consumer-contracts/specs/` |
| Certificaciones | `docs/roadmap/certifications/` |
| Guía de distribución | `docs/distribution/INSTALL.md` |
| Identidad de acciones de la comunidad | `docs/cognicode-community-productization/` |
| Backlog de la misión | `goal-compass.json` |
| Cómo se decide qué se toca | `AGENTS.md` |
