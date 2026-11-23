//! The real `git` behind the hooks port.
//!
//! [`SystemGit`] implements the application layer's
//! [`CommandRunner`](crate::application::change_tracking::hooks::CommandRunner):
//! the application asks a question ("where is the hooks directory?"),
//! and this adapter answers it by running Git.
//!
//! The process is built by the ONE hardened constructor
//! ([`super::git_command::GitCommand`]): the filesystem monitor of the
//! repository is off, Git takes no optional lock, and no shell is
//! involved. The arguments arrive from the port's caller and are
//! FIXED; the repository travels as the value of `-C`, which Git reads
//! as a directory and never as an option.

use std::path::PathBuf;

use super::git_command::GitCommand;
use crate::application::change_tracking::hooks::{CommandRunner, HookError};

/// Runs the real `git` binary.
pub struct SystemGit {
    program: PathBuf,
}

impl SystemGit {
    /// A runner that spawns the system `git`.
    pub fn new() -> Self {
        Self {
            program: PathBuf::from("git"),
        }
    }

    /// A runner that spawns an explicit git binary (a pinned
    /// toolchain path, or a path that cannot resolve).
    pub fn with_program(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
        }
    }
}

impl Default for SystemGit {
    fn default() -> Self {
        Self::new()
    }
}

impl CommandRunner for SystemGit {
    fn run(&self, args: &[&str]) -> Result<(i32, String), HookError> {
        let output = GitCommand::with_program(self.program.clone())
            .output(args)
            .map_err(|error| HookError::Io {
                path: self.program.display().to_string(),
                reason: error.to_string(),
            })?;
        Ok((
            output.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&output.stdout).trim().to_string(),
        ))
    }
}
