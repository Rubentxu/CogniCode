//! B2.W1 — Common execution model for analysis operations.
//!
//! Estado pre-B2.W1:
//!   - CLI dispatch devolvia `Result<CommandOutput, _>` donde solo
//!     `Index` y `Graph` tenian variantes tipadas; el resto caia
//!     en `Other` (println! inline).
//!   - MCP handlers (handle_build_graph, handle_get_file_symbols,
//!     ...) no compartian modelo: cada uno tenia su firma propia y
//!     su manejo de error.
//!   - El envelope `assurance-evidence/v1` llevaba
//!     `CapabilityCompleteness` con el vocabulario
//!     (Complete|Partial|Unknown|Unsupported) pero solo a nivel
//!     del envelope, no como contrato de aplicacion.
//!
//! Lo que aporta este modulo:
//!   - `AnalysisBasis`: parametros de entrada normalizados
//!     (workspace root canonicalizado, perfil del consumidor,
//!     budget, cancelacion).
//!   - `AnalysisOp`: discriminante de operacion (Index, Graph,
//!     Navigate, ...) con sus parametros tipados por variante.
//!   - `AnalysisOutcome<T>`: resultado tipado con un
//!     `OutcomeState` que reusa el vocabulario de
//!     `CapabilityCompleteness` y le anade `Failed` (que el
//!     envelope assurance-evidence/v1 no tiene porque un envelope
//!     con Failed no se serializa).
//!   - `AnalysisProvenance`: procedencia minima
//!     (workspace + operacion + capability + elapsed_ms).
//!   - `AnalysisError`: un tipo error-shape con variantes para
//!     gap / unsupported / io_failure / cancellation / generic,
//!     serializable para que el bin/MCP emitan contexto al
//!     consumer sin perder semantica.
//!
//! Politica B2.W1 (de `odd/tasks/b2-shared-analysis-capability-contracts.md`):
//!   - El contrato es UNA trait con UN metodo, no un service
//!     locator global. Ver `Analyze` abajo.
//!   - Reutiliza `WorkspaceSession` y `AnalysisService`; no
//!     introduce un nuevo motor.
//!   - El dominio NO depende de este modulo (solo lo consume la
//!     capa de aplicacion y los adapters CLI/MCP).
//!   - El envelope `assurance-evidence/v1` se queda con su
//!     `CapabilityCompleteness` propio: la conversion entre ese
//!     y `AnalysisOutcome` ocurre en el adapter, no aqui.

use crate::domain::value_objects::lexical_path::normalize_path;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Parametros de entrada normalizados para cualquier operacion
/// de analisis. La idea es que CLI y MCP produzcan el mismo
/// `AnalysisBasis` antes de delegar, de modo que la cache y los
/// budgets se compartan sin que cada adapter tenga que inventar
/// su propia version del "workspace + opciones".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnalysisBasis {
    workspace_root: PathBuf,
    profile: ConsumerProfile,
    budget: Budget,
}

impl AnalysisBasis {
    /// Construye un basis canonicalizando el workspace root.
    ///
    /// Pipeline de normalizacion:
    ///  1. Normalizacion sintactica: resuelve `.` y `..` por
    ///     componente, sin tocar el disco. Esto garantiza que
    ///     `./a/../b` y `b` produzcan el mismo basis aunque el
    ///     path no exista aun.
    ///  2. Absolutize: si el path es relativo, se resuelve
    ///     contra el cwd.
    ///  3. canonicalize: si el path existe, sigue symlinks y
    ///     vuelve a resolver `.`/`..` desde el disco (cubre
    ///     el caso en que un componente intermedio es un symlink).
    ///     Si no existe, se devuelve el resultado de (1)+(2),
    ///     porque muchas operaciones corren sobre workspaces
    ///     que aun no tienen archivos (e.g. `index build` sobre
    ///     un directorio vacio).
    pub fn for_workspace(workspace_root: PathBuf) -> Self {
        let normalized = normalize_path(&workspace_root);
        // Step 2: absolutize against the cwd. The empty-after-normalize
        // case (".", "", "./..") is anchored at the cwd directly because
        // `std::path::absolute("")` returns the empty path unchanged on
        // stable Rust, which would otherwise produce a relative basis
        // and break the cache key. When the input is a non-empty
        // relative path, prefer `std::path::absolute` and fall back to
        // `cwd.join(normalized)` if the syscall layer is unavailable
        // (sandbox without a working dir, e.g. chroot scenarios).
        let absolute = if normalized.as_os_str().is_empty() {
            std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"))
        } else if normalized.is_absolute() {
            normalized
        } else {
            std::path::absolute(&normalized).unwrap_or_else(|_| {
                std::env::current_dir()
                    .map(|cwd| cwd.join(&normalized))
                    .unwrap_or(normalized)
            })
        };
        let workspace_root = if absolute.exists() {
            absolute.canonicalize().unwrap_or(absolute)
        } else {
            absolute
        };
        Self {
            workspace_root,
            profile: ConsumerProfile::default(),
            budget: Budget::default(),
        }
    }

    pub fn workspace_root(&self) -> &Path {
        &self.workspace_root
    }

    pub fn profile(&self) -> ConsumerProfile {
        self.profile
    }

    pub fn budget(&self) -> Budget {
        self.budget
    }

    pub fn with_profile(mut self, profile: ConsumerProfile) -> Self {
        self.profile = profile;
        self
    }

    pub fn with_budget(mut self, budget: Budget) -> Self {
        self.budget = budget;
        self
    }
}

/// Perfil del consumidor. Hoy solo dos valores: `Human` (CLI
/// interactivo) y `Agent` (MCP server). Esto pinea que las
/// capabilities reportadas (B2.W2) sepan para quien formatean.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConsumerProfile {
    #[default]
    Human,
    Agent,
}

/// Budget de ejecucion. Por defecto sin limite, pero el caller
/// puede fijar `max_elapsed` o `max_entities` para evitar que
/// una operacion bloquee al consumer. Lo consulta la busqueda de usos
/// (`AnalysisService::find_symbol_usages_with_coverage`), que para
/// entre ficheros y publica el corte.
///
/// The graph producer enforces the rest of the shape as well
/// (`application::work_budget::GraphWorkBudget`): entries seen by the
/// inventory, total and per-file source bytes, files handed to the
/// producer in one scheduled batch, relation candidates considered
/// during resolution, and elapsed time. These are estimates of work
/// done —counts of what was read and scheduled—, not a physical
/// memory limit: nothing here measures or caps RSS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Budget {
    pub max_elapsed: Option<Duration>,
    /// How many entities the operation may touch. What an entity is
    /// belongs to the operation: for the usage search it is the files it
    /// reads.
    pub max_entities: Option<usize>,
    /// Inventory entries the graph producer may see before it stops.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_entries: Option<usize>,
    /// Total source bytes the graph producer may read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
    /// Bytes of one individual source file the producer may read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_file_bytes: Option<u64>,
    /// Files handed to one producer batch: the most work scheduled
    /// ahead of the point where cancellation is next consulted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_batch_files: Option<usize>,
    /// Relation candidates the resolution stage may consider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_candidates: Option<usize>,
}

impl Budget {
    /// No bound at all: every field stands open.
    pub const UNLIMITED: Budget = Budget {
        max_elapsed: None,
        max_entities: None,
        max_entries: None,
        max_bytes: None,
        max_file_bytes: None,
        max_batch_files: None,
        max_candidates: None,
    };

    /// The one effective budget of the graph producer, shared by the
    /// CLI, the MCP handlers and background builds: the same counters,
    /// the same cuts, whichever surface asked.
    ///
    /// The numbers bound work, not memory. The elapsed bound is the
    /// one the build has always declared (`BUILD_GRAPH_BUDGET`): the
    /// walk is proportional to the workspace, so no shorter window
    /// covers a platform-scale tree.
    pub const fn graph_producer_default() -> Budget {
        Budget {
            max_elapsed: Some(Duration::from_secs(600)),
            max_entities: None,
            max_entries: Some(1_000_000),
            max_bytes: Some(4 * 1024 * 1024 * 1024),
            max_file_bytes: Some(64 * 1024 * 1024),
            max_batch_files: Some(64),
            max_candidates: Some(10_000_000),
        }
    }
}

/// Estado del resultado. Replica el vocabulario de
/// `CapabilityCompleteness` y le anade `Failed` (que el envelope
/// no necesita porque un envelope con Failed no se serializa,
/// pero un AnalysisOutcome SI puede serializar el estado Failed
/// para que el consumer sepa que la operacion fallo).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OutcomeState {
    Complete,
    Partial,
    Unknown,
    Unsupported,
    Failed,
}

impl OutcomeState {
    /// The word this state is published with.
    ///
    /// One owner for the vocabulary: the SDK, the CLI and the MCP server
    /// publish the same words for the same states, and a word that means
    /// two things is a lie the consumer cannot see. The three surfaces
    /// used to disagree about a directory with nothing to read —the CLI
    /// said "unknown" where the MCP said "unsupported"— because each of
    /// them had its own copy of this list.
    pub fn published_label(self) -> &'static str {
        match self {
            OutcomeState::Complete => "complete",
            OutcomeState::Partial => "partial",
            OutcomeState::Unknown => "unknown",
            OutcomeState::Unsupported => "unsupported",
            OutcomeState::Failed => "failed",
        }
    }
}

/// A name the graph does not hold. Impact and call queries on it have no
/// answer: reporting "no impact" or "no calls" would pass the absence off as a
/// finding, so every interface fails with this message instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolNotInGraph {
    pub name: String,
}

impl std::fmt::Display for SymbolNotInGraph {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Symbol '{}' is not in the project graph; its result is unknown.",
            self.name
        )
    }
}

impl std::error::Error for SymbolNotInGraph {}

/// The symbols a query found, or [`SymbolNotInGraph`] when there are none.
pub fn require_present<T>(found: Vec<T>, name: &str) -> Result<Vec<T>, SymbolNotInGraph> {
    if found.is_empty() {
        return Err(SymbolNotInGraph {
            name: name.to_string(),
        });
    }
    Ok(found)
}

/// Resultado tipado de una operacion de analisis.
///
/// Pineamos constructores que assertan invariantes (gaps no
/// vacios para Partial, reason no vacio para Unsupported, error
/// no vacio para Failed). El panic es intencional: el caller
/// que construya un Partial sin gaps o un Unsupported sin reason
/// tiene un bug semantico que NO se puede expresar fielmente en
/// el tipo. La serializacion incluye `value` solo cuando hay
/// dato; los `gaps`/`reason`/`error` solo cuando aplican.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnalysisOutcome<T> {
    state: OutcomeState,
    value: Option<T>,
    gaps: Vec<AnalysisError>,
    reason: Option<String>,
    error: Option<AnalysisError>,
    provenance: AnalysisProvenance,
}

impl<T> AnalysisOutcome<T> {
    pub fn complete(value: T) -> Self {
        Self {
            state: OutcomeState::Complete,
            value: Some(value),
            gaps: Vec::new(),
            reason: None,
            error: None,
            provenance: AnalysisProvenance::default(),
        }
    }

    pub fn partial(value: T, gaps: Vec<AnalysisError>) -> Self {
        assert!(
            !gaps.is_empty(),
            "Partial expone al menos un gap; sin gaps es Complete"
        );
        Self {
            state: OutcomeState::Partial,
            value: Some(value),
            gaps,
            reason: None,
            error: None,
            provenance: AnalysisProvenance::default(),
        }
    }

    pub fn unknown() -> Self {
        Self {
            state: OutcomeState::Unknown,
            value: None,
            gaps: Vec::new(),
            reason: None,
            error: None,
            provenance: AnalysisProvenance::default(),
        }
    }

    /// An outcome that carries an answer but not a verdict.
    ///
    /// The value is there —the graph was built, and the consumer can read
    /// it— but the question "do you know everything?" has no answer, and
    /// answering "complete" would invent one. Not measuring and measuring
    /// nothing are two different things.
    pub fn unknown_with(value: T) -> Self {
        Self {
            state: OutcomeState::Unknown,
            value: Some(value),
            gaps: Vec::new(),
            reason: None,
            error: None,
            provenance: AnalysisProvenance::default(),
        }
    }

    pub fn unsupported(reason: &str) -> Self {
        assert!(
            !reason.trim().is_empty(),
            "Unsupported requiere reason no vacio"
        );
        Self {
            state: OutcomeState::Unsupported,
            value: None,
            gaps: Vec::new(),
            reason: Some(reason.to_string()),
            error: None,
            provenance: AnalysisProvenance::default(),
        }
    }

    pub fn failed(error: AnalysisError) -> Self {
        assert!(
            !error.message.trim().is_empty(),
            "Failed requiere error no vacio"
        );
        Self {
            state: OutcomeState::Failed,
            value: None,
            gaps: Vec::new(),
            reason: None,
            error: Some(error),
            provenance: AnalysisProvenance::default(),
        }
    }

    pub fn with_provenance(mut self, provenance: AnalysisProvenance) -> Self {
        self.provenance = provenance;
        self
    }

    pub fn state(&self) -> OutcomeState {
        self.state
    }

    pub fn value(&self) -> Option<&T> {
        self.value.as_ref()
    }

    pub fn gaps(&self) -> &[AnalysisError] {
        &self.gaps
    }

    pub fn reason(&self) -> Option<&str> {
        self.reason.as_deref()
    }

    pub fn error(&self) -> Option<&AnalysisError> {
        self.error.as_ref()
    }

    pub fn provenance(&self) -> &AnalysisProvenance {
        &self.provenance
    }

    /// `true` cuando el outcome lleva un valor util
    /// (Complete o Partial). False para Unknown / Unsupported /
    /// Failed. El bin CLI y el MCP server usan esto para
    /// decidir si emiten el campo `value` en el JSON shape.
    pub fn is_producing(&self) -> bool {
        matches!(self.state, OutcomeState::Complete | OutcomeState::Partial)
    }
}

/// Errores parciales / no fatales que un AnalysisOutcome puede
/// llevar dentro. El `kind` discrimina: `gap` (faltan datos
/// parciales), `unsupported` (la operacion no aplica), `io`
/// (fallo recuperable), `cancelled` (el budget detuvo), `generic`
/// (cualquier otro). El `message` se emite al consumer tal cual.
/// The capability of the gap that says a file could not be read.
pub const SKIPPED_FILE_CAPABILITY: &str = "graph";

/// The capability of the gap that says a reference could not be tied to a
/// declaration.
///
/// The two coverages are two gaps with two capabilities, because they are
/// two facts: a presenter that reads one of them as the other tells the
/// consumer half the truth.
pub const PENDING_REFERENCE_CAPABILITY: &str = "graph.pending";

/// The capability of the gap that says a relation was refused.
///
/// Three coverages are three gaps with three capabilities, because they
/// are three facts: a file that could not be read, a reference that could
/// not be tied, and a relation the repository would not take. A presenter
/// that reads one of them as another tells the consumer half the truth.
pub const REJECTED_RELATION_CAPABILITY: &str = "graph.rejected";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnalysisError {
    pub kind: AnalysisErrorKind,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub capability: Option<String>,
}

impl AnalysisError {
    pub fn gap(capability: &str, message: &str) -> Self {
        Self {
            kind: AnalysisErrorKind::Gap,
            message: message.to_string(),
            capability: Some(capability.to_string()),
        }
    }

    pub fn unsupported(message: &str) -> Self {
        Self {
            kind: AnalysisErrorKind::Unsupported,
            message: message.to_string(),
            capability: None,
        }
    }

    pub fn io_failure(message: &str) -> Self {
        Self {
            kind: AnalysisErrorKind::Io,
            message: message.to_string(),
            capability: None,
        }
    }

    pub fn cancelled(message: &str) -> Self {
        Self {
            kind: AnalysisErrorKind::Cancelled,
            message: message.to_string(),
            capability: None,
        }
    }

    pub fn generic(message: &str) -> Self {
        Self {
            kind: AnalysisErrorKind::Generic,
            message: message.to_string(),
            capability: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AnalysisErrorKind {
    Gap,
    Unsupported,
    Io,
    Cancelled,
    Generic,
}

/// Procedencia minima de un AnalysisOutcome. La idea es que el
/// consumer (CLI humano o MCP agent) pueda correlacionar el
/// resultado con la operacion que lo pidio, el workspace sobre
/// el que corrio, y la capability que se intento calcular.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnalysisProvenance {
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub workspace: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub operation: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub capability: Option<String>,
    #[serde(default)]
    pub elapsed_ms: u128,
    /// De donde salio el grafo, cuando la operacion produjo uno.
    ///
    /// `None` en las operaciones que no producen grafo. La distincion no es
    /// cosmetica: un grafo calculado ahora y un grafo calculado antes son la
    /// misma respuesta solo cuando el arbol no cambio, y quien consume es
    /// quien tiene que saber que el producto lo comprobo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph_source: Option<GraphSource>,
    /// What each stage that produced the answer cost, when the
    /// operation measured stages.
    ///
    /// Absent in the operations that do not produce a graph, and in the
    /// routes that measured nothing: an absent measurement is "not
    /// measured", never zero.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase_timings: Option<crate::application::graph_timings::GraphPhaseTimings>,
}

/// De donde salio un grafo.
///
/// Dos respuestas que no son la misma respuesta: la calculada ahora y la
/// servida de antes coinciden solo cuando el arbol no cambio entre las dos.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GraphSource {
    /// El arbol se leyó otra vez.
    Built,
    /// El grafo se sirvió del snapshot durable.
    Cache,
    /// El grafo se sirvió del snapshot durable, y un daemon vivo dijo que
    /// su indice sigue describiendo el arbol.
    ///
    /// El grafo sale del mismo sitio que en `Cache` —el snapshot durable—
    /// pero la comprobacion de frescura no la hizo el producto: la hizo
    /// quien esta mirando el arbol, y por eso no se leyo el contenido de
    /// cada fichero otra vez. Es una palabra distinta porque el consumidor
    /// tiene que saber quien comprobo.
    Daemon,
}

impl GraphSource {
    /// The word this source is published with.
    ///
    /// One owner for the vocabulary: the CLI, the MCP and the SDK publish
    /// the same word for the same source, and a word that means two things
    /// is a lie the consumer cannot see.
    pub fn published_label(self) -> &'static str {
        match self {
            GraphSource::Built => "built",
            GraphSource::Cache => "cache",
            GraphSource::Daemon => "daemon",
        }
    }

    /// The phrase this source is published with, when a surface says
    /// where the graph came from in a sentence.
    pub fn published_message(self) -> &'static str {
        match self {
            GraphSource::Built => "built",
            GraphSource::Cache => "cache (durable snapshot)",
            GraphSource::Daemon => "cache (durable snapshot, vouched by a live daemon)",
        }
    }
}

impl AnalysisProvenance {
    pub fn new(workspace: PathBuf, operation: &str, capability: &str) -> Self {
        Self {
            workspace: Some(workspace),
            operation: Some(operation.to_string()),
            capability: Some(capability.to_string()),
            elapsed_ms: 0,
            graph_source: None,
            phase_timings: None,
        }
    }

    pub fn with_elapsed_ms(mut self, elapsed_ms: u128) -> Self {
        self.elapsed_ms = elapsed_ms;
        self
    }

    /// Dice de donde salio el grafo que esta respuesta publica.
    pub fn with_graph_source(mut self, source: GraphSource) -> Self {
        self.graph_source = Some(source);
        self
    }

    /// Says what each stage that produced the answer cost.
    pub fn with_phase_timings(
        mut self,
        timings: crate::application::graph_timings::GraphPhaseTimings,
    ) -> Self {
        self.phase_timings = Some(timings);
        self
    }
}

/// Trait del contrato comun de ejecucion. UNA trait, UN metodo,
/// tal como pide `odd/tasks/b2-shared-analysis-capability-contracts.md`
/// §Riesgos ("El contrato debe ser UNA funcion/trait, no una
/// indireccion").
///
/// W1 aporta la firma; W2+ la conecta a las operaciones reales.
/// El impl concreto vive en `application::services::analyze` (B2.W2+).
pub trait Analyze: Send + Sync {
    fn execute(&self, basis: &AnalysisBasis, op: AnalysisOp) -> AnalysisOutcome<AnalysisValue>;
}

/// Discriminante de operacion. Replica el vocabulario de
/// `CliCommand` y `Tool` (MCP) sin acoplarse a clap/rmcp: el
/// adapter traduce su propia representacion a `AnalysisOp` y
/// delega en `Analyze::execute`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnalysisOp {
    IndexBuild {
        path: PathBuf,
        strategy: String,
    },
    IndexQuery {
        symbol: String,
        path: PathBuf,
    },
    IndexOutline {
        file: PathBuf,
    },
    IndexSymbolCode {
        file: PathBuf,
        line: u32,
        column: u32,
    },
    GraphFull {
        path: PathBuf,
        rebuild: bool,
    },
    GraphOnDemand {
        symbol: String,
        depth: usize,
    },
    GraphPerFile {
        file: PathBuf,
    },
    GraphHotPaths {
        path: PathBuf,
        limit: usize,
        min_fan_in: usize,
    },
    GraphEntryPoints {
        path: PathBuf,
    },
    GraphLeafFunctions {
        path: PathBuf,
    },
    GraphTracePath {
        from: String,
        to: String,
        max_depth: usize,
    },
    GraphMermaid {
        path: PathBuf,
        format: String,
    },
    GraphHierarchy {
        symbol: String,
        depth: usize,
        direction: String,
    },
    GraphComplexity {
        path: PathBuf,
    },
    GraphImpact {
        symbol: String,
    },
    NavigateHover {
        file: PathBuf,
        line: u32,
        column: u32,
    },
    NavigateDefinition {
        file: PathBuf,
        line: u32,
        column: u32,
    },
    NavigateReferences {
        file: PathBuf,
        line: u32,
        column: u32,
    },
    FindUsages {
        symbol: String,
        scope: Option<PathBuf>,
    },
    /// Captura generica para operaciones que B2.W1 aun no
    /// especializa. La primera WU en cubrirla es B2.W3
    /// (respuestas estructuradas); mientras tanto el
    /// `Analyze` impl puede devolver `Unsupported`.
    Other(String),
}

impl AnalysisOp {
    pub fn operation_id(&self) -> &'static str {
        match self {
            Self::IndexBuild { .. } => "index.build",
            Self::IndexQuery { .. } => "index.query",
            Self::IndexOutline { .. } => "index.outline",
            Self::IndexSymbolCode { .. } => "index.symbol_code",
            Self::GraphFull { .. } => "graph.full",
            Self::GraphOnDemand { .. } => "graph.on_demand",
            Self::GraphPerFile { .. } => "graph.per_file",
            Self::GraphHotPaths { .. } => "graph.hot_paths",
            Self::GraphEntryPoints { .. } => "graph.entry_points",
            Self::GraphLeafFunctions { .. } => "graph.leaf_functions",
            Self::GraphTracePath { .. } => "graph.trace_path",
            Self::GraphMermaid { .. } => "graph.mermaid",
            Self::GraphHierarchy { .. } => "graph.hierarchy",
            Self::GraphComplexity { .. } => "graph.complexity",
            Self::GraphImpact { .. } => "graph.impact",
            Self::NavigateHover { .. } => "navigate.hover",
            Self::NavigateDefinition { .. } => "navigate.definition",
            Self::NavigateReferences { .. } => "navigate.references",
            Self::FindUsages { .. } => "find_usages",
            Self::Other(_) => "other",
        }
    }
}

/// Valor generico que cruza del analysis al adapter. Replica
/// el shape de `IndexResult` y `GraphResult` (ya serializables)
/// pero como enum de primer nivel para que el adapter decida
/// como envolverlo en su representacion nativa (CommandOutput
/// o JSON-RPC).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AnalysisValue {
    Index(IndexValue),
    Graph(GraphValue),
    /// Valor textual estructurado (lo que actualmente sale por
    /// `println!` inline en execute_navigate, execute_doctor,
    /// etc.). B2.W3+ lo migrara a DTOs tipados.
    Text {
        summary: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum IndexValue {
    Build {
        path: PathBuf,
        strategy: String,
        elapsed_ms: u128,
    },
    Query {
        symbol: String,
        path: PathBuf,
        locations: serde_json::Value,
    },
    QueryEmpty {
        symbol: String,
        path: PathBuf,
    },
    Outline {
        file: PathBuf,
        symbols: serde_json::Value,
    },
    SymbolCode {
        file: PathBuf,
        line: u32,
        column: u32,
        code: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GraphValue {
    Full {
        path: PathBuf,
        symbols: usize,
        dependencies: usize,
        elapsed_ms: u128,
        /// The references the build could not tie to a declaration.
        ///
        /// They travel with the value because the consumer asks one question
        /// — "do you know everything?" — and the answer has to say which
        /// references it does not know, in the same place where it says what
        /// it does know.
        pending_references: Vec<crate::domain::value_objects::PendingReference>,
        /// The relations the repository refused.
        ///
        /// A relation that was refused is not a relation of the graph, and
        /// `dependencies` counts the relations the graph holds. Naming the
        /// refusals is what keeps the number and the graph in agreement.
        rejected_relations: Vec<crate::domain::value_objects::RejectedRelation>,
    },
    OnDemand {
        symbol: String,
        depth: usize,
        entries_len: usize,
    },
    PerFile {
        file: PathBuf,
        symbols: usize,
        dependencies: usize,
    },
    HotPaths {
        path: PathBuf,
        entries: serde_json::Value,
    },
    EntryPoints {
        path: PathBuf,
        total: usize,
    },
    LeafFunctions {
        path: PathBuf,
        total: usize,
    },
    TracePathFound {
        from: String,
        to: String,
        hops: serde_json::Value,
    },
    TracePathNotFound {
        from: String,
        to: String,
    },
    Mermaid {
        path: PathBuf,
        diagram: String,
        truncated: bool,
    },
    Hierarchy {
        symbol: String,
        depth: usize,
        total_entries: usize,
    },
    Complexity {
        path: PathBuf,
        metrics: serde_json::Value,
    },
    Impact {
        symbol: String,
        risk_level: String,
        direct_dependents: usize,
        total_impacted_symbols: usize,
    },
}

#[cfg(test)]
mod tests {
    use super::OutcomeState;

    /// The published word of every state, and the wire's own name.
    ///
    /// The word the surfaces publish and the name the serializer writes
    /// are the same promise told twice: a consumer that reads one of
    /// them has to read the same thing. The check below is what keeps
    /// the two from drifting apart.
    #[test]
    fn the_published_word_is_the_word_the_wire_writes() {
        let cases = [
            (OutcomeState::Complete, "complete"),
            (OutcomeState::Partial, "partial"),
            (OutcomeState::Unknown, "unknown"),
            (OutcomeState::Unsupported, "unsupported"),
            (OutcomeState::Failed, "failed"),
        ];
        for (state, expected) in cases {
            assert_eq!(
                state.published_label(),
                expected,
                "the state {state:?} is published with another word"
            );
            let wire = serde_json::to_string(&state).expect("the state serialises");
            assert_eq!(
                wire,
                format!("\"{expected}\""),
                "the wire writes {wire} where the surfaces publish {expected}: \
                 the two are the same promise"
            );
        }
    }
}
