//! Git Infrastructure Module
//!
//! Provides git history integration for temporal indexing.
//! Used to retrieve file modification times from git commit history.

pub mod git_history;
// CAA-03/CGH-021: Git adapter over the neutral SCM ports (domain::scm
// is ungated, so this adapter is ungated too).
pub mod base_snapshot;
pub mod change_source;
// The ONE place a `git` process is built. Every production invocation
// goes through it.
pub mod git_command;
// The real `git` behind the hooks port of the application layer. The
// port it implements (`change_tracking::hooks`) is gated by the evidence
// kernel, so the adapter is gated with it — the same boundary as
// `rename_evidence` below (CGH-218 AC6a).
#[cfg(feature = "evidence-kernel")]
pub mod hooks_runner;
#[cfg(feature = "evidence-kernel")]
pub mod rename_evidence;
pub mod scm_adapter;
// Git blame enrichment: the adapter that answers "who wrote this line?".
#[cfg(feature = "ownership")]
pub mod blame;

pub use base_snapshot::{GitBaseRevision, GitBaseSnapshot};
pub use change_source::GitChangeSource;
pub use git_command::GitCommand;
pub use git_history::{file_mtime, get_file_mtime, git_log_mtime};
#[cfg(feature = "evidence-kernel")]
pub use hooks_runner::SystemGit;
#[cfg(feature = "evidence-kernel")]
pub use rename_evidence::GitRenameEvidenceAdapter;
pub use scm_adapter::GitScmAdapter;

#[cfg(test)]
mod change_source_tests;
#[cfg(test)]
mod git_command_tests;
#[cfg(test)]
mod scm_conformance_tests;
