//! What the architecture evaluator counts as an edge.
//!
//! The compatibility seam ([`crate::compat`]) puts the published
//! producers back at their published paths, and those producers need
//! the core's own tree-sitter extractor — an **infrastructure**
//! adapter. The application layer must not depend on infrastructure:
////! that is rule CR-06 (`architecture.application_no_infrastructure`),
//! whose inventory is zero.
//!
//! This test pins the two facts the seam stands on.
//!
//! 1. A `pub use` **is** an edge. The evaluator's `use` parser wants a
//!    line that starts with `use `, and a `pub use` does not — but the
//!    inline-path scan of the same line finds the `crate::` path
//!    anyway, so the dependency is recorded and the rule fires. A
//!    shim that re-exports infrastructure from inside `application` is
//!    therefore *not* invisible to the gate, however innocent it looks.
//! 2. The crate root is **not** a layer the rule names, so a
//!    dependency from the application layer to the compatibility seam
//!    is not a CR-06 edge. That is where the seam lives, and that is
//!    why its inventory stays at zero.

use cognicode_core::application::architecture::{
    ArchitectureRegistry, ArchitectureSource, SourceFile, canonical_constraints,
    canonical_promoted_admitter,
};
use cognicode_core::domain::architecture::ArchitectureConstraintId;

/// The CR-06 violations of one source file of the application layer.
fn cr06_violations(source: &str) -> usize {
    let mut registry = ArchitectureRegistry::new();
    let admitter = canonical_promoted_admitter();
    let clock = cognicode_core::application::architecture::admission::SystemArchitectureClock;
    for candidate in canonical_constraints() {
        registry
            .admission
            .admit(candidate, &admitter, &clock)
            .result
            .expect("the canonical constraints are admitted");
    }
    let id = ArchitectureConstraintId::new("architecture.application_no_infrastructure")
        .expect("the rule id is well-formed");
    let constraint = registry
        .admission
        .admitted()
        .iter()
        .find(|c| c.id == id)
        .expect("the CR-06 rule is canonical")
        .clone();
    let src = ArchitectureSource {
        files: vec![SourceFile {
            file_path: "application/x.rs".into(),
            module_path: Some("application::x".into()),
            source: source.into(),
        }],
    };
    registry
        .evaluate(&constraint, &src)
        .expect("the evaluation succeeds")
        .violations
        .len()
}

/// A re-export of infrastructure from inside the application layer is
/// an edge, and the rule fires on it.
///
/// The `use` parser wants a line that starts with `use `; a `pub use`
/// does not. The inline-path scan of the same line finds the `crate::`
/// path anyway. A shim that re-exports an infrastructure adapter from
/// inside `application` is therefore not invisible to the gate.
#[test]
fn a_pub_use_of_infrastructure_inside_the_application_is_an_edge() {
    assert_eq!(
        cr06_violations("pub use crate::infrastructure::db::Pool;\n"),
        1,
        "a pub use names the dependency just as a use does"
    );
    assert_eq!(
        cr06_violations("use crate::infrastructure::db::Pool;\n"),
        1,
        "the plain use is the edge the rule was written for"
    );
}

/// The compatibility seam is outside the layer model, so the rule does
/// not fire on it.
///
/// This is the property the whole seam rests on: the crate root has no
/// layer in the model (`LayerId::from_module_path("compat")` is
/// `LayerId::Unknown`), and the CR-06 rules fire only on the layers
/// they name. The published paths re-export from the seam, so the
/// recorded dependency of the application layer is `compat` — and the
/// CR-06 inventory stays at zero.
#[test]
fn the_compatibility_seam_is_outside_the_layer_model() {
    assert_eq!(
        cr06_violations("pub use crate::compat::revision_facts::produce_revision_facts;\n"),
        0,
        "the crate root is not a layer the rule names"
    );
}
