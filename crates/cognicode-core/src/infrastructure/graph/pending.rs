//! Tying a pending reference to a declaration, when the project can prove it.
//!
//! A file that reads a name the reader could not tie to a declaration
//! leaves a fact behind, not a gap in the answer: the reference says what
//! the code states, and the project —which knows every declaration it
//! holds— may still be able to say which one it means.
//!
//! This module is where that second look happens. It resolves a reference
//! against the project-wide index and it never invents a relation: a
//! reference that names one declaration becomes an edge, and a reference
//! that names none, or more than one the project cannot tell apart, stays
//! pending and says why.

use std::path::Path;

use crate::domain::aggregates::call_graph::SymbolId;
use crate::domain::value_objects::Language;
use crate::domain::value_objects::pending_reference::readings;
use crate::domain::value_objects::{
    DependencyType, EdgeWeight, PendingClass, PendingReference, TargetResolution,
};
use crate::infrastructure::graph::per_file_graph::GlobalSymbolIndex;

/// What a project-wide lookup made of the references that could not be tied
/// to a declaration.
#[derive(Debug, Clone, Default)]
pub struct PendingResolution {
    /// The relations that could be proven: the declaration that holds the
    /// reference, the declaration it points at, and the weight that says
    /// what the relation is and how it was obtained.
    ///
    /// A reference the reader stated was read out of the code, so the
    /// relation it becomes is a direct one.
    pub proven: Vec<(SymbolId, SymbolId, EdgeWeight)>,
    /// The references that stayed pending, each with the class that says
    /// why.
    pub pending: Vec<PendingReference>,
}

/// Traits of `std`, `core` and `alloc`, and of `serde`, that application
/// code routinely implements: `impl Display for Thing`, `impl Serialize
/// for SceneFile`, `impl std::error::Error for CodecError`.
///
/// None of them is declared by the project that implements it, so none of
/// them can ever be tied to a declaration of the project — and none of
/// them is a hole in what the project knows. The declaration lives in the
/// standard library or in a crate the project pulls, outside the graph by
/// construction.
const KNOWN_EXTERNAL_RUST_TRAITS: &[&str] = &[
    "Add",
    "AddAssign",
    "AsMut",
    "AsRef",
    "BitAnd",
    "BitAndAssign",
    "BitOr",
    "BitOrAssign",
    "BitXor",
    "BitXorAssign",
    "Borrow",
    "BorrowMut",
    "Clone",
    "Copy",
    "Debug",
    "Default",
    "Deserialize",
    "Deref",
    "DerefMut",
    "Display",
    "Div",
    "DivAssign",
    "Drop",
    "Eq",
    "Error",
    "From",
    "Fn",
    "FnMut",
    "FnOnce",
    "Future",
    "Hash",
    "Index",
    "IndexMut",
    "Into",
    "IntoIterator",
    "Iterator",
    "Mul",
    "MulAssign",
    "Neg",
    "Not",
    "Ord",
    "PartialEq",
    "PartialOrd",
    "Read",
    "Rem",
    "RemAssign",
    "Seek",
    "Send",
    "Serialize",
    "Sized",
    "Sub",
    "SubAssign",
    "Sync",
    "ToOwned",
    "TryFrom",
    "TryInto",
    "Unpin",
    "Write",
];

/// Whether an `inherits` reference names a known external Rust trait.
///
/// The reader already stripped the path —`std::error::Error` arrives as
/// `Error`, and `serde::de::Error` arrives as `Error` too— so the name is
/// read by its last segment, and the classification does not depend on
/// telling the providers apart: both live outside the project.
///
/// This is only ever asked of a reference the project-wide lookup could
/// not tie to any declaration. A trait the project declares —in any file,
/// under any of these names— resolves or stays ambiguous before this
/// question is reached, so a local trait is never classified away. What
/// the classification cannot see is a trait of a dependency the project
/// does not index: that trait is external by construction, and naming it
/// external is the correct answer.
fn is_known_external_rust_inherit(reference: &PendingReference) -> bool {
    if reference.kind != DependencyType::Inherits {
        return false;
    }
    // The classification is Rust's: the same spelling in another language
    // names something else there, and keeps its pending reference.
    if Language::from_path(Path::new(&reference.origin_file)) != Some(Language::Rust) {
        return false;
    }
    let name = reference.target.rsplit([':', '.']).next().unwrap_or("");
    let name = name.split('<').next().unwrap_or(name).trim();
    KNOWN_EXTERNAL_RUST_TRAITS.contains(&name.trim_start_matches(['&', '*']))
}

/// Ties the references that could not be tied to a declaration against the
/// project-wide index.
///
/// A reference is a name the reader heard, and a name that names a path can
/// be read in more than one way. The longest reading that names a
/// declaration wins: when it names exactly one, the relation is proven and
/// becomes an edge; when it names several, the reference stays pending and
/// says how many candidates there were; when it names none, it stays
/// pending as unresolved.
///
/// Only the declarations the writing module can see are candidates. A
/// declaration of a sibling module does not satisfy a reference: the edge
/// would name something the code does not name, and the hole it hides
/// would be a real one.
///
/// Two kinds of reference are not this module's rule. A parent is found by
/// the project-wide rule —the one the per-file route uses— because the
/// declaration that names a parent may live in another module of the
/// project. And a call is not touched at all: the route that
/// read the call already decided which scope applies to it —the
/// project-wide one— and it already said why the call could not be tied
/// to a declaration. This pass would either prove it against a declaration
/// of the caller's own module, inventing the very edge the refusal exists
/// to prevent, or reclassify its motive with a scope the route did not
/// use. A refused call travels through untouched.
///
/// One reference that names no declaration is not a hole: an `inherits`
/// reference to a trait of the Rust standard library or of `serde` —
/// [`KNOWN_EXTERNAL_RUST_TRAITS`]— names a declaration that lives outside
/// the project by construction. Such a reference is classified as
/// external and leaves no pending behind; no declaration is fabricated
/// for it, and none is needed.
pub fn resolve_pending_references(
    pending: Vec<PendingReference>,
    index: &GlobalSymbolIndex,
) -> PendingResolution {
    let mut outcome = PendingResolution::default();
    for reference in pending {
        // A refused call keeps its motive and its candidates: they are the
        // answer of the route that read it, and this pass does not get to
        // change it.
        if reference.kind == DependencyType::Calls {
            outcome.pending.push(reference);
            continue;
        }
        let origin = Path::new(&reference.origin_file);
        let module = origin.parent().unwrap_or(origin);
        // The reference is written in the writer's language, and that
        // language says whether the spelling folds.
        let folds_case = Language::folds_case_in(Some(origin));
        let mut resolution = None;
        if reference.kind == DependencyType::Inherits {
            // A parent is not a reference. The declaration it names lives
            // where the code that declares the parent lives, and the code
            // that implements it may live in another module: the trait of a
            // class is declared in the file that declares it, and the class
            // that implements it in another one. The rule that finds a
            // parent is therefore the project-wide one —the same rule the
            // per-file route uses— and a parent resolved by the rule of
            // the reference would be a parent of the module only: the two
            // routes would answer differently about the same file.
            resolution = Some(index.resolve(&reference.target, Some(origin)));
        } else {
            for reading in readings(&reference.target) {
                // The declarations of the module that writes the reference are
                // the only candidates: infrastructure code is scoped by
                // directory, and a module does not see the declarations of
                // another one —ni de sus hermanos ni de sus padres—. A
                // declaration of a module that the writer cannot see does not
                // satisfy the reference: it would be an edge that nothing
                // proves, and it would hide the hole.
                let in_module = index.candidates_in_module(&reading, module, folds_case);
                if in_module.len() == 1 {
                    resolution = Some(TargetResolution::Resolved(in_module[0].clone()));
                    break;
                }
                if in_module.len() > 1 {
                    resolution = Some(TargetResolution::Ambiguous {
                        name: reading,
                        candidates: in_module,
                    });
                    break;
                }
                // Nothing the writer's module declares carries that reading: a
                // shorter one may still name a declaration.
            }
        }
        match resolution {
            Some(TargetResolution::Resolved(target)) => {
                outcome.proven.push((
                    reference.source.clone(),
                    target,
                    EdgeWeight::direct(reference.kind),
                ));
            }
            Some(TargetResolution::Ambiguous { candidates, .. }) => {
                outcome.pending.push(PendingReference {
                    class: PendingClass::Ambiguous {
                        candidates: candidates.len(),
                    },
                    ..reference
                });
            }
            _ if is_known_external_rust_inherit(&reference) => {
                // A parent the project does not declare because the
                // standard library —or `serde`— declares it: classified
                // as external, it leaves no pending behind. The project
                // declares no such trait anywhere (the lookup above found
                // none), so nothing real is hidden.
            }
            _ => outcome.pending.push(reference),
        }
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// An `inherits` reference to `target`, as a Rust file's reader left it.
    fn reference(origin_file: &str, target: &str) -> PendingReference {
        PendingReference {
            origin_file: origin_file.to_string(),
            origin_line: Some(7),
            source: SymbolId::new(format!("{origin_file}:Thing:1")),
            target: target.to_string(),
            kind: DependencyType::Inherits,
            class: PendingClass::Unresolved,
        }
    }

    /// A trait of the standard library is not a hole in the project: the
    /// project declares no `Display` anywhere, and `impl Display for Thing`
    /// names the `Display` of `std::fmt`, which lives outside the graph by
    /// construction. The reference leaves no pending behind.
    #[test]
    fn an_inherits_reference_to_a_known_std_trait_is_not_pending() {
        let index = GlobalSymbolIndex::new();
        let outcome = resolve_pending_references(
            vec![
                reference("crates/app/src/lib.rs", "Display"),
                reference("crates/app/src/lib.rs", "core::fmt::Display"),
                reference("crates/app/src/lib.rs", "Serialize"),
                reference("crates/app/src/lib.rs", "std::error::Error"),
            ],
            &index,
        );

        assert!(
            outcome.pending.is_empty(),
            "a known external trait is classified, not a hole: {:?}",
            outcome.pending
        );
        assert!(
            outcome.proven.is_empty(),
            "no declaration was fabricated: {:?}",
            outcome.proven
        );
    }

    /// The negative control: a trait the project does not declare and this
    /// resolver does not know is a real hole. It stays pending and says why.
    #[test]
    fn an_inherits_reference_to_an_unknown_trait_stays_pending() {
        let index = GlobalSymbolIndex::new();
        let outcome = resolve_pending_references(
            vec![reference("crates/app/src/lib.rs", "LocalTrait")],
            &index,
        );

        assert_eq!(outcome.pending.len(), 1, "{:?}", outcome.pending);
        assert_eq!(outcome.pending[0].target, "LocalTrait");
        assert_eq!(outcome.pending[0].class, PendingClass::Unresolved);
        assert!(outcome.proven.is_empty(), "{:?}", outcome.proven);
    }

    /// A declaration of the project always wins over the classification: a
    /// trait the project itself declares, spelled like a trait of the
    /// standard library, is the project's trait, and the reference to it
    /// becomes the relation it states.
    #[test]
    fn a_local_trait_named_like_a_std_trait_still_resolves() {
        let mut index = GlobalSymbolIndex::new();
        index.insert(
            SymbolId::new("crates/app/src/traits.rs:Display:1"),
            PathBuf::from("crates/app/src/traits.rs"),
            "Display",
        );
        let pending = reference("crates/app/src/lib.rs", "Display");
        let source = pending.source.clone();

        let outcome = resolve_pending_references(vec![pending], &index);

        assert!(
            outcome.pending.is_empty(),
            "the project declares the trait: {:?}",
            outcome.pending
        );
        assert_eq!(
            outcome.proven,
            vec![(
                source,
                SymbolId::new("crates/app/src/traits.rs:Display:1"),
                EdgeWeight::direct(DependencyType::Inherits),
            )]
        );
    }

    /// The classification is Rust's: a name that means something else in
    /// another language keeps its pending reference there.
    #[test]
    fn a_known_trait_name_in_another_language_stays_pending() {
        let index = GlobalSymbolIndex::new();
        let outcome =
            resolve_pending_references(vec![reference("sdk/index.ts", "Display")], &index);

        assert_eq!(outcome.pending.len(), 1, "{:?}", outcome.pending);
        assert_eq!(outcome.pending[0].class, PendingClass::Unresolved);
    }

    /// More than one declaration the project cannot tell apart is still a
    /// hole, even under a known trait's name: ambiguity is never classified
    /// away.
    #[test]
    fn an_ambiguous_known_trait_stays_pending() {
        let mut index = GlobalSymbolIndex::new();
        index.insert(
            SymbolId::new("crates/a/src/traits.rs:Display:1"),
            PathBuf::from("crates/a/src/traits.rs"),
            "Display",
        );
        index.insert(
            SymbolId::new("crates/b/src/traits.rs:Display:1"),
            PathBuf::from("crates/b/src/traits.rs"),
            "Display",
        );

        let outcome =
            resolve_pending_references(vec![reference("crates/c/src/lib.rs", "Display")], &index);

        assert_eq!(outcome.pending.len(), 1, "{:?}", outcome.pending);
        assert_eq!(
            outcome.pending[0].class,
            PendingClass::Ambiguous { candidates: 2 }
        );
        assert!(outcome.proven.is_empty(), "{:?}", outcome.proven);
    }
}
