//! Canonical CogniCode architecture constraints.
//!
//! The five rules below are the **canonical CogniCode architecture
//! rules** declared in
//! `docs/analysis/e77-architecture-ownership-map.md` (three rules, e77
//! era) and extended by
//! `docs/roadmap/production-ready/adr/ADR-PROPOSAL-APPLICATION-BOUNDARY.md`
//! (two rules, CR-06 era). They are now wired into both the
//! self-hosting E2E test and the production `ControlQueryService`.
//!
//! ## Why a single source of truth
//!
//! Before E2.W1 these constraints were inlined in
//! `crates/cognicode-core/tests/architecture_self_host_e2e.rs::canonical_constraints`.
//! That kept the test self-contained but meant the production wiring
//! had no canonical data to bootstrap from — the `ControlQueryService`
//! was always empty in production, returning `status: "incomplete"`
//! from `query_architecture`.
//!
//! Centralising the constraint list here lets:
//!
//! * the self-host test re-use the same data without drift,
//! * the production wiring helper build a `ControlQueryService` with
//!   real constraints on startup (CP1 first consumer),
//! * future ADRs amend the rule set in one place — the architecture
//!   working group changes the data, not the wiring code.
//!
//! ## Rule families
//!
//! Three `LayerDependency` rules (domain must not reach infrastructure,
//! domain must not reach application, application must not reach
//! infrastructure) plus one `LayerDependency` rule (`application` must
//! not reach `interface`) plus one `NamespaceBoundary` rule
//! (`domain::evidence_kernel` must not drive UI / apps). All five are
//! admitted by a single `HumanPromoter`-class admitter; admission by a
//! non-promoted admitter is rejected upstream, which is the
//! load-bearing property of the admission flow (see
//! [`ArchitectureAdmissionService::admit`](crate::application::architecture::admission::ArchitectureAdmissionService::admit)).
//!
//! ## The scope of the rules
//!
//! The four `LayerDependency` rules examine **production code only**
//! ([`RuleScope::ProductionOnly`]): a dependency that only compiles
//! under `cfg(test)` is not part of the architecture they guard, and
//! reporting it would report a drift that does not exist.
//!
//! The `NamespaceBoundary` rule examines everything, as it always did:
//! the scope belongs to the layer rules, and narrowing a rule family
//! that has no test-only drift today would change a verdict nobody
//! asked to change.
//!
//! A rule that says nothing about the scope sees everything
//! ([`RuleScope::All`]), so every consumer that builds its own rules —
//! Guard, for one — keeps the verdict it had.
//!
//! ## Stability
//!
//! Each constraint id is a string literal in the form
//! `architecture.<snake_case>`. Adding a rule is a non-breaking change
//! (the registry accepts more); removing or renaming a rule is a
//! **breaking change** for any consumer that pins the rule id (e.g.
//! CI gate rules). Renames must go through ADR-011.

use crate::domain::architecture::{
    Admitter, AdmitterRole, ArchitectureConstraintId, ArchitectureConstraintKind,
    ConstraintCandidate, LayerId, NamespaceBoundaryRule, RuleScope, ScopedLayerDependencyRule,
};

/// Build the canonical CogniCode architecture constraints.
///
/// Order is preserved (admission is order-stable; the
/// `ArchitectureReadModel.constraints` array is built from the
/// admitted set in insertion order).
pub fn canonical_constraints() -> Vec<ConstraintCandidate> {
    vec![
        ConstraintCandidate {
            id: ArchitectureConstraintId::new("architecture.domain_no_infrastructure")
                .expect("static id is well-formed"),
            kind: ArchitectureConstraintKind::ScopedLayerDependency(ScopedLayerDependencyRule {
                from_layer: LayerId::Domain,
                forbidden_targets: vec![LayerId::Infrastructure],
                scope: RuleScope::ProductionOnly,
                rationale: "domain has no I/O and must not import infrastructure".into(),
            }),
            adr_ref: Some("ADR-046".into()),
            proposed_by: "human:cognicode-architecture-wg".into(),
        },
        ConstraintCandidate {
            id: ArchitectureConstraintId::new("architecture.domain_no_application")
                .expect("static id is well-formed"),
            kind: ArchitectureConstraintKind::ScopedLayerDependency(ScopedLayerDependencyRule {
                from_layer: LayerId::Domain,
                forbidden_targets: vec![LayerId::Application],
                scope: RuleScope::ProductionOnly,
                rationale: "domain must not depend on orchestration".into(),
            }),
            adr_ref: Some("ADR-046".into()),
            proposed_by: "human:cognicode-architecture-wg".into(),
        },
        // CR-06: application must not reach infrastructure. Application
        // composes use-cases; concrete I/O ports live behind traits in
        // `domain::ports` (or its successors). The current source has
        // ~27 violations; this rule surfaces them as a property of the
        // build. Remediation is the ST-01..05 program (composition
        // roots, ports extraction).
        ConstraintCandidate {
            id: ArchitectureConstraintId::new("architecture.application_no_infrastructure")
                .expect("static id is well-formed"),
            kind: ArchitectureConstraintKind::ScopedLayerDependency(ScopedLayerDependencyRule {
                from_layer: LayerId::Application,
                forbidden_targets: vec![LayerId::Infrastructure],
                scope: RuleScope::ProductionOnly,
                rationale: "application composes use-cases and must not import infrastructure \
                            adapters directly; reach concrete adapters through ports."
                    .into(),
            }),
            adr_ref: Some("ADR-PROPOSAL-APPLICATION-BOUNDARY".into()),
            proposed_by: "human:cognicode-architecture-wg".into(),
        },
        // CR-06: application must not reach interface::mcp. The MCP
        // interface is a thin RPC layer that depends on application;
        // the reverse dependency inverts ownership and makes the
        // application surface captive to the RPC contract. Remediation
        // moves MCP handlers to consume application via a port, not
        // directly. See openspec/changes/2026-09-26-architecture-boundary-hardening.
        ConstraintCandidate {
            id: ArchitectureConstraintId::new("architecture.application_no_interface")
                .expect("static id is well-formed"),
            kind: ArchitectureConstraintKind::ScopedLayerDependency(ScopedLayerDependencyRule {
                from_layer: LayerId::Application,
                // `Interface` is the real boundary: `src/interface/` (MCP,
                // CLI). `Bin` is retained — it is how `interface::mcp` was
                // once mis-classified, and application importing the binary
                // entrypoint is a violation regardless.
                forbidden_targets: vec![LayerId::Interface, LayerId::Bin],
                scope: RuleScope::ProductionOnly,
                rationale: "application must not import the MCP/interface layer; RPC handlers \
                            depend on application, not the reverse."
                    .into(),
            }),
            adr_ref: Some("ADR-PROPOSAL-APPLICATION-BOUNDARY".into()),
            proposed_by: "human:cognicode-architecture-wg".into(),
        },
        ConstraintCandidate {
            id: ArchitectureConstraintId::new("architecture.evidence_kernel_no_presentation")
                .expect("static id is well-formed"),
            kind: ArchitectureConstraintKind::NamespaceBoundary(NamespaceBoundaryRule {
                caller_namespace: "domain::evidence_kernel".into(),
                forbidden_targets: vec!["presentation".into(), "apps".into()],
                rationale: "evidence_kernel must not drive UI".into(),
            }),
            adr_ref: Some("ADR-046".into()),
            proposed_by: "human:cognicode-architecture-wg".into(),
        },
    ]
}

/// The single promoted admitter under which the canonical constraints
/// are admitted.
///
/// Identity is stable: changing this string is a breaking change for
/// audit trails that pin the admitter. Keep it pinned to the
/// architecture working group.
pub fn canonical_promoted_admitter() -> Admitter {
    Admitter {
        id: "human:cognicode-architecture-wg".into(),
        role: AdmitterRole::HumanPromoter,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The canonical list is order-stable and well-formed; any future
    /// change must be intentional (this test fails loudly).
    #[test]
    fn canonical_constraints_have_expected_ids_and_kinds() {
        let cs = canonical_constraints();
        assert_eq!(cs.len(), 5, "expected exactly 5 canonical constraints");

        let ids: Vec<&str> = cs.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "architecture.domain_no_infrastructure",
                "architecture.domain_no_application",
                "architecture.application_no_infrastructure",
                "architecture.application_no_interface",
                "architecture.evidence_kernel_no_presentation",
            ],
            "constraint ids and order must not drift"
        );

        let promoted = canonical_promoted_admitter();
        assert!(promoted.may_admit(), "canonical admitter must be promoted");
        assert_eq!(promoted.id, "human:cognicode-architecture-wg");
    }

    /// CR-06 T1: the application_no_infrastructure constraint is a
    /// layer dependency rule. This test pins the rule's shape so a
    /// future rename of `LayerId` or `ArchitectureConstraintKind`
    /// breaks loudly, instead of silently deactivating the gate.
    ///
    /// The rule is read through [`ArchitectureConstraintKind::layer_rule`],
    /// so the assertion does not depend on *which* variant carries it:
    /// the published rule and the scoped one state the same rule.
    #[test]
    fn application_no_infrastructure_has_layer_dependency_shape() {
        let cs = canonical_constraints();
        let c = cs
            .iter()
            .find(|c| c.id.as_str() == "architecture.application_no_infrastructure")
            .expect("application_no_infrastructure must be canonical");
        let (from_layer, forbidden_targets, _scope) = c
            .kind
            .layer_rule()
            .expect("application_no_infrastructure must be a layer dependency rule");
        assert_eq!(*from_layer, LayerId::Application);
        assert!(
            forbidden_targets.contains(&LayerId::Infrastructure),
            "application_no_infrastructure must forbid LayerId::Infrastructure"
        );
    }

    /// CR-06 T2: the application_no_interface constraint is a layer
    /// dependency rule protecting application from reaching the
    /// interface/MCP layer (currently classified as `LayerId::Bin`).
    /// Pinning the shape prevents future silent rule re-shaping.
    ///
    /// The rule is read through [`ArchitectureConstraintKind::layer_rule`],
    /// so the assertion does not depend on *which* variant carries it:
    /// the published rule and the scoped one state the same rule.
    #[test]
    fn application_no_interface_has_layer_dependency_shape() {
        let cs = canonical_constraints();
        let c = cs
            .iter()
            .find(|c| c.id.as_str() == "architecture.application_no_interface")
            .expect("application_no_interface must be canonical");
        let (from_layer, forbidden_targets, _scope) = c
            .kind
            .layer_rule()
            .expect("application_no_interface must be a layer dependency rule");
        assert_eq!(*from_layer, LayerId::Application);
        assert!(
            !forbidden_targets.is_empty(),
            "application_no_interface must forbid at least one target layer"
        );
    }

    /// The canonical layer rules examine production code only: a
    /// dependency that only compiles under `cfg(test)` is not part of
    /// the architecture they guard.
    ///
    /// The scope is part of the shape of the rule, so it is pinned
    /// here: a rule that quietly went back to examining everything
    /// would report the test-only imports as drift again, and the
    /// inventory would have to grow to hide them.
    #[test]
    fn the_canonical_layer_rules_examine_production_code_only() {
        let cs = canonical_constraints();
        for candidate in &cs {
            let scope = match &candidate.kind {
                ArchitectureConstraintKind::ScopedLayerDependency(rule) => rule.scope,
                ArchitectureConstraintKind::LayerDependency(_) => RuleScope::All,
                _ => continue,
            };
            assert_eq!(
                scope,
                RuleScope::ProductionOnly,
                "the canonical layer rule {} must examine production code only",
                candidate.id.as_str()
            );
        }
    }
}
