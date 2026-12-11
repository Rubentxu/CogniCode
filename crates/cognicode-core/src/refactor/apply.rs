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
//!   4. Before the first write, judge the metadata of every file: what the
//!      publication would not carry is refused here, with the whole batch
//!      untouched (CGH-224).
//!   5. Per edit: read the file, splice `replacement` into `byte_range`,
//!      write a temporary of the apply's own next to the file, `sync_all`,
//!      atomic `rename`.
//!   6. If ANY step fails, restore the previous state of the files already
//!      applied and report the error (AAT-B5-01).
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
        let key = std::fs::canonicalize(&edit.file).unwrap_or_else(|_| edit.file.clone());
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

/// Splice `edit.replacement` en `bytes` según `edit.byte_range`.
/// Devuelve los bytes nuevos. Si `byte_range` está fuera de bounds,
/// devuelve los originales (el apply path detecta esto como
/// `ConcurrentModification` en una capa superior).
fn splice_replacement(bytes: &[u8], edit: &PlannedEdit) -> Vec<u8> {
    let start = edit.byte_range.start;
    let end = edit.byte_range.end.min(bytes.len());
    if start > end || start > bytes.len() {
        return bytes.to_vec();
    }
    let mut out = Vec::with_capacity(start + edit.replacement.len() + (bytes.len() - end));
    out.extend_from_slice(&bytes[..start]);
    out.extend_from_slice(edit.replacement.as_bytes());
    out.extend_from_slice(&bytes[end..]);
    out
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

    // (4) Metadata pre-flight, before the first write. The publication
    //     is a new file: what it would not carry over — setuid/setgid/
    //     sticky, another owner — refuses the whole batch here, while
    //     every file is still as it was.
    let carried: Vec<u32> = plan
        .edits
        .iter()
        .map(|edit| carried_permissions(&edit.file))
        .collect::<Result<_, _>>()?;

    // (5) Recheck the precondition immediately before publishing:
    //     between (3) and here the apply only read metadata, but the
    //     approved state is judged again against the originals as
    //     they are now, so a change in that interval still refuses
    //     the batch with zero writes. What remains after this check
    //     is the documented window: the rename is not a
    //     compare-and-swap (see `apply_with_pre_publish_hook`).
    check_workspace_state_digest(plan, workspace_state_digest)?;
    pre_publish_hook();

    let mut applied: Vec<AppliedFile> = Vec::new();

    // Aplicar cada edición. El primer fallo aborta el batch.
    for (edit, carried) in plan.edits.iter().zip(carried) {
        let rec = match apply_one(edit, workspace_root, carried) {
            Ok(rec) => rec,
            Err(err) => {
                // Rollback: RESTITUYE el estado previo de cada archivo ya
                // aplicado en este batch. Borrar el archivo sería pérdida de
                // datos: el rename atómico de `apply_one` ya reemplazó los
                // bytes originales del usuario, así que deshacer exige
                // reescribirlos (AAT-B5-01).
                for rec in &applied {
                    restore_prior_state(rec);
                }
                return Err(err);
            }
        };
        applied.push(rec);
    }

    Ok(ApplyOutcome {
        plan_id: plan.id,
        plan_digest: plan.digest.clone(),
        applied_files: applied.into_iter().map(|rec| rec.path).collect(),
        rolled_back_files: Vec::new(),
        committed: true,
        error: None,
    })
}

/// Estado previo de un archivo que `apply_one` ya sobrescribió.
struct AppliedFile {
    /// Path absoluto destino (el que quedó renombrado).
    path: PathBuf,
    /// Bytes previos. `None` = el archivo NO existía antes del
    /// apply, así que deshacer es borrarlo, no restaurarlo.
    previous: Option<Vec<u8>>,
}

/// Deshace un `AppliedFile`, devolviendo el archivo a su estado
/// previo.
///
/// Best-effort: `apply` ya devuelve `Err` por el fallo que provocan
/// el rollback, y en esa rama no existe `ApplyOutcome` donde cabría
/// reportar un restore fallido. Un `None` en `previous` significa que
/// el archivo no existía antes, así que deshacer es borrarlo.
fn restore_prior_state(rec: &AppliedFile) {
    match &rec.previous {
        Some(bytes) => {
            let _ = fs::write(&rec.path, bytes);
        }
        None => {
            let _ = fs::remove_file(&rec.path);
        }
    }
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

/// Apply una edición de un solo archivo con un temporal exclusivo + fsync +
/// rename.
///
/// Devuelve el path publicado junto con los bytes que tenía ANTES de la
/// publicación, para que `apply` pueda deshacer el cambio si una edición
/// posterior del mismo batch falla.
fn apply_one(
    edit: &PlannedEdit,
    workspace_root: &Path,
    carried_mode: u32,
) -> Result<AppliedFile, ApplyError> {
    // (a) El path debe ser absoluto (B5.W1 ya exige esto, pero
    //     verificamos aquí también como defensa).
    if !edit.file.is_absolute() {
        return Err(ApplyError::TraversalEscape {
            path: edit.file.clone(),
        });
    }

    // (b) Un solo juicio sobre el path: las reglas del workspace
    //     (TASK-61/62) — hoja symlink, profundidad y frontera canonica,
    //     por la puerta de paths internos (el plan nombra ubicaciones
    //     resueltas, no texto de cliente). El `starts_with` textual que
    //     habia aqui dejaba colar un directorio intermedio que fuera
    //     symlink y escapara del workspace (TASK-219); canonicalizar es
    //     lo que lo ve. `apply` ya valido este plan; se vuelve a pedir
    //     el mismo juicio a la misma autoridad porque apply_one es la
    //     unidad que se prueba sola.
    PathRules::new()
        .with_workspace(vec![workspace_root.to_path_buf()])
        .validate_internal_path(&edit.file)
        .map_err(|e| apply_policy_error(&edit.file, e))?;

    // (e) Leer bytes actuales.
    let current_bytes = fs::read(&edit.file).map_err(|e| ApplyError::IoError {
        path: edit.file.clone(),
        source: e,
    })?;

    // (f) Verifica que el byte_range sigue siendo válido (no
    //     concurrent modification).
    if edit.byte_range.start > current_bytes.len() || edit.byte_range.end > current_bytes.len() {
        return Err(ApplyError::ConcurrentModification {
            path: edit.file.clone(),
            expected_size: edit.byte_range.end,
            actual_size: current_bytes.len(),
        });
    }

    // (g) Compute los nuevos bytes.
    let new_bytes = splice_replacement(&current_bytes, edit);

    // (h) Publish. The temporary is the apply's own: created in exclusive
    //     mode and private from the moment it exists, next to the file it
    //     replaces — the one directory the path rules judged in (b). The
    //     rename publishes the new bytes and the permission bits the file
    //     had in one step, and a failure anywhere leaves the original as
    //     it was, because the writer removes its temporary on the way out.
    let io_error = |source| ApplyError::IoError {
        path: edit.file.clone(),
        source,
    };
    let mut writer =
        AtomicFileWriter::create_private(&edit.file, carried_mode).map_err(io_error)?;
    writer.write(&new_bytes).map_err(io_error)?;
    writer.commit().map_err(io_error)?;

    Ok(AppliedFile {
        path: edit.file.clone(),
        // El rename de (h) ya consumió los bytes originales: es este
        // snapshot el único que permite restaurarlos en el rollback.
        previous: Some(current_bytes),
    })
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

    #[test]
    fn unit_apply_rejects_traversal_at_apply_one_level() {
        let tmp = TempDir::new().unwrap();
        let edit = PlannedEdit {
            file: tmp.path().join("../escape.rs"),
            byte_range: 0..0,
            replacement: "y".to_string(),
            deterministic: true,
        };
        let res = apply_one(&edit, tmp.path(), 0o644);
        assert!(matches!(res, Err(ApplyError::TraversalEscape { .. })));
    }

    #[test]
    fn unit_apply_rejects_symlink_to_outside_workspace() {
        let tmp = TempDir::new().unwrap();
        let link = tmp.path().join("link.txt");
        std::os::unix::fs::symlink("/etc/passwd", &link).unwrap();
        let edit = PlannedEdit {
            file: link.clone(),
            byte_range: 0..0,
            replacement: "new".to_string(),
            deterministic: true,
        };
        let res = apply_one(&edit, tmp.path(), 0o644);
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
    fn unit_apply_one_publishes_by_rename_even_when_the_root_arrives_under_another_name() {
        use std::os::unix::fs::MetadataExt;

        let tmp = TempDir::new().unwrap();
        let real = tmp.path().join("real");
        std::fs::create_dir(&real).unwrap();
        let link = tmp.path().join("link");
        std::os::unix::fs::symlink("real", &link).unwrap();
        let file = real.join("a.rs");
        std::fs::write(&file, "hello world\n").unwrap();
        let inode_before = std::fs::metadata(&file).unwrap().ino();

        let edit = PlannedEdit {
            file: file.clone(),
            byte_range: 6..11,
            replacement: "safe".to_string(),
            deterministic: true,
        };
        let rec = apply_one(&edit, &link, 0o644).expect("apply_one");

        assert_eq!(rec.path, file);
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
}
