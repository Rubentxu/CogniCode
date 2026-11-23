//! The CR-06 inventory of `cognicode-core`, counted.
//!
//! The self-host gate ([`super::architecture_self_host_e2e`]) asserts that
//! the architecture evaluator finds **no** drift in the crate's own
//! source. That assertion is a verdict, not a number: it cannot say
//! *how many* dependencies the application layer still takes from
//! `infrastructure`.
//!
//! This test counts them. It is the instrument that answers "does the
//! compatibility seam reopen the edge CR-06 closed?", and it is the
//! same instrument before and after the change: the number it prints is
//! the number the gate would refuse.
//!
//! The count is deliberately explicit about which rule it measures:
//! [`LayerId::Application`] must not reach [`LayerId::Infrastructure`].
//! That is the CR-06 rule (CGH-204 drove its inventory to zero), and
//! it is the rule a compatibility shim would break if it put an
//! infrastructure adapter back inside the application layer.

use std::fs;
use std::path::{Path, PathBuf};

use cognicode_core::application::architecture::{
    ArchitectureRegistry, ArchitectureSource, SourceFile, canonical_constraints,
    canonical_promoted_admitter,
};
use cognicode_core::domain::architecture::{ArchitectureConstraintId, LayerId, RuleScope};

/// The id of the CR-06 rule this test measures.
const CR06_RULE: &str = "architecture.application_no_infrastructure";

/// Collect every `.rs` file of `root`, skipping `target/` and the
/// `mod.rs` files (a `mod.rs` is a directory entry, not a module).
fn collect_rs_files(root: &Path, out: &mut Vec<PathBuf>) {
    let entries = match fs::read_dir(root) {
        Ok(e) => e,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name.starts_with('.') || name == "target" {
                continue;
            }
            collect_rs_files(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            if path.file_name().and_then(|n| n.to_str()) == Some("mod.rs") {
                continue;
            }
            out.push(path);
        }
    }
}

/// The module path of a file, relative to `src/`.
fn module_path_for(rel: &Path) -> Option<String> {
    let rel = rel.strip_prefix("src").ok()?;
    let mut parts: Vec<String> = Vec::new();
    for comp in rel.components() {
        parts.push(comp.as_os_str().to_string_lossy().replace(".rs", ""));
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("::"))
    }
}

/// The crate's own source, as the evaluator sees it.
fn own_source() -> Option<ArchitectureSource> {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").ok()?;
    let crate_root = Path::new(&manifest);
    let src_root = crate_root.join("src");
    if !src_root.exists() {
        return None;
    }
    let mut paths = Vec::new();
    collect_rs_files(&src_root, &mut paths);
    let mut files = Vec::new();
    for path in paths {
        let rel = path.strip_prefix(crate_root).ok()?;
        let source = fs::read_to_string(&path).ok()?;
        let module_path = module_path_for(rel);
        let file_path = rel
            .strip_prefix("src")
            .unwrap_or(rel)
            .to_string_lossy()
            .to_string();
        files.push(SourceFile {
            file_path,
            module_path,
            source,
        });
    }
    Some(ArchitectureSource { files })
}

/// The CR-06 inventory of the crate's own source: the dependencies the
/// application layer takes from `infrastructure`.
///
/// Returns the count and the violations that make it up, so a failure
/// names the file and the line that opened the edge.
fn cr06_inventory() -> (usize, Vec<String>) {
    let source = own_source().expect("the crate's own source must be on disk");
    let mut registry = ArchitectureRegistry::new();
    let admitter = canonical_promoted_admitter();
    let clock = cognicode_core::application::architecture::admission::SystemArchitectureClock;
    for candidate in canonical_constraints() {
        registry
            .admission
            .admit(candidate, &admitter, &clock)
            .result
            .expect("canonical constraints are admitted");
    }
    let rule_id =
        ArchitectureConstraintId::new(CR06_RULE).expect("the rule id is well-formed");
    let constraint = registry
        .admission
        .admitted()
        .iter()
        .find(|c| c.id == rule_id)
        .expect("the CR-06 rule must be canonical")
        .clone();
    let report = registry
        .evaluate(&constraint, &source)
        .expect("the evaluation must succeed");
    let violations = report
        .violations
        .iter()
        .map(|v| {
            format!(
                "{}:{} -> {}",
                v.file_path, v.line, v.dependency_path
            )
        })
        .collect();
    (report.violations.len(), violations)
}

/// The application layer of this crate must not reach `infrastructure`.
///
/// This is the property CGH-204 closed and the compatibility seam of
/// CGH-209 must not reopen: a shim that puts a default extractor back
/// inside `application` would make this count grow, and the count is
/// the evidence.
#[test]
fn the_cr06_inventory_of_the_core_is_zero() {
    let (count, violations) = cr06_inventory();
    assert_eq!(
        count, 0,
        "the application layer must not reach infrastructure: the CR-06 inventory is {count}\n  - {}",
        violations.join("\n  - ")
    );
}

/// The rule this test measures is the rule it says it is.
///
/// A count of zero is only evidence if the rule that produced it is the
/// CR-06 rule and not some rule that never fires.
#[test]
fn the_measured_rule_is_the_cr06_rule() {
    let mut registry = ArchitectureRegistry::new();
    let admitter = canonical_promoted_admitter();
    let clock = cognicode_core::application::architecture::admission::SystemArchitectureClock;
    for candidate in canonical_constraints() {
        registry
            .admission
            .admit(candidate, &admitter, &clock)
            .result
            .expect("canonical constraints are admitted");
    }
    let constraint = registry
        .admission
        .admitted()
        .iter()
        .find(|c| c.id.as_str() == CR06_RULE)
        .expect("the CR-06 rule must be canonical")
        .clone();
    let rule = match &constraint.kind {
        cognicode_core::domain::architecture::ArchitectureConstraintKind::LayerDependency(rule) => {
            (rule.from_layer, &rule.forbidden_targets, RuleScope::All)
        }
        cognicode_core::domain::architecture::ArchitectureConstraintKind::ScopedLayerDependency(rule) => {
            (rule.from_layer, &rule.forbidden_targets, rule.scope)
        }
        other => panic!("the CR-06 rule must be a layer rule, found {other:?}"),
    };
    assert_eq!(
        rule.0,
        LayerId::Application,
        "the CR-06 rule protects the application layer"
    );
    assert!(
        rule.1.contains(&LayerId::Infrastructure),
        "the CR-06 rule forbids infrastructure"
    );
    assert_eq!(
        rule.2,
        cognicode_core::domain::architecture::RuleScope::ProductionOnly,
        "the CR-06 rule examines production code only"
    );
    // The rule must be able to fire: the synthetic fixture below is a
    // dependency the application layer must never take.
    let fixture = ArchitectureSource {
        files: vec![SourceFile {
            file_path: "application/synthetic.rs".into(),
            module_path: Some("application::synthetic".into()),
            source: "use crate::infrastructure::db::Pool;\n".into(),
        }],
    };
    let report = registry
        .evaluate(&constraint, &fixture)
        .expect("the evaluation must succeed");
    assert_eq!(
        report.violations.len(),
        1,
        "the measured rule must still fire on a synthetic drift"
    );
}
