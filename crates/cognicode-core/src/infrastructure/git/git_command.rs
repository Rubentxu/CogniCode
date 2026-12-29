//! The ONE place a `git` process is built.
//!
//! Every production `git` invocation goes through [`GitCommand`]. The
//! reason is that a `git` command line is not a neutral thing to
//! assemble:
//!
//! * **A repository's configuration is code.** `core.fsmonitor` names a
//!   command Git runs to check the working tree, and `git status` runs
//!   it. A repository whose `.git/config` somebody else wrote would
//!   therefore run that command inside this process: a READ would
//!   EXECUTE. The constructor switches the monitor off for every
//!   invocation (environment configuration, see below), so no read path can reach
//!   it.
//! * **A read must not take a lock.** `GIT_OPTIONAL_LOCKS=0` tells Git
//!   not to refresh the index while reading it.
//! * **An argument is data, never an option.** A revision or a URL that
//!   begins with `-` would otherwise be read as an option, and
//!   `git diff --output=<file>` WRITES that file. The constructor puts
//!   every caller-supplied string behind `--end-of-options` (Git 2.24
//!   and newer) or behind `--`, which Git reads as a path.
//!
//! ## The contract
//!
//! * `git` is spawned directly: no shell, ever.
//! * The program, the repository (`-C`) and the working directory are
//!   the caller's explicit choice.
//! * `args` are FIXED: the subcommand and its options. A caller that
//!   has data to pass uses [`GitCommand::output_with_operands`] (data
//!   behind `--end-of-options`) or [`GitCommand::output_with_paths`]
//!   (paths behind `--`).
//! * The caller never sees the [`std::process::Command`]: it cannot
//!   add an argument of its own.
//!
//! ## What it needs from Git
//!
//! `--end-of-options` exists since Git 2.24. On an older Git the
//! separator is read as an ordinary argument and the call fails
//! loudly — the constructor never falls back to an unguarded form.

use std::ffi::OsString;
use std::io;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};

/// The configuration that switches the filesystem monitor off. It
/// travels in the ENVIRONMENT (`GIT_CONFIG_COUNT` et al.), never in
/// argv: the argv this constructor builds starts with `-C <repo>`, so
/// the repository a call reads is the first thing any intermediary
/// that resolves the repository from argv — a wrapper script, a hook
/// runner — can see. An option pair before `-C` (a `-c` and its value)
/// is read by such parsers as the subcommand, the repository they
/// resolve is the caller's cwd, and the read silently lands on the
/// wrong repository (CGH-377).
const DISABLE_FSMONITOR_KEY: &str = "core.fsmonitor";
const DISABLE_FSMONITOR_VALUE: &str = "false";

/// The environment variable that tells Git not to take optional locks
/// (such as refreshing the index) while reading.
const NO_OPTIONAL_LOCKS: &str = "GIT_OPTIONAL_LOCKS";

/// The separator that ends Git's option parsing: everything after it is
/// DATA, never an option.
const END_OF_OPTIONS: &str = "--end-of-options";

/// The separator that ends Git's revision list: everything after it is
/// a PATH, never an option.
const PATH_SEPARATOR: &str = "--";

/// One hardened `git` invocation.
///
/// The type is a builder of a single process, not a general command
/// factory: it holds the program, the repository and the working
/// directory, and it owns the whole argv.
#[derive(Debug, Clone)]
pub struct GitCommand {
    /// The program spawned as Git. `"git"` in production; overridable
    /// to reproduce the "git absent" failure without touching the
    /// machine's `PATH`.
    program: OsString,
    /// The repository the invocation runs in (`-C <repo>`).
    repo: Option<PathBuf>,
    /// The working directory of the invocation.
    dir: Option<PathBuf>,
}

impl GitCommand {
    /// A command that spawns the system `git`.
    pub fn new() -> Self {
        Self {
            program: OsString::from("git"),
            repo: None,
            dir: None,
        }
    }

    /// A command that spawns an explicit git binary (a pinned
    /// toolchain path, or a path that cannot resolve, to reproduce the
    /// "git absent" failure).
    pub fn with_program(program: impl Into<OsString>) -> Self {
        Self {
            program: program.into(),
            repo: None,
            dir: None,
        }
    }

    /// Runs the invocation inside `repo` (`-C <repo>`).
    pub fn in_repo(mut self, repo: impl Into<PathBuf>) -> Self {
        self.repo = Some(repo.into());
        self
    }

    /// Runs the invocation with `dir` as its working directory.
    pub fn in_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.dir = Some(dir.into());
        self
    }

    /// The arguments this constructor spawns, after the program.
    fn argv(&self, args: &[&str], separator: Option<&str>, data: &[&str]) -> Vec<OsString> {
        let mut argv: Vec<OsString> = Vec::with_capacity(args.len() + data.len() + 2);
        if let Some(repo) = &self.repo {
            argv.push(OsString::from("-C"));
            argv.push(repo.clone().into_os_string());
        }
        argv.extend(args.iter().map(OsString::from));
        if let Some(separator) = separator {
            argv.push(OsString::from(separator));
            argv.extend(data.iter().map(OsString::from));
        }
        argv
    }

    /// The process this constructor spawns.
    fn command(&self, args: &[&str], separator: Option<&str>, data: &[&str]) -> Command {
        let mut command = Command::new(&self.program);
        command
            .args(self.argv(args, separator, data))
            .env(NO_OPTIONAL_LOCKS, "0")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        self.disable_fsmonitor_in_env(&mut command);
        if let Some(dir) = &self.dir {
            command.current_dir(dir);
        }
        command
    }

    /// Appends `core.fsmonitor=false` to the caller-environment
    /// configuration (`GIT_CONFIG_COUNT`/`KEY`/`VALUE`): the same
    /// precedence a `-c` carries, without putting the pair in argv.
    /// A caller's own entries keep their indices; ours takes the next.
    fn disable_fsmonitor_in_env(&self, command: &mut Command) {
        let existing = std::env::var("GIT_CONFIG_COUNT")
            .ok()
            .and_then(|count| count.parse::<usize>().ok())
            .unwrap_or(0);
        command
            .env("GIT_CONFIG_COUNT", (existing + 1).to_string())
            .env(format!("GIT_CONFIG_KEY_{existing}"), DISABLE_FSMONITOR_KEY)
            .env(
                format!("GIT_CONFIG_VALUE_{existing}"),
                DISABLE_FSMONITOR_VALUE,
            );
    }

    /// Runs `git <args>` and captures its output. Every argument is
    /// FIXED: a caller with data to pass uses
    /// [`GitCommand::output_with_operands`] or
    /// [`GitCommand::output_with_paths`].
    pub fn output(&self, args: &[&str]) -> io::Result<Output> {
        self.command(args, None, &[]).output()
    }

    /// Runs `git <args> --end-of-options <operands>`.
    ///
    /// The operands are DATA — a revision, a URL — and Git reads them
    /// as operands even when they begin with `-`. A hostile operand is
    /// rejected by Git instead of being applied as an option.
    pub fn output_with_operands(&self, args: &[&str], operands: &[&str]) -> io::Result<Output> {
        self.command(args, Some(END_OF_OPTIONS), operands).output()
    }

    /// Runs `git <args> -- <paths>`.
    ///
    /// The paths are PATHS: Git reads everything after `--` as a
    /// pathspec, never as an option. Use this for the arguments of a
    /// command whose operands are paths (`git log -- <path>`), and
    /// [`GitCommand::output_with_operands`] for the ones that are
    /// revisions.
    pub fn output_with_paths(&self, args: &[&str], paths: &[&str]) -> io::Result<Output> {
        self.command(args, Some(PATH_SEPARATOR), paths).output()
    }

    /// Spawns `git <args>` with piped stdout and stderr, for a caller
    /// that reads the streams itself.
    pub fn spawn(&self, args: &[&str]) -> io::Result<Child> {
        self.command(args, None, &[]).spawn()
    }

    /// Spawns `git <args> --end-of-options <operands>` with piped
    /// stdout and stderr.
    pub fn spawn_with_operands(&self, args: &[&str], operands: &[&str]) -> io::Result<Child> {
        self.command(args, Some(END_OF_OPTIONS), operands).spawn()
    }

    /// Spawns `git <args>` with piped stdin, stdout and stderr, for a
    /// caller that writes the request stream itself (`git cat-file
    /// --batch`).
    pub fn spawn_with_stdin(&self, args: &[&str]) -> io::Result<Child> {
        let mut command = self.command(args, None, &[]);
        command.stdin(Stdio::piped());
        command.spawn()
    }
}

impl Default for GitCommand {
    fn default() -> Self {
        Self::new()
    }
}
