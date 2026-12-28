//! El registro de goals: una declaración, cuatro superficies.
//!
//! Un goal es lo que un consumidor **pide** (`status`, `find`, `trace`), no
//! lo que el producto **calcula** (`find_usages`, `trace_path`). Hoy esas dos
//! cosas son la misma, y por eso un nombre de tool es un nombre de propósito
//! y una tool nueva obliga a elegir un nombre nuevo sin que nadie sepa qué
//! nombres existen.
//!
//! El registro separa las dos. Cada goal declara **una vez** su nombre, su
//! título, su descripción con ejemplos, su autoridad, su fase mínima, su
//! dueño y sus argumentos; y de esa declaración salen las cuatro superficies
//! por las que un consumidor puede ver al goal:
//!
//! | Superficie | Quién la ve | De dónde sale |
//! |---|---|---|
//! | el esquema MCP | el cliente MCP | [`mcp_descriptor`] |
//! | el comando clap | quien escribe en la terminal | `clap_command` (en `cognicode-cli`) |
//! | la entrada de `product/tools.json` | quien lee el catálogo | [`tools_json_entry`] |
//! | la ayuda | quien escribe `cognicode --help` | [`help_text`] |
//!
//! ## Los argumentos tienen un dueño
//!
//! El struct que lee los argumentos **es** la declaración de los
//! argumentos: de él se deriva el `inputSchema` que el MCP publica, y ese
//! mismo esquema es el que el comando clap expone y el que el catálogo publica.
//! El registro no vuelve a escribir los argumentos: si los escribiera, el
//! esquema tendría dos dueños y podría mentir.
//!
//! ## Lo que este registro NO es
//!
//! - **No es el mecanismo de publicación.** El registro declara los goals;
//!   qué se publica en cada cable lo decide
//!   [`crate::interface::surface`] (los perfiles `default`, `full` y
//!   `legacy`).
//! - **No retira ninguna tool publicada.** Un goal se publica *además* de las
//!   tools en el perfil `full`, y en el perfil `legacy` las tools se
//!   publican como alias con el aviso que nombra al goal que las sustituye.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::path::Path;

use crate::interface::catalog::ToolDescriptor;
use crate::interface::project_graph::{GoalGraph, GraphSession};

/// Lo que un goal puede hacer con el workspace.
///
/// El vocabulario es el del catálogo (`read` | `mutating`), no uno nuevo: un
/// cliente que ya lee la autoridad de una tool lee aquí la misma palabra.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GoalAuthority {
    /// Sólo lee.
    Read,
    /// Escribe en el workspace.
    Mutating,
}

impl GoalAuthority {
    /// La palabra que el catálogo y el cable ya usan.
    pub fn as_str(self) -> &'static str {
        match self {
            GoalAuthority::Read => "read",
            GoalAuthority::Mutating => "mutating",
        }
    }
}

/// La fase del producto en la que un goal ya puede responder.
///
/// Las fases son las del producto (`discover`, `index`, `link`, `analyze`):
/// un goal declara la más temprana en la que su respuesta es verdad, y no
/// una más temprana — un goal que se apoya en el grafo no puede responder en
/// `discover` aunque el fichero esté ahí.
///
/// El orden de las fases es el del producto, y el perfil por defecto lo usa:
/// publica los goals que responden antes del análisis completo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum GoalPhase {
    /// Se ven los ficheros y los símbolos que declaran.
    Discover,
    /// El índice responde: los símbolos se buscan sin recorrer el árbol.
    Index,
    /// Las aristas están unidas: se sabe quién llama a quién.
    Link,
    /// El análisis completo responde: impacto, calidad y caminos.
    Analyze,
}

impl GoalPhase {
    /// Las fases del producto, en orden.
    pub const ALL: [GoalPhase; 4] = [
        GoalPhase::Discover,
        GoalPhase::Index,
        GoalPhase::Link,
        GoalPhase::Analyze,
    ];

    /// El nombre de la fase.
    pub fn as_str(self) -> &'static str {
        match self {
            GoalPhase::Discover => "discover",
            GoalPhase::Index => "index",
            GoalPhase::Link => "link",
            GoalPhase::Analyze => "analyze",
        }
    }

    /// Lo que la fase significa, en una frase.
    pub fn description(self) -> &'static str {
        match self {
            GoalPhase::Discover => "Se ven los ficheros del workspace y los símbolos que declaran.",
            GoalPhase::Index => {
                "El índice responde: los símbolos se buscan por nombre sin recorrer el árbol."
            }
            GoalPhase::Link => "Las aristas están unidas: se sabe quién llama a quién.",
            GoalPhase::Analyze => {
                "El análisis completo responde: impacto, calidad y caminos calientes."
            }
        }
    }
}

/// El contexto en el que un goal se ejecuta.
///
/// Un goal necesita dos cosas del mundo: el workspace que analiza y **dónde
/// guarda el producto lo que deriva de él**. Las dos vienen aquí, así que el
/// goal no adivina ninguna de las dos y la terminal y el cable le dan el
/// mismo contexto.
///
/// La caché es `None` cuando el entorno no dice dónde hay una: el producto
/// entonces no guarda nada en vez de escribir en un sitio inventado.
///
/// Un servidor de larga vida añade lo que ya guarda entre llamadas: la
/// [`GraphSession`]. Sin ella (la terminal, las recetas) cada llamada
/// decide su grafo de cero.
///
/// El grafo de un goal no se decide en el goal: se pide al entorno con
/// [`GoalEnvironment::graph`], y ese es el único sitio que sabe si la
/// sesión lo tiene o si hay que construirlo.
#[derive(Debug, Clone, Copy)]
pub struct GoalEnvironment<'a> {
    /// El workspace que se analiza.
    pub workspace: &'a Path,
    /// Dónde guarda el producto lo que deriva del workspace.
    pub cache_root: Option<&'a Path>,
    /// Lo que la sesión comparte entre llamadas, cuando hay sesión.
    pub session: Option<&'a GraphSession>,
    /// La señal de cancelación de esta petición, si la superficie la tiene.
    pub cancellation: Option<&'a std::sync::Arc<std::sync::atomic::AtomicBool>>,
}

impl<'a> GoalEnvironment<'a> {
    /// El contexto de un goal.
    pub fn new(workspace: &'a Path, cache_root: Option<&'a Path>) -> Self {
        Self {
            workspace,
            cache_root,
            session: None,
            cancellation: None,
        }
    }

    /// El mismo contexto, sobre el estado que comparte una sesión.
    pub fn with_session(self, session: &'a GraphSession) -> Self {
        Self {
            session: Some(session),
            ..self
        }
    }

    /// El mismo contexto, con la señal de cancelación de la petición.
    pub fn with_cancellation(
        self,
        cancellation: &'a std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> Self {
        Self {
            cancellation: Some(cancellation),
            ..self
        }
    }

    /// El grafo de este goal, y el servicio que lo sostiene.
    ///
    /// Un goal que necesita el grafo del workspace lo pide aquí y en
    /// ningún otro sitio: este método decide si el grafo es el que la
    /// sesión ya tiene —y entonces no lo vuelve a construir— o el que
    /// esta llamada tiene que construir de cero. La ruta de una sola
    /// llamada (la terminal, las recetas) sigue siendo la de siempre:
    /// el grafo se construye para esta llamada y se acaba con ella.
    pub fn graph(&self) -> Result<GoalGraph, String> {
        // The request's own withdrawal travels with the graph
        // decision, under the same producer limits every surface
        // shares: a goal whose caller withdrew does not build —and
        // a goal on a shared session registers its interest without
        // cancelling the build for the other goals behind it.
        let budget = crate::application::work_budget::GraphWorkBudget::producer_default(
            self.cancellation
                .cloned()
                .unwrap_or_else(crate::application::work_budget::never_cancelled),
        );
        self.graph_within(&budget)
    }

    /// El grafo de este goal dentro del presupuesto de trabajo dado.
    ///
    /// El llamante que ya decidió el presupuesto —porque sus argumentos
    /// eligen qué trabajo hace la llamada y con qué límites— lo pasa
    /// aquí en vez de dejar que el entorno construya otro con la misma
    /// señal.
    pub fn graph_within(
        &self,
        budget: &crate::application::work_budget::GraphWorkBudget,
    ) -> Result<GoalGraph, String> {
        crate::interface::project_graph::goal_graph_within(
            self.workspace,
            self.cache_root,
            self.session,
            budget,
        )
    }
}

/// Un argumento de un goal, tal y como el esquema lo publica.
///
/// El tipo lo produce el esquema derivado del struct que lee los
/// argumentos; no se escribe a mano, para que el nombre, la descripción y
/// la obligatoriedad tengan un solo dueño.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GoalArgument {
    /// El nombre del argumento.
    pub name: String,
    /// Lo que hace el argumento, en una frase.
    pub description: String,
    /// Si el llamante tiene que mandarlo.
    pub required: bool,
}

/// La declaración de un goal: el único sitio donde vive.
///
/// Los campos son estáticos a propósito: la declaración se compila con el
/// binario, así que un goal no puede aparecer en el catálogo sin que el
/// código que lo sirve esté en el mismo binario.
#[derive(Debug, Clone)]
pub struct GoalSpec {
    /// El nombre del goal: el que el consumidor escribe.
    pub name: &'static str,
    /// El título corto, para las listas.
    pub title: &'static str,
    /// La descripción, con un ejemplo dentro.
    pub description: &'static str,
    /// Los ejemplos de uso, tal y como los escribe el consumidor.
    pub examples: &'static [&'static str],
    /// Lo que el goal puede hacer con el workspace.
    pub authority: GoalAuthority,
    /// La fase más temprana en la que el goal ya responde.
    pub minimum_phase: GoalPhase,
    /// Quién responde por el goal.
    pub owner: &'static str,
    /// Si el trabajo del goal incluye el grafo del workspace.
    ///
    /// La declaración decide la ventana del despacho: una herramienta que
    /// declara `requires_graph` recibe la ventana del grafo, porque su
    /// trabajo incluye construirlo. Un goal que construye el grafo y dice
    /// que no lo necesita recibe el plazo por defecto, y ese plazo depende
    /// del tamaño del árbol —en este repositorio el grafo tarda 28 s en
    /// construirse, y el plazo por defecto son 30 s.
    ///
    /// La verdad la tiene el trabajo del goal, no la declaración: lo que
    /// hace cada goal se mide (una llamada en frío por goal, con su caché
    /// propia) en `a_goal_declares_the_graph_it_needs`, y esta declaración
    /// tiene que coincidir con esa medida.
    pub requires_graph: bool,
    /// Los nombres legados que este goal sustituye.
    ///
    /// El goal no borra un nombre publicado: lo declara su sustituto, y el
    /// perfil `legacy` publica el nombre viejo con el aviso que nombra a
    /// este goal. La lista la escribe el goal, no el perfil: el perfil
    /// derivaría de ella, así que un nombre puede tener un sustituto
    /// declarado y ninguno inventado.
    pub replaces: &'static [&'static str],
    /// La implementación del goal: lee sus argumentos y devuelve su respuesta.
    ///
    /// El goal se implementa una vez y las cuatro superficies la comparten:
    /// el MCP la llama con el contexto de la sesión y los argumentos del
    /// cable; el CLI la llama con el directorio actual y los argumentos que
    /// el comando clap leyó.
    pub run: fn(&GoalEnvironment, &Value) -> Result<Value, String>,
    /// La respuesta del goal en texto.
    ///
    /// El texto lo compone el goal, no el comando: el MCP no lo publica, pero
    /// la terminal sí, y las dos formas de la respuesta tienen que salir de la
    /// misma declaración.
    pub render: fn(&Value) -> String,
}

/// El goal `status`: el estado del producto y del workspace.
pub const STATUS: GoalSpec = GoalSpec {
    name: "status",
    title: "El estado del producto y del workspace",
    description: "Di qué ofrece este build y qué se ve del workspace: las fases del \
producto, los lenguajes detectados, la cobertura de la lectura y los goals con sus \
plantillas de argumentos. Un cliente lo llama antes de decidir; un humano lo llama \
para saber si el workspace está donde cree. Ejemplos: `cognicode status`, \
`cognicode status --format json`.",
    examples: &["cognicode status", "cognicode status --format json"],
    authority: GoalAuthority::Read,
    minimum_phase: GoalPhase::Discover,
    owner: "interface::goals::status",
    requires_graph: false,
    replaces: &[],
    run: status::run,
    render: status::render,
};

/// El goal `context`: el workspace como contexto de trabajo.
pub const CONTEXT: GoalSpec = GoalSpec {
    name: "context",
    title: "El workspace como contexto de trabajo",
    description: "Di qué hay en el workspace: los ficheros que lo componen, los \
lenguajes que se detectan y la cobertura de la lectura. Es el goal que se llama \
antes de tocar nada. Ejemplos: `cognicode context`, `cognicode context --format \
json`.",
    examples: &["cognicode context", "cognicode context --format json"],
    authority: GoalAuthority::Read,
    minimum_phase: GoalPhase::Discover,
    owner: "interface::goals::context",
    requires_graph: false,
    replaces: &["list_files"],
    run: context::run,
    render: context::render,
};

/// El goal `find`: dónde está un símbolo.
pub const FIND: GoalSpec = GoalSpec {
    name: "find",
    title: "Dónde está un símbolo",
    description: "Dónde se declara un nombre (fichero, línea, `id`). v2: declaraciones sin grafo, alcance y huecos (`coverage`: parcial = no está en lo leído; sin huecos = ausencia medida), grafo no evaluado (`graph_coverage_evaluated: false`). `include_graph_coverage: true` da v1: grafo, cobertura y origen; se retira si nadie exige cobertura. Compara `exact`/`case-insensitive`. Ejemplos: `cognicode find --symbol helper`.",
    examples: &[
        "cognicode find --symbol helper",
        "cognicode find --symbol helper --format json",
    ],
    authority: GoalAuthority::Read,
    // La búsqueda de declaraciones lee las fuentes y conserva las
    // coincidencias: responde en cuanto los ficheros y los símbolos que
    // declaran son visibles, sin índice previo ni grafo.
    minimum_phase: GoalPhase::Discover,
    owner: "interface::goals::find",
    requires_graph: false,
    replaces: &["query_symbol_index", "find_references"],
    run: find::run,
    render: find::render,
};

/// El goal `inspect`: qué declara un fichero.
///
/// Gated with the evidence kernel: its `--revision` path assembles facts
/// through `revision_support` (change tracking), which the kernel gates
/// (CGH-218 AC6a).
#[cfg(feature = "evidence-kernel")]
pub const INSPECT: GoalSpec = GoalSpec {
    name: "inspect",
    title: "Qué declara un fichero",
    description: "Lee un fichero y dice qué símbolos declara, con su tipo y su línea, o \
—con `--revision`— los hechos que se ensamblan de una revisión Git y su cobertura. \
No necesita el grafo: parsea el fichero que se le nombra. Se da exactamente uno de \
`--file` y `--revision`. Ejemplos: `cognicode inspect --file src/lib.rs`, \
`cognicode inspect --revision HEAD --format json`.",
    examples: &[
        "cognicode inspect --file src/lib.rs",
        "cognicode inspect --file src/lib.rs --format json",
        "cognicode inspect --revision HEAD --format json",
    ],
    authority: GoalAuthority::Read,
    minimum_phase: GoalPhase::Discover,
    owner: "interface::goals::inspect",
    requires_graph: false,
    replaces: &["get_file_symbols", "get_symbol_code"],
    run: inspect::run,
    render: inspect::render,
};

/// El goal `trace`: quién llama a un símbolo y a quién llama.
pub const TRACE: GoalSpec = GoalSpec {
    name: "trace",
    title: "Quién llama a un símbolo",
    description: "Sigue el grafo de llamadas alrededor de un símbolo: quién lo llama, \
a quién llama y a qué distancia. Ejemplos: `cognicode trace --symbol helper`, \
`cognicode trace --symbol helper --direction callers`.",
    examples: &[
        "cognicode trace --symbol helper",
        "cognicode trace --symbol helper --direction callers",
    ],
    authority: GoalAuthority::Read,
    minimum_phase: GoalPhase::Link,
    owner: "interface::goals::trace",
    requires_graph: true,
    replaces: &["get_call_hierarchy", "trace_path"],
    run: trace::run,
    render: trace::render,
};

/// El goal `impact`: qué rompe un cambio.
pub const IMPACT: GoalSpec = GoalSpec {
    name: "impact",
    title: "Qué rompe un cambio",
    description: "Dice a qué símbolos y a qué ficheros afecta cambiar un símbolo, y \
con qué riesgo. Es la pregunta que se hace antes de tocar nada. Ejemplos: \
`cognicode impact --symbol helper`, `cognicode impact --symbol helper --format json`.",
    examples: &[
        "cognicode impact --symbol helper",
        "cognicode impact --symbol helper --format json",
    ],
    authority: GoalAuthority::Read,
    minimum_phase: GoalPhase::Analyze,
    owner: "interface::goals::impact",
    requires_graph: true,
    replaces: &["analyze_impact"],
    run: impact::run,
    render: impact::render,
};

/// El goal `overview`: cómo es el proyecto.
pub const OVERVIEW: GoalSpec = GoalSpec {
    name: "overview",
    title: "Cómo es el proyecto",
    description: "Resume el proyecto que hay en el workspace: cuántos símbolos tiene, \
cuántas aristas, cuántos ficheros y en qué lenguajes. Ejemplos: \
`cognicode overview`, `cognicode overview --format json`.",
    examples: &["cognicode overview", "cognicode overview --format json"],
    authority: GoalAuthority::Read,
    minimum_phase: GoalPhase::Analyze,
    owner: "interface::goals::overview",
    requires_graph: true,
    replaces: &["project_overview", "codebase_map"],
    run: overview::run,
    render: overview::render,
};

/// El goal `audit`: qué está mal en el proyecto.
pub const AUDIT: GoalSpec = GoalSpec {
    name: "audit",
    title: "Qué está mal en el proyecto",
    description: "Mira el proyecto y dice qué encuentra: el código que no llega a \
usarse y los ciclos de llamadas. Ejemplos: `cognicode audit`, `cognicode audit \
--format json`.",
    examples: &["cognicode audit", "cognicode audit --format json"],
    authority: GoalAuthority::Read,
    minimum_phase: GoalPhase::Analyze,
    owner: "interface::goals::audit",
    requires_graph: true,
    replaces: &["detect_god_functions", "solid_audit"],
    run: audit::run,
    render: audit::render,
};

/// El goal `compare`: qué cambió entre dos revisiones.
///
/// Gated with the evidence kernel: the goal reads change tracking
/// (revision facts, detector runs, the planner) and the detector-reuse
/// store, all gated (CGH-218 AC6a).
#[cfg(feature = "evidence-kernel")]
pub const COMPARE: GoalSpec = GoalSpec {
    name: "compare",
    title: "Qué cambió entre dos revisiones",
    description: "Compara los ficheros versionados entre dos revisiones Git ascendentes y publica por separado los cambios staged HEAD→index y las rutas dirty/untracked del working tree (sin afirmar contenido no leído). Ensambla los hechos de cada revisión (y guarda su snapshot y el read-set del detector sobre la base si hay caché) y publica el impacto y la reutilización de trabajo previo que esos hechos y los read-sets guardados sostienen: `evaluated`, `partial` (cota inferior) o `not_evaluated` con su motivo. Publica además los hallazgos de cada detector que escribe read-set (definiciones de función, definiciones de tipo y buckets S3 sin bloqueo de acceso público) sobre la revisión candidata (`head_findings`, una entrada por detector) con su estado `reused` (solo si está probado que ningún cambio toca lo que el detector leyó; la evidencia sigue siendo de la base) o `rerun`, y el motivo; sin caché o sin read-set es siempre `rerun`. Incluye `architecture_evolution`, evaluación de constraints canónicas sobre el código Rust rastreado en ambas revisiones; cada lado publica scope, digest, cobertura y límites de lectura. Una fuente parcial, constraints distintas o identidad insuficiente devuelve `unknown`, nunca cumplimiento. Publica también la suma de complejidad ciclomática nativa (paths) de las funciones Rust en cada revisión, el productor y la versión de reglas; el delta solo aparece con cobertura completa en ambos lados. La coevolución histórica es correlación, no causalidad. El esquema de respuesta es `cognicode.goal.compare/v2`. Ejemplo: `cognicode compare --base-ref main --head-ref HEAD`.",
    examples: &["cognicode compare --base-ref main --head-ref HEAD"],
    authority: GoalAuthority::Read,
    minimum_phase: GoalPhase::Analyze,
    owner: "interface::goals::compare",
    requires_graph: false,
    replaces: &[],
    run: compare::run,
    render: compare::render,
};

/// El goal `change`: el cambio que se va a hacer.
pub const CHANGE: GoalSpec = GoalSpec {
    name: "change",
    title: "El cambio que se va a hacer",
    description: "Calcula el cambio de un símbolo a otro nombre: los ficheros que \
tocaría, los símbolos que afecta y con qué riesgo. Es el goal que escribe, y por \
eso no aparece en el modo de sólo lectura. Ejemplos: `cognicode change --symbol \
helper --new-name helper2`.",
    examples: &[
        "cognicode change --symbol helper --new-name helper2",
        "cognicode change --symbol helper --new-name helper2 --format json",
    ],
    authority: GoalAuthority::Mutating,
    minimum_phase: GoalPhase::Analyze,
    owner: "interface::goals::change",
    requires_graph: true,
    replaces: &["safe_refactor"],
    run: change::run,
    render: change::render,
};

/// El goal `recipe`: una pregunta compuesta que el producto sabe responder.
///
/// Una receta son **varios goals en un orden**, con lo que se puede
/// reutilizar de la corrida anterior. La respuesta dice qué corrió, qué vino
/// de la caché, cuánto costó y, si algo falló, qué falló y por qué.
///
/// El goal es de sólo lectura: una receta **no** escribe en el workspace, y
/// una receta del workspace tampoco puede invocar un goal que escriba.
pub const RECIPE: GoalSpec = GoalSpec {
    name: "recipe",
    title: "Una receta de goals, con su caché y su presupuesto",
    description: "Corre una receta: varios goals en el orden de sus fases, \
memoizados por lo que el árbol ha cambiado, con los pasos independientes en \
paralelo. Con `plan: true` dice qué correría, qué está en caché y lo que \
costaría, sin ejecutar nada. Ejemplos: `cognicode recipe --name onboard`, \
`cognicode recipe --name pre-change --params '{\"symbol\":\"helper\"}'`, \
`cognicode recipe --name onboard --plan`.",
    examples: &[
        "cognicode recipe --name onboard",
        "cognicode recipe --name pre-change --params '{\"symbol\":\"helper\"}'",
        "cognicode recipe --name onboard --plan",
    ],
    authority: GoalAuthority::Read,
    // La receta necesita el análisis completo: sus pasos son goals de las
    // cuatro fases, y el último de ellos no responde antes de `analyze`.
    minimum_phase: GoalPhase::Analyze,
    owner: "interface::goals::recipe",
    requires_graph: true,
    replaces: &[],
    run: recipe::run,
    render: recipe::render,
};

/// El goal `verify`: el snapshot guardado de una revisión frente a su reconstrucción.
///
/// Gated with the evidence kernel: it reads `change_tracking::revision_facts`
/// (CGH-218 AC6a).
#[cfg(feature = "evidence-kernel")]
pub const VERIFY: GoalSpec = GoalSpec {
    name: "verify",
    title: "El snapshot guardado de una revisión frente a una reconstrucción completa",
    description: "Reconstruye desde cero los hechos de una revisión Git y los compara con el snapshot guardado para ella; no escribe nada. Responde `verified`, `mismatch`, `partial` (faltan hechos de algún fichero analizable) o `not_evaluated` (sin caché o sin snapshot guardado), y nunca presenta un estado incompleto como verificado. Ejemplo: `cognicode verify --revision HEAD`.",
    examples: &[
        "cognicode verify --revision HEAD",
        "cognicode verify --revision HEAD --format json",
    ],
    authority: GoalAuthority::Read,
    minimum_phase: GoalPhase::Analyze,
    owner: "interface::goals::verify",
    requires_graph: false,
    replaces: &[],
    run: verify::run,
    render: verify::render,
};

/// El goal `security`: el pack de seguridad sobre Terraform y Helm.
pub const SECURITY: GoalSpec = GoalSpec {
    name: "security",
    title: "El pack de seguridad sobre Terraform y Helm",
    description: "Corre el pack de seguridad sobre las raíces Terraform y los charts Helm del proyecto y publica un veredicto por unidad y familia: `found`, `not_observed`, `unknown` o `unsupported`, siempre distintos (un `unknown` o `unsupported` nunca se presenta como limpio). Para Helm dice si el chart se renderizó y con qué cobertura; sin el motor `helm` el chart queda `not_rendered` y sus comprobaciones `unknown`. Publica la matriz de capacidades con sus límites (`all_languages` la amplía a todos los lenguajes). Es un informe de candidatos, no una puerta. Ejemplos: `cognicode security`, `cognicode security --format json`.",
    examples: &["cognicode security", "cognicode security --format json"],
    authority: GoalAuthority::Read,
    minimum_phase: GoalPhase::Analyze,
    owner: "interface::goals::security",
    requires_graph: false,
    replaces: &[],
    run: security::run,
    render: security::render,
};

/// The `preflight` goal: the facts delta and cost of in-memory edits.
///
/// Gated with the evidence kernel: it reads change tracking (revision
/// facts, SCM delta) and the `compare` goal, all gated (CGH-218 AC6a).
#[cfg(feature = "evidence-kernel")]
pub const PREFLIGHT: GoalSpec = GoalSpec {
    name: "preflight",
    title: "The facts delta and cost of edits over a revision, without writing",
    description: "Lay in-memory edits over a Git revision and report the facts they would add and remove and what producing them costs, before anything is written. `edits` maps a repository-relative path to the complete new text of the file, or to null to delete it; `base_ref` defaults to HEAD. The workspace, the fact store and the revision snapshots are never written: the candidate revision exists only in the answer, under a handle scoped to `session`, and it is never a real revision handle. The delta reports the same `impact_status` as `compare`: a file no reader claims, or one that cannot be parsed, makes it `partial`. Edits are whole-file text. Example: `cognicode preflight --edits '{\"src/lib.rs\":\"fn a() {}\\n\"}'`.",
    examples: &[
        "cognicode preflight --edits '{\"src/lib.rs\":\"fn a() {}\\n\"}'",
        "cognicode preflight --base-ref main --edits '{\"src/old.rs\":null}' --format json",
    ],
    authority: GoalAuthority::Read,
    minimum_phase: GoalPhase::Analyze,
    owner: "interface::goals::preflight",
    requires_graph: false,
    replaces: &[],
    run: preflight::run,
    render: preflight::render,
};

/// The `dependencies` goal: the resolved Cargo dependency inventory of a revision.
pub const DEPENDENCIES: GoalSpec = GoalSpec {
    name: "dependencies",
    title: "The resolved Cargo dependency inventory of a revision",
    description: "Read the tracked Cargo.toml, Cargo.lock, package.json and package-lock.json files of a Git revision, offline, together with the Rust sources it tracks, and report per workspace unit the packages the lockfile pins (version, source, SHA-256 checksum or pinned Git commit for Cargo, integrity for npm, Package URL identity of the ecosystem), the member declarations that asked for them (kind, target, requirement, features) and whether the lockfile agrees with the manifests: `consistent`, `stale` (a declaration, member or edge disagrees), `partial` (some requirement or file could not be checked), `no_lockfile` or `no_manifest`. The answer is anchored to the revision and to the digest of the lockfile bytes, and states which of the declared, resolved, observed and distributed layers were collected: observed when the Rust sources of the revision were read, and distributed only when an SBOM is supplied. The observed layer is crossed with the declared one per workspace member, and it says what it does not see: the reader sees the `use` declarations the grammar writes, so an import a macro generates, a file an `include!` pulls in and a crate brought in with `#[macro_use]` are not seen, a derive or an attribute is not a declaration, so a crate the code only names through a derive looks unobserved, and a `use` behind a `cfg` attribute is seen whether the attribute holds or not. An import is not a package of the artifact. `sbom` names a CycloneDX JSON (1.2 to 1.7) SBOM of a built artifact, a file in the workspace read offline and never fetched: it is bound to the SHA-256 of its bytes (pin it with `sbom_expected_digest`), read as untrusted data under size, depth and count limits, and compared by name, version, origin and checksum with the resolved inventory of the one unit in scope (several units: narrow with `path`; `sbom_member` names the member when the SBOM subject does not). The report separates what the SBOM lists and the lockfile does not resolve, what the lockfile reaches for a shipping kind and the SBOM omits, what only dev or build dependencies reach and the SBOM lists, and ambiguous, scope and hash disagreements; a missing PURL or hash is unresolved, never guessed. `artifact_digest` binds the SBOM to an artifact only when the SBOM itself states that hash for its subject. An SBOM is a claim of its producer: the artifact is not inspected, a signature is never verified, a source-stage SBOM is not an artifact SBOM, and one that does not list a package does not prove the artifact lacks it. `dependents_of` (`name` or `name@version`) lists the transitive dependents and the workspace members they affect; `base_ref` adds the packages added, removed and updated in the lockfile since that revision; `path` restricts the units. Cargo, build scripts and the network are never run, so resolved features and the kind of edges between non-member packages are not reported, unless `native` asks for the resolution of one unit: the package manager then runs with `--locked --offline`, so no build script runs and nothing is downloaded, under an explicit authorisation and an isolation-capable backend, and publishes the features it enabled and the kind and the target of every edge of the resolve graph, with a coverage of its own. The answer states which ecosystems it covers and which it does not: an ecosystem with no adapter whose native resolution was validated against a golden generated outside the test suite is declared as not covered, and coverage is never inferred from a lockfile found in the tree. Example: `cognicode dependencies --dependents-of serde`.",
    examples: &[
        "cognicode dependencies",
        "cognicode dependencies --dependents-of serde --format json",
        "cognicode dependencies --base-ref main",
        "cognicode dependencies --sbom app.cdx.json --sbom-expected-digest sha256:<hex>",
    ],
    authority: GoalAuthority::Read,
    minimum_phase: GoalPhase::Analyze,
    owner: "interface::goals::dependencies",
    requires_graph: false,
    replaces: &[],
    run: dependencies::run,
    render: dependencies::render,
};

/// El goal `pack`: los símbolos que responden a una petición, con su evidencia.
pub const PACK: GoalSpec = GoalSpec {
    name: "pack",
    title: "Los símbolos que responden a una petición, con evidencia",
    description: "Devuelve un paquete de contexto de símbolos: para cada uno su identidad \
única, el rango de fuente, el digest del fichero, el motivo por el que se eligió y la \
instantánea sobre la que se calculó. Un nombre que varios símbolos declaran se reporta \
como ambigüedad y no se resuelve; se pasa el id del símbolo. El presupuesto \
(`--max-tokens`) acota el texto que se renderiza y se mide sobre ese mismo texto: con \
un tokenizador configurado el recuento es exacto para él, y sin él es una cota \
superior declarada, nunca exacta. El paquete dice qué entregó y qué dejó fuera, y no \
afirma cobertura semántica: nadie la evalúa. Si no cabe todo, devuelve un \
`continuation_token` para la página siguiente de la misma instantánea. Con \
`--change-scope` (`staged`, `working_tree`, `commit`, `range` o `merge_candidate`) \
la semilla son las líneas exactas de un cambio en lugar de símbolos: el paquete \
trae los símbolos que esas líneas tocan, y de ellos los consumidores (si cambia \
la firma), los contratos que implementan y los tests que el grafo alcanza, cada \
uno con la relación que lo justifica. Lo que el grafo no sabe (relaciones sin \
resolver, ficheros que no se pudieron leer, un merge con conflictos, símbolos sin \
test) sale como hueco y el paquete queda `partial`, nunca completo. Con `--mode` \
(`diagnose`, `refactor` o `architecture`) la selección es adaptativa: combina el \
nombre (IDF), un recorrido del grafo con PageRank personalizado, la cercanía y el \
impacto con los pesos declarados del modo, y ordena por valor incremental por token \
sin repetir lo ya elegido; cada símbolo sale como firma, fragmento (`slice`, con las \
líneas omitidas nombradas) o cuerpo completo según el papel que juega (`--detail` lo \
fija). El recorrido se acota con `--max-visits` y `--time-ms`, puede abstenerse \
(`--expansion`) y su resultado se declara `expanded`, `abstained`, `partial`, \
`cancelled` o `unknown`; sin relaciones fiables degrada al nombre y lo dice. La \
puntuación ordena, no es una confianza. `navigation` dice, por símbolo entregado, \
cuánto alcanza expandirlo (líneas de rango, llamantes y llamados directos del grafo) \
y aconseja si parar (`may_stop` o `keep_going`) con los huecos abiertos y lo que nadie \
evaluó: es un consejo sobre lo entregado, no un certificado de cobertura. El sobre \
enlaza, desde el primer símbolo, el rango (L0), el fichero (L1), los consumidores (L2) \
y, como inferencias, la comunidad (L3) y la visión del proyecto (L4); todos son \
lecturas. Es lectura orientativa: no calcula el impacto \
ni decide una puerta. Ejemplos: `cognicode pack --symbols src/lib.rs:helper:10`, \
`cognicode pack --intent \"parse config\" --max-tokens 800`, `cognicode pack \
--change-scope staged`, `cognicode pack --symbols save --mode diagnose`.",
    examples: &[
        "cognicode pack --symbols src/lib.rs:helper:10",
        "cognicode pack --intent \"parse config\" --max-tokens 800",
        "cognicode pack --change-scope staged",
        "cognicode pack --change-scope commit --head HEAD",
        "cognicode pack --symbols save --mode diagnose --max-tokens 1500",
    ],
    authority: GoalAuthority::Read,
    minimum_phase: GoalPhase::Analyze,
    owner: "interface::goals::pack",
    requires_graph: true,
    replaces: &[],
    run: pack::run,
    render: pack::render,
};

/// The `advisories` goal: the resolved Cargo packages of a revision correlated
/// with a pinned OSV feed.
pub const ADVISORIES: GoalSpec = GoalSpec {
    name: "advisories",
    title: "The resolved Cargo packages of a revision correlated with a pinned OSV feed",
    description: "Correlate the resolved Cargo packages of a Git revision with an OSV advisory feed the operator supplies as a file in the workspace (`feed`), offline. The feed is never fetched; pin it with `expected_digest` (SHA-256) and bound its age with `max_age_days`. Each package is `affected` (an advisory covers its locked version, with the advisory id, aliases and fixed versions), `not_found_in_scope` (this feed, at this digest, read completely and recent enough, has no advisory covering the version: it is not a statement that the package is safe), `unknown` (a range or version could not be decided, or the feed is partial or stale) or `not_evaluated` (no usable feed, not a crates.io package, or no lockfile). A feed that is absent, unreadable, over the size limit, not matching its pinned digest or not parseable never yields a clean result. The answer carries the feed digest, the revision and the lockfile digest it was computed against, and which ecosystems and how many advisories were considered. A match is an observation, not exploitability, and does not verify the signature or provenance of any artifact; a yanked release is not known. Policy over matches belongs to the consumer. Example: `cognicode advisories --feed osv-snapshot.json --expected-digest sha256:<hex> --max-age-days 30`.",
    examples: &[
        "cognicode advisories --feed osv-snapshot.json",
        "cognicode advisories --feed osv-snapshot.json --expected-digest sha256:<hex> --max-age-days 30 --format json",
    ],
    authority: GoalAuthority::Read,
    minimum_phase: GoalPhase::Analyze,
    owner: "interface::goals::advisories",
    requires_graph: false,
    replaces: &[],
    run: advisories::run,
    render: advisories::render,
};

/// The `vex` goal: a candidate proposal about the reach of a vulnerable
/// package.
pub const VEX: GoalSpec = GoalSpec {
    name: "vex",
    title: "A candidate proposal about the reach of a vulnerable package",
    description: "Propose, for every package a pinned OSV feed covers, how far the reach of its vulnerable code could be established over the call graph of the tree. The reach is `reachable` (a path from the runtime code to the vulnerable code was found, and the path is published hop by hop), `no_path_with_coverage` (no path was found and the search that looked for one was complete and bounded, with the coverage naming the scope) or `unknown` (the search could not be completed, with the gaps naming why). A package that is only a development dependency is not part of the runtime, and its coverage says so; a package whose code was never observed is `unknown`, never absent. The absence of a path is never a clean bill: `not_affected` needs a normative justification, sufficient evidence, an explicit authorisation and a fixed artefact digest, and without the four the proposal is `under_investigation`. The OpenVEX and CycloneDX documents are candidates and carry no signature and no mark of any agent: they are identified by the digest of their content. The answer names the revision, the lockfile digest, the feed digest and the snapshot it was computed over, so a proposal over other code, another lock or another feed is stale. Example: `cognicode vex --feed osv-snapshot.json --expected-digest sha256:<hex>`.",
    examples: &[
        "cognicode vex --feed osv-snapshot.json",
        "cognicode vex --feed osv-snapshot.json --expected-digest sha256:<hex> --format json",
    ],
    authority: GoalAuthority::Read,
    minimum_phase: GoalPhase::Analyze,
    owner: "interface::goals::vex",
    requires_graph: true,
    replaces: &[],
    run: vex::run,
    render: vex::render,
};

/// El registro: los goals que este build declara.
///
/// The kernel-gated goals (`inspect`, `compare`, `verify`, `preflight`)
/// are declared only when the evidence kernel is on: their implementation
/// reads change tracking, which the kernel gates (CGH-218 AC6a). Every
/// other goal is declared in both builds.
#[cfg(feature = "evidence-kernel")]
static REGISTRY: [GoalSpec; 18] = [
    STATUS,
    CONTEXT,
    FIND,
    INSPECT,
    TRACE,
    IMPACT,
    OVERVIEW,
    AUDIT,
    COMPARE,
    VERIFY,
    CHANGE,
    RECIPE,
    SECURITY,
    PREFLIGHT,
    DEPENDENCIES,
    PACK,
    ADVISORIES,
    VEX,
];

#[cfg(not(feature = "evidence-kernel"))]
static REGISTRY: [GoalSpec; 14] = [
    STATUS,
    CONTEXT,
    FIND,
    TRACE,
    IMPACT,
    OVERVIEW,
    AUDIT,
    CHANGE,
    RECIPE,
    SECURITY,
    DEPENDENCIES,
    PACK,
    ADVISORIES,
    VEX,
];

/// Los goals declarados, en orden de registro.
pub fn registry() -> &'static [GoalSpec] {
    &REGISTRY
}

/// El goal con ese nombre, si el registro lo declara.
pub fn find(name: &str) -> Option<&'static GoalSpec> {
    REGISTRY.iter().find(|goal| goal.name == name)
}

/// El `inputSchema` del goal: el derivado del struct que lee sus argumentos.
///
/// Es el mismo esquema que publica el MCP y el mismo que describe los
/// argumentos del comando clap; el registro no lo reescribe.
pub fn input_schema(goal: &GoalSpec) -> Map<String, Value> {
    match goal.name {
        "status" => crate::interface::schema::schema_of::<status::StatusInput>(),
        "context" => crate::interface::schema::schema_of::<context::ContextInput>(),
        "find" => crate::interface::schema::schema_of::<find::FindInput>(),
        #[cfg(feature = "evidence-kernel")]
        "inspect" => crate::interface::schema::schema_of::<inspect::InspectInput>(),
        "trace" => crate::interface::schema::schema_of::<trace::TraceInput>(),
        "impact" => crate::interface::schema::schema_of::<impact::ImpactInput>(),
        "overview" => crate::interface::schema::schema_of::<overview::OverviewInput>(),
        "audit" => crate::interface::schema::schema_of::<audit::AuditInput>(),
        #[cfg(feature = "evidence-kernel")]
        "compare" => crate::interface::schema::schema_of::<compare::CompareInput>(),
        #[cfg(feature = "evidence-kernel")]
        "verify" => crate::interface::schema::schema_of::<verify::VerifyInput>(),
        "change" => crate::interface::schema::schema_of::<change::ChangeInput>(),
        "recipe" => crate::interface::schema::schema_of::<recipe::RecipeInput>(),
        "security" => crate::interface::schema::schema_of::<security::SecurityInput>(),
        #[cfg(feature = "evidence-kernel")]
        "preflight" => crate::interface::schema::schema_of::<preflight::PreflightInput>(),
        "dependencies" => crate::interface::schema::schema_of::<dependencies::DependenciesInput>(),
        "pack" => crate::interface::schema::schema_of::<pack::PackInput>(),
        "advisories" => crate::interface::schema::schema_of::<advisories::AdvisoriesInput>(),
        "vex" => crate::interface::schema::schema_of::<vex::VexInput>(),
        _ => Map::new(),
    }
}

/// Los argumentos del goal, tal y como los publica su esquema.
pub fn arguments(goal: &GoalSpec) -> Vec<GoalArgument> {
    let schema = input_schema(goal);
    let properties = schema
        .get("properties")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let required = required_names(&schema);

    properties
        .into_iter()
        .map(|(name, property)| GoalArgument {
            description: property
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            required: required.contains(&name.as_str()),
            name,
        })
        .collect()
}

/// La ayuda del goal: su descripción y sus ejemplos.
///
/// Es el `long_about` del comando clap, así que la ayuda y el comando no
/// pueden decir cosas distintas.
pub fn help_text(goal: &GoalSpec) -> String {
    let mut text = String::from(goal.description);
    text.push_str("\n\nEjemplos:\n");
    for example in goal.examples {
        text.push_str("  ");
        text.push_str(example);
        text.push('\n');
    }
    text
}

/// El descriptor MCP del goal: la forma que el catálogo y el cable comparten.
///
/// Se deriva de la misma entrada que publica `product/tools.json`, así que
/// el descriptor y la entrada del catálogo no pueden discrepar.
pub fn mcp_descriptor(goal: &GoalSpec) -> ToolDescriptor {
    serde_json::from_value(tools_json_entry(goal))
        .expect("the derived goal entry is a valid tool descriptor")
}

/// La entrada que el goal ocupa en `product/tools.json`.
///
/// Los campos espejo (`input_schema`, `runtime_metadata`) son los que publica
/// el runtime; los demás los declara el goal. El maestro se escribe a mano,
/// pero sus bloques espejo tienen que ser estos: un check lo compara byte a
/// byte.
///
/// ## Por qué los goals no publican `output_schema`
///
/// MEDIDO el 2026-11-07 sobre este árbol: la lista del perfil por defecto
/// —los cinco goals, sin `outputSchema`— pesa **4.290 bytes** (4.350 por el
/// cable, con las tres features). El mismo esquema del sobre, publicado bajo
/// cada goal, la dejaría entre **26.420** (con el contrato más pequeño que el
/// producto publica) y **65.890** bytes (con el más grande), y el presupuesto
/// es de 6 KB. El goal no anuncia un `outputSchema`: lo que anuncia es **qué
/// pregunta responde** (su `inputSchema`) y **cómo se llama**. El sobre es el
/// mismo para todos.
///
/// El maestro y el runtime tienen que decir lo mismo sobre esto, y lo
/// comprueba `a012_structured_output`.
pub fn tools_json_entry(goal: &GoalSpec) -> Value {
    let mutates = goal.authority == GoalAuthority::Mutating;
    // A mutating goal is authorized only in the mutating install profile.
    // Listing it under a read-only profile would promise an operation that
    // profile's posture refuses to honour.
    let public_profiles: &[&str] = if mutates {
        &["developer"]
    } else {
        &["core", "reviewer"]
    };
    let mut entry = serde_json::json!({
        "name": goal.name,
        "title": goal.title,
        "description": goal.description,
        "category": "goal",
        "authority": goal.authority.as_str(),
        "stability": "stable",
        "estimated_latency_ms": 30,
        "requirements": {
            "graph": goal.requires_graph,
            "persistence": false,
            "cache": null,
            "network": null
        },
        "requirements_status": "not_declared",
        "public_profiles": public_profiles,
        "runtime_metadata": {
            "stability": "stable",
            "category": "goal",
            "requires_graph": goal.requires_graph,
            "requires_persistence": false,
            "estimated_latency_ms": 30,
            "authority": goal.authority.as_str(),
            "mutates_workspace": mutates,
            "tool_version": env!("CARGO_PKG_VERSION")
        },
        "input_schema": Value::Object(input_schema(goal)),
        // El campo existe y vale `null`: el maestro declara los trece
        // campos de cada entrada, y `null` es la respuesta honesta para
        // «no hay contrato» — la misma que dan las tools sin esquema.
        "output_schema": Value::Null,
        "precision_floor": "ast-heuristic",
        "required_args": required_args(goal),
        "limitations": limitations(goal)
    });

    // Un campo que no tiene nada que decir no se publica: un
    // `required_args` vacío dice «no hay argumentos obligatorios» y una
    // lista vacía dice lo mismo de otra manera, y el maestro prefiere la
    // ausencia (es lo que hacen las tools sin argumentos obligatorios).
    if required_args(goal).is_empty() {
        entry
            .as_object_mut()
            .expect("the derived entry is an object")
            .remove("required_args");
    }

    entry
}

/// El `outputSchema` del goal: **ninguno**.
///
/// Los goals no publican un `outputSchema` (el porqué está en
/// [`tools_json_entry`]): el perfil por defecto tiene que caber en 6 KB, y
/// medido el 2026-11-07 sobre este árbol, el esquema del sobre bajo cada
/// goal la dejaría entre 26.420 y 65.890 bytes. La función se queda para
/// quien pregunte, y contesta la verdad: un mapa vacío.
pub fn output_schema(_goal: &GoalSpec) -> Map<String, Value> {
    Map::new()
}

/// Los argumentos que el llamante tiene que mandar.
fn required_args(goal: &GoalSpec) -> Vec<String> {
    arguments(goal)
        .into_iter()
        .filter(|argument| argument.required)
        .map(|argument| argument.name)
        .collect()
}

/// Lo que el goal dice que no hace, en sus propias palabras.
///
/// Un goal que escribe tiene que decirlo: quien lee la lista de
/// `tools/list` tiene que saber, **antes** de llamar, que la llamada toca
/// el workspace. Un goal que sólo lee dice lo otro: que su respuesta no
/// añade un cálculo al que el dueño ya hacía.
///
/// Y un goal que necesita el grafo tiene que decir que lo necesita: la
/// limitación es lo que un cliente lee **antes** de llamar, y sin ella
/// llama a un goal que todavía no puede responder.
fn limitations(goal: &GoalSpec) -> Vec<String> {
    let mut limitations = if goal.authority == GoalAuthority::Mutating {
        vec![
            "El goal tiene autoridad de escritura sobre el workspace: es el único \
             que puede llegar a escribir, y por eso no se anuncia en el modo de \
             sólo lectura. Hoy calcula el cambio y lo publica; aplicarlo es una \
             acción aparte."
                .to_string(),
        ]
    } else if goal.name == "compare" {
        vec![
            "The goal reports committed SCM changes, staged HEAD-to-index changes, and dirty/untracked working-tree paths. It does not read dirty file contents. Impact and prior-work reuse come from committed revision facts and stored execution read-sets: they are partial when facts are missing for some file and not_evaluated when there is nothing to compare. The head findings come from the three detectors that write read-sets, function definitions, type definitions and unprotected S3 buckets, one entry each. The other detectors do not write read-sets yet (the security pack, the dataflow detectors, the detectors imported from legacy rules, and the legacy quality rules), so their findings are not published here and their absence is not a clean result. Head findings are reused only when proven unaffected; with no cache or no read-set for the base they are always a rerun, and over a partial candidate they are a lower bound."
                .to_string(),
            "Architecture evolution evaluates admitted canonical constraints over tracked Rust source only, capped at 256 files, 256 KiB per file and 16 MiB per revision. Missing, unreadable or over-budget source is reported as partial and makes that comparison unknown. The native metric is the sum of cyclomatic paths over Rust functions only; its delta is withheld unless both sides have complete metric coverage."
                .to_string(),
        ]
    } else if goal.name == "dependencies" {
        vec![
            "Reads the tracked Cargo and npm bytes offline: resolved features and the kind of edges between non-member packages are not reported, unless the native resolution of one unit is asked for: it is opt-in, it needs an explicit authorisation, and only an isolation-capable backend may serve it."
                .to_string(),
            "The observed layer is collected from the Rust sources of the revision and crossed with the declared layer per workspace member: the reader sees the `use` declarations the grammar writes, so an import a macro generates, a file an `include!` pulls in and a crate brought in with `#[macro_use]` are not seen, a derive or an attribute is not a declaration, so a crate the code only names through a derive looks unobserved, and a `use` behind a `cfg` attribute is seen whether the attribute holds or not. An import is not a package of the artifact. The distributed layer comes only from an SBOM the operator supplies, as a producer claim: only the Cargo and npm ecosystems and CycloneDX JSON are read, and every other ecosystem is declared as not covered until it has an adapter with validated native resolution."
                .to_string(),
        ]
    } else if goal.name == "advisories" {
        vec![
            "Reads a pinned OSV feed from a workspace file, offline and never fetched: a match is an observation, not exploitability, and not artifact signature verification."
                .to_string(),
            "Only crates.io packages of Cargo lockfiles are correlated; yanked status comes only from an operator-supplied registry index snapshot and is `unknown` when its entry is absent, stale or unparseable; a stale, partial or unparseable feed never yields a clean result."
                .to_string(),
        ]
    } else if goal.name == "vex" {
        vec![
            "The reach is decided over the static call graph of the analysed tree, bounded to twelve hops: a reflection, a foreign function or a macro expansion is not followed, and the holes the search left are published with every proposal.".to_string(),
            "The absence of a path is never a clean bill: only a normative justification, sufficient evidence, an explicit authorisation and a fixed artefact digest support `not_affected`, and the documents carry no signature and no mark of any agent.".to_string(),
        ]
    } else if goal.name == "pack" {
        vec![
            "The selection is by identity, name weight and direct relation: a pack that delivered every candidate is still not a statement about the code it did not select."
                .to_string(),
            "The budget measures the rendered text, not the structured answer."
                .to_string(),
            "A `mode` selects adaptively with declared weights over a walk of the graph that depth, fan-out, a visit budget and a deadline bound; a walk that was cut, cancelled or found no relation it believes is reported and the pack is partial or degrades to the name. The score orders candidates, it is not a confidence. The weights were measured on a small synthetic corpus: the diagnose weights were searched, the refactor and architecture weights are declared and not validated on real projects."
                .to_string(),
            "A change scope reads the Git repository that holds the workspace (the workspace may be a subdirectory: only the paths inside it are read, relative to it) and its changed lines, never a heuristic: an unreadable, conflicted or unclassified side is a gap and the pack is partial. The consumers and tests are the relations the graph holds, not an impact analysis, and the pack decides nothing about a merge. Calls written inside macros and relations the reader does not publish (such as a Rust trait implementation) are not in the graph and so are not seen; a root commit is read against the empty tree. The consumers of a deleted symbol are read from the base snapshot the change starts at, which is named in the answer: they are published apart from the items of the head, each of them saying which revision it was read from, and a base that cannot be read is a gap, never a base without consumers."
                .to_string(),
            "The navigation counts the direct edges the graph records and the envelope links the first symbol only; the stop advice is about the delivered page, not a certificate of coverage, and the community and overview levels are inferences of the graph, not facts of the code."
                .to_string(),
        ]
    } else if goal.name == "trace" {
        vec![
            "Go dispatch through function values is not linked: a handler registered in a table and invoked through a function-typed field, map element or variable (`c.run(args)`) has no edge from the dispatcher and no caller from the registration, so `trace` lists only the direct calls the dispatcher writes. Interface calls are tied by bare name, not by the receiver's type. Precision is `ast-heuristic`: direct calls link; the values a call flows through do not."
                .to_string(),
        ]
    } else if goal.name == "find" {
        vec![
            "Default contract (v2) inventories once, reads each source at most once, builds no graph and writes no snapshot; an empty answer over holes is a partial search, not an absence, and only an empty answer adds the `not indexed` note for languages whose declaration kinds the index does not read. Graph facts stay unevaluated (`graph_coverage_evaluated: false`), never a measured zero. A source that cannot be read (I/O error, invalid UTF-8 or a failed parse) is a coverage hole: the call answers `Ok` with `coverage` partial and a summary that says the search is partial, never a silently complete list. Scope admission (ambiguous nested repository, entry or byte limit), a withdrawn request and an over-budget source fail with an error before reading, never as a partial list. The opt-in v1 route (`include_graph_coverage: true`) builds or serves the graph with measured coverage and origin (`graph_source`) and retires only when no consumer requires graph coverage."
                .to_string(),
        ]
    } else {
        vec![
            "El goal se monta sobre el dueño que ya calcula esto: su respuesta no \
             añade un cálculo nuevo."
                .to_string(),
        ]
    };
    if goal.requires_graph {
        limitations.push(
            "El goal trabaja sobre el grafo del workspace: necesita que `build_graph` \
             lo tenga construido y al día."
                .to_string(),
        );
    }
    limitations
}

/// Los nombres de los argumentos que el llamante tiene que mandar.
pub fn required_names(schema: &Map<String, Value>) -> Vec<&str> {
    schema
        .get("required")
        .and_then(Value::as_array)
        .map(|names| names.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

/// El goal como lo publica la respuesta de `status`: su identidad, su
/// autoridad y sus argumentos.
pub fn goal_info(goal: &GoalSpec) -> GoalInfo {
    GoalInfo {
        name: goal.name.to_string(),
        title: goal.title.to_string(),
        description: goal.description.to_string(),
        examples: goal.examples.iter().map(|e| e.to_string()).collect(),
        authority: goal.authority.as_str().to_string(),
        minimum_phase: goal.minimum_phase.as_str().to_string(),
        owner: goal.owner.to_string(),
        arguments: arguments(goal),
    }
}

/// Un goal tal y como lo describe la respuesta de `status`.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GoalInfo {
    /// El nombre del goal.
    pub name: String,
    /// El título corto.
    pub title: String,
    /// La descripción del goal.
    pub description: String,
    /// Los ejemplos de uso.
    pub examples: Vec<String>,
    /// Lo que el goal puede hacer: `read` o `mutating`.
    pub authority: String,
    /// La fase más temprana en la que el goal ya responde.
    pub minimum_phase: String,
    /// Quién responde por el goal.
    pub owner: String,
    /// Los argumentos del goal y su plantilla.
    pub arguments: Vec<GoalArgument>,
}

pub mod advisories;
pub mod audit;
pub mod change;
pub mod common;
// The kernel-gated goals: each reads change tracking (or the
// detector-reuse store), which the evidence kernel gates. Gating the
// module with the kernel keeps a `--no-default-features` build from
// compiling a module that cites hidden items (CGH-218 AC6a).
#[cfg(feature = "evidence-kernel")]
pub mod compare;
pub mod context;
pub mod dependencies;
pub mod find;
pub mod impact;
#[cfg(feature = "evidence-kernel")]
pub mod inspect;
pub mod overview;
pub mod pack;
#[cfg(feature = "evidence-kernel")]
pub mod preflight;
pub mod recipe;
#[cfg(feature = "evidence-kernel")]
pub mod revision_support;
pub mod security;
pub mod status;
pub mod trace;
#[cfg(feature = "evidence-kernel")]
pub mod verify;
pub mod vex;

#[cfg(test)]
mod session_differential;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_registry_declares_the_goal_with_its_whole_declaration() {
        let goal = find("status").expect("the registry declares the goal `status`");
        assert!(!goal.title.is_empty(), "the goal has no title");
        assert!(
            goal.description.contains("Ejemplos:") || goal.description.contains("ejemplo"),
            "the description carries no example: {}",
            goal.description
        );
        assert!(!goal.examples.is_empty(), "the goal declares no example");
        assert!(!goal.owner.is_empty(), "the goal has no owner");
    }

    #[test]
    fn every_phase_has_a_name_and_a_description() {
        for phase in GoalPhase::ALL {
            assert!(!phase.as_str().is_empty());
            assert!(!phase.description().is_empty());
        }
    }

    #[test]
    fn compare_goal_is_declared_as_a_read_only_revision_comparison() {
        let goal = find("compare").expect("the registry declares the compare goal");
        let schema = input_schema(goal);
        let properties = schema
            .get("properties")
            .and_then(Value::as_object)
            .expect("compare publishes input properties");

        assert_eq!(goal.authority, GoalAuthority::Read);
        assert!(!goal.requires_graph);
        assert!(properties.contains_key("base_ref"));
        assert!(properties.contains_key("head_ref"));
    }
}
