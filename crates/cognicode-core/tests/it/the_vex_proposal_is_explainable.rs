//! CGH-107 — la propuesta VEX es explicable.
//!
//! La propuesta dice hasta dónde se pudo establecer el alcance del código
//! vulnerable de un paquete, y lo dice con la ruta que lo demuestra, con la
//! cobertura que la sostiene y con los huecos que no pudo tapar. Este test
//! es el que distingue los tres estados del alcance sobre **el mismo
//! fixture**, y el que comprueba que ninguna ausencia de camino se lee
//! como una factura limpia:
//!
//! | paquete | qué es | alcance | estado |
//! |---|---|---|---|
//! | `vuln-lib` | el código vulnerable está en el árbol y el runtime lo llama | `reachable` | `affected` |
//! | `unused-lib` | el código vulnerable está en el árbol y nadie lo llama | `no_path_with_coverage` | `under_investigation` |
//! | `helper-lib` | sólo es una dependencia de desarrollo | `no_path_with_coverage` | `under_investigation` |
//! | `external-lib` | su código no está en el árbol | `unknown` | `under_investigation` |
//!
//! Y el mismo fixture con un hueco en la búsqueda —un fichero que la
//! lectura no pudo abrir— cambia el estado del paquete que no tenía camino:
//! la cobertura incompleta lo devuelve a `unknown`.

use std::collections::BTreeMap;

use cognicode_core::application::advisory_correlation::FeedSupply;
use cognicode_core::application::dependency_inventory::InventoryLimits;
use cognicode_core::application::vex::{
    GraphCoverage, PendingCall, VexAnswer, VexAuthorization, VexQuery, answer as propose,
};
use cognicode_core::domain::advisory_matching::FeedLimits;
use cognicode_core::domain::aggregates::{CallGraph, Symbol, SymbolId};
use cognicode_core::domain::scm::{
    ContentDigest, InventoryEntry, PathKey, ProviderCapabilities, RevisionHandle, RevisionReader,
    ScmError, SourceInventory, SourceRef, SourceRevision,
};
use cognicode_core::domain::value_objects::dependency_type::DependencyType;
use cognicode_core::domain::value_objects::location::Location;
use cognicode_core::domain::value_objects::symbol_kind::SymbolKind;
use cognicode_core::domain::vex::{CitationKind, Reachability, ReachabilityGap, VexStatus};
use cognicode_core::infrastructure::graph::project_call_graph;
use cognicode_core::refactor::apply::AuthorizationToken;

/// El manifiesto del fixture: dos dependencias del runtime y una de
/// desarrollo.
const MANIFEST: &str = "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\nvuln-lib = \"1.0.0\"\nunused-lib = \"2.0.0\"\nexternal-lib = \"4.0.0\"\n\n[dev-dependencies]\nhelper-lib = \"3.0.0\"\n";

/// El lockfile del fixture: los cuatro paquetes resueltos, todos de
/// crates.io, con su checksum.
fn lock() -> String {
    let package = |name: &str, version: &str| {
        format!(
            "[[package]]\nname = \"{name}\"\nversion = \"{version}\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum = \"{}\"\n",
            "a".repeat(64)
        )
    };
    format!(
        "version = 3\n\n[[package]]\nname = \"app\"\nversion = \"0.1.0\"\ndependencies = [\"external-lib\", \"helper-lib\", \"unused-lib\", \"vuln-lib\"]\n\n{}{}{}{}",
        package("vuln-lib", "1.0.0"),
        package("unused-lib", "2.0.0"),
        package("helper-lib", "3.0.0"),
        package("external-lib", "4.0.0"),
    )
}

/// El feed del fixture: un aviso por paquete, cada uno con la versión
/// bloqueada dentro de su rango.
fn feed() -> String {
    let record = |id: &str, name: &str, version: &str, fixed: &str| {
        format!(
            "{{\"id\":\"{id}\",\"modified\":\"2099-01-10T00:00:00Z\",\"affected\":[{{\"package\":{{\"ecosystem\":\"crates.io\",\"name\":\"{name}\"}},\"ranges\":[{{\"type\":\"SEMVER\",\"events\":[{{\"introduced\":\"{version}\"}},{{\"fixed\":\"{fixed}\"}}]}}]}}]}}"
        )
    };
    format!(
        "[{},{},{},{}]",
        record("RUSTSEC-2099-0001", "vuln-lib", "1.0.0", "1.0.1"),
        record("RUSTSEC-2099-0002", "unused-lib", "2.0.0", "2.0.1"),
        record("RUSTSEC-2099-0003", "helper-lib", "3.0.0", "3.0.1"),
        record("RUSTSEC-2099-0004", "external-lib", "4.0.0", "4.0.1"),
    )
}

/// 2099-01-10T00:00:00Z, el `modified` de los registros del feed.
const PUBLISHED: i64 = 4071686400;

/// El lector de la revisión del fixture: los bytes del manifiesto y del
/// lockfile, y nada más.
struct Fixture {
    files: BTreeMap<String, Vec<u8>>,
}

impl Fixture {
    fn new() -> Self {
        Self {
            files: BTreeMap::from([
                ("Cargo.toml".to_string(), MANIFEST.as_bytes().to_vec()),
                ("Cargo.lock".to_string(), lock().into_bytes()),
            ]),
        }
    }

    /// La misma revisión con otro lockfile: el factor **lock** del stale.
    fn with_lock_version(&self, version: &str) -> Self {
        let mut other = Fixture::new();
        other.files.insert(
            "Cargo.lock".to_string(),
            lock().replace("2.0.0", version).into_bytes(),
        );
        other
    }

    /// La misma revisión con otro manifiesto: el factor **code** del stale.
    fn with_other_manifest(&self) -> Self {
        let mut other = Fixture::new();
        other.files.insert(
            "Cargo.toml".to_string(),
            MANIFEST
                .replace("unused-lib = \"2.0.0\"\n", "")
                .into_bytes(),
        );
        other
    }
}

impl RevisionReader for Fixture {
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::NONE
    }

    fn resolve(&self, source: &SourceRef, reference: &str) -> Result<SourceRevision, ScmError> {
        let handle = RevisionHandle::new(&format!("rev-{reference}")).expect("handle");
        let entries: Vec<InventoryEntry> = self
            .files
            .iter()
            .map(|(path, bytes)| InventoryEntry {
                path: PathKey::new(path).expect("path"),
                content: ContentDigest::from_bytes(bytes),
            })
            .collect();
        let inventory = SourceInventory::new(&handle, entries).expect("inventory");
        Ok(SourceRevision::new(
            source.clone(),
            handle,
            inventory.content_digest(),
        ))
    }

    fn inventory(&self, revision: &SourceRevision) -> Result<SourceInventory, ScmError> {
        let entries: Vec<InventoryEntry> = self
            .files
            .iter()
            .map(|(path, bytes)| InventoryEntry {
                path: PathKey::new(path).expect("path"),
                content: ContentDigest::from_bytes(bytes),
            })
            .collect();
        SourceInventory::new(revision.handle(), entries)
    }

    fn content(&self, _revision: &SourceRevision, path: &PathKey) -> Result<Vec<u8>, ScmError> {
        self.files
            .get(path.as_str())
            .cloned()
            .ok_or_else(|| ScmError::ContentUnavailable {
                path: path.as_str().into(),
            })
    }
}

/// El grafo del fixture: el runtime llama al código vulnerable y el código
/// de `unused-lib` no lo llama nadie.
fn graph() -> CallGraph {
    let mut graph = CallGraph::new();
    let main: SymbolId = graph.add_symbol(Symbol::new(
        "main",
        SymbolKind::Function,
        Location::new("app/src/main.rs", 10, 1),
    ));
    let parse: SymbolId = graph.add_symbol(Symbol::new(
        "parse",
        SymbolKind::Function,
        Location::new("vendor/vuln-lib/src/lib.rs", 5, 1),
    ));
    let helper: SymbolId = graph.add_symbol(Symbol::new(
        "helper",
        SymbolKind::Function,
        Location::new("vendor/unused-lib/src/lib.rs", 5, 1),
    ));
    graph
        .add_dependency(&main, &parse, DependencyType::Calls)
        .expect("the runtime calls the vulnerable code");
    let _ = helper;
    graph
}

/// La fuente del fixture.
fn source() -> SourceRef {
    SourceRef::new("memory", "repo").expect("source")
}

/// La consulta del fixture.
fn query() -> VexQuery {
    VexQuery {
        revision: "head".to_string(),
        path: None,
        feed: FeedSupply::Bytes {
            origin: "feed.json".to_string(),
            bytes: feed().into_bytes(),
        },
        expected_digest: None,
        max_age_days: None,
        now_unix: PUBLISHED,
        authorization: None,
        justification: None,
        artifact: None,
    }
}

/// La consulta con el feed cambiado: el factor **advisory** del stale.
fn query_with_other_feed() -> VexQuery {
    let mut query = query();
    query.feed = FeedSupply::Bytes {
        origin: "feed.json".to_string(),
        bytes: feed()
            .replace("2099-01-10T00:00:00Z", "2099-01-11T00:00:00Z")
            .into_bytes(),
    };
    query
}

/// La propuesta de un paquete.
fn proposal_of<'a>(
    answer: &'a VexAnswer,
    package: &str,
) -> &'a cognicode_core::domain::vex::VexProposal {
    answer
        .proposal_for(package)
        .unwrap_or_else(|| panic!("{package} has a proposal"))
}

#[test]
fn the_three_states_of_the_reach_are_told_apart_on_the_same_fixture() {
    let projection = project_call_graph(&graph());
    let answer = propose(
        &Fixture::new(),
        &source(),
        &query(),
        &InventoryLimits::default(),
        &FeedLimits::default(),
        projection.as_ref(),
        &GraphCoverage::default(),
        &cognicode_core::infrastructure::ingest::source_extraction::TreeSitterSourceExtraction,
    )
    .expect("the proposals of the fixture");

    // El paquete cuyo código está en el árbol y al que el runtime llama.
    let vulnerable = proposal_of(&answer, "vuln-lib");
    assert_eq!(vulnerable.reachability, Reachability::Reachable);
    assert_eq!(vulnerable.status, VexStatus::Affected);

    // El paquete cuyo código está en el árbol y al que nadie llama: la
    // búsqueda se completó y se publica su cobertura.
    let unused = proposal_of(&answer, "unused-lib");
    assert_eq!(unused.reachability, Reachability::NoPathWithCoverage);
    assert_eq!(unused.status, VexStatus::UnderInvestigation);
    assert!(unused.coverage.complete);
    assert!(unused.coverage.bounded);

    // El paquete que sólo es una dependencia de desarrollo: no es del
    // runtime, y la cobertura lo dice en vez de fingir que se analysó.
    let helper = proposal_of(&answer, "helper-lib");
    assert_eq!(helper.reachability, Reachability::NoPathWithCoverage);
    assert_eq!(helper.status, VexStatus::UnderInvestigation);
    assert!(
        helper
            .coverage
            .gaps
            .contains(&ReachabilityGap::TestOnlyDependency)
    );

    // El paquete cuyo código no está en el árbol: no se pudo completar la
    // búsqueda, así que el alcance es desconocido — nunca ausente.
    let external = proposal_of(&answer, "external-lib");
    assert_eq!(external.reachability, Reachability::Unknown);
    assert_eq!(external.status, VexStatus::UnderInvestigation);
    assert!(
        external
            .coverage
            .gaps
            .contains(&ReachabilityGap::ExternalDependencyNotObserved)
    );
}

#[test]
fn a_hole_in_the_search_turns_a_negative_into_an_unknown() {
    let projection = project_call_graph(&graph());
    let coverage = GraphCoverage {
        skipped_files: vec!["vendor/unused-lib/src/lib.rs".to_string()],
        pending_calls: Vec::new(),
        rejected_relations: Vec::new(),
    };
    let answer = propose(
        &Fixture::new(),
        &source(),
        &query(),
        &InventoryLimits::default(),
        &FeedLimits::default(),
        projection.as_ref(),
        &coverage,
        &cognicode_core::infrastructure::ingest::source_extraction::TreeSitterSourceExtraction,
    )
    .expect("the proposals of the fixture");

    // La búsqueda con un hueco deja de estar completa: el paquete que no
    // tenía camino pasa a desconocido.
    let unused = proposal_of(&answer, "unused-lib");
    assert_eq!(unused.reachability, Reachability::Unknown);
    assert!(!unused.coverage.complete);
    assert!(unused.coverage.gaps.contains(&ReachabilityGap::FileSkipped));

    // Y lo que tenía camino lo sigue teniendo: un hueco no puede volver
    // falso un camino que se encontró.
    let vulnerable = proposal_of(&answer, "vuln-lib");
    assert_eq!(vulnerable.reachability, Reachability::Reachable);
}

#[test]
fn a_call_the_graph_could_not_tie_to_a_declaration_is_a_hole_in_the_search() {
    let projection = project_call_graph(&graph());
    let coverage = GraphCoverage {
        skipped_files: Vec::new(),
        pending_calls: vec![PendingCall {
            origin_file: "app/src/main.rs".to_string(),
            origin_line: 12,
            target: "unused_lib::helper".to_string(),
        }],
        rejected_relations: Vec::new(),
    };
    let answer = propose(
        &Fixture::new(),
        &source(),
        &query(),
        &InventoryLimits::default(),
        &FeedLimits::default(),
        projection.as_ref(),
        &coverage,
        &cognicode_core::infrastructure::ingest::source_extraction::TreeSitterSourceExtraction,
    )
    .expect("the proposals of the fixture");

    let unused = proposal_of(&answer, "unused-lib");
    assert_eq!(unused.reachability, Reachability::Unknown);
    assert!(
        unused
            .coverage
            .gaps
            .contains(&ReachabilityGap::ReferenceWithoutDeclaration)
    );
}

#[test]
fn the_path_links_the_package_the_api_the_version_the_target_the_snapshot_and_the_evidence() {
    let projection = project_call_graph(&graph());
    let answer = propose(
        &Fixture::new(),
        &source(),
        &query(),
        &InventoryLimits::default(),
        &FeedLimits::default(),
        projection.as_ref(),
        &GraphCoverage::default(),
        &cognicode_core::infrastructure::ingest::source_extraction::TreeSitterSourceExtraction,
    )
    .expect("the proposals of the fixture");

    let proposal = proposal_of(&answer, "vuln-lib");

    // La identidad del paquete y su versión.
    assert_eq!(proposal.package.id, "vuln-lib@1.0.0");
    assert_eq!(proposal.package.name, "vuln-lib");
    assert_eq!(proposal.package.version, "1.0.0");
    assert_eq!(
        proposal.package.purl.as_deref(),
        Some("pkg:cargo/vuln-lib@1.0.0")
    );

    // La identidad de la API: el símbolo del grafo, con su fichero y su
    // línea, y el tipo de la relación.
    let path = proposal.path.as_ref().expect("a path was found");
    assert_eq!(path.hops.len(), 1);
    let hop = &path.hops[0];
    assert_eq!(hop.from.name, "main");
    assert_eq!(hop.from.file, "app/src/main.rs");
    assert_eq!(hop.to.name, "parse");
    assert_eq!(hop.to.file, "vendor/vuln-lib/src/lib.rs");
    assert_eq!(hop.to.line, 5);
    assert_eq!(hop.dependency_type, DependencyType::Calls);
    assert!(!hop.rationale.is_empty());

    // La configuración: el miembro que declara el paquete y el tipo de la
    // declaración.
    assert!(proposal.declaration.members.contains(&"app".to_string()));
    assert_ne!(
        proposal.declaration.kind,
        cognicode_core::domain::dependency_inventory::declared::DependencyKind::Development
    );

    // El snapshot y los digests sobre los que se calculó.
    assert!(!proposal.basis.snapshot.workspace.is_empty());
    assert!(!proposal.basis.content_digest.is_empty());
    assert!(proposal.basis.lock_digest.is_some());
    assert!(proposal.basis.feed_digest.is_some());

    // Las observaciones en las que se apoya.
    assert!(
        proposal
            .evidence
            .iter()
            .any(|citation| citation.kind == CitationKind::InventoryRecord)
    );
    assert!(
        proposal
            .evidence
            .iter()
            .any(|citation| citation.kind == CitationKind::Lockfile)
    );
    assert!(
        proposal
            .evidence
            .iter()
            .any(|citation| citation.kind == CitationKind::AdvisoryRecord)
    );
}

#[test]
fn not_affected_needs_the_justification_the_evidence_the_authorisation_and_the_digest() {
    let projection = project_call_graph(&graph());

    // Sin nada de lo que falta, la propuesta es una candidata.
    let answer = propose(
        &Fixture::new(),
        &source(),
        &query(),
        &InventoryLimits::default(),
        &FeedLimits::default(),
        projection.as_ref(),
        &GraphCoverage::default(),
        &cognicode_core::infrastructure::ingest::source_extraction::TreeSitterSourceExtraction,
    )
    .expect("the proposals of the fixture");
    assert_eq!(
        proposal_of(&answer, "unused-lib").status,
        VexStatus::UnderInvestigation
    );

    // Con las cuatro, el paquete sin camino puede decir `not_affected`.
    let mut authorised = query();
    authorised.justification = Some(cognicode_core::domain::vex::NormativeJustification {
        policy: "release-policy/v1".to_string(),
        rule: "a package whose vulnerable code is not in the execute path".to_string(),
        citation: "docs/release-policy.md#execute-path".to_string(),
    });
    authorised.artifact = Some(cognicode_core::domain::vex::ArtifactFingerprint {
        algorithm: "sha256".to_string(),
        value: "e".repeat(64),
    });
    authorised.authorization = Some(VexAuthorization {
        token: AuthorizationToken {
            value: "operator-token".to_string(),
            created_at: chrono::DateTime::from_timestamp(PUBLISHED, 0).expect("moment"),
        },
        granted_by: "operator".to_string(),
        scope: "vex/unused-lib@2.0.0".to_string(),
    });
    let answer = propose(
        &Fixture::new(),
        &source(),
        &authorised,
        &InventoryLimits::default(),
        &FeedLimits::default(),
        projection.as_ref(),
        &GraphCoverage::default(),
        &cognicode_core::infrastructure::ingest::source_extraction::TreeSitterSourceExtraction,
    )
    .expect("the proposals of the fixture");

    // El paquete sin camino y con la búsqueda completa dice `not_affected`.
    let unused = proposal_of(&answer, "unused-lib");
    assert_eq!(unused.reachability, Reachability::NoPathWithCoverage);
    assert_eq!(unused.status, VexStatus::NotAffected);
    assert!(unused.authorization.is_some());
    assert!(unused.justification.is_some());
    assert!(unused.artifact.is_some());

    // El paquete cuyo alcance se desconocía **no** dice `not_affected`: un
    // hueco en la búsqueda no se tapa con una autorización.
    let external = proposal_of(&answer, "external-lib");
    assert_eq!(external.reachability, Reachability::Unknown);
    assert_eq!(external.status, VexStatus::UnderInvestigation);

    // Y el que tiene camino dice `affected`: la ruta manda.
    let vulnerable = proposal_of(&answer, "vuln-lib");
    assert_eq!(vulnerable.status, VexStatus::Affected);
}

#[test]
fn a_token_that_is_not_the_operators_authorises_nothing() {
    let projection = project_call_graph(&graph());
    let mut query = query();
    query.justification = Some(cognicode_core::domain::vex::NormativeJustification {
        policy: "release-policy/v1".to_string(),
        rule: "a package whose vulnerable code is not in the execute path".to_string(),
        citation: "docs/release-policy.md#execute-path".to_string(),
    });
    query.artifact = Some(cognicode_core::domain::vex::ArtifactFingerprint {
        algorithm: "sha256".to_string(),
        value: "e".repeat(64),
    });
    query.authorization = Some(VexAuthorization {
        token: AuthorizationToken {
            value: "   ".to_string(),
            created_at: chrono::DateTime::from_timestamp(PUBLISHED, 0).expect("moment"),
        },
        granted_by: "operator".to_string(),
        scope: "vex/unused-lib@2.0.0".to_string(),
    });
    let answer = propose(
        &Fixture::new(),
        &source(),
        &query,
        &InventoryLimits::default(),
        &FeedLimits::default(),
        projection.as_ref(),
        &GraphCoverage::default(),
        &cognicode_core::infrastructure::ingest::source_extraction::TreeSitterSourceExtraction,
    )
    .expect("the proposals of the fixture");

    // Sin token válido no hay autorización, y sin autorización la propuesta
    // se queda en `under_investigation`.
    let unused = proposal_of(&answer, "unused-lib");
    assert!(unused.authorization.is_none());
    assert_eq!(unused.status, VexStatus::UnderInvestigation);
}

#[test]
fn the_proposal_is_stale_when_the_code_the_lock_or_the_advisory_changes() {
    let projection = project_call_graph(&graph());
    let limits = InventoryLimits::default();
    let feed_limits = FeedLimits::default();
    let coverage = GraphCoverage::default();

    let first = propose(
        &Fixture::new(),
        &source(),
        &query(),
        &limits,
        &feed_limits,
        projection.as_ref(),
        &coverage,
        &cognicode_core::infrastructure::ingest::source_extraction::TreeSitterSourceExtraction,
    )
    .expect("the proposals of the fixture");
    let basis = first.basis.clone();
    assert!(
        !first
            .proposal_for("vuln-lib")
            .expect("proposal")
            .is_stale_against(&basis)
    );

    // El factor **lock**: otro lockfile resuelve otro grafo de paquetes.
    let other_lock = propose(
        &Fixture::new().with_lock_version("2.0.9"),
        &source(),
        &query(),
        &limits,
        &feed_limits,
        projection.as_ref(),
        &coverage,
        &cognicode_core::infrastructure::ingest::source_extraction::TreeSitterSourceExtraction,
    )
    .expect("the proposals of the fixture");
    assert!(
        other_lock
            .proposal_for("vuln-lib")
            .expect("proposal")
            .is_stale_against(&basis)
    );

    // El factor **advisory**: otro feed dice otra cosa.
    let other_feed = propose(
        &Fixture::new(),
        &source(),
        &query_with_other_feed(),
        &limits,
        &feed_limits,
        projection.as_ref(),
        &coverage,
        &cognicode_core::infrastructure::ingest::source_extraction::TreeSitterSourceExtraction,
    )
    .expect("the proposals of the fixture");
    assert!(
        other_feed
            .proposal_for("vuln-lib")
            .expect("proposal")
            .is_stale_against(&basis)
    );

    // El factor **code**: otro código es otra base.
    let other_code = propose(
        &Fixture::new().with_other_manifest(),
        &source(),
        &query(),
        &limits,
        &feed_limits,
        projection.as_ref(),
        &coverage,
        &cognicode_core::infrastructure::ingest::source_extraction::TreeSitterSourceExtraction,
    )
    .expect("the proposals of the fixture");
    assert!(
        other_code
            .proposal_for("vuln-lib")
            .expect("proposal")
            .is_stale_against(&basis)
    );
}

/// Lo que el fixture dice de cada paquete **por construcción**: el runtime
/// llama al código de `vuln-lib` y al de nadie más; `unused-lib` está en el
/// árbol sin ser llamado; `helper-lib` es sólo de desarrollo; el código de
/// `external-lib` no está en el árbol.
///
/// Es la verdad con la que se mide la respuesta, y no se deriva de ella:
/// el fixture la declara y la respuesta la contrasta.
fn truth() -> Vec<(&'static str, Reachability)> {
    vec![
        ("vuln-lib", Reachability::Reachable),
        ("unused-lib", Reachability::NoPathWithCoverage),
        ("helper-lib", Reachability::NoPathWithCoverage),
        ("external-lib", Reachability::Unknown),
    ]
}

#[test]
fn the_precision_and_the_false_negatives_are_measured_with_the_adversaries() {
    let projection = project_call_graph(&graph());
    let answer = propose(
        &Fixture::new(),
        &source(),
        &query(),
        &InventoryLimits::default(),
        &FeedLimits::default(),
        projection.as_ref(),
        &GraphCoverage::default(),
        &cognicode_core::infrastructure::ingest::source_extraction::TreeSitterSourceExtraction,
    )
    .expect("the proposals of the fixture");

    let mut correct = 0usize;
    let mut reachable = 0usize;
    let mut false_negatives = 0usize;
    for (package, expected) in truth() {
        let stated = proposal_of(&answer, package).reachability;
        if expected == Reachability::Reachable {
            reachable += 1;
            if stated != Reachability::Reachable {
                false_negatives += 1;
            }
        }
        if stated == expected {
            correct += 1;
        }
    }

    let total = truth().len();
    println!("precision {correct}/{total}, false negatives {false_negatives}/{reachable}");
    assert_eq!(correct, total, "every adversary is told apart");
    assert_eq!(false_negatives, 0, "no reachable package is told otherwise");
}

#[test]
fn the_bound_of_the_search_is_published_and_never_used_as_a_proof() {
    let projection = project_call_graph(&graph());
    let answer = propose(
        &Fixture::new(),
        &source(),
        &query(),
        &InventoryLimits::default(),
        &FeedLimits::default(),
        projection.as_ref(),
        &GraphCoverage::default(),
        &cognicode_core::infrastructure::ingest::source_extraction::TreeSitterSourceExtraction,
    )
    .expect("the proposals of the fixture");

    for package in ["vuln-lib", "unused-lib", "helper-lib", "external-lib"] {
        let proposal = proposal_of(&answer, package);
        // El alcance de la búsqueda se nombra, con su límite: una búsqueda
        // acotada no es una prueba de nada, y por eso se publica.
        assert!(
            proposal.coverage.scope.contains("hops"),
            "{}: {}",
            package,
            proposal.coverage.scope
        );
        assert!(
            proposal.coverage.scope.contains("reflection"),
            "{}: the boundaries of the method are named",
            package
        );
    }
}
