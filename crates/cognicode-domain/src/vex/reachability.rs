//! How the reach of a package is decided, and how the code of a package is
//! found in the analysed tree.
//!
//! Two rules live here, and both are pure:
//!
//! - **the assessment**: a path found is a proof; the absence of a path is
//!   a statement about the search, and it is only a statement when the
//!   search was complete and bounded. Anything else is `unknown`.
//! - **the identification of the package's code**: a crate is laid out in a
//!   directory that carries its name, and the vendored copy of a crate is
//!   laid out the same way. The directories that carry the name are the
//!   code of the package, and when the tree holds more than one of them the
//!   observation is ambiguous: the proposal says so instead of choosing.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::domain::vex::model::{Reachability, ReachabilityGap, SearchCoverage};

/// What the search found for one package.
#[derive(Debug, Clone, PartialEq)]
pub struct ReachabilityFinding {
    /// The path the search found, when it found one.
    pub path: Option<crate::domain::vex::model::ReachabilityPath>,
    /// What the search covered.
    pub coverage: SearchCoverage,
}

/// Decides the reach of a package from what the search found.
///
/// A path is a proof and it is published: the state is `reachable` whatever
/// else the search could not see, because a hole in the search cannot make
/// a found path untrue.
///
/// The absence of a path is not a proof. It is `no_path_with_coverage` only
/// when the search was **complete** and **bounded** over the scope it
/// declares; otherwise it is `unknown`, and the gaps say why. Nothing else
/// turns an absent path into a clean bill.
pub fn assess(finding: &ReachabilityFinding) -> Reachability {
    if finding.path.is_some() {
        return Reachability::Reachable;
    }
    if finding.coverage.complete && finding.coverage.bounded {
        return Reachability::NoPathWithCoverage;
    }
    Reachability::Unknown
}

/// The name of a crate, as the tree spells a directory.
///
/// Cargo accepts `vuln-lib` and `vuln_lib` for the same crate, and a
/// directory may carry either spelling. The comparison is made on the
/// normalised name, so the two spellings are one name.
pub fn normalised_crate_name(name: &str) -> String {
    name.trim().to_lowercase().replace('-', "_")
}

/// The directories of `files` that carry the name of `package`.
///
/// A crate is laid out in a directory that carries its name — `vuln-lib/`
/// for the crate `vuln-lib` — and the vendored copy of a crate is laid out
/// the same way. Every ancestor of every file is looked at, and the ones
/// whose name is the crate's name are the code of the crate.
///
/// More than one directory means the tree holds two copies of the crate:
/// the observation is ambiguous, and the caller says so instead of picking
/// one.
pub fn package_directories(files: &[&str], package: &str) -> BTreeSet<PathBuf> {
    let wanted = normalised_crate_name(package);
    let mut directories = BTreeSet::new();
    for file in files {
        let path = Path::new(file);
        let Some(parent) = path.parent() else {
            continue;
        };
        for ancestor in parent.ancestors() {
            let Some(name) = ancestor.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if normalised_crate_name(name) == wanted {
                directories.insert(ancestor.to_path_buf());
            }
        }
    }
    directories
}

/// Whether a file lies under one of the directories of the package.
pub fn belongs_to_package(file: &str, directories: &BTreeSet<PathBuf>) -> bool {
    let path = Path::new(file);
    directories
        .iter()
        .any(|directory| path.starts_with(directory))
}

/// Whether a directory is inside another one.
pub fn is_inside(inner: &Path, outer: &Path) -> bool {
    inner.starts_with(outer)
}

/// The coverage of a search, with the gaps it leaves.
///
/// The gaps are sorted, so two searches that left the same holes say the
/// same thing. The coverage is **complete** when no gap of the search could
/// hide a path: the boundaries of the method — what the reader never
/// follows — are named in the scope and do not make the search unfinished.
pub fn coverage_of(
    scope: impl Into<String>,
    symbols_examined: usize,
    bounded: bool,
    gaps: Vec<ReachabilityGap>,
) -> SearchCoverage {
    let mut gaps = gaps;
    gaps.sort_unstable();
    gaps.dedup();
    let complete = !gaps.iter().any(|gap| gap.could_hide_a_path());
    SearchCoverage {
        scope: scope.into(),
        complete,
        bounded,
        symbols_examined,
        gaps,
    }
}

/// The boundaries every search of this method has.
///
/// The reader does not follow a reflection, a foreign function or a macro
/// expansion, and no search of a call graph can. They are published with
/// every proposal, because a reader that does not know them reads a
/// negative as more than it is.
pub fn method_boundaries() -> Vec<ReachabilityGap> {
    vec![
        ReachabilityGap::ReflectionNotResolved,
        ReachabilityGap::ForeignFunctionNotResolved,
        ReachabilityGap::MacroExpansionNotResolved,
    ]
}
