//! PRF-F6-W3-bis-SBOM: contract test for `build-sboms-for-lane.sh`.
//!
//! Closes the second half of the bug surfaced by Actions run
//! #35995529045: even after the lane-name contract was fixed, the
//! flatten step still failed because the per-binary SBOMs the
//! script expects never reached the lane artifacts. The cause was
//! that the workflow's SBOM step (`cargo cyclonedx --format json`
//! from the workspace root) produces no file, and the upload path
//! (`crates/*.cdx.json`) is a one-level glob that does not match
//! the layout where cargo-cyclonedx actually writes per-binary
//! SBOMs (`crates/<crate>/<bin>_bin.cdx.json`).
//!
//! QMR-21 adds the provisioning split on top of that contract:
//!
//! 1. **Provision once, pin the version.** `provision-sbom-generator.sh`
//!    prepares the explicit version in `scripts/ci/cargo-cyclonedx.version`
//!    (installing only from that stage) and reports `preparation_ms`.
//!    `build-sboms-for-lane.sh` never installs: absence exits fast with a
//!    diagnostic (exit 2) and a version discrepancy exits 3, so the
//!    delivery lane stops before generating anything.
//! 2. **Minimal data for format, selection and names.** The layout,
//!    cleanup, metadata-format and diagnostic tests run against a tiny
//!    fixture workspace and a stub generator, one per distinct crate, with
//!    no network and no real toolchain build.
//! 3. **One real distribution test.** A single test runs the real
//!    `cargo-cyclonedx` (prepared by the lane provision stage) against a
//!    private copy of the workspace and validates the three canonical
//!    artifacts, their CycloneDX metadata and the stray-file cleanup. It
//!    is the only test that invokes the real generator, so the suite never
//!    races three parallel generator builds or three implicit installs.
//! 4. **Isolation.** Every test owns its own temp workspace; the real
//!    distribution copy excludes build output and previous SBOMs, and the
//!    repository tree sees nothing.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Duration;

use tempfile::TempDir;

fn repo_root() -> PathBuf {
    let mut p = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    p.pop();
    p.pop();
    p
}

fn sbom_script() -> PathBuf {
    repo_root().join("scripts/ci/build-sboms-for-lane.sh")
}

fn provision_script() -> PathBuf {
    repo_root().join("scripts/ci/provision-sbom-generator.sh")
}

/// The explicit generator version the lane provision stage prepares.
fn pinned_generator_version() -> String {
    let path = repo_root().join("scripts/ci/cargo-cyclonedx.version");
    let text =
        fs::read_to_string(&path).unwrap_or_else(|e| panic!("read pin {}: {e}", path.display()));
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with('#'))
        .and_then(|line| line.split_whitespace().next())
        .map(str::to_string)
        .unwrap_or_else(|| panic!("{} must declare a version", path.display()))
}

// TIER1_PLATFORMS is x86_64-only until TF-7 provisions aarch64
// (release_contract.rs). Restore the second element when the lane
// exists. The SBOM contract is per-lane, so a single target is enough
// to pin it; a second would be a coverage gain, not a correctness
// requirement.
const TIER1_TRIPLES: &[&str] = &["x86_64-unknown-linux-gnu"];
const PUBLISHED_COMPONENTS: &[&str] = &["cogh", "cognicode", "cognicode-mcp"];

/// Directories that are build output or tooling state, never workspace
/// source: copying them would cost time and carry nothing the tool reads.
const NOT_WORKSPACE_SOURCE: &[&str] = &["target", "node_modules", ".git", "pkg"];

// -------------------------------------------------------------------
// Stub generator environment (minimal data, no network, no real tool)
// -------------------------------------------------------------------

/// A fake `cargo-cyclonedx` that reports a version, writes the per-bin
/// SBOM files cargo-cyclonedx would write, and records which crate it was
/// invoked for. Modes: `normal`, `defective` (omits `cognicode_bin`),
/// `fail` (non-zero exit).
const STUB_GENERATOR: &str = r##"#!/usr/bin/env bash
set -euo pipefail
if [[ "${1:-}" == "cyclonedx" && "${2:-}" == "--version" ]]; then
  echo "cargo-cyclonedx-cyclonedx ${SBOM_STUB_VERSION:?}"
  exit 0
fi
if [[ "${1:-}" == "cyclonedx" ]]; then
  shift
fi
if [[ " $* " == *" --format json "* && " $* " == *" --describe binaries "* ]]; then
  crate="$(basename "$PWD")"
  mode="${SBOM_STUB_MODE:-normal}"
  if [[ "${mode}" == "fail" ]]; then
    echo "stub generator failed on purpose" >&2
    exit 1
  fi
  emit() {
    local bin="$1"
    printf '{"bomFormat":"CycloneDX","specVersion":"1.5","metadata":{"component":{"type":"application","name":"%s"}},"components":[{"type":"library","name":"stub-dependency"}]}\n' "${bin}" > "${bin}_bin.cdx.json"
  }
  case "${crate}" in
    cognicode-cli)
      emit cogh
      if [[ "${mode}" != "defective" ]]; then emit cognicode; fi
      emit cognicode-release
      ;;
    cognicode-mcp)
      emit cognicode-mcp
      emit mcp-client
      ;;
    *)
      echo "stub generator: unexpected crate ${crate}" >&2
      exit 1
      ;;
  esac
  echo "${crate}" >> "${SBOM_STUB_INVOCATIONS_LOG:?}"
  exit 0
fi
echo "stub generator: unsupported arguments: $*" >&2
exit 1
"##;

/// A fake `cargo`: forwards `cyclonedx` to the stub generator, records any
/// `install` attempt (and can simulate success by materializing the stub
/// under `CARGO_INSTALL_ROOT/bin`), and refuses everything else.
const STUB_CARGO: &str = r##"#!/usr/bin/env bash
set -euo pipefail
if [[ "${1:-}" == "install" ]]; then
  shift
  printf 'install %s\n' "$*" >> "${SBOM_STUB_INSTALL_LOG:?}"
  if [[ "${SBOM_STUB_INSTALL_MODE:-ok}" == "fail" ]]; then
    echo "stub cargo install failed on purpose" >&2
    exit 1
  fi
  root="${CARGO_INSTALL_ROOT:?the test must isolate the install root}"
  mkdir -p "${root}/bin"
  cp "${SBOM_STUB_GENERATOR_SOURCE:?}" "${root}/bin/cargo-cyclonedx"
  chmod +x "${root}/bin/cargo-cyclonedx"
  exit 0
fi
if [[ "${1:-}" == "cyclonedx" ]]; then
  shift
  exec cargo-cyclonedx cyclonedx "$@"
fi
echo "stub cargo: unsupported arguments: $*" >&2
exit 1
"##;

fn write_executable(path: &Path, contents: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap_or_else(|e| panic!("create {}: {e}", parent.display()));
    }
    fs::write(path, contents).unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
    use std::os::unix::fs::PermissionsExt;
    let mut permissions = fs::metadata(path).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).unwrap();
}

struct CommandResult {
    success: bool,
    code: Option<i32>,
    stdout: String,
    stderr: String,
    combined: String,
    duration: Duration,
}

fn run_command(mut command: Command) -> CommandResult {
    let started = std::time::Instant::now();
    let output: Output = command.output().expect("spawn script under test");
    let duration = started.elapsed();
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    let combined = format!("{stdout}{stderr}");
    CommandResult {
        success: output.status.success(),
        code: output.status.code(),
        stdout,
        stderr,
        combined,
        duration,
    }
}

/// Isolated toolchain environment: private PATH, HOME, install root and
/// logs. Nothing in these tests can reach the operator's installation.
struct StubEnv {
    dir: TempDir,
}

impl StubEnv {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("stub env temp dir");
        let env = Self { dir };
        fs::create_dir_all(env.home()).unwrap();
        fs::create_dir_all(env.install_root()).unwrap();
        fs::write(env.install_log(), "").unwrap();
        fs::write(env.invocations_log(), "").unwrap();
        write_executable(&env.generator_source(), STUB_GENERATOR);
        env
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    fn home(&self) -> PathBuf {
        self.root().join("home")
    }

    fn install_root(&self) -> PathBuf {
        self.root().join("install-root")
    }

    fn generator_source(&self) -> PathBuf {
        self.root().join("generator-source.sh")
    }

    fn install_log(&self) -> PathBuf {
        self.root().join("install.log")
    }

    fn invocations_log(&self) -> PathBuf {
        self.root().join("invocations.log")
    }

    /// PATH with a pinned stub generator already prepared.
    fn prepared_path(&self) -> String {
        let bin = self.root().join("prepared-bin");
        write_executable(&bin.join("cargo-cyclonedx"), STUB_GENERATOR);
        write_executable(&bin.join("cargo"), STUB_CARGO);
        format!(
            "{}:{}:/usr/bin:/bin",
            bin.display(),
            self.install_root().join("bin").display()
        )
    }

    /// PATH without cargo-cyclonedx; only a recording cargo stub exists.
    fn unprovisioned_path(&self) -> String {
        let bin = self.root().join("unprovisioned-bin");
        write_executable(&bin.join("cargo"), STUB_CARGO);
        format!("{}:/usr/bin:/bin", bin.display())
    }

    /// PATH where `cargo install` can materialize the pinned stub into
    /// `CARGO_INSTALL_ROOT/bin`, which is already on PATH for verification.
    fn provision_path(&self) -> String {
        let bin = self.root().join("provision-bin");
        write_executable(&bin.join("cargo"), STUB_CARGO);
        format!(
            "{}:{}:/usr/bin:/bin",
            bin.display(),
            self.install_root().join("bin").display()
        )
    }

    fn configure(
        &self,
        command: &mut Command,
        path: &str,
        version: &str,
        mode: &str,
        install_mode: &str,
    ) {
        command
            .env("PATH", path)
            .env("HOME", self.home())
            .env("SBOM_STUB_VERSION", version)
            .env("SBOM_STUB_MODE", mode)
            .env("SBOM_STUB_INSTALL_MODE", install_mode)
            .env("SBOM_STUB_INSTALL_LOG", self.install_log())
            .env("SBOM_STUB_INVOCATIONS_LOG", self.invocations_log())
            .env("SBOM_STUB_GENERATOR_SOURCE", self.generator_source())
            .env("CARGO_INSTALL_ROOT", self.install_root());
    }

    fn run_build(
        &self,
        path: &str,
        root: &Path,
        target: &str,
        version: &str,
        mode: &str,
        install_mode: &str,
    ) -> CommandResult {
        let mut command = Command::new("bash");
        command.arg(sbom_script()).arg(target).arg(root);
        self.configure(&mut command, path, version, mode, install_mode);
        run_command(command)
    }

    fn run_provision(
        &self,
        path: &str,
        argument: Option<&str>,
        version: &str,
        install_mode: &str,
    ) -> CommandResult {
        let mut command = Command::new("bash");
        command.arg(provision_script());
        if let Some(argument) = argument {
            command.arg(argument);
        }
        self.configure(&mut command, path, version, "normal", install_mode);
        run_command(command)
    }

    fn install_calls(&self) -> Vec<String> {
        fs::read_to_string(self.install_log())
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }

    fn generator_invocations(&self) -> Vec<String> {
        fs::read_to_string(self.invocations_log())
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }
}

// -------------------------------------------------------------------
// Minimal workspace fixture (layout, names, selection, formatting)
// -------------------------------------------------------------------

/// Tiny stand-in for the repository workspace: only the crate directories
/// the published component map names, plus an unrelated crate for stray
/// SBOM cleanup. No manifests or sources are needed because the stub
/// generator answers the script directly.
struct MinimalWorkspace {
    dir: TempDir,
}

impl MinimalWorkspace {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("minimal workspace temp dir");
        for crate_dir in ["cognicode-cli", "cognicode-mcp", "unrelated"] {
            fs::create_dir_all(dir.path().join("crates").join(crate_dir)).unwrap();
        }
        Self { dir }
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    fn canonical_path(&self, component: &str, target: &str) -> PathBuf {
        self.root()
            .join(format!("crates/{component}-{target}.cdx.json"))
    }

    fn canonical_sbom_paths(&self, target: &str) -> Vec<PathBuf> {
        PUBLISHED_COMPONENTS
            .iter()
            .map(|component| self.canonical_path(component, target))
            .collect()
    }
}

// -------------------------------------------------------------------
// Layer 1: script execution and selection with minimal data
// -------------------------------------------------------------------

/// With a prepared pinned generator the script produces exactly the three
/// canonical SBOMs, invokes the generator once per distinct crate (never
/// once per component) and reports the generator version and execution
/// time separately from provisioning.
#[test]
fn prf_f6_w3_bis_sbom_script_produces_canonical_layout() {
    let pin = pinned_generator_version();
    let target = TIER1_TRIPLES[0];
    let env = StubEnv::new();
    let path = env.prepared_path();
    let workspace = MinimalWorkspace::new();

    let result = env.run_build(&path, workspace.root(), target, &pin, "normal", "ok");
    assert!(
        result.success,
        "build-sboms-for-lane.sh failed for target={target}; output:\n{}",
        result.combined
    );

    for expected in workspace.canonical_sbom_paths(target) {
        assert!(
            result
                .stdout
                .contains(&format!("staged {}", expected.display())),
            "script output missing the staged marker for {}; got:\n{}",
            expected.display(),
            result.combined
        );
        assert!(
            expected.exists(),
            "missing canonical SBOM {} after running the script",
            expected.display()
        );
        let bytes = fs::metadata(&expected).unwrap().len();
        assert!(
            bytes > 50,
            "canonical SBOM {} is suspiciously small ({bytes} bytes)",
            expected.display()
        );
    }

    let invocations = env.generator_invocations();
    assert_eq!(
        invocations,
        vec!["cognicode-cli".to_string(), "cognicode-mcp".to_string()],
        "the generator must run once per distinct crate, not once per published component"
    );
    assert!(
        result.combined.contains(&format!("version={pin}")),
        "the prepared generator version must be identified in the output:\n{}",
        result.combined
    );
    assert!(
        result.combined.contains("execution_ms="),
        "execution time must be recorded separately:\n{}",
        result.combined
    );
    assert!(
        !result.combined.contains("preparation_ms="),
        "the build stage must not report preparation time as its own:\n{}",
        result.combined
    );
    assert!(
        env.install_calls().is_empty(),
        "the build script must never install the generator, even when it is already prepared"
    );
}

/// Spurious per-bin SBOMs and stale per-crate SBOMs must not survive into
/// the workspace tree. Minimal fixture data pins the selection/cleanup rule.
#[test]
fn prf_f6_w3_bis_sbom_script_cleans_up_non_published_bin_sboms() {
    let pin = pinned_generator_version();
    let target = TIER1_TRIPLES[0];
    let env = StubEnv::new();
    let path = env.prepared_path();
    let workspace = MinimalWorkspace::new();
    let stub = br#"{"bomFormat":"CycloneDX","specVersion":"1.5","components":[]}"#;

    let spurious_path = workspace
        .root()
        .join("crates/cognicode-mcp/mcp-client_bin.cdx.json");
    let release_spurious = workspace
        .root()
        .join("crates/cognicode-cli/cognicode-release_bin.cdx.json");
    let unrelated_spurious = workspace
        .root()
        .join("crates/unrelated/explorer-api_bin.cdx.json");
    let stale_per_crate = workspace
        .root()
        .join("crates/cognicode-cli/cognicode-cli.cdx.json");
    for planted in [
        &spurious_path,
        &release_spurious,
        &unrelated_spurious,
        &stale_per_crate,
    ] {
        fs::write(planted, stub).unwrap();
    }

    let result = env.run_build(&path, workspace.root(), target, &pin, "normal", "ok");
    assert!(
        result.success,
        "script failed; output:\n{}",
        result.combined
    );

    for planted in [
        &spurious_path,
        &release_spurious,
        &unrelated_spurious,
        &stale_per_crate,
    ] {
        assert!(
            !planted.exists(),
            "stale/stray SBOM {} was not cleaned up; selection must remove non-published and per-crate leftovers",
            planted.display()
        );
    }
    for expected in workspace.canonical_sbom_paths(target) {
        assert!(
            expected.exists(),
            "cleanup removed a canonical SBOM {}",
            expected.display()
        );
    }
}

// -------------------------------------------------------------------
// Layer 2: SBOM format and metadata with minimal data
// -------------------------------------------------------------------

/// Each generated SBOM must be valid CycloneDX JSON and have a
/// `metadata.component.name` matching the published binary. This runs on
/// minimal fixture data; the real distribution check below pins the full
/// transitive dependency catalogue.
#[test]
fn prf_f6_w3_bis_sbom_script_generated_sboms_have_correct_metadata() {
    let pin = pinned_generator_version();
    let target = TIER1_TRIPLES[0];
    let env = StubEnv::new();
    let path = env.prepared_path();
    let workspace = MinimalWorkspace::new();

    let result = env.run_build(&path, workspace.root(), target, &pin, "normal", "ok");
    assert!(
        result.success,
        "script failed; output:\n{}",
        result.combined
    );

    for component in PUBLISHED_COMPONENTS {
        let path = workspace.canonical_path(component, target);
        let text =
            fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        let value: serde_json::Value = serde_json::from_str(&text)
            .unwrap_or_else(|e| panic!("{} is not valid JSON: {e}", path.display()));
        assert_eq!(
            value["bomFormat"].as_str(),
            Some("CycloneDX"),
            "{}: bomFormat must be CycloneDX",
            path.display()
        );
        let spec = value["specVersion"].as_str().unwrap_or("");
        assert!(
            spec.starts_with("1."),
            "{}: specVersion must be 1.x, got {spec}",
            path.display()
        );
        let name = value["metadata"]["component"]["name"]
            .as_str()
            .unwrap_or_else(|| panic!("{}: metadata.component.name missing", path.display()));
        assert_eq!(
            name,
            *component,
            "{}: metadata.component.name={name} does not match published stem {component}",
            path.display()
        );
        assert_eq!(
            value["metadata"]["component"]["type"].as_str(),
            Some("application"),
            "{}: metadata.component.type must be 'application' for a binary SBOM",
            path.display()
        );
        let count = value["components"].as_array().map(|a| a.len()).unwrap_or(0);
        assert!(
            count >= 1,
            "{}: components array must catalogue at least one dependency",
            path.display()
        );
    }
}

// -------------------------------------------------------------------
// Provisioning diagnostics and timing
// -------------------------------------------------------------------

/// The build script never installs and never generates when the generator
/// is absent: it fails fast with a diagnostic that names the pin and the
/// provision stage.
#[test]
fn prf_f6_w3_bis_sbom_script_fails_fast_when_generator_is_absent() {
    let pin = pinned_generator_version();
    let target = TIER1_TRIPLES[0];
    let env = StubEnv::new();
    let path = env.unprovisioned_path();
    let workspace = MinimalWorkspace::new();

    let result = env.run_build(&path, workspace.root(), target, &pin, "normal", "ok");

    assert!(!result.success, "a missing generator must fail the lane");
    assert_eq!(
        result.code,
        Some(2),
        "absence must be its own fast diagnostic (exit 2), got {:?}:\n{}",
        result.code,
        result.combined
    );
    assert!(
        result.duration < Duration::from_secs(5),
        "absence diagnostic must be fast, took {:?}",
        result.duration
    );
    assert!(
        result.stderr.contains("cargo-cyclonedx is not prepared"),
        "the diagnostic must name the missing tool:\n{}",
        result.combined
    );
    assert!(
        result.stderr.contains(&pin),
        "the diagnostic must identify the pinned version:\n{}",
        result.combined
    );
    assert!(
        result.stderr.contains("provision-sbom-generator.sh"),
        "the diagnostic must point at the provision stage:\n{}",
        result.combined
    );
    assert!(
        env.install_calls().is_empty(),
        "the build script must never attempt to install tools"
    );
    assert!(
        env.generator_invocations().is_empty(),
        "no generator invocation may happen without a prepared tool"
    );
    for expected in workspace.canonical_sbom_paths(target) {
        assert!(
            !expected.exists(),
            "a failed run must not stage {}",
            expected.display()
        );
    }
}

/// The provision --check mode reports absence without installing.
#[test]
fn prf_f6_provision_check_fails_fast_when_generator_is_absent() {
    let pin = pinned_generator_version();
    let env = StubEnv::new();
    let path = env.unprovisioned_path();

    let result = env.run_provision(&path, Some("--check"), &pin, "ok");

    assert!(
        !result.success,
        "check must fail when the generator is absent"
    );
    assert_eq!(result.code, Some(2), "output:\n{}", result.combined);
    assert!(
        result.combined.contains("cargo-cyclonedx is not prepared"),
        "the check must name the missing tool:\n{}",
        result.combined
    );
    assert!(
        env.install_calls().is_empty(),
        "--check must never install anything"
    );
}

/// A present generator reporting another version is a real discrepancy,
/// distinct from absence: it exits 3, names both versions and never installs.
#[test]
fn prf_f6_w3_bis_sbom_script_separates_version_discrepancy_from_absence() {
    let pin = pinned_generator_version();
    let mismatched = "9.9.9-not-pinned";
    let target = TIER1_TRIPLES[0];
    let env = StubEnv::new();
    let path = env.prepared_path();
    let workspace = MinimalWorkspace::new();

    let build = env.run_build(&path, workspace.root(), target, mismatched, "normal", "ok");
    assert!(!build.success, "a version discrepancy must fail the lane");
    assert_eq!(
        build.code,
        Some(3),
        "a discrepancy must be distinct from absence (exit 3), got {:?}:\n{}",
        build.code,
        build.combined
    );
    assert!(
        build.stderr.contains("version mismatch"),
        "the diagnostic must classify the discrepancy:\n{}",
        build.combined
    );
    assert!(
        build.stderr.contains(mismatched) && build.stderr.contains(&pin),
        "the diagnostic must name found and pinned versions:\n{}",
        build.combined
    );
    assert!(
        env.generator_invocations().is_empty(),
        "a mismatched generator must not generate SBOMs"
    );

    let provision = env.run_provision(&path, None, mismatched, "ok");
    assert!(
        !provision.success,
        "provision must stop on a version discrepancy"
    );
    assert_eq!(provision.code, Some(3), "output:\n{}", provision.combined);
    assert!(
        provision.stderr.contains("version mismatch"),
        "output:\n{}",
        provision.combined
    );
    assert!(
        env.install_calls().is_empty(),
        "a discrepancy must not be silently overwritten by an install"
    );
}

/// First provision installs the exact pinned version once and records
/// preparation time; the second (warm) provision reuses it without another
/// install and records preparation time separately from build execution.
#[test]
fn prf_f6_provision_prepares_pinned_generator_once_and_reuses_it_warm() {
    let pin = pinned_generator_version();
    let target = TIER1_TRIPLES[0];
    let env = StubEnv::new();
    let path = env.provision_path();

    let first = env.run_provision(&path, None, &pin, "ok");
    assert!(first.success, "first provision failed:\n{}", first.combined);
    assert!(
        first
            .combined
            .contains(&format!("action=installed version={pin} preparation_ms=")),
        "first provision must identify the installed version and preparation time:\n{}",
        first.combined
    );
    assert!(
        env.install_root().join("bin/cargo-cyclonedx").is_file(),
        "the pinned generator must be materialized in the isolated install root"
    );
    let installs = env.install_calls();
    assert_eq!(
        installs.len(),
        1,
        "expected one install call, got {installs:?}"
    );
    assert!(
        installs[0].contains("install cargo-cyclonedx")
            && installs[0].contains(&format!("--version {pin}"))
            && installs[0].contains("--locked"),
        "the provision stage must install the exact pinned version with --locked: {:?}",
        installs[0]
    );

    let second = env.run_provision(&path, None, &pin, "ok");
    assert!(
        second.success,
        "warm provision failed:\n{}",
        second.combined
    );
    assert!(
        second
            .combined
            .contains(&format!("action=reused version={pin} preparation_ms=")),
        "warm provision must reuse the prepared generator and report preparation time:\n{}",
        second.combined
    );
    assert_eq!(
        env.install_calls().len(),
        1,
        "a warm provision must not reinstall the generator"
    );

    let workspace = MinimalWorkspace::new();
    let build = env.run_build(&path, workspace.root(), target, &pin, "normal", "ok");
    assert!(
        build.success,
        "build after provision failed:\n{}",
        build.combined
    );
    assert!(
        build.combined.contains(&format!("version={pin}")),
        "build must report the identified version:\n{}",
        build.combined
    );
    assert!(
        build.combined.contains("execution_ms="),
        "build must report execution time:\n{}",
        build.combined
    );
    assert!(
        !build.combined.contains("preparation_ms="),
        "build timing must be separate from preparation timing:\n{}",
        build.combined
    );
    assert_eq!(
        env.install_calls().len(),
        1,
        "building after provisioning must never install tools"
    );
}

/// When the provision stage cannot install the pinned tool, the lane stops
/// loudly and emits no success marker.
#[test]
fn prf_f6_provision_stops_the_lane_when_install_fails() {
    let pin = pinned_generator_version();
    let env = StubEnv::new();
    let path = env.provision_path();

    let result = env.run_provision(&path, None, &pin, "fail");

    assert!(!result.success, "failed install must stop the lane");
    assert!(
        result
            .stderr
            .contains("failed to install pinned cargo-cyclonedx"),
        "the diagnostic must name the failed provisioning:\n{}",
        result.combined
    );
    assert!(
        result.stderr.contains(&pin),
        "the diagnostic must identify the pinned version:\n{}",
        result.combined
    );
    assert!(
        !env.install_root().join("bin/cargo-cyclonedx").exists(),
        "a failed install must not leave a generator"
    );
    assert!(
        !result.combined.contains("sbom-generator: action="),
        "a failed provision must not emit a success marker:\n{}",
        result.combined
    );
    assert_eq!(env.install_calls().len(), 1);
}

/// A generator that exits 0 but omits an expected per-binary SBOM stops the
/// lane and leaves no partial canonical artifact set.
#[test]
fn prf_f6_w3_bis_sbom_script_stops_when_generator_output_is_defective() {
    let pin = pinned_generator_version();
    let target = TIER1_TRIPLES[0];
    let env = StubEnv::new();
    let path = env.prepared_path();
    let workspace = MinimalWorkspace::new();

    let result = env.run_build(&path, workspace.root(), target, &pin, "defective", "ok");

    assert!(
        !result.success,
        "defective generator output must fail the lane"
    );
    assert_eq!(result.code, Some(1), "output:\n{}", result.combined);
    assert!(
        result
            .stderr
            .contains("did not produce the expected per-binary SBOMs"),
        "the diagnostic must name the artifact failure:\n{}",
        result.combined
    );
    assert!(
        result.combined.contains("cognicode_bin.cdx.json"),
        "the missing artifact must be named:\n{}",
        result.combined
    );
    for expected in workspace.canonical_sbom_paths(target) {
        assert!(
            !expected.exists(),
            "defective output must not leave a partial canonical SBOM {}",
            expected.display()
        );
    }
}

/// Static pin: the build script never installs; only the provision stage
/// does, at the version pinned in `cargo-cyclonedx.version`.
#[test]
fn prf_f6_w3_bis_sbom_build_script_never_installs_tools() {
    let build = fs::read_to_string(sbom_script()).unwrap();
    let live_build: String = build
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !live_build.contains("cargo install"),
        "build-sboms-for-lane.sh must never install tools; only the provision stage may"
    );
    let provision = fs::read_to_string(provision_script()).unwrap();
    let live_provision: String = provision
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        live_provision.contains("cargo install cargo-cyclonedx --version"),
        "the provision stage must install the explicit pinned version"
    );
    let pin = pinned_generator_version();
    assert!(
        !pin.is_empty() && pin.chars().all(|c| c.is_ascii_digit() || c == '.'),
        "cargo-cyclonedx.version must hold an explicit version, got {pin:?}"
    );
    assert!(
        build.contains("version=${GENERATOR_VERSION}"),
        "the build script must print the version it used"
    );
}

// -------------------------------------------------------------------
// Real distribution test: one private full workspace, one generator run
// -------------------------------------------------------------------

/// A private copy of the workspace: the manifests, the lockfile, the
/// toolchain pin and every crate. It lives in a temp dir that is removed
/// when the value drops, on every exit path, so nothing needs a cleanup
/// guard and nothing is shared with the other tests.
struct PrivateWorkspace {
    dir: TempDir,
}

impl PrivateWorkspace {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("a private workspace needs a temp dir");
        let source = repo_root();
        for file in [
            "Cargo.toml",
            "Cargo.lock",
            "rust-toolchain.toml",
            ".cargo/config.toml",
        ] {
            copy_file(&source.join(file), &dir.path().join(file));
        }
        copy_tree(&source.join("crates"), &dir.path().join("crates"));
        Self { dir }
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    /// Set of canonical SBOM paths the script must produce.
    fn canonical_sbom_paths(&self, target: &str) -> Vec<PathBuf> {
        PUBLISHED_COMPONENTS
            .iter()
            .map(|c| self.root().join(format!("crates/{c}-{target}.cdx.json")))
            .collect()
    }

    /// Run the real SBOM script for the given rust target against this copy.
    fn run_sbom_script(&self, target: &str) -> CommandResult {
        let mut command = Command::new("bash");
        command.arg(sbom_script()).arg(target).arg(self.root());
        run_command(command)
    }
}

fn copy_file(from: &Path, to: &Path) {
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent).unwrap_or_else(|e| panic!("create {}: {e}", parent.display()));
    }
    // `fs::copy` follows symlinks: the crates' LICENSE files are links to
    // the root licenses, and the copy gets their content.
    fs::copy(from, to)
        .unwrap_or_else(|e| panic!("copy {} -> {}: {e}", from.display(), to.display()));
}

/// Copy a directory tree, leaving out build output and any SBOM a previous
/// run of the tool left behind (the copy must start without them).
fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap_or_else(|e| panic!("create {}: {e}", to.display()));
    for entry in fs::read_dir(from).unwrap_or_else(|e| panic!("read {}: {e}", from.display())) {
        let entry = entry.unwrap_or_else(|e| panic!("entry of {}: {e}", from.display()));
        let name = entry.file_name();
        let name_text = name.to_string_lossy();
        let path = entry.path();
        // `metadata` (not `file_type`) so a symlink is judged by what it
        // points at.
        let meta = fs::metadata(&path).unwrap_or_else(|e| panic!("stat {}: {e}", path.display()));
        if meta.is_dir() {
            if !NOT_WORKSPACE_SOURCE.contains(&name_text.as_ref()) {
                copy_tree(&path, &to.join(&name));
            }
        } else if !name_text.ends_with(".cdx.json") && !name_text.ends_with(".cdx.xml") {
            copy_file(&path, &to.join(&name));
        }
    }
}

/// The single real distribution test. It runs the actual generator (prepared
/// by the lane provision stage at the pinned version) against a private
/// workspace copy, validates the three canonical artifacts and their
/// CycloneDX metadata, and proves the stray-file cleanup. It is the only
/// test invoking the real tool, so no three parallel generator builds and no
/// implicit installations can happen.
#[test]
fn prf_f6_w3_bis_sbom_distribution_run_validates_three_artifacts_and_cleanup() {
    let pin = pinned_generator_version();
    let target = TIER1_TRIPLES[0];
    let workspace = PrivateWorkspace::new();
    let stub = br#"{"bomFormat":"CycloneDX","specVersion":"1.5","components":[]}"#;

    // Plant the leftovers a previous run or another bin would leave behind.
    let planted = [
        workspace
            .root()
            .join("crates/cognicode-mcp/mcp-client_bin.cdx.json"),
        workspace
            .root()
            .join("crates/cognicode-cli/cognicode-release_bin.cdx.json"),
        workspace
            .root()
            .join("crates/cognicode-cli/cognicode-cli.cdx.json"),
        workspace
            .root()
            .join("crates/cognicode-core/explorer-api_bin.cdx.json"),
    ];
    for path in &planted {
        fs::write(path, stub).unwrap();
    }

    let result = workspace.run_sbom_script(target);
    assert!(
        result.success,
        "real distribution run failed; the lane provision stage must prepare cargo-cyclonedx {pin}; output:\n{}",
        result.combined
    );
    assert!(
        result.combined.contains(&format!("version={pin}")),
        "real run must identify the pinned generator version:\n{}",
        result.combined
    );
    assert!(
        result.combined.contains("execution_ms="),
        "real run must record execution time separately:\n{}",
        result.combined
    );
    assert!(
        !result.combined.contains("Installing cargo-cyclonedx"),
        "the real build stage must never install the generator:\n{}",
        result.combined
    );

    let mut sboms: HashMap<String, serde_json::Value> = HashMap::new();
    for expected in workspace.canonical_sbom_paths(target) {
        let stem = expected
            .file_name()
            .unwrap()
            .to_string_lossy()
            .trim_end_matches(&format!("-{target}.cdx.json"))
            .to_string();
        assert!(
            result
                .stdout
                .contains(&format!("staged {}", expected.display())),
            "script output missing the staged marker for {}; got:\n{}",
            expected.display(),
            result.combined
        );
        assert!(
            expected.exists(),
            "missing canonical SBOM {} after running the script",
            expected.display()
        );
        let bytes = fs::metadata(&expected).unwrap().len();
        assert!(
            bytes > 1000,
            "canonical SBOM {} is suspiciously small ({} bytes)",
            expected.display(),
            bytes
        );
        let text = fs::read_to_string(&expected)
            .unwrap_or_else(|e| panic!("read {}: {e}", expected.display()));
        let value: serde_json::Value = serde_json::from_str(&text)
            .unwrap_or_else(|e| panic!("{} is not valid JSON: {e}", expected.display()));
        assert_eq!(
            value["bomFormat"].as_str(),
            Some("CycloneDX"),
            "{}: bomFormat must be CycloneDX",
            expected.display()
        );
        let spec = value["specVersion"].as_str().unwrap_or("");
        assert!(
            spec.starts_with("1."),
            "{}: specVersion must be 1.x, got {spec}",
            expected.display()
        );
        let name = value["metadata"]["component"]["name"]
            .as_str()
            .unwrap_or_else(|| panic!("{}: metadata.component.name missing", expected.display()));
        assert_eq!(
            name,
            stem,
            "{}: metadata.component.name={name} does not match published stem {stem}",
            expected.display()
        );
        assert_eq!(
            value["metadata"]["component"]["type"].as_str(),
            Some("application"),
            "{}: metadata.component.type must be 'application' for a binary SBOM",
            expected.display()
        );
        sboms.insert(stem, value);
    }

    // Components array must be non-empty and the real transitive closure:
    // a regression emitting an empty or per-crate SBOM would surface here.
    for component in PUBLISHED_COMPONENTS {
        let value = sboms
            .get(*component)
            .unwrap_or_else(|| panic!("missing validated SBOM for {component}"));
        let count = value["components"].as_array().map(|a| a.len()).unwrap_or(0);
        assert!(
            count > 50,
            "crates/{component}-{target}.cdx.json: components array is suspiciously small ({count} entries)"
        );
    }

    // Cleanup: every planted leftover is gone and crates/ holds exactly the
    // three canonical SBOMs at its root, with no per-bin leftovers.
    for path in &planted {
        assert!(
            !path.exists(),
            "stray/stale SBOM {} was not cleaned up by the real run",
            path.display()
        );
    }
    let mut canonical_on_disk: Vec<String> = fs::read_dir(workspace.root().join("crates"))
        .unwrap()
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.file_type().map(|t| t.is_file()).unwrap_or(false))
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .filter(|name| name.ends_with(".cdx.json"))
        .collect();
    canonical_on_disk.sort();
    let mut expected_names: Vec<String> = PUBLISHED_COMPONENTS
        .iter()
        .map(|component| format!("{component}-{target}.cdx.json"))
        .collect();
    expected_names.sort();
    assert_eq!(
        canonical_on_disk, expected_names,
        "the canonical SBOM set at crates/ must be exactly the three published components"
    );
    for entry in fs::read_dir(workspace.root().join("crates")).unwrap() {
        let crate_dir = entry.unwrap().path();
        if !crate_dir.is_dir() {
            continue;
        }
        for file in fs::read_dir(&crate_dir).unwrap() {
            let path = file.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy();
            assert!(
                !name.ends_with("_bin.cdx.json"),
                "per-bin SBOM leftover {} survived the real run",
                path.display()
            );
        }
    }
}
