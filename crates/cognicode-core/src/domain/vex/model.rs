//! The vocabulary of a VEX proposal.
//!
//! A proposal is a **candidate**, not a verdict. It says what was observed
//! about the reach of a vulnerable package, names the observations it rests
//! on, and names the holes it could not see. It never says "safe" because
//! a search found nothing: the absence of a path is a statement about the
//! search, and the search is described next to it.
//!
//! Three states, and only three, describe the reach of a package:
//!
//! - [`Reachability::Reachable`]: a path was found. The path is published
//!   hop by hop, so a reader can check it.
//! - [`Reachability::NoPathWithCoverage`]: no path was found **and** the
//!   search that looked for it was complete and bounded. The coverage says
//!   what the search covered.
//! - [`Reachability::Unknown`]: the search could not be completed. The
//!   gaps say why.
//!
//! The third is the default, and the second is never reached by the mere
//! absence of a path: the coverage has to be complete for it, and the
//! coverage is what says so.

use serde::{Deserialize, Serialize};

use crate::domain::advisory_matching::AdvisoryHit;
use crate::domain::dependency_inventory::declared::DependencyKind;
use crate::domain::value_objects::dependency_type::DependencyType;
use crate::domain::value_objects::snapshot_key::SnapshotKey;

/// How far the reach of a vulnerable package could be established.
///
/// The three states answer one question — *can the workspace's runtime code
/// reach the vulnerable code of this package?* — and the answer is only
/// published when the evidence supports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reachability {
    /// A path from the workspace's runtime code to the package's code was
    /// found, and the path is published hop by hop.
    Reachable,
    /// No path was found, and the search that looked for it was complete
    /// and bounded: it covered the whole scope it declares.
    ///
    /// This state is about **the search**, never about the package: it says
    /// that nothing in the searched scope reaches the package, and it says
    /// what the scope was.
    NoPathWithCoverage,
    /// The search could not be completed. The gaps say what was in the way.
    ///
    /// An unknown reach is never read as a safe one. It is the state a
    /// package whose code was never observed stays in.
    Unknown,
}

impl Reachability {
    /// The name of the state, as the proposals and the documents spell it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Reachable => "reachable",
            Self::NoPathWithCoverage => "no_path_with_coverage",
            Self::Unknown => "unknown",
        }
    }

    /// Whether a path was found.
    pub fn is_reachable(self) -> bool {
        matches!(self, Self::Reachable)
    }
}

/// A hole in what the search could see.
///
/// The gaps are the honest half of a proposal: the reader is told what the
/// search could not look at, so a reader never reads a negative as a
/// complete statement about the world.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReachabilityGap {
    /// The package's own code was never in the analysed tree: a registry
    /// dependency has no sources here, and nothing was read that could say
    /// whether it is reached.
    ExternalDependencyNotObserved,
    /// A call the graph could not tie to a declaration. The call may reach
    /// the package; the graph cannot say.
    ReferenceWithoutDeclaration,
    /// A relation the repository refused to publish.
    RelationRefused,
    /// A file the walk could not read.
    FileSkipped,
    /// More than one directory of the tree carries the package's name, so
    /// the code the proposal is about is ambiguous.
    AmbiguousSource,
    /// The package is only declared as a development dependency: it is not
    /// part of the runtime the search looked at.
    TestOnlyDependency,
    /// The call goes through a reflection the reader cannot follow.
    ReflectionNotResolved,
    /// The call goes through a foreign function the reader cannot follow.
    ForeignFunctionNotResolved,
    /// The call goes through a macro the reader does not expand.
    MacroExpansionNotResolved,
}

impl ReachabilityGap {
    /// The name of the gap, as the proposals and the documents spell it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ExternalDependencyNotObserved => "external_dependency_not_observed",
            Self::ReferenceWithoutDeclaration => "reference_without_declaration",
            Self::RelationRefused => "relation_refused",
            Self::FileSkipped => "file_skipped",
            Self::AmbiguousSource => "ambiguous_source",
            Self::TestOnlyDependency => "test_only_dependency",
            Self::ReflectionNotResolved => "reflection_not_resolved",
            Self::ForeignFunctionNotResolved => "foreign_function_not_resolved",
            Self::MacroExpansionNotResolved => "macro_expansion_not_resolved",
        }
    }

    /// Whether the gap could hide a path from the runtime code to the
    /// package.
    ///
    /// The scope boundaries — what the method never follows, whatever the
    /// tree holds — do not make a search unfinished: the scope they belong
    /// to is named in the coverage, and the claim a negative search makes
    /// is a claim **inside** that scope. Every other gap is a hole in this
    /// search, and a search with a hole in it is not complete.
    pub fn could_hide_a_path(self) -> bool {
        !matches!(
            self,
            Self::TestOnlyDependency
                | Self::ReflectionNotResolved
                | Self::ForeignFunctionNotResolved
                | Self::MacroExpansionNotResolved
        )
    }
}

/// What the search covered, and what it could not.
///
/// `complete` says the search finished over the scope it declares, with no
/// hole in it; `bounded` says the scope is finite and named. A negative
/// claim needs both: without them the state is [`Reachability::Unknown`].
///
/// The gaps are the holes of this search plus the boundaries of the method.
/// The boundaries are always there — the reader does not follow a
/// reflection, a foreign function or a macro expansion — and they are
/// named in the scope, so a reader never reads a negative as a statement
/// about the world and not only about the tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchCoverage {
    /// What the search looked at, in the words of the caller.
    pub scope: String,
    /// Whether the search finished over that scope.
    pub complete: bool,
    /// Whether the scope is finite and named.
    pub bounded: bool,
    /// How many symbols the search looked at.
    pub symbols_examined: usize,
    /// The holes the search left open, and the boundaries of the method.
    pub gaps: Vec<ReachabilityGap>,
}

/// The identity of a package, as the proposals carry it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackageIdentity {
    /// The package id inside its inventory (`name@version`).
    pub id: String,
    /// The package name.
    pub name: String,
    /// The locked version.
    pub version: String,
    /// Its Package URL identity, when it has one.
    pub purl: Option<String>,
}

/// The identity of an API: the symbol the graph holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiIdentity {
    /// The symbol id in the graph.
    pub symbol: String,
    /// The name of the symbol.
    pub name: String,
    /// The kind of the symbol.
    pub kind: String,
    /// The file the symbol is declared in.
    pub file: String,
    /// The line the symbol is declared at.
    pub line: u32,
}

/// One hop of a reachability path.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReachabilityHop {
    /// The symbol the hop leaves.
    pub from: ApiIdentity,
    /// The symbol the hop arrives at.
    pub to: ApiIdentity,
    /// What kind of relation the hop is.
    pub dependency_type: DependencyType,
    /// How firmly the relation is known.
    pub confidence: f64,
    /// Why the hop is there, in the words of the graph.
    pub rationale: String,
}

/// The path from the workspace's runtime code to the vulnerable code.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReachabilityPath {
    /// The hops, in order.
    pub hops: Vec<ReachabilityHop>,
}

/// The declaration that binds the package: how it is used and where.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeclarationBinding {
    /// The kind of the declaration: normal, development or build.
    pub kind: DependencyKind,
    /// The target the declaration is bound to, when it names one.
    pub target: Option<String>,
    /// The members that declare the package.
    pub members: Vec<String>,
    /// The features the declaration enables.
    pub features: Vec<String>,
}

impl DeclarationBinding {
    /// Whether every declaration of the package is a development one.
    ///
    /// A package that is only ever declared as a development dependency is
    /// not part of the runtime: the runtime path does not exist, and the
    /// proposal says so instead of pretending the package was analysed.
    pub fn is_test_only(&self) -> bool {
        self.kind == DependencyKind::Development
    }
}

/// What the proposal may say about the package.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VexStatus {
    /// The default: the proposal does not say the package is affected and
    /// does not say it is not.
    UnderInvestigation,
    /// The vulnerable code is reachable from the workspace's runtime code.
    Affected,
    /// The package is not affected, on the grounds a normative
    /// justification, an authorisation and a fixed artefact digest carry.
    NotAffected,
}

impl VexStatus {
    /// The name of the status, as the proposals and the documents spell it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UnderInvestigation => "under_investigation",
            Self::Affected => "affected",
            Self::NotAffected => "not_affected",
        }
    }
}

/// The rule that supports a `not_affected` statement.
///
/// A justification is **normative**: it names the policy or the rule that
/// holds the statement up, not an opinion about the package. A justification
/// without a policy and a citation is not a justification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NormativeJustification {
    /// The policy or the rule the statement rests on.
    pub policy: String,
    /// The rule of that policy, in its own words.
    pub rule: String,
    /// Where the rule is written down.
    pub citation: String,
}

/// The authorisation of an operator, as the proposal records it.
///
/// The token itself is **not** recorded: it travels by its own channel and
/// the proposal keeps only what the reader needs to know who authorised
/// what, and when.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperatorAuthorization {
    /// What the authorisation is about.
    pub subject: String,
    /// Who granted it.
    pub granted_by: String,
    /// When it was granted, in seconds since the Unix epoch.
    pub granted_at_unix: i64,
    /// What it covers.
    pub scope: String,
}

/// The digest of the artefact a statement is about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactFingerprint {
    /// The algorithm of the digest.
    pub algorithm: String,
    /// The digest itself, lowercase hex.
    pub value: String,
}

/// The kind of observation a citation names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CitationKind {
    /// A hop of the call graph: the path the proposal rests on.
    GraphHop,
    /// A record of the advisory feed.
    AdvisoryRecord,
    /// The resolved entry of the package in the inventory.
    InventoryRecord,
    /// The lockfile the resolved graph was read from.
    Lockfile,
}

impl CitationKind {
    /// The name of the kind, as the proposals spell it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::GraphHop => "graph_hop",
            Self::AdvisoryRecord => "advisory_record",
            Self::InventoryRecord => "inventory_record",
            Self::Lockfile => "lockfile",
        }
    }
}

/// The observation a claim rests on.
///
/// The kernel's [`crate::domain::evidence_kernel::evidence::Evidence`]
/// grades a fact of the kernel's pipeline. A proposal does not mint facts:
/// it cites the observations it was computed from — a hop of the call
/// graph, the record of the advisory, the entry of the inventory — and says
/// which of them carries a digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceCitation {
    /// What kind of observation this is.
    pub kind: CitationKind,
    /// Where the observation is: a file and a line, a record id, a path.
    pub reference: String,
    /// The digest of the bytes the observation rests on, when it has one.
    pub digest: Option<String>,
}

/// What the proposal was computed over.
///
/// The basis is what makes the proposal **stale-able**: a proposal computed
/// over one code, one lockfile and one feed says nothing about another.
/// The three digests are the three factors that decide it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposalBasis {
    /// The revision the proposal is about.
    pub revision: String,
    /// The digest of the code of that revision.
    pub content_digest: String,
    /// The digest of the lockfile the resolved graph was read from.
    pub lock_digest: Option<String>,
    /// The digest of the resolved package graph.
    pub resolved_digest: String,
    /// The digest of the advisory feed.
    pub feed_digest: Option<String>,
    /// The identity of the analysis the proposal was computed with.
    pub snapshot: SnapshotKey,
}

impl ProposalBasis {
    /// Whether this basis is the basis the proposal was computed over.
    ///
    /// The three factors are the three the staleness of a proposal hangs
    /// on: the **code** (its digest), the **lock** (the digest of the
    /// lockfile and of the resolved graph) and the **advisory** (the digest
    /// of the feed). A proposal whose basis differs from the current one
    /// says nothing about the current tree, and this is the question that
    /// decides whether it may be reused.
    pub fn matches(&self, other: &ProposalBasis) -> bool {
        self.content_digest == other.content_digest
            && self.lock_digest == other.lock_digest
            && self.resolved_digest == other.resolved_digest
            && self.feed_digest == other.feed_digest
    }
}

/// The proposal about one package and one advisory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VexProposal {
    /// The package the proposal is about.
    pub package: PackageIdentity,
    /// The advisory the proposal is about.
    pub advisory: AdvisoryHit,
    /// What the proposal may say.
    pub status: VexStatus,
    /// How far the reach of the package could be established.
    pub reachability: Reachability,
    /// The path, when one was found.
    pub path: Option<ReachabilityPath>,
    /// What the search covered.
    pub coverage: SearchCoverage,
    /// The declaration that binds the package.
    pub declaration: DeclarationBinding,
    /// What the proposal was computed over.
    pub basis: ProposalBasis,
    /// The observations the proposal rests on.
    pub evidence: Vec<EvidenceCitation>,
    /// The normative justification, when there is one.
    pub justification: Option<NormativeJustification>,
    /// The authorisation of the operator, when there is one.
    pub authorization: Option<OperatorAuthorization>,
    /// The digest of the artefact the statement is about.
    pub artifact: Option<ArtifactFingerprint>,
    /// What the reader should know, in the words of the proposal.
    pub notes: Vec<String>,
}

impl VexProposal {
    /// Whether the evidence the proposal carries is enough to support a
    /// `not_affected` statement.
    ///
    /// Two things are needed: a **complete and bounded** search that found
    /// no path, and the observations that search rested on. A search that
    /// could not be completed says nothing about the package, so it is
    /// never enough — not with an authorisation, not with a digest.
    pub fn evidence_is_sufficient(&self) -> bool {
        if self.reachability != Reachability::NoPathWithCoverage {
            return false;
        }
        self.coverage.complete
            && self.coverage.bounded
            && self
                .evidence
                .iter()
                .any(|citation| citation.kind == CitationKind::InventoryRecord)
    }

    /// Whether the proposal has everything a `not_affected` statement needs.
    ///
    /// The four are: a **normative justification**, **sufficient evidence**,
    /// an **explicit authorisation** and a **fixed artefact digest**. Without
    /// the four, the status is `under_investigation` — never `not_affected`.
    pub fn may_say_not_affected(&self) -> bool {
        self.justification.is_some()
            && self.authorization.is_some()
            && self.artifact.is_some()
            && self.evidence_is_sufficient()
    }

    /// The status the proposal may hold, given what it carries.
    ///
    /// A reachable package is `affected`: the path is the proof. A package
    /// that is not reachable is `not_affected` only when the four are there;
    /// in every other case it is `under_investigation`.
    pub fn status_of(&self) -> VexStatus {
        if self.reachability.is_reachable() {
            return VexStatus::Affected;
        }
        if self.may_say_not_affected() {
            return VexStatus::NotAffected;
        }
        VexStatus::UnderInvestigation
    }

    /// Whether the proposal is stale with respect to a current basis.
    pub fn is_stale_against(&self, current: &ProposalBasis) -> bool {
        !self.basis.matches(current)
    }
}
