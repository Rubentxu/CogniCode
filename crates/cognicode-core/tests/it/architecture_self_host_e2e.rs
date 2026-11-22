//! Self-hosting architectural evaluation (WU5).
//!
//! This test exercises the e77 architecture evaluator against the
//! **actual source** of `cognicode-core` — the same crate the
//! evaluator lives in. It is the first real consumer of the
//! self-hosting seam (e76) and the only meaningful signal that the
//! evaluator is load-bearing: a green test means the evaluator is
//! *checking real source*, not running on trivial fixtures.
//!
//! The three constraints admitted here are the **canonical CogniCode
//! architecture rules** declared in
//! `docs/analysis/e77-architecture-ownership-map.md`. They are the
//! rules a maintainer would manually enforce today; e77 makes them
//! mechanical.
//!
//! If a rule ever fires on the current source, **the test fails** and
//! a real drift must be fixed. Conversely, if the evaluator cannot
//! find any drift when the source has one, the test fails — that is
//! the signal that the evaluator is *not* load-bearing and must be
//! downgraded.
//!
//! The test is also a property: re-running it on the same source must
//! always yield the same result. Synthetic evidence ids are derived
//! from a stable hash (see `evaluator::stable_hash_id`) so report
//! equality is testable.

use std::fs;
use std::path::{Path, PathBuf};

use cognicode_core::application::architecture::{
    ArchitectureDateClock, ArchitectureRegistry, ArchitectureSource, ControlQueryService,
    SourceFile, canonical_constraints, canonical_promoted_admitter,
};
use cognicode_core::domain::architecture::{
    Admitter, AdmitterRole, ArchitectureViolation, LayerId,
};
use cognicode_core::domain::findings::{EvidenceClass, FindingGate, RiskLevel};

const CORE_SRC_ROOT: &str = "src";

/// Walk a directory recursively and collect every `.rs` file (skipping
/// `target/`, hidden directories, and `mod.rs` files — `mod.rs` would
/// double-count modules).
fn collect_rs_files(root: &Path, out: &mut Vec<PathBuf>) {
    let entries = match fs::read_dir(root) {
        Ok(e) => e,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            // Skip hidden dirs and well-known build dirs.
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name.starts_with('.') || name == "target" {
                continue;
            }
            collect_rs_files(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            // Skip `mod.rs` files: the test is interested in modules,
            // not the directory entries that re-export them. Each
            // module shows up as a `.rs` file at its own level.
            if path.file_name().and_then(|n| n.to_str()) == Some("mod.rs") {
                continue;
            }
            out.push(path);
        }
    }
}

/// Derive a `module_path` from a path relative to `CORE_SRC_ROOT`.
/// E.g. `src/domain/findings/finding.rs` → `domain::findings::finding`.
fn module_path_for(rel: &Path) -> Option<String> {
    let rel = rel.strip_prefix(CORE_SRC_ROOT).ok()?;
    let mut parts: Vec<String> = Vec::new();
    for comp in rel.components() {
        let s = comp.as_os_str().to_string_lossy().to_string();
        // Drop the `.rs` extension on the last component.
        let s = s.trim_end_matches(".rs").to_string();
        parts.push(s);
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("::"))
    }
}

/// Build an `ArchitectureSource` from the live `cognicode-core`
/// source tree. Returns `None` if the tree cannot be located (e.g.
/// the test is run from outside the crate root); the test is skipped
/// in that case rather than failed, because the self-host property
/// requires the source on disk.
fn build_self_host_source(crate_root: &Path) -> Option<ArchitectureSource> {
    let src_root = crate_root.join(CORE_SRC_ROOT);
    if !src_root.exists() {
        return None;
    }
    let mut files = Vec::new();
    let mut paths = Vec::new();
    collect_rs_files(&src_root, &mut paths);
    for path in paths {
        let rel = path.strip_prefix(crate_root).ok()?;
        let source = fs::read_to_string(&path).ok()?;
        let module_path = module_path_for(rel);
        // CR-06: emit file_path relative to `src/` so the value
        // matches what the CR-06 allowlist (and any other
        // architecture allowlist, in current or future constraints)
        // records as `file_path`. The previous shape
        // (`src/application/foo.rs`) was internal-relative; the
        // module path (`application::foo`) is the canonical surface.
        let file_path_rel = rel
            .strip_prefix("src")
            .unwrap_or(rel)
            .to_string_lossy()
            .to_string();
        files.push(SourceFile {
            file_path: file_path_rel,
            module_path,
            source,
        });
    }
    Some(ArchitectureSource { files })
}

/// Locate the crate root by walking up from `CARGO_MANIFEST_DIR`
/// until we find `Cargo.toml`. This makes the test work both when
/// run from the crate root and from a parent workspace.
fn locate_crate_root() -> Option<PathBuf> {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").ok()?;
    let mut here: Option<&Path> = Some(Path::new(&manifest));
    while let Some(p) = here {
        if p.join("Cargo.toml").exists() {
            return Some(p.to_path_buf());
        }
        here = p.parent();
    }
    None
}

/// The self-host gate.
///
/// e82.1 closed the last real drift (P1.4: `domain::behaviors::runtime` →
/// `application::intelligence_log::CausalRecorder`), so this test is no longer
/// `#[ignore]`d: it now runs as part of normal verification and asserts that the
/// evaluator finds **zero** drift in `cognicode-core`'s own source.
///
/// A failing run means either a new drift, or that the evaluator stopped
/// checking real source; both must be surfaced, never absorbed.
#[test]
fn self_host_evaluator_finds_zero_drift_on_clean_source() {
    let crate_root = match locate_crate_root() {
        Some(p) => p,
        None => {
            eprintln!("self-host skipped: CARGO_MANIFEST_DIR not set");
            return;
        }
    };
    let source = match build_self_host_source(&crate_root) {
        Some(s) => s,
        None => {
            eprintln!(
                "self-host skipped: source tree not found at {}",
                crate_root.display()
            );
            return;
        }
    };
    // The test is only meaningful if we actually have source files.
    assert!(!source.files.is_empty(), "no source files collected");

    let mut registry = ArchitectureRegistry::new();
    let admitter = canonical_promoted_admitter();
    let clock = cognicode_core::application::architecture::admission::SystemArchitectureClock;
    for candidate in canonical_constraints() {
        let out = registry.admission.admit(candidate, &admitter, &clock);
        assert!(
            out.result.is_ok(),
            "self-host: failed to admit canonical constraint: {:?}",
            out.result
        );
    }

    let gate = FindingGate::new(EvidenceClass::B, RiskLevel::Medium);
    let mut all_violations: Vec<String> = Vec::new();
    for constraint in registry.admission.admitted() {
        let report = registry
            .evaluate(constraint, &source)
            .expect("self-host evaluation must succeed");
        for violation in &report.violations {
            // Record every violation. The post-e77.1 evaluator
            // emits violations as the primary output; the gate is
            // only consulted by downstream assembly. We log all
            // violations so the self-host test still flags the
            // real drifts in `cognicode-core`'s source.
            //
            // CR-06: the registry filters via `cr06_allowlist`. A
            // drift that appears here is *new* and must be added to
            // the allowlist (with owner+rationale+expiry) or fixed
            // in code. The two states are not equivalent: the
            // allowlist is an inventory, not a permission slip.
            all_violations.push(format!(
                "{} @ {}:{} -> {} (rationale: {})",
                violation.finding_kind.as_str(),
                violation.file_path,
                violation.line,
                violation.dependency_path,
                violation.rationale,
            ));
        }
    }
    let _ = gate; // kept for parity with prior shape; unused on violations.

    assert!(
        all_violations.is_empty(),
        "self-host: architecture evaluator found drifts in cognicode-core's own source:\n  - {}",
        all_violations.join("\n  - ")
    );
}

#[test]
fn self_host_evaluator_finds_real_drift_in_synthetic_fixture() {
    // The counterpart to the ignored test above: a *positive*
    // demonstration that the evaluator is load-bearing. If the
    // evaluator could not find any drift in a fixture that is
    // obviously wrong, it would not be load-bearing and e77 would
    // have to be downgraded. This test is the gate that proves the
    // evaluator is doing real work, not running on trivial fixtures.
    use cognicode_core::domain::architecture::{
        Admitter, AdmitterRole, ArchitectureConstraintId, ArchitectureConstraintKind,
        LayerDependencyRule, LayerId, RuleScope,
    };

    let candidate = cognicode_core::domain::architecture::ConstraintCandidate {
        id: ArchitectureConstraintId::new("architecture.test_layer").unwrap(),
        kind: ArchitectureConstraintKind::LayerDependency(LayerDependencyRule {
            from_layer: LayerId::Domain,
            forbidden_targets: vec![LayerId::Infrastructure],
            scope: RuleScope::All,
            rationale: "test".into(),
        }),
        adr_ref: Some("ADR-046".into()),
        proposed_by: "human:test".into(),
    };

    let mut registry = ArchitectureRegistry::new();
    let admitter = Admitter {
        id: "human:test".into(),
        role: AdmitterRole::HumanPromoter,
    };
    let clock = cognicode_core::application::architecture::admission::SystemArchitectureClock;
    let out = registry.admission.admit(candidate, &admitter, &clock);
    assert!(out.result.is_ok());
    let constraint = registry.admission.admitted().first().unwrap().clone();

    // Synthetic fixture: a domain file that imports infrastructure.
    let source = ArchitectureSource {
        files: vec![SourceFile {
            file_path: "src/domain/example.rs".into(),
            module_path: Some("domain::example".into()),
            source: "use crate::infrastructure::db::Pool;\n".into(),
        }],
    };

    let report = registry
        .evaluate(&constraint, &source)
        .expect("evaluator must succeed on valid input");
    assert_eq!(
        report.violations.len(),
        1,
        "evaluator must find the synthetic drift"
    );
    assert_eq!(
        report.violations[0].finding_kind.as_str(),
        "architecture.layer_dependency"
    );
}

#[test]
fn self_host_admitted_constraints_are_promoted() {
    // The admission flow is part of the self-host contract: a
    // non-promoted admitter cannot admit a constraint, so even if
    // someone tries to sneak in a constraint via the wrong path,
    // the evaluator never sees it.
    let mut registry = ArchitectureRegistry::new();
    let candidate = canonical_constraints().into_iter().next().unwrap();
    let non_promoted = Admitter {
        id: "ai:test".into(),
        role: AdmitterRole::Other,
    };
    let out = registry.admission.admit(
        candidate.clone(),
        &non_promoted,
        &cognicode_core::application::architecture::admission::SystemArchitectureClock,
    );
    assert!(out.result.is_err());
    assert!(!registry.is_admitted(&candidate));
}

/// CR-06 T7 (synthetic drift detector for application_no_infrastructure).
///
/// Pins the load-bearing property of the rule added in CR-06: when an
/// `application/` module imports `crate::infrastructure::...`, the
/// evaluator MUST emit a violation with `constraint_id =
/// architecture.application_no_infrastructure`. If this test ever
/// fails (no violation found), the rule is silently no-op — the gate
/// has stopped working and must be repaired, not relaxed.
#[test]
fn cr06_synthetic_drift_application_to_infrastructure_is_detected() {
    let mut registry = ArchitectureRegistry::new();
    let admitter = canonical_promoted_admitter();
    let clock = cognicode_core::application::architecture::admission::SystemArchitectureClock;
    let candidate = canonical_constraints()
        .into_iter()
        .find(|c| c.id.as_str() == "architecture.application_no_infrastructure")
        .expect("CR-06: application_no_infrastructure must be canonical");
    let out = registry.admission.admit(candidate, &admitter, &clock);
    assert!(out.result.is_ok());
    let constraint = registry.admission.admitted().first().unwrap().clone();

    // Synthetic fixture: an application module importing
    // `crate::infrastructure::parser::Language`. The shape of this
    // string must not change casually — it is the contract of the
    // gate.
    let source = ArchitectureSource {
        files: vec![SourceFile {
            file_path: "src/application/example.rs".into(),
            module_path: Some("application::example".into()),
            source: "use crate::infrastructure::parser::Language;\n".into(),
        }],
    };

    let report = registry
        .evaluate(&constraint, &source)
        .expect("evaluator must succeed on valid input");
    assert_eq!(
        report.violations.len(),
        1,
        "application_no_infrastructure must detect application→infrastructure drift; got 0"
    );
    let v = &report.violations[0];
    assert_eq!(
        v.constraint_id.as_str(),
        "architecture.application_no_infrastructure"
    );
    assert_eq!(v.from_layer, LayerId::Application);
}

/// CR-06 T7 (synthetic drift detector for application_no_interface).
///
/// Pins the load-bearing property of the rule: when an
/// `application/` module imports the MCP interface layer, the
/// evaluator MUST emit a violation with `constraint_id =
/// architecture.application_no_interface`. This test proves the gate
/// is live and not a no-op.
///
/// The fixture is the PRODUCTIVE import shape, deliberately:
/// `crate::interface::mcp::security::...` is what `file_operations.rs`
/// and `workspace_session.rs` actually carry. The original version of
/// this test planted `crate::bin::something_interface` instead, which
/// proved that Bin→Bin classification worked while the real boundary
/// (`application → interface`) sailed through as `LayerId::Unknown`
/// and never fired — a false negative the allowlist documented as
/// "current source: zero drifts" (audit 2026-09-30). Testing the
/// literal production shape is what makes this test able to catch
/// that regression class.
#[test]
fn cr06_synthetic_drift_application_to_interface_is_detected() {
    let mut registry = ArchitectureRegistry::new();
    let admitter = canonical_promoted_admitter();
    let clock = cognicode_core::application::architecture::admission::SystemArchitectureClock;
    let candidate = canonical_constraints()
        .into_iter()
        .find(|c| c.id.as_str() == "architecture.application_no_interface")
        .expect("CR-06: application_no_interface must be canonical");
    let out = registry.admission.admit(candidate, &admitter, &clock);
    assert!(out.result.is_ok());
    let constraint = registry.admission.admitted().first().unwrap().clone();

    // Productive fixture: the exact import two application modules carry
    // today. The gate must fire on `interface::mcp`.
    let source = ArchitectureSource {
        files: vec![SourceFile {
            file_path: "src/application/example.rs".into(),
            module_path: Some("application::example".into()),
            source: "use crate::interface::mcp::security::{InputValidator, SecurityError};\n"
                .into(),
        }],
    };

    let report = registry
        .evaluate(&constraint, &source)
        .expect("evaluator must succeed on valid input");
    assert_eq!(
        report.violations.len(),
        1,
        "application_no_interface must detect application→interface drift; got 0"
    );
    let v = &report.violations[0];
    assert_eq!(
        v.constraint_id.as_str(),
        "architecture.application_no_interface"
    );
    assert_eq!(v.from_layer, LayerId::Application);
}

/// The Bin target stays forbidden too: `crate::bin::...` is how
/// `interface::mcp` was once classified, and application code importing
/// the binary entrypoint is a boundary violation regardless.
#[test]
fn cr06_synthetic_drift_application_to_bin_is_still_detected() {
    let mut registry = ArchitectureRegistry::new();
    let admitter = canonical_promoted_admitter();
    let clock = cognicode_core::application::architecture::admission::SystemArchitectureClock;
    let candidate = canonical_constraints()
        .into_iter()
        .find(|c| c.id.as_str() == "architecture.application_no_interface")
        .expect("CR-06: application_no_interface must be canonical");
    let out = registry.admission.admit(candidate, &admitter, &clock);
    assert!(out.result.is_ok());
    let constraint = registry.admission.admitted().first().unwrap().clone();

    let source = ArchitectureSource {
        files: vec![SourceFile {
            file_path: "src/application/example.rs".into(),
            module_path: Some("application::example".into()),
            source: "use crate::bin::something_interface;\n".into(),
        }],
    };

    let report = registry
        .evaluate(&constraint, &source)
        .expect("evaluator must succeed on valid input");
    assert_eq!(
        report.violations.len(),
        1,
        "application_no_interface must keep detecting application→bin drift; got 0"
    );
}

/// A dependency written *inline*, where it is used, is still a dependency.
///
/// The shape in this fixture is the one the domain used to carry: a port
/// that reached for the infrastructure adapter where the projection was
/// needed, without naming it in a `use` line. A gate that only reads
/// imports calls that clean, so the gate has to read the path itself.
#[test]
fn cr06_synthetic_drift_domain_reaches_infrastructure_inline_is_detected() {
    let mut registry = ArchitectureRegistry::new();
    let admitter = canonical_promoted_admitter();
    let clock = cognicode_core::application::architecture::admission::SystemArchitectureClock;
    let candidate = canonical_constraints()
        .into_iter()
        .find(|c| c.id.as_str() == "architecture.domain_no_infrastructure")
        .expect("CR-06: domain_no_infrastructure must be canonical");
    let out = registry.admission.admit(candidate, &admitter, &clock);
    assert!(out.result.is_ok());
    let constraint = registry.admission.admitted().first().unwrap().clone();

    let source = ArchitectureSource {
        files: vec![SourceFile {
            file_path: "src/domain/example.rs".into(),
            module_path: Some("domain::example".into()),
            source: concat!(
                "pub fn project(graph: &CallGraph) -> Arc<dyn CallGraphProjectionPort> {\n",
                "    Arc::new(crate::infrastructure::graph::CallGraphProjection::from_call_graph(graph))\n",
                "}\n",
            )
            .into(),
        }],
    };

    let report = registry
        .evaluate(&constraint, &source)
        .expect("evaluator must succeed on valid input");
    assert_eq!(
        report.violations.len(),
        1,
        "domain_no_infrastructure must detect a domain reaching infrastructure inline; got 0"
    );
    let v = &report.violations[0];
    assert_eq!(
        v.constraint_id.as_str(),
        "architecture.domain_no_infrastructure"
    );
    assert_eq!(v.from_layer, LayerId::Domain);
    assert_eq!(
        v.line, 2,
        "the violation must point at the line that names the path"
    );
}

/// The same rule holds one layer up: an application module that reaches
/// for infrastructure inline is drifting, whether it names the path in a
/// `use` line or where it uses it.
#[test]
fn cr06_synthetic_drift_application_reaches_infrastructure_inline_is_detected() {
    let mut registry = ArchitectureRegistry::new();
    let admitter = canonical_promoted_admitter();
    let clock = cognicode_core::application::architecture::admission::SystemArchitectureClock;
    let candidate = canonical_constraints()
        .into_iter()
        .find(|c| c.id.as_str() == "architecture.application_no_infrastructure")
        .expect("CR-06: application_no_infrastructure must be canonical");
    let out = registry.admission.admit(candidate, &admitter, &clock);
    assert!(out.result.is_ok());
    let constraint = registry.admission.admitted().first().unwrap().clone();

    let source = ArchitectureSource {
        files: vec![SourceFile {
            file_path: "src/application/example.rs".into(),
            module_path: Some("application::example".into()),
            source: "pub fn walk(root: &Path) {\n    let _ = crate::infrastructure::walk_policy::contained_ignore_walk(root);\n}\n"
                .into(),
        }],
    };

    let report = registry
        .evaluate(&constraint, &source)
        .expect("evaluator must succeed on valid input");
    assert_eq!(
        report.violations.len(),
        1,
        "application_no_infrastructure must detect an application reaching infrastructure inline; got 0"
    );
    let v = &report.violations[0];
    assert_eq!(
        v.constraint_id.as_str(),
        "architecture.application_no_infrastructure"
    );
    assert_eq!(v.from_layer, LayerId::Application);
}

/// A path written in a string is not a dependency.
///
/// The rule above has to be able to tell a path that is *used* from a
/// path that is merely *mentioned* — in a message, in a doc comment, in
/// a fixture. Without that, every string that quotes an import would be
/// a drift, and the inventory would fill up with noise.
#[test]
fn cr06_a_path_quoted_in_a_string_is_not_a_dependency() {
    let mut registry = ArchitectureRegistry::new();
    let admitter = canonical_promoted_admitter();
    let clock = cognicode_core::application::architecture::admission::SystemArchitectureClock;
    let candidate = canonical_constraints()
        .into_iter()
        .find(|c| c.id.as_str() == "architecture.domain_no_infrastructure")
        .expect("CR-06: domain_no_infrastructure must be canonical");
    let out = registry.admission.admit(candidate, &admitter, &clock);
    assert!(out.result.is_ok());
    let constraint = registry.admission.admitted().first().unwrap().clone();

    let source = ArchitectureSource {
        files: vec![SourceFile {
            file_path: "src/domain/example.rs".into(),
            module_path: Some("domain::example".into()),
            source: concat!(
                "pub const EXAMPLE: &str = \"use crate::infrastructure::db::Pool;\";\n",
                "// crate::infrastructure::graph::CallGraphProjection\n",
            )
            .into(),
        }],
    };

    let report = registry
        .evaluate(&constraint, &source)
        .expect("evaluator must succeed on valid input");
    assert!(
        report.violations.is_empty(),
        "a path quoted in a string or a comment is not a dependency; got {:?}",
        report.violations
    );
}

/// The allowlist names the modules it forgives; it does not forgive the
/// subtree they live in.
///
/// `analysis_service.rs` is already allowed to reach a handful of
/// `infrastructure::graph` modules. A *new* module under that subtree is
/// a new coupling, and it has to be seen: the real inventory, applied to
/// the real source plus one synthetic import, must report that import and
/// nothing else.
#[test]
fn cr06_a_new_module_under_an_allowlisted_subtree_is_still_drift() {
    const FILE: &str = "application/services/analysis_service.rs";
    const NEW_COUPLING: &str = "infrastructure::graph::brand_new_module::Thing";

    let Some(crate_root) = locate_crate_root() else {
        eprintln!("self-host skipped: CARGO_MANIFEST_DIR not set");
        return;
    };
    let Some(mut source) = build_self_host_source(&crate_root) else {
        eprintln!("self-host skipped: source tree not found");
        return;
    };
    let target = source
        .files
        .iter_mut()
        .find(|f| f.file_path == FILE)
        .expect("the file the allowlist names must be in the measured tree");
    target
        .source
        .push_str("\nuse crate::infrastructure::graph::brand_new_module::Thing;\n");

    let mut registry = ArchitectureRegistry::new();
    let admitter = canonical_promoted_admitter();
    let clock = cognicode_core::application::architecture::admission::SystemArchitectureClock;
    for candidate in canonical_constraints() {
        assert!(
            registry
                .admission
                .admit(candidate, &admitter, &clock)
                .result
                .is_ok()
        );
    }

    let mut reported: Vec<String> = Vec::new();
    for constraint in registry.admission.admitted() {
        let report = registry
            .evaluate(constraint, &source)
            .expect("self-host evaluation must succeed");
        reported.extend(
            report
                .violations
                .iter()
                .map(|v| format!("{} -> {}", v.file_path, v.dependency_path)),
        );
    }
    assert_eq!(
        reported,
        vec![format!("{FILE} -> {NEW_COUPLING}")],
        "an import of a module that is not in the allowlist must be reported, and it must be the only thing reported"
    );
}

/// A **production** import of the interface layer in
/// `workspace_session.rs` makes the self-host fail.
///
/// This is the case that was not detected before 2026-10-01. The
/// allowlist carried an entry for `interface::` in that file, and
/// `TemporaryException::matches` ignores line numbers: one entry
/// forgave every occurrence of the path in the file, so the
/// `#[cfg(test)]` import it was written for was enough to make a
/// production import of the same path disappear. Measured then:
/// reintroducing `use crate::interface::mcp::security::InputValidator;`
/// at the top of the file left the self-host green.
///
/// The exception is gone and the evaluator tells production code from
/// test code, so the production import is a drift: the self-host
/// reports it and the build fails.
///
/// The import is planted in the measured copy of the tree, never in the
/// file on disk: a source file that carries it would leave the
/// self-host red for every run that follows.
#[test]
fn a_production_import_of_the_interface_layer_fails_the_self_host() {
    const FILE: &str = "application/workspace_session.rs";
    const IMPORT: &str = "use crate::interface::mcp::security::InputValidator;\n";
    const IMPORTED: &str = "interface::mcp::security::InputValidator";

    let Some(crate_root) = locate_crate_root() else {
        eprintln!("self-host skipped: CARGO_MANIFEST_DIR not set");
        return;
    };
    let Some(mut source) = build_self_host_source(&crate_root) else {
        eprintln!("self-host skipped: source tree not found");
        return;
    };
    let target = source
        .files
        .iter_mut()
        .find(|f| f.file_path == FILE)
        .expect("the file the allowlist named must be in the measured tree");
    // The import goes at the top of the file: production code, outside
    // every `#[cfg(test)]` scope of the file.
    target.source.insert_str(0, IMPORT);

    let mut registry = ArchitectureRegistry::new();
    let admitter = canonical_promoted_admitter();
    let clock = cognicode_core::application::architecture::admission::SystemArchitectureClock;
    for candidate in canonical_constraints() {
        assert!(
            registry
                .admission
                .admit(candidate, &admitter, &clock)
                .result
                .is_ok()
        );
    }

    let mut reported: Vec<String> = Vec::new();
    for constraint in registry.admission.admitted() {
        let report = registry
            .evaluate(constraint, &source)
            .expect("self-host evaluation must succeed");
        reported.extend(
            report
                .violations
                .iter()
                .map(|v| format!("{} -> {}", v.file_path, v.dependency_path)),
        );
    }
    assert_eq!(
        reported,
        vec![format!("{FILE} -> {IMPORTED}")],
        "a production import of the interface layer must be reported as \
         drift: the allowlist no longer forgives the file, and the rule \
         examines production code"
    );
}

/// A date clock that always answers the same day.
///
/// The registry reads the civil date from this port instead of from the
/// system clock, so a test can say "today is the day after the expiry"
/// and get the same verdict every time.
#[derive(Debug)]
struct FixedDateClock(&'static str);

impl ArchitectureDateClock for FixedDateClock {
    fn today_iso(&self) -> String {
        self.0.to_string()
    }
}

/// The day after the expiry every CR-06 entry carries (`2026-12-31`).
/// With this date the whole inventory is expired and nothing is
/// suppressed.
const AFTER_EXPIRY: &str = "2027-01-01";

/// The day before it. With this date the inventory is alive and
/// suppresses what it forgives.
const BEFORE_EXPIRY: &str = "2026-12-30";

/// The number of production dependencies that surface once the
/// inventory expires.
///
/// Measured on the 10-entry inventory with the evaluator itself, over
/// `cognicode-core`'s own source, with the date fixed the day after the
/// expiry: **41** violations, all of them
/// `architecture.application_no_infrastructure`, spread over 6 files
/// (23 distinct `(file, dependency)` pairs, 20 distinct paths).
///
/// On the 20-entry inventory it was **67** violations over 7 files
/// (42 distinct pairs, 38 distinct paths). The **26** that went away are
/// the ten CR-06 entries `analysis_service.rs` carried: the service does
/// not build the graph any more — it asks the port
/// `application::ports::graph_build::GraphBuild`, and the pipeline that
/// answers it lives in `infrastructure::graph::project_graph`.
///
/// On the 23-entry inventory it was **125** violations over 9 files
/// (63 distinct pairs, 55 distinct paths). The **58** that went away are
/// the build report vocabulary — `SkipReason`, `SkippedFile`,
/// `BuildStatus`, `BuildReport`, `ManifestHole`, the two walk classifiers
/// and `extract_docstring` — which is enums and structs of `String` that
/// do no I/O and know nothing about tree-sitter: it moved to the domain,
/// and `infrastructure` re-exports it under the names it already had.
///
/// Before this measurement it was **161** violations over 14 files
/// (99 distinct pairs, 83 distinct paths). The **36** that went away are
/// the production dependencies of the five files that no production path
/// called: the extract stage, the refresh stage, the analyze stage, the
/// AST lift and the LSP proxy. Four of them are deleted; the fifth (the
/// LSP proxy) moved to the integration-test tree, and a test-scoped
/// dependency is not a production one.
///
/// The number may only go **down**: every entry that is retired takes
/// one or more of these dependencies with it, and a rise means new debt
/// entered the tree.
///
/// The brief for this task quoted **135** for the same measurement. It
/// does not reproduce here, and the number is not adjusted to match:
/// the measurement is the evaluator's, and the evaluator is the owner
/// of the question "is this a dependency?". A count taken from the
/// source text (a grep over `use crate::infrastructure`, say) cannot
/// see the dependencies that are written inline, where they are used, and
/// it cannot tell a production dependency from a test-scoped one.
///
/// The ten entries `analysis_service.rs` carried are gone: the service
/// names no infrastructure at all now, production or test. The number
/// below was measured with this very instrument over the base and over
/// the tree that retired them — 67 and then 41 — and the test prints the
/// measurement it makes, so the ceiling is never alone.
///
/// The last ten are gone too. The application reaches its adapters
/// through ports now — the parser and the strategies of a refactor, the
/// community detection of a graph, the reading of a source file — and
/// the inventory has nothing left to forgive. The measurement is **0**,
/// and it was measured with this instrument: the same tree, the same
/// date, the same evaluator.
const EXPIRED_PRODUCTION_DEPENDENCIES: usize = 0;

/// A registry over the canonical constraints and a **fixed** date.
fn registry_with_date(date: &'static str) -> ArchitectureRegistry {
    let mut registry = ArchitectureRegistry::new().with_date_clock(FixedDateClock(date));
    let admitter = canonical_promoted_admitter();
    let clock = cognicode_core::application::architecture::admission::SystemArchitectureClock;
    for candidate in canonical_constraints() {
        let out = registry.admission.admit(candidate, &admitter, &clock);
        assert!(
            out.result.is_ok(),
            "self-host: failed to admit canonical constraint: {:?}",
            out.result
        );
    }
    registry
}

/// Every violation the registry reports for the source, across the
/// admitted constraints.
fn violations_of(
    registry: &ArchitectureRegistry,
    source: &ArchitectureSource,
) -> Vec<ArchitectureViolation> {
    let mut violations = Vec::new();
    for constraint in registry.admission.admitted() {
        let report = registry
            .evaluate(constraint, source)
            .expect("self-host evaluation must succeed");
        violations.extend(report.violations);
    }
    violations
}

/// The self-host source, or a skip when the tree is not on disk.
fn self_host_source() -> Option<ArchitectureSource> {
    let crate_root = locate_crate_root()?;
    build_self_host_source(&crate_root)
}

/// The 31 of December is visible from today.
///
/// The inventory expires on `2026-12-31`. On that day the whole
/// CR-06 debt surfaces at once — without a line of code changing — and
/// this test is what makes that day reviewable **before** it arrives:
/// the date is fixed, so the number of production dependencies that
/// would surface is a measurement, not a surprise.
///
/// The number may only go down.
#[test]
fn self_host_expiry_surfaces_the_pinned_number_of_production_dependencies() {
    let Some(source) = self_host_source() else {
        eprintln!("self-host skipped: source tree not found");
        return;
    };
    assert!(!source.files.is_empty(), "no source files collected");

    let registry = registry_with_date(AFTER_EXPIRY);
    let violations = violations_of(&registry, &source);

    // The measurement, published: the number of violations and the
    // shape it is made of. An audit reads this line, not the constant
    // alone: the constant is the ceiling, and the ceiling is only
    // believable when the measurement that produced it is next to it.
    let pairs: std::collections::HashSet<(String, String)> = violations
        .iter()
        .map(|violation| {
            (
                violation.file_path.clone(),
                violation.dependency_path.clone(),
            )
        })
        .collect();
    let paths: std::collections::HashSet<String> = violations
        .iter()
        .map(|violation| violation.dependency_path.clone())
        .collect();
    let files: std::collections::HashSet<String> = violations
        .iter()
        .map(|violation| violation.file_path.clone())
        .collect();
    println!(
        "EXPIRED PRODUCTION DEPENDENCIES: violations={} pairs={} paths={} files={}",
        violations.len(),
        pairs.len(),
        paths.len(),
        files.len()
    );

    assert!(
        violations.is_empty(),
        "the expired inventory surfaces {} production dependencies, and the \
         inventory has nothing left to forgive: every application dependency \
         on infrastructure went through a port:\n{}",
        violations.len(),
        violations
            .iter()
            .map(|v| format!(
                "  {} @ {} -> {}",
                v.constraint_id, v.file_path, v.dependency_path
            ))
            .collect::<Vec<_>>()
            .join("\n"),
    );
    assert_eq!(
        violations.len(),
        EXPIRED_PRODUCTION_DEPENDENCIES,
        "the expired inventory surfaces {} production dependencies, and the \
         inventory has nothing left to forgive: every application dependency \
         on infrastructure went through a port.",
        violations.len(),
    );
}

/// The verdict does not change because the clock moved.
///
/// With a date before the expiry the inventory is alive and the
/// self-host says what it says today: no drift. The date is the only
/// difference between this verdict and the expired one.
#[test]
fn self_host_before_the_expiry_keeps_the_current_verdict() {
    let Some(source) = self_host_source() else {
        eprintln!("self-host skipped: source tree not found");
        return;
    };

    let registry = registry_with_date(BEFORE_EXPIRY);
    let violations = violations_of(&registry, &source);
    assert!(
        violations.is_empty(),
        "the self-host must stay green while the inventory is alive; the \
         clock must not change the verdict:\n{}",
        violations
            .iter()
            .map(|v| format!(
                "{} @ {}:{} -> {}",
                v.constraint_id.as_str(),
                v.file_path,
                v.line,
                v.dependency_path
            ))
            .collect::<Vec<_>>()
            .join("\n")
    );
}

/// The inventory carries no exception.
///
/// The inventory was the freeze-and-track mechanism for the drift the
/// application layer owed to infrastructure: every exception named one
/// debt, with an owner and an expiry, and the registry suppressed it
/// until the expiry passed. The last ten are gone, so the inventory is
/// gone with them.
///
/// The mechanism stays — the registry still knows how to suppress a
/// violation an exception names — but there is nothing to suppress, and
/// this test is what says so: an inventory that grew again would hide a
/// production dependency of the application layer behind a date.
#[test]
fn self_host_the_inventory_carries_no_exception() {
    let Some(source) = self_host_source() else {
        eprintln!("self-host skipped: source tree not found");
        return;
    };

    let registry = registry_with_date(AFTER_EXPIRY);
    assert!(
        registry.temporary_exceptions().is_empty(),
        "the CR-06 inventory is empty: every application dependency on \
         infrastructure went through a port. The registry still carries \
         {:?} exception(s), and each of them hides a production dependency \
         until its expiry passes.",
        registry.temporary_exceptions().len(),
    );
    let violations = violations_of(&registry, &source);
    assert!(
        violations.is_empty(),
        "the source holds no application dependency on infrastructure, so \
         the empty inventory forgives nothing that is there:\n{}",
        violations
            .iter()
            .map(|v| format!(
                "{} @ {}:{} -> {}",
                v.constraint_id.as_str(),
                v.file_path,
                v.line,
                v.dependency_path
            ))
            .collect::<Vec<_>>()
            .join("\n")
    );
}

/// The product query and the self-host see the same number.
///
/// The control-plane query projects the same registry over the same
/// source, so the number of violations it reports is the number the
/// self-host reports. The two paths cannot drift apart.
#[test]
fn self_host_the_product_query_sees_the_same_number_as_the_self_host() {
    let Some(source) = self_host_source() else {
        eprintln!("self-host skipped: source tree not found");
        return;
    };

    let direct = violations_of(&registry_with_date(AFTER_EXPIRY), &source).len();
    let service = ControlQueryService::new(registry_with_date(AFTER_EXPIRY));
    let model = service.query_architecture("ws-self-host", None, &source);

    assert_eq!(
        model.violations.len(),
        direct,
        "the product query must report the same number of violations as \
         the self-host over the same source and the same date"
    );
    assert_eq!(
        model.violations.len(),
        EXPIRED_PRODUCTION_DEPENDENCIES,
        "the expired inventory surfaces {} production dependencies, and the \
         inventory has nothing left to forgive.",
        model.violations.len(),
    );
}
