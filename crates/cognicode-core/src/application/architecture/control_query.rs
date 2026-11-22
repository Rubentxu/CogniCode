//! Control Plane read model for executable architecture (CP1.0 WU2/WU3).
//!
//! Answers exactly one product question today:
//!
//! > "What is the architecture state of workspace W at snapshot S?"
//!
//! Design invariants (CP0 carry-forward):
//!
//! * **Read-only, authority-free, stateless.** Nothing here admits a
//!   constraint, mints a permit, or persists anything.
//! * **Projects existing truth** — [`crate::application::architecture`]
//!   surfaces — it never re-implements the evaluator.
//! * **Fail-closed semantics**: `unknown != clean`, `incomplete !=
//!   compliant`, and `zero violations != success` unless the evaluation
//!   actually completed ([`EvaluationStatus`]).
//! * DTOs carry **references** (ids, paths, grounding facts), never
//!   copies of canonical truth.

use crate::application::architecture::ArchitectureRegistry;
use crate::application::architecture::evaluator::{ArchitectureSource, SourceFile};
use crate::domain::architecture::{ArchitectureConstraint, ArchitectureConstraintKind};
use sha2::{Digest, Sha256};

/// Overall status of a read projection. The discriminator that keeps
/// the semantics fail-closed.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum EvaluationStatus {
    /// The evaluation ran to completion over the supplied source.
    /// Only then does `violations: []` mean "no violations found".
    Evaluated,
    /// A required canonical input was unavailable (no admitted
    /// constraints, empty source) or an evaluation errored.
    /// `violations` is meaningless here.
    Incomplete,
}

/// A projected constraint reference. Identity + summary only.
#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct ConstraintRef {
    pub id: String,
    pub kind: String,
    pub adr_ref: Option<String>,
}

/// A projected violation. References and coordinates only — the
/// canonical record stays in the domain/evidence kernel.
#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct ViolationRef {
    /// Deterministic violation id (display form).
    pub id: String,
    /// The constraint that fired.
    pub constraint_id: String,
    /// Source coordinates.
    pub file_path: String,
    pub line: u32,
    /// The dependency path that triggered the rule.
    pub dependency_path: String,
    /// Grounding fact id, when the violation is grounded. `None`
    /// means the violation is explanatory-only and cannot gate.
    #[serde(rename = "grounding_fact_id", skip_serializing_if = "Option::is_none")]
    pub grounding_fact: Option<String>,
}

/// The Control Plane read projection for one workspace architecture
/// query. Emitted by [`ControlQueryService::query_architecture`].
#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct ArchitectureReadModel {
    /// Workspace reference (identity only; the caller already owns it).
    pub workspace_ref: String,
    /// Human-readable snapshot/analysis identity, if the caller has one.
    pub snapshot_ref: Option<String>,
    /// Fail-closed discriminator. See [`EvaluationStatus`].
    pub status: EvaluationStatus,
    /// Constraints that took part in the evaluation (admitted only).
    pub constraints: Vec<ConstraintRef>,
    /// Violations found. Empty ONLY when `status == Evaluated`.
    pub violations: Vec<ViolationRef>,
    /// Number of `use` statements actually examined.
    pub statements_examined: u64,
    /// Constraints that could not be evaluated (parse errors etc.).
    /// Non-empty implies `status == Incomplete`.
    pub unevaluated_constraints: Vec<String>,
}

/// Canonical kind name for a constraint kind (projected, not derived at runtime).
fn kind_name(kind: &ArchitectureConstraintKind) -> String {
    match kind {
        ArchitectureConstraintKind::LayerDependency(_) => "layer_dependency".into(),
        ArchitectureConstraintKind::ForbiddenDependency(_) => "forbidden_dependency".into(),
        ArchitectureConstraintKind::NamespaceBoundary(_) => "namespace_boundary".into(),
    }
}

/// Read-only, authority-free Control Plane query boundary (CP1.0 WU3).
///
/// HTTP handlers must go through this boundary, never directly to a
/// canonical store. The service is stateless: it composes a registry
/// (admission set + evaluator) with the source supplied per query.
#[derive(Debug)]
pub struct ControlQueryService {
    registry: ArchitectureRegistry,
}

impl ControlQueryService {
    /// Compose over the registry wired by the host. The registry owns
    /// the admission set; this service never mutates it. There is no
    /// `Default`: an empty registry would silently read as
    /// `Incomplete`, so hosts must wire it explicitly.
    pub fn new(registry: ArchitectureRegistry) -> Self {
        Self { registry }
    }

    /// Borrow the underlying registry (for hosts that need to wire
    /// admission receipts). Read-only escape hatch.
    pub fn registry(&self) -> &ArchitectureRegistry {
        &self.registry
    }

    /// Answer: "What is the architecture state of workspace W at
    /// snapshot S?"
    ///
    /// * Evaluates every **admitted** constraint against `source`.
    /// * A parse failure in any constraint demotes the whole projection
    ///   to [`EvaluationStatus::Incomplete`] while keeping the partial
    ///   results visible (never a silent `[]`).
    /// * No admitted constraints => [`EvaluationStatus::Incomplete`]
    ///   with empty `constraints` — NOT a clean verdict.
    pub fn query_architecture(
        &self,
        workspace_ref: &str,
        snapshot_ref: Option<&str>,
        source: &ArchitectureSource,
    ) -> ArchitectureReadModel {
        let admitted: Vec<ArchitectureConstraint> = self.registry.admission.admitted().to_vec();
        if admitted.is_empty() {
            return ArchitectureReadModel {
                workspace_ref: workspace_ref.to_string(),
                snapshot_ref: snapshot_ref.map(str::to_string),
                status: EvaluationStatus::Incomplete,
                constraints: Vec::new(),
                violations: Vec::new(),
                statements_examined: 0,
                unevaluated_constraints: Vec::new(),
            };
        }

        let mut constraints = Vec::with_capacity(admitted.len());
        let mut violations = Vec::new();
        let mut unevaluated = Vec::new();
        let mut statements_examined = 0u64;

        for constraint in &admitted {
            constraints.push(ConstraintRef {
                id: constraint.id.as_str().to_string(),
                kind: kind_name(&constraint.kind),
                adr_ref: constraint.adr_ref.clone(),
            });
            match self.registry.evaluate(constraint, source) {
                Ok(report) => {
                    statements_examined += report.statements_examined as u64;
                    for v in report.violations {
                        violations.push(ViolationRef {
                            id: v.id.to_string(),
                            constraint_id: v.constraint_id.as_str().to_string(),
                            file_path: v.file_path,
                            line: v.line,
                            dependency_path: v.dependency_path,
                            grounding_fact: v.grounding.as_ref().map(|g| g.fact.to_string()),
                        });
                    }
                }
                Err(_) => {
                    unevaluated.push(constraint.id.as_str().to_string());
                }
            }
        }

        let status = if unevaluated.is_empty() {
            EvaluationStatus::Evaluated
        } else {
            EvaluationStatus::Incomplete
        };

        ArchitectureReadModel {
            workspace_ref: workspace_ref.to_string(),
            snapshot_ref: snapshot_ref.map(str::to_string),
            status,
            constraints,
            violations,
            statements_examined,
            unevaluated_constraints: unevaluated,
        }
    }
}

/// Convenience constructor mirroring the evaluator input shape.
pub fn source_from_files(files: Vec<(String, Option<String>, String)>) -> ArchitectureSource {
    ArchitectureSource {
        files: files
            .into_iter()
            .map(|(file_path, module_path, source)| SourceFile {
                file_path,
                module_path,
                source,
            })
            .collect(),
    }
}

/// Build a `ControlQueryService` pre-loaded with the **canonical
/// CogniCode architecture constraints** (`architecture.domain_no_infrastructure`,
/// `architecture.domain_no_application`,
/// `architecture.evidence_kernel_no_presentation`).
///
/// This is the wiring helper for the first consumer of this boundary:
/// it turns the previously-empty production registry into a real one with
/// the canonical constraints admitted by a promoted admitter.
///
/// ## Why this lives here
///
/// * The constraints themselves live in [`mod@crate::application::architecture::canonical_constraints`]
///   as a single source of truth (shared with the self-hosting E2E
///   test).
/// * The admission flow lives in
///   [`ArchitectureAdmissionService`](super::admission::ArchitectureAdmissionService).
/// * The wiring step that combines them — which the **production
///   binary** (not just the test fixture) needs to call at startup —
///   lives next to the `ControlQueryService` constructor because
///   that's the only thing that consumes the registry.
///
/// ## Failure mode
///
/// If a candidate is rejected (e.g. someone removed the `expect` from
/// the static id parsing in `canonical_constraints`), this function
/// panics. That is intentional: a deployment that boots without the
/// canonical rule set must crash loudly, not silently serve an empty
/// registry that returns `status: "incomplete"` for every query. The
/// fail-closed contract is the load-bearing property — see
/// `crates/cognicode-explorer/src/api.rs::control_plane_architecture`.
pub fn wire_canonical_control_query() -> ControlQueryService {
    use crate::application::architecture::admission::ArchitectureAdmissionService;
    use crate::application::architecture::{
        SystemArchitectureClock, canonical_constraints, canonical_promoted_admitter,
    };

    let mut admission = ArchitectureAdmissionService::new();
    let admitter = canonical_promoted_admitter();
    let clock = SystemArchitectureClock;
    for candidate in canonical_constraints() {
        let outcome = admission.admit(candidate, &admitter, &clock);
        outcome
            .result
            .expect("canonical constraint admission must succeed");
    }
    let registry = ArchitectureRegistry::new()
        .with_admission(admission)
        .with_temporary_exceptions(crate::application::architecture::cr06_allowlist::exceptions());
    ControlQueryService::new(registry)
}

/// Build an [`ArchitectureSource`] by scanning the Rust source files of
/// a workspace source root. `module_path` is derived from the path
/// relative to the root (`src/domain/service.rs` -> `domain::service`),
/// which is what `LayerId::from_module_path` resolves against. Files
/// that cannot be read are skipped; the query fail-closed status
/// handles reduced coverage.
#[deprecated(
    since = "0.102.1",
    note = "usa read_from_source_root: la identidad de lo que se leyó viaja con la lectura"
)]
pub fn source_from_source_root(root: &std::path::Path) -> ArchitectureSource {
    read_from_source_root(root).source
}

/// Una lectura de fuentes: lo que el recorrido recogió y la identidad de
/// lo que recogió.
///
/// Las dos cosas salen de la misma pasada, así que la identidad no puede
/// describir un conjunto de ficheros distinto del que se va a examinar.
pub struct SourceRead {
    /// Las fuentes que el recorrido recogió. El evaluador examina
    /// exactamente estas.
    pub source: ArchitectureSource,
    /// La identidad de esas fuentes.
    pub basis: SourceBasis,
    /// Lo que el recorrido alcanzó y no pudo leer, ordenado por ruta. Una
    /// lectura con huecos es parcial: la identidad cubre lo leído y no dice
    /// nada de esto.
    pub unreadable: Vec<UnreadableSource>,
}

/// Un fichero o un directorio que el recorrido alcanzó y no pudo leer.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct UnreadableSource {
    /// La ruta relativa a la raíz leída, con `/` como separador (`.` es la
    /// propia raíz).
    pub path: String,
    /// El motivo que dio el sistema operativo.
    pub reason: String,
}

impl UnreadableSource {
    fn new(root: &std::path::Path, path: &std::path::Path, error: &std::io::Error) -> Self {
        let relative = relative_to(root, path);
        Self {
            path: if relative.is_empty() {
                ".".to_string()
            } else {
                relative
            },
            reason: error.to_string(),
        }
    }
}

/// El estado de la identidad de una lectura.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceBasisStatus {
    /// La lectura recogió ficheros: hay identidad.
    Computed,
    /// La lectura no recogió ningún fichero: no hay identidad.
    Empty,
}

/// La identidad de lo que una lectura leyó.
///
/// Cubre exactamente los ficheros que el recorrido recogió —ni uno más
/// ni uno menos—, así que es identidad por construcción: quien la
/// compara sabe qué fuentes sostienen el veredicto, y un fichero que
/// cambia después de la lectura cambia la identidad.
///
/// La identidad se calcula sobre la ruta **relativa a la raíz leída**, no
/// sobre la ruta absoluta: el mismo código tiene la misma identidad donde
/// esté el árbol. Sin esa propiedad, un consumidor en otra máquina no
/// podría preguntar «¿esto es el análisis del código que hay aquí?».
///
/// Sin ficheros leídos no hay identidad que publicar: el resumen del
/// conjunto vacío se parecería a «no hay nada» y a «no lo sé», y son
/// hechos distintos.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SourceBasis {
    /// Cuántos ficheros de fuentes leyó el recorrido.
    pub files: u64,
    /// La identidad del contenido leído: forma canónica —rutas relativas
    /// ordenadas, longitud prefijada— resumida con SHA-256 y truncada a
    /// 128 bits. Ausente cuando no se leyó nada.
    pub digest: Option<String>,
    /// Si hay identidad, y por qué no la hay cuando no la hay.
    pub status: SourceBasisStatus,
    /// El motivo de la ausencia, cuando la ausencia es el estado.
    pub reason: Option<&'static str>,
}

/// Lee el árbol de fuentes de una raíz y calcula, en la misma pasada, la
/// identidad de lo que leyó.
///
/// El `module_path` de cada fichero sale de su ruta relativa a la raíz
/// (`src/domain/service.rs` -> `domain::service`), que es lo que
/// `LayerId::from_module_path` resuelve. Un fichero o un directorio que no
/// se puede leer no entra en la lectura y **se publica** en `unreadable`: la
/// lectura no es completa y lo dice.
///
/// La identidad se calcula sobre el mismo conjunto que el evaluador va a
/// examinar y sobre la ruta **relativa** de cada fichero, de modo que el
/// mismo código tiene la misma identidad donde esté el árbol.
///
/// Es superficie publicada: el endpoint del plano de control del repositorio
/// `cognicode-explorer` la llama, así que retirarla o cambiar su forma exige
/// una deprecación explícita y la actualización de ese consumidor primero.
pub fn read_from_source_root(root: &std::path::Path) -> SourceRead {
    let mut files: Vec<SourceFile> = Vec::new();
    // La identidad ordena por ruta relativa, así que se guarda en qué
    // orden cae cada fichero en vez de copiar su contenido: el contenido
    // ya está en `files` y no hace falta tenerlo dos veces.
    let mut order: Vec<(String, usize)> = Vec::new();
    let mut unreadable: Vec<UnreadableSource> = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) => {
                unreadable.push(UnreadableSource::new(root, &dir, &error));
                continue;
            }
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if path
                    .file_name()
                    .is_some_and(|n| n == "target" || n == "node_modules")
                {
                    continue;
                }
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let source = match std::fs::read_to_string(&path) {
                    Ok(source) => source,
                    Err(error) => {
                        unreadable.push(UnreadableSource::new(root, &path, &error));
                        continue;
                    }
                };
                let rel = path.strip_prefix(root).unwrap_or(&path).with_extension("");
                let segments: Vec<String> = rel
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy().to_string())
                    .filter(|seg| seg != "mod" && seg != "lib" && seg != "main" && seg != "src")
                    .collect();
                order.push((relative_to(root, &path), files.len()));
                files.push(SourceFile {
                    file_path: path.display().to_string(),
                    module_path: (!segments.is_empty()).then(|| segments.join("::")),
                    source,
                });
            }
        }
    }
    // El recorrido sigue el sistema de ficheros, que no garantiza un
    // orden. Sin ordenar, el mismo código daría identidades distintas.
    order.sort_unstable();
    unreadable.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    let basis = source_basis_of(&files, &order);
    SourceRead {
        source: ArchitectureSource { files },
        basis,
        unreadable,
    }
}

/// La ruta de un fichero relativa a la raíz leída, con `/` como
/// separador para que la misma forma valga en cualquier sistema.
fn relative_to(root: &std::path::Path, path: &std::path::Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect::<Vec<_>>()
        .join("/")
}

/// La identidad de un conjunto de fuentes ya ordenadas por su ruta
/// relativa.
///
/// `order` empareja cada ruta relativa con el índice del fichero dentro
/// de `files`; viene ordenado porque el orden es parte de la forma
/// canónica, no un detalle de la implementación.
fn source_basis_of(files: &[SourceFile], order: &[(String, usize)]) -> SourceBasis {
    if files.is_empty() {
        return SourceBasis {
            files: 0,
            digest: None,
            status: SourceBasisStatus::Empty,
            reason: Some("la lectura no recogió ningún fichero de fuentes"),
        };
    }

    let mut hasher = Sha256::new();
    for (relative, index) in order {
        let content = &files[*index].source;
        hasher.update((relative.len() as u64).to_le_bytes());
        hasher.update(relative.as_bytes());
        hasher.update((content.len() as u64).to_le_bytes());
        hasher.update(content.as_bytes());
    }
    let bytes = hasher.finalize();
    let digest = bytes[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<_>>()
        .join("");
    SourceBasis {
        files: files.len() as u64,
        digest: Some(format!("sha256:{digest}")),
        status: SourceBasisStatus::Computed,
        reason: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::architecture::SystemArchitectureClock;
    use crate::application::architecture::admission::ArchitectureAdmissionService;
    use crate::domain::architecture::{
        Admitter, AdmitterRole, ArchitectureConstraintId, ConstraintCandidate, LayerDependencyRule,
        LayerId, RuleScope,
    };

    fn promoted_admitter() -> Admitter {
        Admitter {
            id: "cp-test@human".into(),
            role: AdmitterRole::HumanPromoter,
        }
    }

    fn layer_candidate(id: &str) -> ConstraintCandidate {
        ConstraintCandidate {
            id: ArchitectureConstraintId::new(id).unwrap(),
            kind: ArchitectureConstraintKind::LayerDependency(LayerDependencyRule {
                from_layer: LayerId::Domain,
                forbidden_targets: vec![LayerId::Infrastructure],
                scope: RuleScope::All,
                rationale: "domain must not reach infrastructure".into(),
            }),
            adr_ref: None,
            proposed_by: "cp1-test".into(),
        }
    }

    fn service_with(candidate: ConstraintCandidate) -> ControlQueryService {
        let mut admission = ArchitectureAdmissionService::new();
        let clock = SystemArchitectureClock;
        let outcome = admission.admit(candidate, &promoted_admitter(), &clock);
        assert!(outcome.result.is_ok(), "admission must succeed in fixture");
        let registry = ArchitectureRegistry::new().with_admission(admission);
        ControlQueryService::new(registry)
    }

    fn source_with(use_line: &str) -> ArchitectureSource {
        source_from_files(vec![(
            "src/domain/service.rs".into(),
            // module_path must resolve via LayerId::from_module_path ("domain::...")
            Some("domain::service".into()),
            use_line.to_string(),
        )])
    }

    fn empty_source() -> ArchitectureSource {
        source_from_files(vec![(
            "src/domain/empty.rs".into(),
            Some("domain::empty".into()),
            String::new(),
        )])
    }

    #[test]
    fn no_admitted_constraints_is_incomplete_not_clean() {
        // Fail-closed: an empty admission set must never read as
        // "zero violations => compliant".
        let svc = ControlQueryService::new(ArchitectureRegistry::new());
        let model = svc.query_architecture("ws-1", Some("snap-1"), &source_with("use std::io;"));
        assert_eq!(model.status, EvaluationStatus::Incomplete);
        assert!(model.constraints.is_empty());
        assert!(model.violations.is_empty());
    }

    #[test]
    fn admitted_and_clean_source_evaluates_with_zero_violations() {
        // An admitted constraint over a clean source evaluates with no violations.
        let svc = service_with(layer_candidate("architecture.cp.domain_no_infra"));
        let model = svc.query_architecture("ws-1", None, &source_with("use std::collections;"));
        assert_eq!(model.status, EvaluationStatus::Evaluated);
        assert_eq!(model.constraints.len(), 1);
        assert_eq!(model.constraints[0].id, "architecture.cp.domain_no_infra");
        assert!(model.violations.is_empty());
        assert!(model.unevaluated_constraints.is_empty());
        assert_eq!(model.statements_examined, 1);
    }

    #[test]
    fn violation_is_projected_with_reference_not_truth() {
        // A real violation is projected as a reference with its coordinates.
        let svc = service_with(layer_candidate("architecture.cp.domain_no_infra"));
        let model = svc.query_architecture(
            "ws-1",
            None,
            &source_with("use crate::infrastructure::db::Pool;"),
        );
        assert_eq!(model.status, EvaluationStatus::Evaluated);
        assert_eq!(model.violations.len(), 1);
        let v = &model.violations[0];
        assert_eq!(v.constraint_id, "architecture.cp.domain_no_infra");
        assert_eq!(v.file_path, "src/domain/service.rs");
        assert!(v.line >= 1);
        assert!(v.dependency_path.contains("infrastructure"));
        // Ungrounded violation: no grounding fact => cannot gate.
        assert!(v.grounding_fact.is_none());
    }

    #[test]
    fn parse_failure_is_incomplete_even_with_partial_violations() {
        // An evaluator error on any constraint leaves the read incomplete,
        // never clean.
        let svc = service_with(layer_candidate("architecture.cp.bad_id_surface"));
        let model = svc.query_architecture("ws-1", None, &empty_source());
        assert_eq!(model.status, EvaluationStatus::Incomplete);
        assert_eq!(model.unevaluated_constraints.len(), 1);
    }

    #[test]
    fn service_is_read_only_no_admission_leak() {
        // The query boundary exposes no way to admit. Runtime pin: a query
        // must not change the admission set.
        let svc = service_with(layer_candidate("architecture.cp.readonly"));
        let before = svc.registry().admission.admitted().len();
        let _ = svc.query_architecture("ws", None, &source_with("use std::fmt;"));
        let after = svc.registry().admission.admitted().len();
        assert_eq!(before, after);
    }

    /// Un árbol con el mismo código, en dos sitios distintos.
    fn same_code_in_two_places() -> (tempfile::TempDir, tempfile::TempDir) {
        let a = tempfile::TempDir::new().expect("tempdir");
        let b = tempfile::TempDir::new().expect("tempdir");
        for root in [&a, &b] {
            let dir = root.path().join("src/domain");
            std::fs::create_dir_all(&dir).expect("mkdir");
            std::fs::write(dir.join("service.rs"), "use std::io;\npub struct T;\n").expect("write");
        }
        (a, b)
    }

    #[test]
    fn la_identidad_no_depende_de_donde_vive_el_arbol() {
        // Un consumidor que compara el código que hay ahora con el que
        // el producto miró la última vez necesita que el mismo código
        // tenga la misma identidad donde esté el árbol: si la identidad
        // dependiera de la ruta absoluta, dos máquinas compararían dos
        // identidades distintas para el mismo código, y la comparación
        // no compararía nada.
        let (a, b) = same_code_in_two_places();

        let read_a = read_from_source_root(a.path());
        let read_b = read_from_source_root(b.path());

        assert_eq!(
            read_a.basis.status,
            SourceBasisStatus::Computed,
            "basis a: {:?}",
            read_a.basis
        );
        assert_eq!(
            read_b.basis.status,
            SourceBasisStatus::Computed,
            "basis b: {:?}",
            read_b.basis
        );
        assert_eq!(read_a.basis.files, 1, "el árbol de prueba trae un fichero");
        assert_eq!(
            read_a.basis.digest, read_b.basis.digest,
            "el mismo código tiene que tener la misma identidad donde esté el árbol"
        );
    }
}
