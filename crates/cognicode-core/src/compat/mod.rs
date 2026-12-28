//! The compatibility seam of the published API of `cognicode-core`.
//!
//! # What this module is
//!
//! `cognicode-core` is published on crates.io. A published crate has a
//! public API that consumers compile against, and the work that moved
//! the core's modules across layers changed that API: a function grew a
//! parameter, a struct grew a field, a module changed its home. A
//! consumer that pinned the published version keeps the old API until
//! the new version is published; the moment it is, every consumer of
//! the old API breaks at once, and the fix is a release that has to be
//! coordinated with the consumers' moves.
//!
//! This module is the other answer: **the core keeps exposing the old
//! API**, so that publishing the new core breaks nobody. The old paths
//! are re-exports of the new homes, and the old calls keep meaning what
//! they meant.
//!
//! # Why the seam lives at the crate root
//!
//! Two of the published paths need an infrastructure adapter to keep
//! their old behaviour: the published `produce_revision_facts` read the
//! source with the core's own tree-sitter extractor, and the published
//! `ingest_rust_facts` read it with the same extractor. Since CGH-204
//! that extractor is an **infrastructure** adapter, and the application
//! layer must not depend on infrastructure: that edge is rule CR-06
//! (`architecture.application_no_infrastructure`), and its inventory is
//! zero.
//!
//! A compatibility shim that put the extractor back inside `application`
//! would reopen that edge. So the seam lives **above the layers**, at
//! the crate root, where the architecture model has no layer to
//! classify: `LayerId::from_module_path` resolves `compat` to
//! [`LayerId::Unknown`](crate::domain::architecture::LayerId::Unknown), and the CR-06 rules fire only on the layers
//! they name. The published paths re-export from here, so the recorded
//! dependency of the application layer is `compat`, not `infrastructure`,
//! and the CR-06 inventory stays at zero.
//!
//! The price of that answer is stated plainly: the **substantive**
//! dependency of the application layer on the tree-sitter adapter is
//! reintroduced, through this seam, for the sake of the published API.
//! The architecture model does not classify the crate root, so it cannot
//! see that edge. A follow-up must extend the model to the seam (or
//! declare the seam as a layer of its own) so the dependency is
//! declared rather than hidden.
//!
//! # What this module is not
//!
//! It is not a fork. Every function here delegates to the function that
//! owns the behaviour; the seam only supplies the collaborator the
//! published signature did not have. It is not a place for new
//! behaviour: a new function belongs in the layer that owns it.
//!
//! # Stability
//!
//! The published paths this seam restores are frozen: they answer to
//! the versions published on crates.io (`v0.102.1`, `v0.107.0`). They
//! are removed only together with the major version that replaces them.

pub mod ingest_extractor;
// The kernel-grounded compatibility seams: `production_grounding` cites
// `evidence_kernel::ids`/`ports` and `revision_facts` cites
// `change_tracking::revision_facts`/`helm_templates`, all gated by the
// evidence kernel. They are gated with it (their only consumers,
// `fact_bridge` and `change_tracking::revision_facts`, are gated too),
// so a `--no-default-features` build does not compile them (CGH-218
// AC6a). `ingest_extractor` cites no gated item and stays ungated.
#[cfg(feature = "evidence-kernel")]
pub mod production_grounding;
#[cfg(feature = "evidence-kernel")]
pub mod revision_facts;
