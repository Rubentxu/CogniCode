//! The constructor's guarantees, measured on a real repository.
//!
//! Two of them are observable from the outside:
//!
//! * **A read never executes what the repository declares.** A
//!   `.git/config` that names a filesystem monitor makes Git RUN that
//!   program while it reads the working tree. The constructor switches
//!   the monitor off, so a read of a repository somebody else wrote
//!   cannot execute code.
//! * **A caller string is data, never an option.** A revision or a URL
//!   that begins with `-` would otherwise be read as an option, and
//!   `git diff --output=<file>` WRITES that file. The constructor puts
//!   every caller string behind `--end-of-options`, so Git rejects it.
//!
//! The fixtures are hermetic: no user configuration, no hooks, a pinned
//! `PATH`. The repository is a laboratory, not the machine's.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

use tempfile::TempDir;

use super::git_command::GitCommand;
use super::git_history::git_log_mtime;
use super::hooks_runner::SystemGit;
use super::rename_evidence::GitRenameEvidenceAdapter;
use super::scm_adapter::GitScmAdapter;
use crate::application::change_tracking::hooks::CommandRunner;
use crate::domain::evidence_kernel::ports::RenameEvidencePort;
use crate::domain::scm::{SourceRef, WorkingCopyReader};

/// Runs git in `repo` with no user configuration, no hooks and a pinned
/// `PATH`. The repository is a laboratory: it has to behave the same on
/// every machine.
fn git(repo: &Path, args: &[&str]) -> String {
    let no_configuration = repo.join("no-git-configuration");
    let output = Command::new("git")
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_GLOBAL", &no_configuration)
        .env("GIT_CONFIG_SYSTEM", &no_configuration)
        .args(args)
        .current_dir(repo)
        .output()
        .expect("git is available for the constructor tests");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("git prints UTF-8")
}

/// A repository with one commit, and no user configuration inherited.
fn repository() -> TempDir {
    let repo = tempfile::tempdir().expect("tempdir");
    git(repo.path(), &["init", "-q", "-b", "main"]);
    git(repo.path(), &["config", "user.name", "Constructor"]);
    git(
        repo.path(),
        &["config", "user.email", "constructor@example.invalid"],
    );
    git(repo.path(), &["config", "commit.gpgsign", "false"]);
    fs::write(repo.path().join("a.txt"), "alpha\n").expect("write a.txt");
    git(repo.path(), &["add", "-A"]);
    git(repo.path(), &["commit", "-q", "-m", "first"]);
    repo
}

/// A repository whose `.git/config` declares a filesystem monitor: a
/// program Git RUNS to check the working tree. The monitor writes a
/// witness file, so "did Git run it?" is answerable from outside.
#[cfg(unix)]
fn repository_with_witness_monitor() -> (TempDir, PathBuf) {
    let repo = repository();
    let witness = repo.path().join("fsmonitor-ran");
    let monitor = repo.path().join("fsmonitor.sh");
    fs::write(
        &monitor,
        format!("#!/bin/sh\ntouch '{}'\n", witness.display()),
    )
    .expect("write the monitor");
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&monitor, fs::Permissions::from_mode(0o755)).expect("chmod the monitor");
    git(
        repo.path(),
        &["config", "core.fsmonitor", &monitor.to_string_lossy()],
    );
    (repo, witness)
}

/// AC2 — no read path runs the filesystem monitor the repository
/// declares.
#[cfg(unix)]
#[test]
fn no_read_path_runs_the_configured_filesystem_monitor() {
    let (repo, witness) = repository_with_witness_monitor();
    let path = repo.path();
    let source = SourceRef::new("git", "witness").expect("a fixed source");

    // `git status` is the read that would run the monitor.
    let adapter = GitScmAdapter::new(path);
    let _ = adapter.dirty_paths(&source);

    // The other reads of the product: the log, the diff and the
    // hooks-directory resolution.
    let _ = git_log_mtime(&path.join("a.txt"));
    let _ = GitRenameEvidenceAdapter::new().renames_between(path, "HEAD", "HEAD");
    let _ = SystemGit::new().run(&[
        "-C",
        &path.to_string_lossy(),
        "rev-parse",
        "--git-path",
        "hooks",
    ]);

    assert!(
        !witness.exists(),
        "a read path executed the filesystem monitor the repository declared: \
         the constructor did not switch it off"
    );

    // The control: the SAME repository, read WITHOUT the constructor.
    // It proves the witness was armed, so the assertion above is not
    // vacuous.
    let no_configuration = path.join("no-git-configuration");
    let control = Command::new("git")
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_GLOBAL", &no_configuration)
        .env("GIT_CONFIG_SYSTEM", &no_configuration)
        .args(["status", "--porcelain"])
        .current_dir(path)
        .output()
        .expect("git is available for the constructor tests");
    assert!(
        control.status.success(),
        "the control read failed: {}",
        String::from_utf8_lossy(&control.stderr)
    );
    assert!(
        witness.exists(),
        "the fixture did not arm the filesystem monitor, so the assertion \
         above proved nothing"
    );
}

/// CGH-377 — a read named for a repository reads THAT repository,
/// wherever the process runs. The test process runs inside this
/// repository's tree, so a constructor whose `-C` is not the first
/// thing in argv (an option pair before it) is read by intermediaries
/// that resolve the repository from argv as belonging to the cwd —
/// and the read silently answers for the wrong repository: deletes
/// refused, facts of another tree, a complete side that was never
/// read. The named repository's HEAD must answer here.
#[test]
fn a_read_named_for_a_repository_reads_that_repository_not_the_cwd() {
    let repo = repository();
    let named_head = git(repo.path(), &["rev-parse", "HEAD"]);
    let named_head = named_head.trim();

    let output = GitCommand::new()
        .in_repo(repo.path())
        .output(&["rev-parse", "HEAD"])
        .expect("git runs");
    assert!(output.status.success(), "git rev-parse failed");
    let answered = String::from_utf8_lossy(&output.stdout);
    assert_eq!(
        answered.trim(),
        named_head,
        "the constructor answered for the cwd's repository, not the named one"
    );
}

/// AC3 — a revision that looks like an option is rejected, and it does
/// not write the file it names.
#[test]
fn a_hostile_revision_is_rejected_and_writes_no_file() {
    let repo = repository();
    let target = repo.path().join("written-by-git");
    let hostile = format!("--output={}", target.display());

    // The rename evidence: the revisions are caller strings.
    let renames = GitRenameEvidenceAdapter::new().renames_between(repo.path(), &hostile, "HEAD");
    assert!(
        renames.is_empty(),
        "a revision that names a file was accepted as a revision: {renames:?}"
    );
    assert!(
        !target.exists(),
        "a hostile revision wrote the file it names"
    );

    // The SCM adapter: the same reference, through the other read.
    let adapter = GitScmAdapter::new(repo.path());
    assert!(
        adapter.merge_base(&hostile, "HEAD").is_err(),
        "a revision that names a file was accepted as a reference"
    );
    assert!(
        !target.exists(),
        "a hostile revision wrote the file it names"
    );
}

/// AC3 — the URL of a clone is caller text too: it is rejected, and it
/// writes nothing.
#[test]
fn a_hostile_clone_url_is_rejected_and_writes_no_file() {
    let repo = tempfile::tempdir().expect("tempdir");
    let target = repo.path().join("written-by-git");
    let destination = repo.path().join("clone");
    let hostile = format!("--output={}", target.display());

    let output = GitCommand::new()
        .output_with_operands(
            &["clone", "--depth=1"],
            &[&hostile, &destination.to_string_lossy()],
        )
        .expect("git runs");

    assert!(
        !output.status.success(),
        "a URL that names a file was accepted as a repository to clone"
    );
    assert!(
        !target.exists(),
        "a hostile clone URL wrote the file it names"
    );
    assert!(
        !destination.exists(),
        "a hostile clone URL created the destination directory"
    );
}

/// AC2 — a read takes no optional lock: Git does not refresh the index
/// while reading it.
#[test]
fn a_read_does_not_refresh_the_index() {
    let repo = repository();
    let index = repo.path().join(".git/index");
    let before = fs::read(&index).expect("read the index");

    // Make the cached stat information stale: a tracked file whose
    // timestamp is older than the one the index recorded. Git re-reads
    // it, and when it may take the optional lock it rewrites the index.
    let tracked = repo.path().join("a.txt");
    fs::File::options()
        .write(true)
        .open(&tracked)
        .expect("open the tracked file")
        .set_modified(SystemTime::now() - Duration::from_secs(3600))
        .expect("make the tracked file stale");

    let output = GitCommand::new()
        .in_repo(repo.path())
        .output(&["status", "--porcelain"])
        .expect("git runs");
    assert!(output.status.success(), "git status failed");

    assert_eq!(
        fs::read(&index).expect("read the index"),
        before,
        "the read refreshed the index: it took an optional lock"
    );

    // The control: the SAME repository and the SAME stale file, read
    // WITHOUT the constructor. It proves the fixture discriminates, so
    // the assertion above is not vacuous.
    fs::File::options()
        .write(true)
        .open(&tracked)
        .expect("open the tracked file")
        .set_modified(SystemTime::now() - Duration::from_secs(3600))
        .expect("make the tracked file stale again");
    let no_configuration = repo.path().join("no-git-configuration");
    let control = Command::new("git")
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_GLOBAL", &no_configuration)
        .env("GIT_CONFIG_SYSTEM", &no_configuration)
        .args(["status", "--porcelain"])
        .current_dir(repo.path())
        .output()
        .expect("git is available for the constructor tests");
    assert!(
        control.status.success(),
        "the control read failed: {}",
        String::from_utf8_lossy(&control.stderr)
    );
    assert_ne!(
        fs::read(&index).expect("read the index"),
        before,
        "the control read did not refresh the index, so the assertion above \
         proved nothing"
    );
}
