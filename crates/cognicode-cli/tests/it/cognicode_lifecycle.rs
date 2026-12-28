//! Integration tests for `cogh` lifecycle commands: doctor, reshim,
//! uninstall, list, current. These lock down the contracts defined
//! in `openspec/specs/cognicode-lifecycle/spec.md` that are
//! exercisable without network or registry.
//!
//! Covers 5 of 10 specs (the remaining 5 are network-dependent and
//! belong to a future cycle that mocks the registry):
//!
//! - REQ #4 "cogh uninstall preserves other versions" — contract only
//!   (the current implementation is a stub that prints a descriptor
//!   line; verifying that the line is recognised is the strongest
//!   offline assertion).
//!
//! - REQ #7 "cogh doctor validates the install" — full coverage of
//!   the healthy + uninitialised + tracker-missing branches.
//!
//! - REQ #8 "cogh reshim regenerates the shims directory" — contract
//!   only (current impl prints "not yet implemented").
//!
//! - REQ #9 "cogh current reads the tracker" — lifecycle hook
//!   (re-asserted with lifecycle-specific framing).
//!
//! - REQ #10 "cogh list shows installed plugins" — lifecycle hook.
//!
//! Out of scope (network-dependent): REQ #1 idempotency, REQ #2
//! atomicity, REQ #3 update reversibility, REQ #5 lockfile pinning,
//! REQ #6 update respects lock.
//!
//! TDD contract: every test is RED before this commit, GREEN after.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use crate::common;

/// Path to the `cogh` binary.
///
/// `common::binary_path` resolves with the right precedence
/// (`CARGO_BIN_EXE_cogh` > runtime env > `CARGO_TARGET_DIR` > workspace
/// fallback). The harness keeps the test working whether you run it
/// under `cargo test`, `cargo-nextest`, or with a custom `CARGO_TARGET_DIR`.
fn cogh() -> PathBuf {
    common::binary_path("cogh")
}

/// Run `cogh --home <home> <args...>` and capture output.
fn run_cogh<I, S>(home: &Path, args: I) -> Output
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    Command::new(cogh())
        .arg("--home")
        .arg(home)
        .args(args)
        .output()
        .expect("spawn cogh binary")
}

/// Run `cogh --home <home> <args...>` with a project directory as cwd, so
/// `.cognicode.lock` resolves inside that temporary project.
fn run_cogh_in(dir: &Path, home: &Path, args: &[&str]) -> Output {
    Command::new(cogh())
        .current_dir(dir)
        .arg("--home")
        .arg(home)
        .args(args)
        .output()
        .expect("spawn cogh binary")
}

/// Run `cogh init --home <home>` to populate the home layout with
/// bundled plugins.
fn init_home(home: &Path) -> Output {
    run_cogh(home, ["init"])
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

// ============================================================================
// REQ #7 "cogh doctor validates the install"
// ============================================================================

#[test]
fn cogh_doctor_reports_healthy_on_initialised_home() {
    let home = tempfile::tempdir().expect("temp home");
    let init = init_home(home.path());
    assert!(
        init.status.success(),
        "cogh init must succeed before doctor; got {:?}\nstderr: {}",
        init.status,
        String::from_utf8_lossy(&init.stderr)
    );

    let out = run_cogh(home.path(), ["doctor"]);
    assert!(
        out.status.success(),
        "cogh doctor on healthy home must exit 0; got {:?}",
        out.status
    );
    let body = stdout(&out);
    // e74 WU4-followup: doctor is now a four-dimension report.
    // `cogh init` populates bin/, shims/, tracker/, but not
    // `tracker/version`. The Core health dimension reports Pass
    // (home+bin+shims present) with a Warn-level annotation about
    // the missing version file. Either detail string is honest
    // evidence that the install is not Fail.
    assert!(body.contains("cogh doctor"), "missing header; got: {body}");
    assert!(
        body.contains("Core health"),
        "missing `Core health` dimension; got: {body}"
    );
    assert!(
        body.contains("home, bin/, shims/ present") || body.contains("tracker/version missing"),
        "missing unified Core health detail; got: {body}"
    );
}

#[test]
fn cogh_doctor_reports_uninitialised_home_on_fresh_dir() {
    let home = tempfile::tempdir().expect("temp home");
    // Note: no init step — fresh tempdir.
    let out = run_cogh(home.path(), ["doctor"]);

    assert!(
        out.status.success(),
        "cogh doctor on uninitialised home must exit 0 (it reports, not errors); got {:?}",
        out.status
    );
    let body = stdout(&out);
    // e74 WU4: the dimension `Core health` is the direct descendant
    // of the old `home not initialized` string. On a fresh tempdir
    // the detail is either `home <path> does not exist` (when home
    // itself is missing) or `missing: bin/, shims/` (when partial
    // layout was created). Either is honest evidence of the failure.
    assert!(
        body.contains("Core health"),
        "missing `Core health` dimension; got: {body}"
    );
    assert!(
        body.contains("does not exist") || body.contains("missing:"),
        "expected Core health to flag layout gap (`does not exist` or `missing:`); got: {body}"
    );
}

#[test]
fn cogh_doctor_warns_when_tracker_version_missing() {
    let home = tempfile::tempdir().expect("temp home");
    let init = init_home(home.path());
    assert!(
        init.status.success(),
        "cogh init must succeed; got {:?}",
        init.status
    );
    // Remove the tracker/version file to force the warn-level marker.
    let tracker = home.path().join("tracker").join("version");
    if tracker.exists() {
        fs::remove_file(&tracker).expect("remove tracker version");
    }

    let out = run_cogh(home.path(), ["doctor"]);
    assert!(
        out.status.success(),
        "cogh doctor must still exit 0 when tracker is missing; got {:?}",
        out.status
    );
    let body = stdout(&out);
    // e74 WU4: tracker is now a Warn-level annotation under the
    // `Core health` dimension rather than a standalone warn marker.
    // The previous contract asserted `tracker/version missing`; we
    // accept either that exact string (if a Core-health Warn detail
    // mentions the tracker) or the WARN level marker that proves the
    // doctor correctly distinguishes a Warn from a Fail.
    assert!(
        body.contains("WARN") || body.contains("tracker/version missing"),
        "expected WARN marker or `tracker/version missing`; got: {body}"
    );
}

// ============================================================================
// REQ #8 "cogh reshim regenerates the shims directory"
// ============================================================================

#[test]
fn cogh_reshim_rejects_unpinned_home_instead_of_fake_success() {
    let home = tempfile::tempdir().expect("temp home");
    let init = init_home(home.path());
    assert!(
        init.status.success(),
        "init must succeed: {}",
        stdout(&init)
    );

    let out = run_cogh(home.path(), ["reshim"]);
    assert!(
        !out.status.success(),
        "reshim without an active version must fail"
    );
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("no active version"),
        "diagnostic must explain why no shims can be regenerated: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

// ============================================================================
// REQ #4 "cogh uninstall preserves other versions"
// ============================================================================

#[test]
fn cogh_uninstall_emits_recognisable_message_for_known_plugin() {
    let home = tempfile::tempdir().expect("temp home");
    let init = init_home(home.path());
    assert!(
        init.status.success(),
        "cogh init must succeed; got {:?}",
        init.status
    );

    let out = run_cogh(
        home.path(),
        ["uninstall", "mcp-server", "--version", "0.92.0"],
    );
    assert!(
        out.status.success(),
        "cogh uninstall must exit 0 (it's a stub that prints); got {:?}",
        out.status
    );
    let body = stdout(&out);
    assert!(
        body.contains("uninstall: plugin=mcp-server version=0.92.0"),
        "expected `uninstall: plugin=mcp-server version=0.92.0` descriptor; got: {body}"
    );
}

// ============================================================================
// REQ #10 "cogh list shows installed plugins" (lifecycle hook)
// ============================================================================

#[test]
fn cogh_list_reports_installed_plugins_after_init() {
    let home = tempfile::tempdir().expect("temp home");
    let init = init_home(home.path());
    assert!(
        init.status.success(),
        "cogh init must succeed; got {:?}",
        init.status
    );

    let out = run_cogh(home.path(), ["list"]);
    assert!(
        out.status.success(),
        "cogh list must exit 0; got {:?}",
        out.status
    );
    let body = stdout(&out);
    assert!(
        body.contains("Plugin"),
        "expected table header `Plugin`; got: {body}"
    );
    assert!(
        body.contains("Installed"),
        "expected column `Installed`; got: {body}"
    );
    assert!(
        body.contains("Latest Available"),
        "expected column `Latest Available`; got: {body}"
    );
    assert!(
        body.contains("(installed)"),
        "expected at least one `(installed)` row; got: {body}"
    );
}

// ============================================================================
// REQ #9 "cogh current reads the tracker" (lifecycle hook)
// ============================================================================

#[test]
fn cogh_current_reports_unpinned_state_on_initialised_home_without_tracker() {
    let home = tempfile::tempdir().expect("temp home");
    let init = init_home(home.path());
    assert!(
        init.status.success(),
        "cogh init must succeed; got {:?}",
        init.status
    );
    // Init does not write a tracker version by default — the empty state
    // is the lifecycle default we want to assert here.
    let tracker = home.path().join("tracker").join("version");
    if tracker.exists() {
        fs::remove_file(&tracker).expect("remove tracker version");
    }

    let out = run_cogh(home.path(), ["current"]);
    assert!(
        out.status.success(),
        "cogh current must exit 0; got {:?}",
        out.status
    );
    let trimmed = stdout(&out).trim().to_string();
    assert_eq!(
        trimmed, "(no version pinned)",
        "expected `(no version pinned)` after init without a tracker file; got: {trimmed:?}"
    );
}

// ============================================================================
// `cogh update` pin and plugin selection
// ============================================================================

/// Build a local staging directory. One release produces a single-object
/// `releases.json`; several produce the list form.
fn staging_with_releases(versions: &[&str]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("staging dir");
    let items: Vec<String> = versions
        .iter()
        .map(|version| {
            let asset = format!("bundle-{version}-x86_64-unknown-linux-gnu.yaml");
            format!(
                r#"{{
  "tag_name": "v{version}",
  "draft": false,
  "prerelease": false,
  "assets": [
    {{ "name": "{asset}", "browser_download_url": "https://example.invalid/{asset}" }}
  ]
}}"#
            )
        })
        .collect();
    let json = if items.len() == 1 {
        items[0].clone()
    } else {
        format!("[{}]", items.join(","))
    };
    fs::write(dir.path().join("releases.json"), json).expect("write releases.json");
    dir
}

#[test]
fn cogh_update_dry_run_respects_lockfile_pin_offline() {
    let project = tempfile::tempdir().expect("project dir");
    let home = tempfile::tempdir().expect("cogh home");
    let staging = staging_with_releases(&["0.95.0"]);
    let staging_arg = staging.path().to_str().unwrap();

    // Control: without a pin, the current valid selection is preserved.
    let control = run_cogh_in(
        project.path(),
        home.path(),
        &[
            "update",
            "mcp-server",
            "--staging",
            staging_arg,
            "--dry-run",
        ],
    );
    assert!(
        control.status.success(),
        "unpinned preview must succeed; stderr: {}",
        String::from_utf8_lossy(&control.stderr)
    );
    assert!(
        stdout(&control).contains("would install 0.95.0"),
        "unpinned preview must announce the staging release; got: {}",
        stdout(&control)
    );

    // Pinned to 0.94.0 while only 0.95.0 is staged: the pin governs.
    fs::write(
        project.path().join(".cognicode.lock"),
        r#"{"plugins":{"mcp-server":"0.94.0"}}"#,
    )
    .expect("write lockfile");
    let locked = run_cogh_in(
        project.path(),
        home.path(),
        &[
            "update",
            "mcp-server",
            "--staging",
            staging_arg,
            "--dry-run",
        ],
    );
    assert!(
        !locked.status.success(),
        "a pin to an unavailable version must be rejected; stdout: {}",
        stdout(&locked)
    );
    assert!(
        String::from_utf8_lossy(&locked.stderr).contains("0.94.0"),
        "error must name the pinned version; stderr: {}",
        String::from_utf8_lossy(&locked.stderr)
    );
    assert!(
        !stdout(&locked).contains("would install"),
        "rejected preview must not announce an installation; stdout: {}",
        stdout(&locked)
    );
    assert!(
        !stdout(&locked).contains("0.95.0"),
        "rejected preview must not announce the wrong version; stdout: {}",
        stdout(&locked)
    );

    // Unknown plugin: rejected explicitly, no success announcement.
    let unknown = run_cogh_in(
        project.path(),
        home.path(),
        &[
            "update",
            "absent-plugin-example",
            "--staging",
            staging_arg,
            "--dry-run",
        ],
    );
    assert!(
        !unknown.status.success(),
        "unknown plugin must not succeed; stdout: {}",
        stdout(&unknown)
    );
    assert!(
        !stdout(&unknown).contains("would install"),
        "unknown plugin must not announce success; stdout: {}",
        stdout(&unknown)
    );
    let unknown_err = String::from_utf8_lossy(&unknown.stderr);
    assert!(
        unknown_err.contains("unknown plugin") || unknown_err.contains("absent-plugin-example"),
        "error must identify the unknown plugin; stderr: {unknown_err}"
    );
}

#[test]
fn cogh_update_dry_run_honours_available_pin_from_two_version_staging() {
    let project = tempfile::tempdir().expect("project dir");
    let home = tempfile::tempdir().expect("cogh home");
    let staging = staging_with_releases(&["0.95.0", "0.94.0"]);
    fs::write(
        project.path().join(".cognicode.lock"),
        r#"{"plugins":{"mcp-server":"0.94.0"}}"#,
    )
    .expect("write lockfile");

    let out = run_cogh_in(
        project.path(),
        home.path(),
        &[
            "update",
            "mcp-server",
            "--staging",
            staging.path().to_str().unwrap(),
            "--dry-run",
        ],
    );
    assert!(
        out.status.success(),
        "an available pin must resolve; stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let body = stdout(&out);
    assert!(
        body.contains("would install 0.94.0"),
        "announced version must be the pin; got: {body}"
    );
    assert!(
        !body.contains("would install 0.95.0"),
        "newer release must not override the pin; got: {body}"
    );
}
