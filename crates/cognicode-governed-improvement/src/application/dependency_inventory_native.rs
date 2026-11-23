//! The opt-in native resolution of a workspace unit.
//!
//! The offline reading of a revision never runs a package manager: it
//! reads the bytes of the manifests and the lockfile and stops there. That
//! is the default and it stays the default. What this module adds is the
//! *opt-in* way to ask the package manager itself, and it is opt-in in
//! three ways at once:
//!
//! * the operator asks for it explicitly, naming the unit;
//! * the operator authorises it with a token, and the authorisation is
//!   judged against the clock like any other authorisation of this
//!   repository;
//! * the execution is served by an isolation-capable backend, because the
//!   spec demands isolation. A backend that cannot serve it answers
//!   `UnavailableCapability`, and the resolution does not happen: there is
//!   no fallback to an unisolated run.
//!
//! The command is `cargo metadata --locked --offline --format-version 1`:
//!
//! * `--locked` refuses to change the lockfile, so the resolution is the
//!   one the repository pins;
//! * `--offline` refuses to reach the network, so nothing is downloaded
//!   and no registry index is updated;
//! * `cargo metadata` resolves the dependency graph and compiles nothing,
//!   so no build script of the unit runs.
//!
//! The sandbox sees the workspace and nothing else: the workspace is
//! mounted read-only, and the host's Cargo home is not mounted at all, so
//! no host configuration and no credential is readable inside it. An
//! isolation image that serves the resolution therefore has to carry the
//! toolchain and the package cache the resolution needs.

use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, Utc};

use cognicode_core::application::change_tracking::planner::WorkId;
use cognicode_core::application::dependency_inventory_native::{CollectedNative, NativeRequest};
use crate::application::portable_execution::{
    ExecutionBackend, ExecutionBounds, ExecutionOutcome, ExecutionSpec, MountPropagation,
    RequiresIsolation, WorkspaceMount,
};
use cognicode_core::domain::dependency_inventory::native::{NativeLayer, parse as parse_native};
use cognicode_core::domain::dependency_inventory::model::ResolvedPackage;
use cognicode_core::domain::execution::ActorRef;
use cognicode_core::domain::execution::CorrelationId;
use cognicode_core::domain::execution::scope::AnalysisScope;
use cognicode_core::domain::kernel_ids::SnapshotId;
use cognicode_core::domain::naming::NamespacedName;
use cognicode_core::domain::value_objects::WorkspaceId;
use cognicode_core::refactor::apply::{ApplyError, validate_authorization_token_at};

/// What the host offers the native resolution of a unit: the backend that
/// may serve it and the workspace it runs in.
///
/// The backend is the isolation-capable one: the resolution demands
/// isolation, and a backend that cannot isolate the work answers
/// `UnavailableCapability` instead of running it unisolated. Nothing is
/// launched when the operator did not ask for the resolution.
pub struct NativeContext {
    /// The backend that may serve the resolution.
    pub backend: Box<dyn ExecutionBackend>,
    /// The workspace the resolution runs in. The sandbox sees this
    /// directory and nothing else.
    pub workspace: PathBuf,
}

/// Collects the native resolution of the unit the request names.
///
/// The packages of the unit are the ones the resolution is matched
/// against: the resolution publishes its own graph, and the layer binds
/// it to what the inventory already knows of the unit. The result is
/// published as it came: the coverage the run measured, or the reason it
/// did not happen.
pub fn collect(
    context: &NativeContext,
    request: &NativeRequest,
    packages: &[ResolvedPackage],
    now: DateTime<Utc>,
) -> CollectedNative {
    let layer = match resolve(context.backend.as_ref(), &context.workspace, request, now) {
        Ok(bytes) => match parse_native(&bytes, packages) {
            Ok(layer) => layer,
            Err(error) => NativeLayer::not_collected(&error.to_string()),
        },
        Err(failure) => NativeLayer::not_collected(&failure.reason()),
    };
    CollectedNative {
        unit_root: request.unit_root.clone(),
        layer,
    }
}

/// The program the native resolution runs.
pub const PROGRAM: &str = "cargo";

/// The arguments the native resolution runs.
pub const ARGV: [&str; 5] = ["metadata", "--locked", "--offline", "--format-version", "1"];

/// How long the resolution may take before the host stops it.
pub const DEADLINE: Duration = Duration::from_secs(180);

/// The identity of the work the resolution is.
const WORK: &str = "inventory.native";

/// The correlation of the resolution.
const CORRELATION: &str = "dependency-inventory-native";

/// Why the native resolution did not happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeFailure {
    /// The operator did not authorise the resolution.
    Unauthorised(String),
    /// The request names a path outside the workspace.
    Refused(String),
    /// No isolation-capable backend could serve the request.
    UnavailableCapability(String),
    /// The tool ran and published no resolution.
    Failed(String),
}

impl NativeFailure {
    /// Why it happened, in one sentence, for the layer that says so.
    pub fn reason(&self) -> String {
        match self {
            Self::Unauthorised(reason) => {
                format!("the native resolution was not authorised: {reason}")
            }
            Self::Refused(reason) => format!("the native resolution was refused: {reason}"),
            Self::UnavailableCapability(reason) => format!(
                "the native resolution was not collected: no isolation-capable backend could serve it ({reason})"
            ),
            Self::Failed(reason) => format!("the native resolution failed: {reason}"),
        }
    }
}

impl std::fmt::Display for NativeFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.reason())
    }
}

impl std::error::Error for NativeFailure {}

/// The directory of the unit, inside the workspace.
///
/// The unit root is a relative path: a name that leaves the workspace is
/// refused instead of being resolved, so the resolution can never read
/// outside the tree the operator authorised.
fn unit_directory(workspace: &Path, unit_root: &str) -> Result<PathBuf, NativeFailure> {
    if unit_root.starts_with('/') {
        return Err(NativeFailure::Refused(format!(
            "`{unit_root}` is an absolute path, not a unit of the workspace"
        )));
    }
    let mut directory = workspace.to_path_buf();
    for part in unit_root.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                return Err(NativeFailure::Refused(format!(
                    "`{unit_root}` leaves the workspace"
                )));
            }
            other => directory.push(other),
        }
    }
    Ok(directory)
}

/// The spec the resolution runs: the tool, its arguments, the directory of
/// the unit, the isolation the request demands and the workspace the
/// sandbox may see.
fn spec(workspace: &Path, cwd: PathBuf) -> Result<ExecutionSpec, NativeFailure> {
    let work_id = WorkId::new(NamespacedName::new(WORK).map_err(|error| {
        NativeFailure::Refused(format!(
            "the identity of the work is not a valid name: {error}"
        ))
    })?);
    let correlation = CorrelationId::new(CORRELATION).map_err(|error| {
        NativeFailure::Refused(format!("the correlation is not valid: {error}"))
    })?;
    Ok(ExecutionSpec {
        work_id,
        program: PROGRAM.to_string(),
        argv: ARGV.iter().map(|argument| argument.to_string()).collect(),
        cwd,
        env: Vec::new(),
        isolation: RequiresIsolation::Yes,
        bounds: ExecutionBounds {
            wall_clock: Some(DEADLINE),
            memory_bytes: None,
            cpu_micros: None,
        },
        scope: AnalysisScope::new(WorkspaceId::default(), SnapshotId::new(0)),
        actor: ActorRef::system(WORK),
        correlation,
        mounts: vec![WorkspaceMount {
            host_path: workspace.to_path_buf(),
            container_path: workspace.to_path_buf(),
            read_only: true,
            propagation: MountPropagation::Private,
        }],
    })
}

/// Runs the native resolution of one unit and returns what the tool
/// published.
///
/// The resolution happens only when the authorisation holds and an
/// isolation-capable backend serves the spec. A backend that cannot
/// isolate the work answers `UnavailableCapability` and the resolution
/// does not happen.
pub fn resolve(
    backend: &dyn ExecutionBackend,
    workspace: &Path,
    request: &NativeRequest,
    now: DateTime<Utc>,
) -> Result<Vec<u8>, NativeFailure> {
    validate_authorization_token_at(&request.authorisation, now).map_err(|error| match error {
        ApplyError::AuthorizationMissing => {
            NativeFailure::Unauthorised("no authorisation was given".to_string())
        }
        ApplyError::AuthorizationInvalid => {
            NativeFailure::Unauthorised("the authorisation is not a fresh one".to_string())
        }
        other => NativeFailure::Unauthorised(other.to_string()),
    })?;
    let cwd = unit_directory(workspace, &request.unit_root)?;
    let spec = spec(workspace, cwd)?;
    match backend.execute(&spec) {
        ExecutionOutcome::Success { detail } => Ok(detail
            .stdout
            .map(|captured| captured.text.into_bytes())
            .unwrap_or_default()),
        ExecutionOutcome::CommandFailure { detail } => Err(NativeFailure::Failed(format!(
            "the tool exited with code {:?}: {}",
            detail.exit_code, detail.reason
        ))),
        ExecutionOutcome::InfrastructureFailure { detail } => {
            Err(NativeFailure::Failed(detail.reason))
        }
        ExecutionOutcome::UnavailableCapability { detail } => {
            Err(NativeFailure::UnavailableCapability(detail.reason))
        }
        ExecutionOutcome::BoundedPolicyViolation { detail } => Err(NativeFailure::Failed(format!(
            "the host stopped the resolution: {}",
            detail.reason
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cognicode_core::refactor::apply::AuthorizationToken;
    use crate::application::evidence_bundle::EvidenceBundleId;
    use crate::application::portable_execution::{
        BackendCapabilities, Captured, Failure, Missing, MissingCapability, NativeProcessBackend,
        SuccessDetail,
    };
    use std::sync::Mutex;

    /// A backend that records the spec it received and answers with what
    /// the test decides.
    struct RecordingBackend {
        isolation: bool,
        seen: Mutex<Vec<ExecutionSpec>>,
        outcome: Mutex<Option<ExecutionOutcome>>,
    }

    impl RecordingBackend {
        fn new(isolation: bool) -> Self {
            Self {
                isolation,
                seen: Mutex::new(Vec::new()),
                outcome: Mutex::new(None),
            }
        }

        fn answering(outcome: ExecutionOutcome) -> Self {
            let backend = Self::new(true);
            *backend.outcome.lock().expect("the outcome is written once") = Some(outcome);
            backend
        }

        fn seen(&self) -> Vec<ExecutionSpec> {
            self.seen.lock().expect("the specs are read").clone()
        }
    }

    impl ExecutionBackend for RecordingBackend {
        fn id(&self) -> &'static str {
            "recording"
        }

        fn capabilities(&self) -> BackendCapabilities {
            if self.isolation {
                BackendCapabilities::isolation_capable()
            } else {
                BackendCapabilities::native_capable()
            }
        }

        fn execute(&self, spec: &ExecutionSpec) -> ExecutionOutcome {
            self.seen
                .lock()
                .expect("the specs are written")
                .push(spec.clone());
            match self.outcome.lock().expect("the outcome is read").clone() {
                Some(outcome) => outcome,
                None => ExecutionOutcome::Success {
                    detail: SuccessDetail {
                        bundle_id: EvidenceBundleId(0),
                        exit_code: 0,
                        stdout: Some(Captured::inlined("{}")),
                        stderr: None,
                        duration: Duration::from_millis(1),
                    },
                },
            }
        }
    }

    fn token(issued_at: DateTime<Utc>) -> AuthorizationToken {
        AuthorizationToken {
            value: "cgt-native".to_string(),
            created_at: issued_at,
        }
    }

    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-11-21T12:00:00Z")
            .expect("the moment is valid")
            .with_timezone(&Utc)
    }

    fn request(unit_root: &str, issued_at: DateTime<Utc>) -> NativeRequest {
        NativeRequest {
            unit_root: unit_root.to_string(),
            authorisation: token(issued_at),
        }
    }

    #[test]
    fn a_resolution_without_an_authorisation_never_reaches_the_backend() {
        let backend = RecordingBackend::new(true);

        let failure = resolve(
            &backend,
            Path::new("/workspace"),
            &request("", now() - chrono::Duration::hours(2)),
            now(),
        )
        .expect_err("an expired authorisation is refused");

        assert!(matches!(failure, NativeFailure::Unauthorised(_)));
        assert!(backend.seen().is_empty(), "the tool was never launched");
    }

    #[test]
    fn an_authorisation_without_a_value_never_reaches_the_backend() {
        let backend = RecordingBackend::new(true);
        let mut request = request("", now());
        request.authorisation.value = "  ".to_string();

        let failure = resolve(&backend, Path::new("/workspace"), &request, now())
            .expect_err("an empty authorisation is refused");

        assert!(matches!(failure, NativeFailure::Unauthorised(_)));
        assert!(backend.seen().is_empty(), "the tool was never launched");
    }

    #[test]
    fn a_unit_that_leaves_the_workspace_is_refused_before_the_tool_runs() {
        let backend = RecordingBackend::new(true);

        let failure = resolve(
            &backend,
            Path::new("/workspace"),
            &request("../elsewhere", now()),
            now(),
        )
        .expect_err("a path outside the workspace is refused");

        assert!(matches!(failure, NativeFailure::Refused(_)));
        assert!(backend.seen().is_empty(), "the tool was never launched");
    }

    #[test]
    fn the_spec_demands_isolation_and_never_downloads() {
        let backend = RecordingBackend::new(true);

        resolve(
            &backend,
            Path::new("/workspace"),
            &request("crates/app", now()),
            now(),
        )
        .expect("the resolution is served");

        let specs = backend.seen();
        assert_eq!(specs.len(), 1);
        let spec = &specs[0];
        assert!(spec.isolation.requires_isolation());
        assert_eq!(spec.program, PROGRAM);
        assert_eq!(spec.argv, ARGV.to_vec());
        assert!(spec.argv.contains(&"--offline".to_string()));
        assert!(spec.argv.contains(&"--locked".to_string()));
        assert_eq!(spec.cwd, PathBuf::from("/workspace/crates/app"));
        assert_eq!(spec.mounts.len(), 1);
        assert!(spec.mounts[0].read_only);
        assert_eq!(spec.mounts[0].host_path, PathBuf::from("/workspace"));
    }

    #[test]
    fn a_backend_that_cannot_isolate_the_work_refuses_it() {
        // The real native backend is the one that cannot isolate: it
        // refuses the spec instead of running the tool unisolated.
        let failure = resolve(
            &NativeProcessBackend::new(),
            Path::new("/workspace"),
            &request("", now()),
            now(),
        )
        .expect_err("an unisolated backend cannot serve the request");

        assert!(matches!(failure, NativeFailure::UnavailableCapability(_)));
    }

    #[test]
    fn the_unavailable_capability_of_the_seam_is_never_a_resolution() {
        let backend = RecordingBackend::answering(ExecutionOutcome::UnavailableCapability {
            detail: Missing {
                bundle_id: EvidenceBundleId(0),
                reason: "no isolation backend".to_string(),
                capability: MissingCapability::IsolationBackend,
            },
        });

        let failure = resolve(
            &backend,
            Path::new("/workspace"),
            &request("", now()),
            now(),
        )
        .expect_err("the seam refused the request");

        assert!(matches!(failure, NativeFailure::UnavailableCapability(_)));
    }

    #[test]
    fn a_tool_that_fails_is_not_a_resolution() {
        let backend = RecordingBackend::answering(ExecutionOutcome::CommandFailure {
            detail: Failure {
                bundle_id: EvidenceBundleId(0),
                reason: "exit 101".to_string(),
                exit_code: Some(101),
                stdout: None,
                stderr: None,
                duration: Duration::from_millis(1),
            },
        });

        let failure = resolve(
            &backend,
            Path::new("/workspace"),
            &request("", now()),
            now(),
        )
        .expect_err("the tool failed");

        assert!(matches!(failure, NativeFailure::Failed(_)));
    }

    #[test]
    fn what_the_tool_published_is_returned_as_it_is() {
        let backend = RecordingBackend::answering(ExecutionOutcome::Success {
            detail: SuccessDetail {
                bundle_id: EvidenceBundleId(0),
                exit_code: 0,
                stdout: Some(Captured::inlined("{\"packages\":[]} ")),
                stderr: None,
                duration: Duration::from_millis(1),
            },
        });

        let bytes = resolve(
            &backend,
            Path::new("/workspace"),
            &request("", now()),
            now(),
        )
        .expect("the resolution is served");

        assert_eq!(
            String::from_utf8(bytes).expect("the bytes are text"),
            "{\"packages\":[]} "
        );
    }
}
