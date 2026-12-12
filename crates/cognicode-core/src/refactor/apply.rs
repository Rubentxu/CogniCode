//! `cognicode-core::refactor::apply` — B5.W3.
//!
//! Apply with authority and rollback. Reads a
//! [`crate::refactor::plan::RefactorPlan`] (B5.W1) and a
//! `workspace_state_digest` computed at preview time, and applies the
//! [`PlannedEdit`]s of the plan on the workspace: one exclusive temporary
//! + fsync + atomic rename per file.
//!
//! ## Flow
//!
//!   1. Validate the `AuthorizationToken` (separate channel; not derived
//!      from the plan; AAT-B5-03).
//!   2. For every path of the plan: judge it with the workspace path rules
//!      ([`PathRules`]) BEFORE reading a byte — `..` and symlinks are
//!      refused, and so is anything whose canonical form leaves the
//!      workspace.
//!   3. Recompute the `workspace_state_digest` from the files of the plan
//!      and compare it with the digest of the preview. Mismatch =>
//!      `WorkspaceStateMismatch` (the workspace mutated between preview
//!      and apply; refuse, no blind patching).
//!   4. Prepare EVERY file before publishing any (CGH-226): read each
//!      original once, judge its metadata (what the publication would
//!      not carry is refused here, with the whole batch untouched,
//!      CGH-224), compare the digest of those prepared originals with
//!      the approved state (CGH-240: the bytes that will be transformed
//!      and restored on rollback are the approved ones, even under an
//!      A→B→A sequence during preparation), and compute the final
//!      bytes with the same one-pass transformation the preview used —
//!      invalid ranges and overlaps refuse the batch here, before the
//!      first write.
//!   5. Per file: write a temporary of the apply's own next to the file,
//!      `sync_all`, atomic `rename`.
//!   6. If a publication fails, restore the files already published to
//!      their exact original bytes in REVERSE order and report the
//!      error (AAT-B5-01). A restore that cannot complete — an I/O
//!      failure, or a file a third party changed after publication,
//!      which is never overwritten silently — is reported as
//!      `IncompleteRecovery` with the paths and the recoverable
//!      originals; a full rollback is never claimed when one failed.
//!
//! ## There is no shared staging tree
//!
//! Up to CGH-224 the apply wrote each file to
//! `<workspace>/.cognicode-staging/<plan-id>/<relative path>` and renamed
//! it over the original. That tree was created and removed without asking
//! the path rules: a `.cognicode-staging` that was a symbolic link to a
//! directory outside the workspace sent the removal, the creation and the
//! stage write outside. Each edit is now published through
//! [`AtomicFileWriter`], next to the file it replaces — the one directory
//! the path rules have already judged. A `.cognicode-staging` entry left
//! by an earlier version is not used, not removed and not followed.
//!
//! ## What a publication carries, and what it does not
//!
//! The rename publishes the new bytes together with the permission bits
//! the file had: a private file stays private (0600), an executable one
//! stays executable. The published file is a new inode, and that is the
//! whole list of what the publication cannot carry. Before the first byte
//! is written the apply refuses the batch, naming the file, when one of
//! its files:
//!
//!   - has the setuid, setgid or sticky bit set — an edit never leaves a
//!     privileged file behind;
//!   - belongs to another user or group than the one the published file
//!     will belong to. Judged on Linux, where the identity of the process
//!     is read from `/proc/self`; elsewhere it is neither judged nor
//!     carried.
//!
//! Not carried and not seen: access control lists and other extended
//! attributes. The standard library cannot list them, so a file that has
//! them is published without them, and the permission bits above are not
//! a promise about them.
//!
//! ## Two limits this apply does not cross
//!
//! The path rules judge a path once, before it is used. A directory that
//! is replaced by a symbolic link after that judgment is not caught here,
//! and the exclusive creation of the temporary protects the name of the
//! temporary, not the directory it lives in. And the digest check is
//! optimistic, not a compare-and-swap (CGH-225): the precondition is
//! rechecked immediately before publication, but a file that changes
//! after that last check and before its rename is replaced, because
//! the rename publishes unconditionally. No adversarial resistance
//! is claimed; there is no boundary here that could support it.
//!
//! The batch is NOT atomic (CGH-226): files are published one by one,
//! and a process crash between two publications leaves the earlier
//! files published. Recovery is implemented only for a publication
//! failure handled in-process — at that point earlier files are
//! restored in reverse order, and anything that could not be restored
//! is returned in `IncompleteRecovery` with its original bytes. No
//! recovery after a crash is promised.
//!
//! ## Por qué `workspace_state_digest` viene del preview
//!
//! El plan de B5.W1 lleva un `digest` (sha256 sobre los campos del
//! plan). NO lleva el estado del workspace sobre el que se calculó.
//! Ese dato lo emite el preview (B5.W2). Apply lo recibe por
//! argumento separado para que el caller (CLI o MCP) pase
//! explícitamente "el preview que vio el humano antes de autorizar".
//! Sin ese dato, apply no puede detectar mutaciones concurrentes.
//!
//! ## Por qué no se deriva el token del plan (AAT-B5-03)
//!
//! El `AuthorizationToken` se pasa por argumento separado. El apply
//! path NO lo lee del plan, NO lo computa desde el plan, y NO acepta
//! un campo `authorization_token` en ningún JSON que pase por el MCP
//! read-only (`SafeRefactorInput` lleva `deny_unknown_fields`).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

use crate::application::ports::PathPolicyError;
use crate::application::services::atomic_file_writer::{AtomicFileWriter, NotCarried};
use crate::domain::findings::digest::{DigestStream, sha256_short};
use crate::paths::PathRules;

use super::plan::{PlannedEdit, RefactorPlan};
use super::preview::{PreviewError, transform_file_edits};

/// How long a write token is good for. Past that window the consent is no
/// longer "current" and it is refused.
const TOKEN_MAX_AGE_HOURS: i64 = 1;

// =============================================================================
// Hash utility
// =============================================================================

/// Hash determinista corto de un contenido (16 chars hex).
///
/// Lo usamos para computar `workspace_state_digest` sobre los bytes
/// actuales del workspace. Mismo input => mismo hash.
pub fn hash_bytes(bytes: &[u8]) -> String {
    sha256_short(bytes)
}

/// Hash of the prepared *originals*: one entry per file, ordered by
/// path, over `path || original bytes`.
///
/// This is the state the human consented to when the preview showed
/// them. It is deliberately NOT a hash of the result: hashing the
/// post-replacement bytes (the pre-CGH-225 contract) made a change
/// inside the replaced range vanish before the hash, so the consent
/// survived a modification nobody had approved. The result is bound
/// separately, by the plan digest the proposal matches against.
pub fn compute_workspace_state_digest_from_originals(originals: &[(PathBuf, &[u8])]) -> String {
    let mut entries: Vec<&(PathBuf, &[u8])> = originals.iter().collect();
    entries.sort_by(|a, b| a.0.to_string_lossy().cmp(&b.0.to_string_lossy()));
    let mut stream = DigestStream::new();
    for (path, bytes) in entries {
        stream
            .update(path.to_string_lossy().as_bytes())
            .update(b"\0")
            .update(bytes)
            .update(b"\0");
    }
    stream.finish_short()
}

/// Compute the `workspace_state_digest` for a plan from the files as
/// they are on disk now: one hash entry per distinct file over its
/// full original bytes (CGH-225). The path in each entry is the
/// canonical one, so the preview's prepared originals — read under
/// their canonical path — and this recomputation name the same file.
///
/// A file that cannot be read is an explicit `IoError`, never empty
/// bytes behind a digest.
pub fn compute_workspace_state_digest(plan: &RefactorPlan) -> Result<String, ApplyError> {
    let mut entries: Vec<(PathBuf, Vec<u8>)> = Vec::new();
    for edit in sorted_edits(plan) {
        let key = canonical_file_key(&edit.file);
        if entries.iter().any(|(path, _)| path == &key) {
            continue;
        }
        let bytes = std::fs::read(&edit.file).map_err(|source| ApplyError::IoError {
            path: edit.file.clone(),
            source,
        })?;
        entries.push((key, bytes));
    }
    let borrowed: Vec<(PathBuf, &[u8])> = entries
        .iter()
        .map(|(path, bytes)| (path.clone(), bytes.as_slice()))
        .collect();
    Ok(compute_workspace_state_digest_from_originals(&borrowed))
}

/// Recompute the digest over the current originals and compare it
/// with the approved one. Reused for the precondition in `apply` and
/// for its recheck immediately before publication (CGH-225).
fn check_workspace_state_digest(plan: &RefactorPlan, expected: &str) -> Result<(), ApplyError> {
    let actual_digest = compute_workspace_state_digest(plan)?;
    if actual_digest != expected {
        return Err(ApplyError::WorkspaceStateMismatch {
            expected: expected.to_string(),
            actual: actual_digest,
        });
    }
    Ok(())
}

/// The one key that names a real file for grouping and digesting:
/// its canonical path when it can be canonicalized, else the path as
/// written. Shared by the digest deduplication (CGH-225) and by
/// `prepare_files`' grouping (CGH-226), so two spellings of one file
/// are one file everywhere in apply — never a second authority.
fn canonical_file_key(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn sorted_edits(plan: &RefactorPlan) -> Vec<&PlannedEdit> {
    let mut edits: Vec<&PlannedEdit> = plan.edits.iter().collect();
    edits.sort_by(|a, b| {
        a.file
            .to_string_lossy()
            .cmp(&b.file.to_string_lossy())
            .then_with(|| a.byte_range.start.cmp(&b.byte_range.start))
            .then_with(|| a.byte_range.end.cmp(&b.byte_range.end))
    });
    edits
}

// =============================================================================
// AuthorizationToken
// =============================================================================

/// Token de autorización de write. **Opaque** para el apply path: se
/// recibe por canal separado (no del plan JSON) y NO se deriva del
/// contenido del plan (AAT-B5-03). Se serializa solo dentro de la
/// proposal (TASK-220), que es quien lo acuña y lo persiste con su
/// momento de emisión.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuthorizationToken {
    pub value: String,
    pub created_at: DateTime<Utc>,
}

/// Validar un `AuthorizationToken` por contrato.
///
/// Reglas:
///   - `value` no vacío (`AuthorizationMissing`).
///   - `created_at` dentro de la ventana de 1h (`AuthorizationInvalid`).
///
/// Esta función NO valida contra un server-side whitelist: el modelo
/// de amenazas es que el token se emite por canal separado al aplicar
/// y caduca por tiempo. Un token "envejecido" no es consentimiento
/// reciente.
pub fn validate_authorization_token(token: &AuthorizationToken) -> Result<(), ApplyError> {
    validate_authorization_token_at(token, Utc::now())
}

/// La misma validación con el reloj inyectado: la ventana de una hora
/// se juzga contra `now`, no contra el reloj de pared, y un test puede
/// demostrar que un token caducado se rechaza (TASK-220 AC #3).
pub fn validate_authorization_token_at(
    token: &AuthorizationToken,
    now: DateTime<Utc>,
) -> Result<(), ApplyError> {
    if token.value.trim().is_empty() {
        return Err(ApplyError::AuthorizationMissing);
    }
    let age = now.signed_duration_since(token.created_at);
    let max = chrono::Duration::hours(TOKEN_MAX_AGE_HOURS);
    if age > max || age < -max {
        return Err(ApplyError::AuthorizationInvalid);
    }
    Ok(())
}

// =============================================================================
// ApplyOutcome + ApplyError
// =============================================================================

/// Resultado de un apply. Si `committed == false`, no se ha escrito
/// nada; ver `error`. Si `committed == true`, `applied_files`
/// lista lo que se renombró.
#[derive(Debug, Clone)]
pub struct ApplyOutcome {
    pub plan_id: Uuid,
    pub plan_digest: String,
    pub applied_files: Vec<PathBuf>,
    pub rolled_back_files: Vec<PathBuf>,
    pub committed: bool,
    pub error: Option<String>,
}

/// Errores honestos del apply path. Cada variante es una historia
/// distinta; no se presenta `Complete/clean/no impact` para
/// `Partial/Unknown/Failed` (AGENTS.md disciplina).
#[derive(Debug)]
pub enum ApplyError {
    /// El token estaba vacío o no se pasó.
    AuthorizationMissing,
    /// El token estaba presente pero caducado o mal-formado.
    AuthorizationInvalid,
    /// El workspace cambió desde el preview (digest mismatch).
    WorkspaceStateMismatch { expected: String, actual: String },
    /// El path es un symlink: no se escribe a través de él, apunte
    /// adentro o afuera (AAT-B5-02; el preview es simétrico).
    SymlinkEscape { path: PathBuf },
    /// El path no puede entrar al workspace: traversal textual, fuera
    /// de la frontera canónica, demasiado profundo o con caracteres
    /// inválidos (la misma familia de rechazo que producían las
    /// guardas textuales que sustituyó la delegación de TASK-219).
    TraversalEscape { path: PathBuf },
    /// El archivo del plan ya no tiene el `byte_range` esperado
    /// (cambió de tamaño o de contenido entre preview y apply).
    ConcurrentModification {
        path: PathBuf,
        expected_size: usize,
        actual_size: usize,
    },
    /// Error de I/O durante staging/rename/delete, o el path que no
    /// se pudo inspeccionar (rechazado por las reglas del workspace).
    IoError {
        path: PathBuf,
        source: std::io::Error,
    },
    /// The file carries metadata the publication would not carry over —
    /// setuid/setgid/sticky, or another owner than the one the published
    /// file would belong to. Refused before the first write (CGH-224).
    MetadataNotCarried {
        path: PathBuf,
        not_carried: NotCarried,
    },
    /// An edit range is inverted (`start > end`) or falls outside the
    /// prepared original. Refused during preparation, before any write
    /// (CGH-226).
    InvalidRange {
        path: PathBuf,
        range: std::ops::Range<usize>,
        file_size: usize,
    },
    /// Two edits of the same file overlap in the original's offsets.
    /// Refused during preparation, before any write (CGH-226).
    OverlappingEdits {
        path: PathBuf,
        range_a: std::ops::Range<usize>,
        range_b: std::ops::Range<usize>,
    },
    /// Publishing `failed_path` failed AND restoring an earlier file
    /// did not complete, so the batch is neither committed nor fully
    /// rolled back. `unrecovered` names each file that still holds the
    /// published bytes (or third-party bytes) together with the
    /// original bytes that recover it; nothing here claims a complete
    /// rollback. No recovery after a process crash is promised
    /// (CGH-226).
    IncompleteRecovery {
        failed_path: PathBuf,
        publish_error: String,
        unrecovered: Vec<UnrecoveredFile>,
    },
}

/// A file a failed batch could not restore: where it is, the exact
/// original bytes that would recover it, and why the restore did not
/// happen. Carried inside [`ApplyError::IncompleteRecovery`] so the
/// caller can recover by hand instead of being told a rollback
/// completed when it did not (CGH-226).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnrecoveredFile {
    pub path: PathBuf,
    pub original_bytes: Vec<u8>,
    pub reason: String,
}

impl std::fmt::Display for ApplyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApplyError::AuthorizationMissing => write!(
                f,
                "authorization_token missing: apply requires an explicit token \
                 received via a separate channel"
            ),
            ApplyError::AuthorizationInvalid => write!(
                f,
                "authorization_token invalid: empty, expired, or malformed"
            ),
            ApplyError::WorkspaceStateMismatch { expected, actual } => write!(
                f,
                "workspace state mismatch: digest expected={} actual={}; \
                 rebuild the plan",
                expected, actual
            ),
            ApplyError::SymlinkEscape { path } => write!(
                f,
                "refusing to write through symlink: {} (symlinked paths are not followed)",
                path.display()
            ),
            ApplyError::TraversalEscape { path } => write!(
                f,
                "refusing path outside the workspace boundary: {}",
                path.display()
            ),
            ApplyError::ConcurrentModification {
                path,
                expected_size,
                actual_size,
            } => write!(
                f,
                "concurrent modification on {}: expected_size={} actual_size={}",
                path.display(),
                expected_size,
                actual_size
            ),
            ApplyError::IoError { path, source } => {
                write!(f, "I/O error on {}: {}", path.display(), source)
            }
            ApplyError::MetadataNotCarried { path, not_carried } => {
                write!(f, "refusing to edit {}: {not_carried}", path.display())
            }
            ApplyError::InvalidRange {
                path,
                range,
                file_size,
            } => write!(
                f,
                "invalid edit range {:?} for {} (size={}); refused before writing",
                range,
                path.display(),
                file_size
            ),
            ApplyError::OverlappingEdits {
                path,
                range_a,
                range_b,
            } => write!(
                f,
                "overlapping edits in {}: {:?} vs {:?}; refused before writing",
                path.display(),
                range_a,
                range_b
            ),
            ApplyError::IncompleteRecovery {
                failed_path,
                publish_error,
                unrecovered,
            } => write!(
                f,
                "incomplete recovery: publishing {} failed ({publish_error}) and {} file(s) \
                 could not be restored to their originals: {}; the batch is not rolled back",
                failed_path.display(),
                unrecovered.len(),
                unrecovered
                    .iter()
                    .map(|u| format!("{} ({})", u.path.display(), u.reason))
                    .collect::<Vec<_>>()
                    .join("; ")
            ),
        }
    }
}

impl std::error::Error for ApplyError {}

// =============================================================================
// apply() — el corazón del WU
// =============================================================================

/// Applies `plan` on `workspace_root` with a separate authority.
///
/// Pre-conditions:
///   - `token` valid and recent.
///   - `workspace_state_digest` equal to the digest the preview computed
///     on the same files.
///
/// If everything passes: `Ok(ApplyOutcome { committed: true, .. })`. If
/// anything fails: `Err(ApplyError)`, and nothing of the apply's own is
/// left behind — a refusal before the first write leaves the workspace
/// untouched, a failure after it restores the files already applied.
pub fn apply(
    plan: &RefactorPlan,
    workspace_state_digest: &str,
    token: &AuthorizationToken,
    workspace_root: &Path,
) -> Result<ApplyOutcome, ApplyError> {
    apply_with_pre_publish_hook(plan, workspace_state_digest, token, workspace_root, &|| {})
}

/// The apply with a seam between the last precondition check and the
/// first publication. Production passes a no-op (see [`apply`]); the
/// CGH-225 unit test passes a hook that mutates an original in that
/// exact window, to pin what this contract does and does not promise:
/// the digest check is optimistic, not a compare-and-swap, and a file
/// changed after the last check is replaced by the publication. No
/// adversarial resistance is claimed — there is no boundary here that
/// could support it.
fn apply_with_pre_publish_hook(
    plan: &RefactorPlan,
    workspace_state_digest: &str,
    token: &AuthorizationToken,
    workspace_root: &Path,
    pre_publish_hook: &dyn Fn(),
) -> Result<ApplyOutcome, ApplyError> {
    apply_with_hooks(
        plan,
        workspace_state_digest,
        token,
        workspace_root,
        pre_publish_hook,
        &|_, _| {},
    )
}

/// [`apply_with_pre_publish_hook`] plus a seam after each successful
/// publication (`index`, `path`), which the CGH-226 unit tests use to
/// inject a third-party change or a restore failure in the window
/// between publication and rollback. Production passes no-ops.
fn apply_with_hooks(
    plan: &RefactorPlan,
    workspace_state_digest: &str,
    token: &AuthorizationToken,
    workspace_root: &Path,
    pre_publish_hook: &dyn Fn(),
    post_publish_hook: &dyn Fn(usize, &Path),
) -> Result<ApplyOutcome, ApplyError> {
    // (1) Token válido.
    validate_authorization_token(token)?;

    // (2) Todos los paths del plan pasan por las reglas del workspace
    //     ANTES de leer un byte: el digest se calcula sobre lo que las
    //     reglas ya dejaron entrar. Leer a través de un symlink que
    //     escapa para calcular el digest era tocar fuera del workspace
    //     (goldfish TASK-219). La puerta es la de paths internos: el
    //     plan nombra ubicaciones resueltas, no texto de cliente.
    let rules = PathRules::new().with_workspace(vec![workspace_root.to_path_buf()]);
    for edit in &plan.edits {
        if !edit.file.is_absolute() {
            return Err(ApplyError::TraversalEscape {
                path: edit.file.clone(),
            });
        }
        rules
            .validate_internal_path(&edit.file)
            .map_err(|e| apply_policy_error(&edit.file, e))?;
    }

    // (3) Workspace state digest coincide. An unreadable original is
    //     an explicit IoError here, before anything is written.
    check_workspace_state_digest(plan, workspace_state_digest)?;

    // (4) Prepare EVERY file before the first write (CGH-226): one
    //     read of each original, the metadata judgement (CGH-224), and
    //     the shared one-pass transformation whose result is exactly
    //     the preview's `new_bytes`. Invalid ranges and overlaps refuse
    //     the batch here, while every file is still as it was.
    let prepared = prepare_files(plan, &|path| fs::read(path), workspace_state_digest)?;

    // (5) Recheck the precondition immediately before publishing: the
    //     approved state is judged again against the originals as they
    //     are now, so a change since preparation still refuses the
    //     batch with zero writes. What remains after this check is the
    //     documented window: the rename is not a compare-and-swap
    //     (see `apply_with_pre_publish_hook`).
    check_workspace_state_digest(plan, workspace_state_digest)?;
    pre_publish_hook();

    // (6) Publish one prepared file at a time. The first failure aborts
    //     the batch and restores what is already published, in reverse
    //     order; a restore that cannot complete is reported explicitly,
    //     never as a completed rollback.
    let mut published: Vec<&PreparedFile> = Vec::new();
    for (index, prep) in prepared.iter().enumerate() {
        match publish_prepared_file(prep, workspace_root) {
            Ok(()) => {
                published.push(prep);
                post_publish_hook(index, &prep.path);
            }
            Err(err) => {
                let unrecovered = restore_published(&published);
                if unrecovered.is_empty() {
                    // Every published file is byte-identical to its
                    // pre-apply original again; the publish error is
                    // the whole story.
                    return Err(err);
                }
                return Err(ApplyError::IncompleteRecovery {
                    failed_path: prep.path.clone(),
                    publish_error: err.to_string(),
                    unrecovered,
                });
            }
        }
    }

    Ok(ApplyOutcome {
        plan_id: plan.id,
        plan_digest: plan.digest.clone(),
        applied_files: published.iter().map(|prep| prep.path.clone()).collect(),
        rolled_back_files: Vec::new(),
        committed: true,
        error: None,
    })
}

/// One file, prepared for publication (CGH-226): the single copy of
/// its original, the final bytes computed from it by the shared
/// transformation, and the permission bits the publication carries.
/// This is the unit preview and apply share — one copy, one
/// transformation, one publication per file, however many edits the
/// file carries.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PreparedFile {
    path: PathBuf,
    original: Vec<u8>,
    new_bytes: Vec<u8>,
    carried_mode: u32,
}

/// Prepare every file of `plan` before anything is published: group
/// the edits per file, read each original exactly once through `read`,
/// judge the metadata the publication would not carry (CGH-224), and
/// transform with the preview's core, so `new_bytes` here is the
/// preview's `new_bytes`. Invalid or overlapping ranges refuse the
/// whole batch here, with zero writes.
///
/// CGH-240: the digest of the *prepared* originals — the exact bytes
/// that will be transformed and restored on rollback — is compared
/// with the approved `workspace_state_digest` before any
/// transformation. The disk checks in `apply` bracket this function,
/// but without this comparison an A→B→A sequence during preparation
/// (disk back at A by the second check) would let B feed the
/// transformation and the rollback while the approved digest still
/// matched. A mismatch refuses the batch here, with zero writes.
fn prepare_files(
    plan: &RefactorPlan,
    read: &dyn Fn(&Path) -> std::io::Result<Vec<u8>>,
    expected_workspace_state_digest: &str,
) -> Result<Vec<PreparedFile>, ApplyError> {
    // Phase 1: read every original once and judge its metadata.
    let mut staged: Vec<(PathBuf, Vec<&PlannedEdit>, Vec<u8>, u32)> = Vec::new();
    for group in group_edits_by_file(plan) {
        let (path, edits) = group;
        let original = read(&path).map_err(|source| ApplyError::IoError {
            path: path.clone(),
            source,
        })?;
        let carried_mode = carried_permissions(&path)?;
        staged.push((path, edits, original, carried_mode));
    }

    // Phase 2: the prepared originals themselves must be the approved
    // state, before anything is transformed from them.
    let prepared_originals: Vec<(PathBuf, &[u8])> = staged
        .iter()
        .map(|(path, _, original, _)| (path.clone(), original.as_slice()))
        .collect();
    let actual_digest = compute_workspace_state_digest_from_originals(&prepared_originals);
    if actual_digest != expected_workspace_state_digest {
        return Err(ApplyError::WorkspaceStateMismatch {
            expected: expected_workspace_state_digest.to_string(),
            actual: actual_digest,
        });
    }

    // Phase 3: transform each verified original.
    let mut prepared: Vec<PreparedFile> = Vec::new();
    for (path, edits, original, carried_mode) in staged {
        let group_edits: Vec<PlannedEdit> = edits.iter().map(|e| (*e).clone()).collect();
        let (new_bytes, _) =
            transform_file_edits(&path, &original, &group_edits).map_err(|e| match e {
                PreviewError::OverlappingEdits {
                    path,
                    range_a,
                    range_b,
                } => ApplyError::OverlappingEdits {
                    path,
                    range_a,
                    range_b,
                },
                PreviewError::RangeOutOfBounds {
                    path,
                    range,
                    file_size,
                } => ApplyError::InvalidRange {
                    path,
                    range,
                    file_size,
                },
                other => ApplyError::IoError {
                    path: path.clone(),
                    source: std::io::Error::other(other.to_string()),
                },
            })?;
        prepared.push(PreparedFile {
            path,
            original,
            new_bytes,
            carried_mode,
        });
    }
    Ok(prepared)
}

/// The plan's edits grouped by file, in sorted order (file, then
/// range): one group per distinct real file, whatever the edit count
/// and whatever spelling each edit uses. Grouping is by the canonical
/// key the digest deduplicates on ([`canonical_file_key`]) — the same
/// key the preview groups by after `PathRules` validation — not by
/// textual `PathBuf` equality, so two spellings of one file prepare
/// and publish as a single transformation and overlaps between their
/// edits are judged together. The group's path is that canonical
/// key, the spelling-free name of the file.
fn group_edits_by_file(plan: &RefactorPlan) -> Vec<(PathBuf, Vec<&PlannedEdit>)> {
    let mut groups: Vec<(PathBuf, Vec<&PlannedEdit>)> = Vec::new();
    for edit in sorted_edits(plan) {
        let key = canonical_file_key(&edit.file);
        match groups.iter_mut().find(|(path, _)| *path == key) {
            Some((_, edits)) => edits.push(edit),
            None => groups.push((key, vec![edit])),
        }
    }
    groups
}

/// Restore already-published files to their exact originals in REVERSE
/// publication order, publishing each original through
/// [`AtomicFileWriter`] like the apply itself. Returns one
/// [`UnrecoveredFile`] per file that could not be restored: unreadable,
/// changed by a third party after publication (never overwritten
/// silently), or unwritable. An empty return means every published
/// file is byte-identical to its pre-apply original again.
fn restore_published(published: &[&PreparedFile]) -> Vec<UnrecoveredFile> {
    let mut unrecovered: Vec<UnrecoveredFile> = Vec::new();
    for prep in published.iter().rev() {
        let unrecovered_file = |reason: String| UnrecoveredFile {
            path: prep.path.clone(),
            original_bytes: prep.original.clone(),
            reason,
        };
        let current = match fs::read(&prep.path) {
            Ok(bytes) => bytes,
            Err(e) => {
                unrecovered.push(unrecovered_file(format!(
                    "cannot read the published file to verify it before restoring: {e}"
                )));
                continue;
            }
        };
        if current != prep.new_bytes {
            unrecovered.push(unrecovered_file(
                "the file changed after publication; third-party work is not overwritten"
                    .to_string(),
            ));
            continue;
        }
        let io_error = |source: std::io::Error| ApplyError::IoError {
            path: prep.path.clone(),
            source,
        };
        let restored = AtomicFileWriter::create_private(&prep.path, prep.carried_mode)
            .map_err(io_error)
            .and_then(|mut writer| {
                writer.write(&prep.original).map_err(io_error)?;
                writer.commit().map_err(io_error)
            });
        if let Err(e) = restored {
            unrecovered.push(unrecovered_file(format!("restore failed: {e}")));
        }
    }
    unrecovered
}

/// El rechazo de las reglas del workspace, en las palabras del apply.
/// La hoja symlink no se escribe a traves (AAT-B5-02); el escape del
/// workspace y el traversal son `TraversalEscape`, la misma respuesta
/// que daban las guardas textuales que sustituye esto; lo que no se
/// pudo ni inspeccionar es un error de I/O honesto.
fn apply_policy_error(path: &Path, error: PathPolicyError) -> ApplyError {
    match error {
        PathPolicyError::SymlinkDetected { .. } => ApplyError::SymlinkEscape {
            path: path.to_path_buf(),
        },
        PathPolicyError::PathOutsideWorkspace
        | PathPolicyError::PathTraversalAttempt { .. }
        | PathPolicyError::PathTooDeep { .. }
        | PathPolicyError::InvalidPathCharacters { .. } => ApplyError::TraversalEscape {
            path: path.to_path_buf(),
        },
        PathPolicyError::PathNotAccessible { .. } => ApplyError::IoError {
            path: path.to_path_buf(),
            source: std::io::Error::other(
                "path not accessible (rejected by the workspace path rules)",
            ),
        },
    }
}

/// The permission bits the publication of `path` carries over from the
/// file that is there now — or the refusal, when the file has something
/// the publication would not carry.
///
/// The owner is judged against what a file published in the file's own
/// directory would be born with: that is the directory the temporary is
/// created in.
fn carried_permissions(path: &Path) -> Result<u32, ApplyError> {
    let metadata = fs::symlink_metadata(path).map_err(|source| ApplyError::IoError {
        path: path.to_path_buf(),
        source,
    })?;
    let published_as = AtomicFileWriter::published_identity(path.parent().unwrap_or(path))
        .map_err(|source| ApplyError::IoError {
            path: path.to_path_buf(),
            source,
        })?;
    AtomicFileWriter::carried_permissions(&metadata, published_as).map_err(|not_carried| {
        ApplyError::MetadataNotCarried {
            path: path.to_path_buf(),
            not_carried,
        }
    })
}

/// Publish one prepared file with an exclusive temporary + fsync +
/// rename. The prepared `new_bytes` are the preview's bytes for this
/// file; `prep.original` stays the only copy from which a later
/// failure restores it.
fn publish_prepared_file(prep: &PreparedFile, workspace_root: &Path) -> Result<(), ApplyError> {
    // (a) El path debe ser absoluto (B5.W1 ya exige esto, pero
    //     verificamos aquí también como defensa).
    if !prep.path.is_absolute() {
        return Err(ApplyError::TraversalEscape {
            path: prep.path.clone(),
        });
    }

    // (b) Un solo juicio sobre el path: las reglas del workspace
    //     (TASK-61/62) — hoja symlink, profundidad y frontera canonica,
    //     por la puerta de paths internos (el plan nombra ubicaciones
    //     resueltas, no texto de cliente). El `starts_with` textual que
    //     habia aqui dejaba colar un directorio intermedio que fuera
    //     symlink y escapara del workspace (TASK-219); canonicalizar es
    //     lo que lo ve. `apply` ya valido este plan; se vuelve a pedir
    //     el mismo juicio a la misma autoridad porque esta funcion es
    //     la unidad que se prueba sola.
    PathRules::new()
        .with_workspace(vec![workspace_root.to_path_buf()])
        .validate_internal_path(&prep.path)
        .map_err(|e| apply_policy_error(&prep.path, e))?;

    // Publish. The temporary is the apply's own: created in exclusive
    //     mode and private from the moment it exists, next to the file it
    //     replaces — the one directory the path rules judged in (b). The
    //     rename publishes the new bytes and the permission bits the file
    //     had in one step, and a failure anywhere leaves the original as
    //     it was, because the writer removes its temporary on the way out.
    let io_error = |source| ApplyError::IoError {
        path: prep.path.clone(),
        source,
    };
    let mut writer =
        AtomicFileWriter::create_private(&prep.path, prep.carried_mode).map_err(io_error)?;
    writer.write(&prep.new_bytes).map_err(io_error)?;
    writer.commit().map_err(io_error)?;
    Ok(())
}

// =============================================================================
// Unit tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::analysis_basis::AnalysisBasis;
    use crate::architecture::diagnostic::Severity;
    use crate::refactor::plan::{Risk, build_plan};
    use std::fs;
    use tempfile::TempDir;

    fn simple_plan(tmp: &TempDir) -> RefactorPlan {
        let file = tmp.path().join("a.rs");
        fs::write(&file, "hello world").unwrap();
        build_plan(
            tmp.path().to_path_buf(),
            AnalysisBasis::for_workspace(tmp.path().to_path_buf()),
            vec![file.clone()],
            vec![PlannedEdit {
                file: file.clone(),
                byte_range: 6..11,
                replacement: "Rust".to_string(),
                deterministic: true,
            }],
            vec![],
            vec![Risk {
                id: "R-test".to_string(),
                description: "test".to_string(),
                evidence: None,
                severity: Severity::Info,
            }],
        )
        .expect("build_plan")
    }

    #[test]
    fn unit_hash_bytes_is_stable() {
        assert_eq!(hash_bytes(b"hello"), hash_bytes(b"hello"));
        assert_ne!(hash_bytes(b"hello"), hash_bytes(b"hello!"));
        assert_eq!(hash_bytes(b"").len(), 16);
    }

    #[test]
    fn unit_validate_authorization_token_rejects_empty_and_stale() {
        let empty = AuthorizationToken {
            value: String::new(),
            created_at: Utc::now(),
        };
        assert!(matches!(
            validate_authorization_token(&empty),
            Err(ApplyError::AuthorizationMissing)
        ));
        let stale = AuthorizationToken {
            value: "tk".into(),
            created_at: Utc::now() - chrono::Duration::hours(2),
        };
        assert!(matches!(
            validate_authorization_token(&stale),
            Err(ApplyError::AuthorizationInvalid)
        ));
        let fresh = AuthorizationToken {
            value: "tk-fresh".into(),
            created_at: Utc::now(),
        };
        assert!(validate_authorization_token(&fresh).is_ok());
    }

    /// TASK-220 AC #3 — la ventana se juzga contra el reloj inyectado:
    /// un token emitido «ahora» está vivo, caduca cuando `now` lo
    /// alcanza, y el límite exacto de la ventana sigue siendo válido.
    #[test]
    fn unit_validate_authorization_token_at_judges_with_the_injected_clock() {
        let issued_at = Utc::now();
        let token = AuthorizationToken {
            value: "tk".into(),
            created_at: issued_at,
        };

        // Vivo mientras la ventana no se agote, incluso si el token se
        // emite «en el futuro» del reloj de pared.
        assert!(validate_authorization_token_at(&token, issued_at).is_ok());
        assert!(
            validate_authorization_token_at(&token, issued_at + chrono::Duration::hours(1)).is_ok(),
            "the exact window boundary is still inside"
        );
        assert!(matches!(
            validate_authorization_token_at(&token, issued_at + chrono::Duration::hours(2)),
            Err(ApplyError::AuthorizationInvalid)
        ));
        assert!(matches!(
            validate_authorization_token_at(&token, issued_at - chrono::Duration::hours(2)),
            Err(ApplyError::AuthorizationInvalid)
        ));
    }

    fn prepared(path: PathBuf, original: &[u8], new_bytes: &[u8]) -> PreparedFile {
        PreparedFile {
            path,
            original: original.to_vec(),
            new_bytes: new_bytes.to_vec(),
            carried_mode: 0o644,
        }
    }

    #[test]
    fn unit_publish_rejects_traversal_at_publish_level() {
        let tmp = TempDir::new().unwrap();
        let prep = prepared(tmp.path().join("../escape.rs"), b"", b"y");
        let res = publish_prepared_file(&prep, tmp.path());
        assert!(matches!(res, Err(ApplyError::TraversalEscape { .. })));
    }

    #[test]
    fn unit_publish_rejects_symlink_to_outside_workspace() {
        let tmp = TempDir::new().unwrap();
        let link = tmp.path().join("link.txt");
        std::os::unix::fs::symlink("/etc/passwd", &link).unwrap();
        let prep = prepared(link, b"", b"new");
        let res = publish_prepared_file(&prep, tmp.path());
        assert!(matches!(res, Err(ApplyError::SymlinkEscape { .. })));
    }

    /// AAT-B5-01 — the edit is published by a rename next to the file,
    /// whatever name the root arrives under. The observable is the inode:
    /// a publication by rename gives the file a new one, and an edit
    /// written in place would keep the one it had. The root is the
    /// symbolic link `link` for `real`, the case in which the staging path
    /// the old apply derived from a textual `strip_prefix` fell back to
    /// writing in place.
    #[cfg(unix)]
    #[test]
    fn unit_publish_prepared_publishes_by_rename_even_when_the_root_arrives_under_another_name() {
        use std::os::unix::fs::MetadataExt;

        let tmp = TempDir::new().unwrap();
        let real = tmp.path().join("real");
        std::fs::create_dir(&real).unwrap();
        let link = tmp.path().join("link");
        std::os::unix::fs::symlink("real", &link).unwrap();
        let file = real.join("a.rs");
        std::fs::write(&file, "hello world\n").unwrap();
        let inode_before = std::fs::metadata(&file).unwrap().ino();

        let plan = build_plan(
            real.clone(),
            AnalysisBasis::for_workspace(real.clone()),
            vec![file.clone()],
            vec![PlannedEdit {
                file: file.clone(),
                byte_range: 6..11,
                replacement: "safe".to_string(),
                deterministic: true,
            }],
            vec![],
            vec![],
        )
        .unwrap();
        let digest = compute_workspace_state_digest(&plan).expect("digest of the original");
        let prepared_files = prepare_files(&plan, &|p| std::fs::read(p), &digest).expect("prepare");
        assert_eq!(prepared_files[0].path, file);
        publish_prepared_file(&prepared_files[0], &link).expect("publish prepared");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "hello safe\n");
        assert_ne!(
            std::fs::metadata(&file).unwrap().ino(),
            inode_before,
            "the edit is published by a rename, never written in place"
        );
    }

    #[test]
    fn unit_compute_workspace_state_digest_changes_with_file_content() {
        let tmp = TempDir::new().unwrap();
        let file = tmp.path().join("a.rs");
        fs::write(&file, "old_a").unwrap();
        let plan = build_plan(
            tmp.path().to_path_buf(),
            AnalysisBasis::for_workspace(tmp.path().to_path_buf()),
            vec![file.clone()],
            vec![PlannedEdit {
                file: file.clone(),
                byte_range: 0..5,
                replacement: "new_a".to_string(),
                deterministic: true,
            }],
            vec![],
            vec![],
        )
        .unwrap();
        let d1 = compute_workspace_state_digest(&plan).expect("digest of the original");
        fs::write(&file, "old_a_modified").unwrap();
        let d2 = compute_workspace_state_digest(&plan).expect("digest of the original");
        assert_ne!(d1, d2, "digest MUST change when bytes change");
    }

    /// El método `apply` (alto nivel) con un plan válido debe
    /// splicer el `byte_range` y commit el resultado.
    #[test]
    fn unit_apply_full_happy_path() {
        let tmp = TempDir::new().unwrap();
        let plan = simple_plan(&tmp);
        let digest = compute_workspace_state_digest(&plan).expect("digest of the original");
        let token = AuthorizationToken {
            value: "tk-test".to_string(),
            created_at: Utc::now(),
        };
        let outcome = apply(&plan, &digest, &token, tmp.path()).expect("apply");
        assert!(outcome.committed);
        assert_eq!(outcome.applied_files.len(), 1);
        let content = fs::read_to_string(tmp.path().join("a.rs")).unwrap();
        assert_eq!(content, "hello Rust");
        // Nothing of the apply's own is left behind, and the old shared
        // staging tree is not created any more.
        assert!(
            std::fs::symlink_metadata(tmp.path().join(".cognicode-staging")).is_err(),
            "the apply no longer stages in a shared tree"
        );
    }

    /// CGH-225 AC-4 — the deterministic barrier: a hook mutates the
    /// original after the last precondition check (the recheck
    /// immediately before publication) and before the rename. The
    /// publication replaces the mutated file: the check is
    /// optimistic, not a compare-and-swap, and no adversarial
    /// resistance is promised. This pins the window that remains;
    /// closing it would need a CAS boundary the platform does not
    /// offer here.
    #[test]
    fn unit_a_mutation_after_the_last_check_is_the_documented_window() {
        let tmp = TempDir::new().unwrap();
        let plan = simple_plan(&tmp);
        let digest = compute_workspace_state_digest(&plan).expect("digest of the original");
        let token = AuthorizationToken {
            value: "tk-test".to_string(),
            created_at: Utc::now(),
        };
        let file = tmp.path().join("a.rs");
        let hook_file = file.clone();
        let outcome = apply_with_pre_publish_hook(&plan, &digest, &token, tmp.path(), &move || {
            fs::write(&hook_file, "hello other").expect("the mutation in the window");
        })
        .expect("the documented window publishes");
        assert!(outcome.committed);
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            "hello Rust",
            "a mutation after the last check falls in the window the contract does not close"
        );
    }

    /// CGH-225 AC-2 — an unreadable original is an explicit error,
    /// never empty bytes behind a digest.
    #[test]
    fn unit_compute_digest_on_a_missing_original_is_an_explicit_io_error() {
        let tmp = TempDir::new().unwrap();
        let plan = simple_plan(&tmp);
        fs::remove_file(tmp.path().join("a.rs")).unwrap();
        let res = compute_workspace_state_digest(&plan);
        assert!(
            matches!(res, Err(ApplyError::IoError { .. })),
            "a missing original must be an explicit IoError, got {res:?}"
        );
    }

    /// CGH-225 — the state digest covers the original, not the
    /// result: two plans that differ only in the replacement text
    /// share a workspace digest (the result is bound by each plan's
    /// own digest, which the proposal matches separately).
    #[test]
    fn unit_the_state_digest_does_not_cover_the_result() {
        let tmp = TempDir::new().unwrap();
        let file = tmp.path().join("a.rs");
        fs::write(&file, "hello world").unwrap();
        let plan_with = |replacement: &str| {
            build_plan(
                tmp.path().to_path_buf(),
                AnalysisBasis::for_workspace(tmp.path().to_path_buf()),
                vec![file.clone()],
                vec![PlannedEdit {
                    file: file.clone(),
                    byte_range: 6..11,
                    replacement: replacement.to_string(),
                    deterministic: true,
                }],
                vec![],
                vec![],
            )
            .expect("build plan")
        };
        let a = plan_with("safe");
        let b = plan_with("other");
        assert_ne!(a.digest, b.digest, "the plans differ in their result");
        assert_eq!(
            compute_workspace_state_digest(&a).expect("digest of the original"),
            compute_workspace_state_digest(&b).expect("digest of the original"),
            "the approved state is the same original both times"
        );
    }

    /// CGH-226 AC#3 — preparation reads each file once, however many
    /// edits it carries: the read count does not grow with the edit
    /// count on a file.
    #[test]
    fn unit_prepare_reads_each_file_once_regardless_of_edit_count() {
        use std::cell::RefCell;
        use std::collections::HashMap;

        let tmp = TempDir::new().unwrap();
        let file_a = tmp.path().join("a.rs");
        let file_b = tmp.path().join("b.rs");
        fs::write(&file_a, "hello world foo bar").unwrap();
        fs::write(&file_b, "untouched").unwrap();
        let plan = build_plan(
            tmp.path().to_path_buf(),
            AnalysisBasis::for_workspace(tmp.path().to_path_buf()),
            vec![file_a.clone(), file_b.clone()],
            vec![
                PlannedEdit {
                    file: file_a.clone(),
                    byte_range: 6..11,
                    replacement: "Rust".to_string(),
                    deterministic: true,
                },
                PlannedEdit {
                    file: file_a.clone(),
                    byte_range: 12..16,
                    replacement: "extended!".to_string(),
                    deterministic: true,
                },
                PlannedEdit {
                    file: file_a.clone(),
                    byte_range: 16..19,
                    replacement: "baz".to_string(),
                    deterministic: true,
                },
                PlannedEdit {
                    file: file_b.clone(),
                    byte_range: 0..9,
                    replacement: "changed".to_string(),
                    deterministic: true,
                },
            ],
            vec![],
            vec![],
        )
        .unwrap();

        let digest = compute_workspace_state_digest(&plan).expect("digest of the originals");
        let reads: RefCell<HashMap<PathBuf, usize>> = RefCell::new(HashMap::new());
        let prepared_files = prepare_files(
            &plan,
            &|path| {
                *reads.borrow_mut().entry(path.to_path_buf()).or_insert(0) += 1;
                fs::read(path)
            },
            &digest,
        )
        .expect("prepare");

        let reads = reads.into_inner();
        assert_eq!(reads[&file_a], 1, "three edits, one read of the original");
        assert_eq!(reads[&file_b], 1);
        assert_eq!(
            prepared_files.len(),
            2,
            "one prepared file per distinct file"
        );
        assert_eq!(
            prepared_files[0].new_bytes,
            b"hello Rust extended!baz".to_vec(),
            "all of a file's edits land in one pass over the original"
        );
    }

    /// CGH-240 AC-3 — deterministic A→B→A during preparation: the
    /// approved state is A (`hello world` on disk); the reader seam
    /// yields B (`hello other`) — the file as it stood
    /// mid-preparation before returning to A on disk, which is where
    /// it still is when the test ends. B differs from A only inside
    /// the replaced range, so the result bytes alone cannot expose
    /// it; the digest of the prepared originals can, and preparation
    /// must refuse before transforming or publishing anything.
    /// (RED on the pre-fix code: B fed the transformation and the
    /// rollback bytes while the approved digest still matched.)
    #[test]
    fn unit_prepare_rejects_b_originals_in_an_aba_sequence() {
        let tmp = TempDir::new().unwrap();
        let plan = simple_plan(&tmp);
        let approved = compute_workspace_state_digest(&plan).expect("approved digest of A");
        let b_digest = {
            let key = canonical_file_key(&tmp.path().join("a.rs"));
            compute_workspace_state_digest_from_originals(&[(key, b"hello other".as_slice())])
        };

        let res = prepare_files(
            &plan,
            &|_| Ok::<Vec<u8>, std::io::Error>(b"hello other".to_vec()),
            &approved,
        );
        assert!(
            matches!(
                res,
                Err(ApplyError::WorkspaceStateMismatch { ref expected, ref actual })
                    if expected == &approved && actual == &b_digest
            ),
            "B must be rejected against the approved A digest, got {res:?}"
        );
        assert_eq!(
            fs::read_to_string(tmp.path().join("a.rs")).unwrap(),
            "hello world",
            "the file is A again — the sequence really was A→B→A"
        );
    }

    /// CGH-226 AC#2 — a third party touches an already-published file
    /// before the rollback: the restore must not overwrite that work,
    /// must not claim a complete rollback, and must hand back the
    /// original bytes so the caller can recover by hand.
    #[cfg(unix)]
    #[test]
    fn unit_a_third_party_change_between_publication_and_restore_is_incomplete_recovery() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = TempDir::new().unwrap();
        let dir_a = tmp.path().join("a");
        let dir_b = tmp.path().join("b");
        fs::create_dir_all(&dir_a).unwrap();
        fs::create_dir_all(&dir_b).unwrap();
        let file_a = dir_a.join("a.rs");
        let file_b = dir_b.join("b.rs");
        fs::write(&file_a, "hello world").unwrap();
        fs::write(&file_b, "untouched").unwrap();
        let plan = build_plan(
            tmp.path().to_path_buf(),
            AnalysisBasis::for_workspace(tmp.path().to_path_buf()),
            vec![file_a.clone(), file_b.clone()],
            vec![
                PlannedEdit {
                    file: file_a.clone(),
                    byte_range: 6..11,
                    replacement: "safe".to_string(),
                    deterministic: true,
                },
                PlannedEdit {
                    file: file_b.clone(),
                    byte_range: 0..9,
                    replacement: "changed".to_string(),
                    deterministic: true,
                },
            ],
            vec![],
            vec![],
        )
        .unwrap();
        let digest = compute_workspace_state_digest(&plan).unwrap();
        let token = AuthorizationToken {
            value: "tk-test".to_string(),
            created_at: Utc::now(),
        };

        let tampered = file_a.clone();
        let dir_b_hook = dir_b.clone();
        let res = apply_with_hooks(
            &plan,
            &digest,
            &token,
            tmp.path(),
            &|| {},
            &move |index, _| {
                if index == 0 {
                    // After file_a is published: a third party rewrites
                    // it, and file_b's directory stops being writable
                    // so its publication fails and rollback runs.
                    fs::write(&tampered, "third party work").unwrap();
                    fs::set_permissions(&dir_b_hook, fs::Permissions::from_mode(0o500)).unwrap();
                }
            },
        );
        fs::set_permissions(&dir_b, fs::Permissions::from_mode(0o700)).unwrap();

        match res {
            Err(ApplyError::IncompleteRecovery {
                failed_path,
                unrecovered,
                ..
            }) => {
                assert_eq!(failed_path, file_b);
                assert_eq!(unrecovered.len(), 1);
                assert_eq!(unrecovered[0].path, file_a);
                assert_eq!(
                    unrecovered[0].original_bytes,
                    b"hello world".to_vec(),
                    "the recoverable original travels with the error"
                );
            }
            other => panic!("expected IncompleteRecovery, got {other:?}"),
        }
        assert_eq!(
            fs::read_to_string(&file_a).unwrap(),
            "third party work",
            "third-party work is never overwritten silently by a restore"
        );
        assert_eq!(fs::read_to_string(&file_b).unwrap(), "untouched");
    }

    /// CGH-226 AC#2 — the restore itself fails (I/O): the result is an
    /// explicit incomplete recovery naming the path and carrying the
    /// original, and the published bytes stay in place, unsaid to be
    /// rolled back.
    #[cfg(unix)]
    #[test]
    fn unit_a_failed_restore_is_reported_as_incomplete_recovery_with_the_original() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = TempDir::new().unwrap();
        let dir_a = tmp.path().join("a");
        let dir_b = tmp.path().join("b");
        fs::create_dir_all(&dir_a).unwrap();
        fs::create_dir_all(&dir_b).unwrap();
        let file_a = dir_a.join("a.rs");
        let file_b = dir_b.join("b.rs");
        fs::write(&file_a, "hello world").unwrap();
        fs::write(&file_b, "untouched").unwrap();
        let plan = build_plan(
            tmp.path().to_path_buf(),
            AnalysisBasis::for_workspace(tmp.path().to_path_buf()),
            vec![file_a.clone(), file_b.clone()],
            vec![
                PlannedEdit {
                    file: file_a.clone(),
                    byte_range: 6..11,
                    replacement: "safe".to_string(),
                    deterministic: true,
                },
                PlannedEdit {
                    file: file_b.clone(),
                    byte_range: 0..9,
                    replacement: "changed".to_string(),
                    deterministic: true,
                },
            ],
            vec![],
            vec![],
        )
        .unwrap();
        let digest = compute_workspace_state_digest(&plan).unwrap();
        let token = AuthorizationToken {
            value: "tk-test".to_string(),
            created_at: Utc::now(),
        };

        let dir_a_hook = dir_a.clone();
        let dir_b_hook = dir_b.clone();
        let res = apply_with_hooks(
            &plan,
            &digest,
            &token,
            tmp.path(),
            &|| {},
            &move |index, _| {
                if index == 0 {
                    // file_a is published; make its directory unwritable
                    // so restoring it fails, and file_b's too so its
                    // publication fails and triggers the rollback.
                    fs::set_permissions(&dir_a_hook, fs::Permissions::from_mode(0o500)).unwrap();
                    fs::set_permissions(&dir_b_hook, fs::Permissions::from_mode(0o500)).unwrap();
                }
            },
        );
        fs::set_permissions(&dir_a, fs::Permissions::from_mode(0o700)).unwrap();
        fs::set_permissions(&dir_b, fs::Permissions::from_mode(0o700)).unwrap();

        match res {
            Err(ApplyError::IncompleteRecovery {
                failed_path,
                unrecovered,
                ..
            }) => {
                assert_eq!(failed_path, file_b);
                assert_eq!(unrecovered.len(), 1);
                assert_eq!(unrecovered[0].path, file_a);
                assert_eq!(unrecovered[0].original_bytes, b"hello world".to_vec());
                assert!(
                    unrecovered[0].reason.contains("restore failed"),
                    "the reason must say the restore failed: {}",
                    unrecovered[0].reason
                );
            }
            other => panic!("expected IncompleteRecovery, got {other:?}"),
        }
        assert_eq!(
            fs::read_to_string(&file_a).unwrap(),
            "hello safe",
            "the published bytes remain, reported as unrecovered, not as rolled back"
        );
    }
}
