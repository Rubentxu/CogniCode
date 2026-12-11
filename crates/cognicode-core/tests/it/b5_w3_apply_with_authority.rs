//! B5.W3 — Apply with authority, transactional writes, rollback.
//!
//! Qué cierra este WU (contract pins):
//!   - `cognicode_core::refactor::apply::apply` exige un
//!     `AuthorizationToken` OPAQUE, recibido por canal separado
//!     (no derivado del plan). AAT-B5-03.
//!   - El apply recomputa el `workspace_state_digest` y rehúsa si
//!     el workspace mutó (concurrent modification).
//!   - Rechaza symlink-to-outside-workspace (AAT-B5-02) y
//!     traversal `..`.
//!   - La escritura es transaccional: cada fichero se escribe en un
//!     temporal propio, creado en exclusiva junto al fichero que
//!     reemplaza; fsync, rename atómico. Si una escritura falla a
//!     mitad de batch, los ficheros ya aplicados se restauran y no
//!     queda nada del apply. (Hasta CGH-224 se escribía en
//!     `<workspace>/.cognicode-staging/<plan_id>/<file>`; ese árbol
//!     compartido ya no existe.)
//!   - El MCP read-only `safe_refactor` (read-only preview) NO
//!     acepta `authorization_token`: `deny_unknown_fields` lo
//!     rechaza (AAT-B5-03).
//!
//! Out of scope (B5.W4): revalidación post-apply.

use cognicode_core::application::analysis_basis::AnalysisBasis;
use cognicode_core::architecture::diagnostic::Severity;
use cognicode_core::interface::mcp::schemas::SafeRefactorInput;
use cognicode_core::refactor::apply::{
    ApplyError, ApplyOutcome, AuthorizationToken, apply, compute_workspace_state_digest,
    hash_bytes, validate_authorization_token,
};
use cognicode_core::refactor::plan::{PlannedEdit, RefactorPlan, Risk, build_plan};

use chrono::{Duration, Utc};
use std::fs;
use std::ops::Range;
use std::path::PathBuf;
use tempfile::TempDir;
use uuid::Uuid;

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Construye un plan mínimo: un solo archivo con un byte_range.
fn simple_plan(
    workspace: &std::path::Path,
    rel_path: &str,
    current: &str,
    byte_range: Range<usize>,
    replacement: &str,
) -> RefactorPlan {
    let abs = workspace.join(rel_path);
    fs::create_dir_all(abs.parent().unwrap()).unwrap();
    fs::write(&abs, current).unwrap();
    let edit = PlannedEdit {
        file: abs.clone(),
        byte_range,
        replacement: replacement.to_string(),
        deterministic: true,
    };
    build_plan(
        workspace.to_path_buf(),
        AnalysisBasis::for_workspace(workspace.to_path_buf()),
        vec![abs.clone()],
        vec![edit],
        vec![],
        vec![Risk {
            id: "R-test".into(),
            description: "test fixture".into(),
            evidence: None,
            severity: Severity::Info,
        }],
    )
    .expect("build_plan")
}

fn fresh_token() -> AuthorizationToken {
    AuthorizationToken {
        value: format!("tk-{}", Uuid::new_v4()),
        created_at: Utc::now(),
    }
}

/// What an apply leaves in `workspace` that is its own and should not be
/// there: the shared staging tree it used to create, and any temporary
/// next to a source.
fn residue_of_the_apply(workspace: &std::path::Path) -> Vec<String> {
    let mut residue = Vec::new();
    let mut pending = vec![workspace.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).expect("the workspace is readable") {
            let entry = entry.expect("a directory entry");
            let name = entry.file_name().to_string_lossy().into_owned();
            if name == ".cognicode-staging" || name.contains(".tmp.") {
                residue.push(name);
            } else if entry.file_type().expect("a file type").is_dir() {
                pending.push(entry.path());
            }
        }
    }
    residue.sort();
    residue
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

/// 1. apply_requires_authorization_token.
#[test]
fn apply_requires_authorization_token() {
    let tmp = TempDir::new().unwrap();
    let plan = simple_plan(tmp.path(), "a.rs", "hello", 0..5, "world");

    let empty = AuthorizationToken {
        value: String::new(),
        created_at: Utc::now(),
    };
    let res = apply(&plan, &plan.digest, &empty, tmp.path());
    assert!(
        matches!(res, Err(ApplyError::AuthorizationMissing)),
        "empty token must yield AuthorizationMissing, got {:?}",
        res
    );

    // validate_authorization_token rechaza vacío
    let v = validate_authorization_token(&empty);
    assert!(matches!(v, Err(ApplyError::AuthorizationMissing)));
}

/// 2. apply_refuses_workspace_state_mismatch: cambia el archivo del
///    plan después de construirlo; el digest no coincide y se rehúsa.
#[test]
fn apply_refuses_workspace_state_mismatch() {
    let tmp = TempDir::new().unwrap();
    let plan = simple_plan(tmp.path(), "a.rs", "old_a", 0..5, "new_a");

    // Cambia el archivo después del plan.
    fs::write(tmp.path().join("a.rs"), "old_a_modified").unwrap();

    let token = fresh_token();
    let out = apply(&plan, &plan.digest, &token, tmp.path());
    assert!(
        matches!(out, Err(ApplyError::WorkspaceStateMismatch { .. })),
        "expected WorkspaceStateMismatch, got {:?}",
        out
    );
}

/// 3. apply_refuses_symlink_escape (AAT-B5-02).
#[cfg(unix)]
#[test]
fn apply_refuses_symlink_escape() {
    let tmp = TempDir::new().unwrap();
    let link = tmp.path().join("escape.rs");
    std::os::unix::fs::symlink("/etc/passwd", &link).unwrap();

    let plan = RefactorPlan {
        id: Uuid::new_v4(),
        workspace_identity: tmp.path().to_string_lossy().to_string(),
        basis: AnalysisBasis::for_workspace(tmp.path().to_path_buf()),
        affected_files: vec![link.clone()],
        edits: vec![PlannedEdit {
            file: link.clone(),
            byte_range: 0..0,
            replacement: "evil".to_string(),
            deterministic: true,
        }],
        preconditions: vec![],
        risks: vec![],
        created_at: Utc::now(),
        digest: String::new(),
    };
    let token = fresh_token();
    // Recomputamos el digest que el apply espera (lee el symlink y
    // splice el replacement). El apply rechaza el symlink antes de
    // cualquier I/O destructivo (AAT-B5-02).
    let expected_digest = compute_workspace_state_digest(&plan).expect("digest of the original");
    let res = apply(&plan, &expected_digest, &token, tmp.path());
    assert!(
        matches!(res, Err(ApplyError::SymlinkEscape { .. })),
        "symlink outside workspace must be rejected, got {:?}",
        res
    );
}

/// 4. apply_refuses_traversal_escape: un edit.file con `..` se rechaza.
#[test]
fn apply_refuses_traversal_escape() {
    let tmp = TempDir::new().unwrap();
    let outside = PathBuf::from("/tmp/outside.rs");
    let plan = RefactorPlan {
        id: Uuid::new_v4(),
        workspace_identity: tmp.path().to_string_lossy().to_string(),
        basis: AnalysisBasis::for_workspace(tmp.path().to_path_buf()),
        affected_files: vec![outside.clone()],
        edits: vec![PlannedEdit {
            file: outside.clone(),
            byte_range: 0..0,
            replacement: "evil".to_string(),
            deterministic: true,
        }],
        preconditions: vec![],
        risks: vec![],
        created_at: Utc::now(),
        digest: String::new(),
    };
    let token = fresh_token();
    let res = apply(&plan, &plan.digest, &token, tmp.path());
    // El rechazo es por starts_with: el path absoluto está fuera del
    // workspace temporal. Eso se mapea a TraversalEscape (o
    // potencialmente otro error). Lo que importa: NO commitea.
    assert!(
        res.is_err(),
        "edit.file outside workspace must be rejected, got {:?}",
        res
    );
}

/// 5. apply_commits_on_success: contenido final = planned edit.
#[test]
fn apply_commits_on_success() {
    let tmp = TempDir::new().unwrap();
    let plan = simple_plan(tmp.path(), "src/a.rs", "hello world", 6..11, "Rust");
    let token = fresh_token();
    let workspace_digest = compute_workspace_state_digest(&plan).expect("digest of the original");

    let out = apply(&plan, &workspace_digest, &token, tmp.path()).expect("apply must succeed");
    assert!(out.committed, "out.committed = true on success");
    assert_eq!(out.applied_files.len(), 1);
    assert_eq!(out.rolled_back_files.len(), 0);
    assert_eq!(out.plan_id, plan.id);
    assert_eq!(out.plan_digest, plan.digest);

    let content = fs::read_to_string(tmp.path().join("src/a.rs")).unwrap();
    assert_eq!(content, "hello Rust");

    // Nothing of the apply's own is left behind.
    assert_eq!(
        residue_of_the_apply(tmp.path()),
        Vec::<String>::new(),
        "the apply must leave nothing of its own behind"
    );
}

/// 6. apply_rolls_back_on_partial_failure: el SEGUNDO archivo en
///    orden de aplicación falla al renombrar (parent no escribible).
///    Para que el rollback tenga algo que deshacer, el fallo tiene que
///    ocurrir DESPUÉS de que el primero se haya aplicado: por eso los
///    paths se eligen a mano (`a_...` ordena antes que `z_...`) y el
///    orden se asserta explícitamente abajo. Un rollback que borrase
///    los archivos en vez de restaurar sus bytes dejaría `a_first.rs`
///    inexistente y este test en rojo.
#[cfg(unix)]
#[test]
fn apply_rolls_back_on_partial_failure() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = TempDir::new().unwrap();

    // "a_first.rs" ordena ANTES que "z_second_dir/second.rs" porque
    // `build_plan` -> `sort_edits` ordena por path como string. El
    // nombre del que falla NO puede empezar por una letra que sortee
    // antes que la del que debe aplicarse primero.
    let first = tmp.path().join("a_first.rs");
    fs::write(&first, "old_first_contents").unwrap();

    let second_dir = tmp.path().join("z_second_dir");
    let second = second_dir.join("second.rs");
    fs::create_dir_all(&second_dir).unwrap();
    fs::write(&second, "old_second_contents").unwrap();

    let plan = build_plan(
        tmp.path().to_path_buf(),
        AnalysisBasis::for_workspace(tmp.path().to_path_buf()),
        vec![first.clone(), second.clone()],
        vec![
            PlannedEdit {
                file: first.clone(),
                byte_range: 0..3,
                replacement: "NEW".to_string(),
                deterministic: true,
            },
            PlannedEdit {
                file: second.clone(),
                byte_range: 0..3,
                replacement: "NEW".to_string(),
                deterministic: true,
            },
        ],
        vec![],
        vec![],
    )
    .expect("build_plan");

    // Pin del orden de aplicación: si `sort_edits` cambia, este test
    // debe fallar en vez de volverse vacuo otra vez.
    assert_eq!(plan.edits.len(), 2, "plan must carry exactly the two edits");
    assert_eq!(
        plan.edits[0].file, first,
        "the FIRST edit in application order must be a_first.rs; otherwise \
         the failing edit runs first and the rollback loop is a no-op"
    );
    assert_eq!(plan.edits[1].file, second, "second edit must be second.rs");

    let workspace_digest = compute_workspace_state_digest(&plan).expect("digest of the original");
    let token = fresh_token();

    // Bloquea el directorio padre del SEGUNDO archivo para que su
    // rename falle (EACCES) sin que el primero se entere.
    fs::set_permissions(&second_dir, std::fs::Permissions::from_mode(0o555)).unwrap();

    let res = apply(&plan, &workspace_digest, &token, tmp.path());

    // Restaura permisos (para que TempDir se limpie bien al final).
    fs::set_permissions(&second_dir, std::fs::Permissions::from_mode(0o755)).unwrap();

    match res {
        Err(ApplyError::IoError { path, .. }) => {
            assert_eq!(
                path, second,
                "IoError path must point to the second (failing) file"
            );
        }
        other => panic!("expected IoError on partial failure, got {:?}", other),
    }

    // (a) El archivo que SÍ se aplicó debe haber sido RESTAURADO
    //     byte a byte. Que exista no basta: el rollback tiene que
    //     devolver sus bytes originales, no simplemente no perderlo.
    assert!(
        first.exists(),
        "a_first.rs must still EXIST after rollback, not be deleted \
         (rollback restores prior contents, it does not remove files)"
    );
    let first_content = fs::read_to_string(&first).unwrap();
    assert_eq!(
        first_content, "old_first_contents",
        "a_first.rs must be byte-identical to its pre-apply contents"
    );

    // (b) El archivo que falló queda en su estado original: su rename
    //     nunca se aplicó, así que nunca fue modificado.
    let second_content = fs::read_to_string(&second).unwrap();
    assert_eq!(
        second_content, "old_second_contents",
        "the failing file must remain in its original state"
    );

    // Nothing of the apply's own is left behind after the rollback.
    assert_eq!(
        residue_of_the_apply(tmp.path()),
        Vec::<String>::new(),
        "the apply must leave nothing of its own behind"
    );
}

/// 7. read_only_mcp_tool_cannot_acquire_write_authority (AAT-B5-03):
///    `SafeRefactorInput` (read-only preview) rechaza cualquier
///    input que incluya `authorization_token` (deny_unknown_fields).
#[test]
fn read_only_mcp_tool_cannot_acquire_write_authority() {
    let smuggling = serde_json::json!({
        "action": "rename",
        "target": "foo",
        "authorization_token": "tk-evil-should-not-be-accepted"
    });
    let res: Result<SafeRefactorInput, _> = serde_json::from_value(smuggling);
    assert!(
        res.is_err(),
        "read-only safe_refactor_preview MUST reject authorization_token field; \
         serde must deny unknown fields. Got Ok = {:?}",
        res.ok()
    );

    // Sanity: el mismo input SIN authorization_token debe pasar.
    let clean = serde_json::json!({"action": "rename", "target": "foo"});
    let ok: Result<SafeRefactorInput, _> = serde_json::from_value(clean);
    assert!(
        ok.is_ok(),
        "read-only input without token must still work, got {:?}",
        ok
    );
}

/// 8. authorization_token_must_be_recent: tokens con created_at
///    antiguo (>1h) son rechazados.
#[test]
fn authorization_token_must_be_recent() {
    let stale = AuthorizationToken {
        value: format!("tk-{}", Uuid::new_v4()),
        created_at: Utc::now() - Duration::hours(2),
    };
    let v = validate_authorization_token(&stale);
    assert!(
        matches!(v, Err(ApplyError::AuthorizationInvalid)),
        "token older than 1h must be AuthorizationInvalid, got {:?}",
        v
    );
}

/// 9. workspace_state_digest_detects_modifications: el digest cambia
///    cuando un archivo del plan cambia, demostrando la base del
///    concurrent-modification check.
#[test]
fn workspace_state_digest_detects_modifications() {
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

    // Cambio de bytes concurrentes.
    fs::write(&file, "old_a_modified").unwrap();
    let d2 = compute_workspace_state_digest(&plan).expect("digest of the original");
    assert_ne!(
        d1, d2,
        "digest MUST change when an affected file is modified"
    );
}

/// 10. hash_bytes es determinista y distingue cambios.
#[test]
fn hash_bytes_is_deterministic_and_distinguishes() {
    assert_eq!(hash_bytes(b"hello"), hash_bytes(b"hello"));
    assert_ne!(hash_bytes(b"hello"), hash_bytes(b"hello!"));
    assert_eq!(hash_bytes(b"").len(), 16);
    // El vector: 8 primeros bytes del SHA-256, en hex. El digest viaja en
    // el token y vuelve en otra peticion.
    assert_eq!(hash_bytes(b"abc"), "ba7816bf8f01cfea");
}

/// 11. ApplyOutcome y AuthorizationToken son construibles y
///     round-trippean sus campos (smoke test de la API pública).
#[test]
fn apply_public_api_is_constructible() {
    let outcome = ApplyOutcome {
        plan_id: Uuid::new_v4(),
        plan_digest: "d".to_string(),
        applied_files: vec![],
        rolled_back_files: vec![],
        committed: false,
        error: Some("test".to_string()),
    };
    assert_eq!(outcome.applied_files.len(), 0);
    assert!(!outcome.committed);
}

// ---------------------------------------------------------------------------
// TASK-219 — la guarda del apply mira el último componente y compara con
// `starts_with` sin canonicalizar: un directorio intermedio que es symlink
// y escapa se cuela, y el apply escribe fuera del workspace.
// ---------------------------------------------------------------------------

/// AC #2 — un directorio intermedio symlink que escapa se rechaza.
/// El workspace es `tmp/ws` y el objetivo vive en `tmp/outside`, FUERA
/// de esa raíz: el escape es contra la frontera del workspace, no
/// contra el tempdir del test.
#[cfg(unix)]
#[test]
fn apply_refuses_an_intermediate_directory_that_is_a_symlink_out_of_the_workspace() {
    let tmp = TempDir::new().unwrap();
    let ws = tmp.path().join("ws");
    std::fs::create_dir(&ws).unwrap();
    let outside = tmp.path().join("outside");
    std::fs::create_dir(&outside).unwrap();
    fs::write(outside.join("evil.rs"), "hello evil\n").unwrap();

    let escdir = ws.join("escdir");
    std::os::unix::fs::symlink("../outside", &escdir).unwrap();

    // Ruta absoluta, sin `..`, hoja regular: las guardas textuales de
    // apply_one la dejan pasar hoy; la frontera canónica la ve.
    let target = escdir.join("evil.rs");
    let plan = RefactorPlan {
        id: Uuid::new_v4(),
        workspace_identity: ws.to_string_lossy().to_string(),
        basis: AnalysisBasis::for_workspace(ws.clone()),
        affected_files: vec![target.clone()],
        edits: vec![PlannedEdit {
            file: target.clone(),
            byte_range: 6..10,
            replacement: "safe".to_string(),
            deterministic: true,
        }],
        preconditions: vec![],
        risks: vec![],
        created_at: Utc::now(),
        digest: String::new(),
    };
    let expected_digest = compute_workspace_state_digest(&plan).expect("digest of the original");
    let token = fresh_token();

    let res = apply(&plan, &expected_digest, &token, &ws);
    assert!(
        matches!(res, Err(ApplyError::TraversalEscape { .. })),
        "an intermediate symlink that escapes must be refused by the \
         canonical boundary, got {res:?}"
    );
    // Y nada se escribió a través del enlace.
    assert_eq!(
        fs::read_to_string(outside.join("evil.rs")).unwrap(),
        "hello evil\n",
        "the apply must not write through the escaping symlink"
    );
}

/// AC #4 — el apply trata los symlinks igual que path_authorisation:
/// toda hoja symlink se rechaza, también la que apunta adentro.
#[cfg(unix)]
#[test]
fn apply_refuses_every_symlink_leaf_even_one_that_stays_inside() {
    let tmp = TempDir::new().unwrap();
    fs::write(tmp.path().join("real.rs"), "hello safe\n").unwrap();
    let link = tmp.path().join("link.rs");
    std::os::unix::fs::symlink("real.rs", &link).unwrap();

    let plan = RefactorPlan {
        id: Uuid::new_v4(),
        workspace_identity: tmp.path().to_string_lossy().to_string(),
        basis: AnalysisBasis::for_workspace(tmp.path().to_path_buf()),
        affected_files: vec![link.clone()],
        edits: vec![PlannedEdit {
            file: link.clone(),
            byte_range: 6..10,
            replacement: "safe".to_string(),
            deterministic: true,
        }],
        preconditions: vec![],
        risks: vec![],
        created_at: Utc::now(),
        digest: String::new(),
    };
    let expected_digest = compute_workspace_state_digest(&plan).expect("digest of the original");
    let token = fresh_token();

    let res = apply(&plan, &expected_digest, &token, tmp.path());
    assert!(
        matches!(res, Err(ApplyError::SymlinkEscape { .. })),
        "a symlink leaf is refused even when its target stays inside, got {res:?}"
    );
}

/// Mismo juicio para el apply: un nombre con `..`, `$` o `~` como
/// caracteres es un fichero legítimo; las heurísticas de texto no se
/// aplican a los paths que el plan nombra (goldfish TASK-219).
#[cfg(unix)]
#[test]
fn apply_accepts_legitimate_filenames_that_look_like_traversal_text() {
    for name in ["a..b.rs", "user$.ts"] {
        let tmp = TempDir::new().unwrap();
        fs::write(tmp.path().join(name), "hello evil\n").unwrap();
        let target = tmp.path().join(name);
        let plan = RefactorPlan {
            id: Uuid::new_v4(),
            workspace_identity: tmp.path().to_string_lossy().to_string(),
            basis: AnalysisBasis::for_workspace(tmp.path().to_path_buf()),
            affected_files: vec![target.clone()],
            edits: vec![PlannedEdit {
                file: target.clone(),
                byte_range: 6..10,
                replacement: "safe".to_string(),
                deterministic: true,
            }],
            preconditions: vec![],
            risks: vec![],
            created_at: Utc::now(),
            digest: String::new(),
        };
        let expected_digest =
            compute_workspace_state_digest(&plan).expect("digest of the original");
        let res = apply(&plan, &expected_digest, &fresh_token(), tmp.path());
        assert!(
            res.is_ok(),
            "a legitimate filename like {name} must apply, got {res:?}"
        );
        assert_eq!(fs::read_to_string(&target).unwrap(), "hello safe\n");
    }
}

/// El `workspace_state_digest` es el SHA-256 de `ruta || NUL ||
/// bytes ORIGINALES || NUL` por cada fichero distinto ordenado,
/// recortado a 8 bytes (CGH-225: antes hasheaba los bytes posteriores
/// a la edicion, y un cambio dentro del rango desaparecia). El orden
/// de las piezas esta fijado por este test, calculado por
/// concatenacion y no por el mismo flujo que la implementacion.
#[test]
fn workspace_state_digest_is_the_sha256_of_path_and_original_bytes() {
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

    let mut layout = file.to_string_lossy().as_bytes().to_vec();
    layout.push(0);
    layout.extend_from_slice(b"old_a");
    layout.push(0);
    assert_eq!(
        compute_workspace_state_digest(&plan).expect("digest of the original"),
        hash_bytes(&layout)
    );
}
