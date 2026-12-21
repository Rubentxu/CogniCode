//! CGH-316 (FSQ-07): la selección explícita de raíz gobierna el inventario
//! y el índice, no solo el goal find.
//!
//! El recorrido de producción bajaba a cualquier checkout anidado bajo la
//! raíz elegida: un padre con decenas de worktrees hermanos entregaba las
//! fuentes de todos ellos como si fueran del proyecto preguntado. La
//! frontera que FSQ-01 aplicó a la admisión de find —un directorio con
//! marcador `.git` (fichero o carpeta) es otro repositorio— es ahora la
//! misma en el inventario del que nacen manifiesto, índice y caché: el
//! subárbol anidado no se recorre, y su exclusión es visible sin confundirse
//! con un borrado ni con un agujero de cobertura.
//!
//! Ningún directorio se excluye por llamarse `wt`: lo que decide es el
//! marcador, nunca el nombre.

use std::path::Path;

use cognicode_core::application::graph_snapshot::{
    load_durable_snapshot, save_durable_snapshot, snapshot_key_for,
};
use cognicode_core::application::ingest::{ScanEntry, scan_for_changes, walk_files};
use cognicode_core::domain::aggregates::call_graph::CallGraph;
use cognicode_core::domain::value_objects::file_manifest::FileManifest;
use cognicode_core::infrastructure::graph::source_files;

/// Un padre marcado, con un checkout vecino anidado bajo `wt/` y un árbol
/// suelto sin marcador bajo el mismo `wt/`.
fn parent_with_neighbour() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let parent = tmp.path().join("parent");
    // La raíz elegida es un repositorio (carpeta `.git`).
    std::fs::create_dir_all(parent.join(".git")).expect(".git dir");
    write_source(&parent.join("src/parent.rs"), "parent_symbol");

    // El checkout vecino: otro repositorio anidado, con su marcador.
    let neighbour = parent.join("wt/neighbour");
    std::fs::create_dir_all(neighbour.join(".git")).expect("neighbour .git dir");
    write_source(&neighbour.join("src/neighbour.rs"), "neighbour_symbol");

    // Un árbol sin marcador bajo el mismo nombre `wt`: no es un repositorio,
    // así que la frontera no lo excluye — nunca se excluye por el nombre.
    write_source(&parent.join("wt/loose/loose.rs"), "loose_symbol");

    (tmp, parent, neighbour)
}

fn write_source(path: &Path, symbol: &str) {
    std::fs::create_dir_all(path.parent().expect("parent dir")).expect("mkdir");
    std::fs::write(path, format!("pub fn {symbol}() -> u32 {{ 1 }}\n")).expect("source");
}

#[test]
fn an_explicit_root_does_not_walk_the_neighbouring_checkout() {
    let (_tmp, parent, neighbour) = parent_with_neighbour();

    let inventory = source_files::inventory(&parent);
    let paths: Vec<String> = inventory
        .files
        .iter()
        .map(|f| f.path.to_string_lossy().into_owned())
        .collect();

    assert!(
        paths.iter().any(|p| p.ends_with("src/parent.rs")),
        "las fuentes de la raíz elegida están en el inventario: {paths:?}"
    );
    assert!(
        paths.iter().any(|p| p.ends_with("wt/loose/loose.rs")),
        "un árbol sin marcador no se excluye por llamarse wt: {paths:?}"
    );
    assert!(
        !paths.iter().any(|p| p.ends_with("neighbour.rs")),
        "el inventario no recorre el checkout vecino tras resolver la frontera: {paths:?}"
    );

    // La exclusión es visible y no es un agujero: nada tras la frontera se
    // predica ausente, porque nunca se declaró dentro del ámbito.
    assert_eq!(
        inventory.excluded_repositories,
        vec![neighbour.clone()],
        "la exclusión del checkout vecino queda registrada como exclusión"
    );
    assert!(
        inventory.coverage_holes().iter().all(|hole| !hole
            .path
            .starts_with(&neighbour.to_string_lossy().to_string())),
        "lo excluido por la frontera no es un agujero de cobertura"
    );
}

#[test]
fn selecting_the_neighbour_as_root_changes_the_result() {
    let (_tmp, parent, neighbour) = parent_with_neighbour();

    let from_parent = source_files::inventory(&parent);
    let from_neighbour = source_files::inventory(&neighbour);

    let parent_has_neighbour = from_parent
        .files
        .iter()
        .any(|f| f.path.ends_with("neighbour.rs"));
    let neighbour_has_its_own = from_neighbour
        .files
        .iter()
        .any(|f| f.path.ends_with("neighbour.rs"));

    assert!(
        neighbour_has_its_own,
        "elegido como raíz, el checkout vecino sí entrega sus fuentes"
    );
    assert!(
        !parent_has_neighbour,
        "y elegido el padre, las mismas fuentes quedan fuera: cambiar solo la raíz cambia el resultado"
    );
    assert!(
        from_neighbour.excluded_repositories.is_empty(),
        "la raíz elegida nunca se excluye a sí misma: {:?}",
        from_neighbour.excluded_repositories
    );
}

#[test]
fn a_git_file_marks_the_same_boundary_as_a_git_directory() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let parent = tmp.path().join("parent");
    std::fs::create_dir_all(parent.join(".git")).expect(".git dir");
    write_source(&parent.join("src/parent.rs"), "parent_symbol");

    // Submódulo o worktree: el marcador es un fichero, no una carpeta.
    // (Un nombre que el filtro por nombre no poda: la exclusión ha de
    // venir de la frontera, no de `vendor/`.)
    let submodule = parent.join("modules/sub");
    std::fs::create_dir_all(&submodule).expect("submodule dir");
    std::fs::write(
        submodule.join(".git"),
        "gitdir: ../.git/modules/vendor/sub\n",
    )
    .expect(".git file");
    write_source(&submodule.join("src/sub.rs"), "submodule_symbol");

    let inventory = source_files::inventory(&parent);

    assert!(
        !inventory.files.iter().any(|f| f.path.ends_with("sub.rs")),
        "un submódulo anidado no entra en el inventario del padre"
    );
    assert_eq!(
        inventory.excluded_repositories,
        vec![submodule],
        "el submódulo queda registrado como exclusión por la frontera"
    );
}

#[test]
fn the_scan_index_obeys_the_same_boundary_and_never_publishes_an_exclusion_as_a_deletion() {
    let (_tmp, parent, neighbour) = parent_with_neighbour();

    let walked = walk_files(&parent);
    assert!(
        !walked.iter().any(|p| p.ends_with("neighbour.rs")),
        "el índice no recoge ficheros del checkout vecino: {walked:?}"
    );
    assert!(
        walked.iter().any(|p| p.ends_with("wt/loose/loose.rs")),
        "el árbol sin marcador sigue en el índice: {walked:?}"
    );

    // Un índice anterior conocía el fichero vecino. Que la frontera lo
    // excluya ahora no es un borrado: publicar Deleted sería confundir la
    // exclusión con un archivo que nadie borró.
    let mut previous = std::collections::HashMap::new();
    previous.insert(
        "wt/neighbour/src/neighbour.rs".to_string(),
        ScanEntry {
            content_hash: Some("previous-hash".to_string()),
            mtime_millis: Some(1_000),
        },
    );
    let changes = scan_for_changes(&parent, &previous);
    assert!(
        !changes.iter().any(|c| c.path.ends_with("neighbour.rs")),
        "la exclusión por la frontera no se publica como borrado: {changes:?}"
    );
    let _ = neighbour;
}

#[test]
fn the_cache_key_distinguishes_the_scope_besides_the_producer() {
    let (_tmp, parent, neighbour) = parent_with_neighbour();
    let db = _tmp.path().join("graph.cache");

    // Una caché amplia anterior: mismo productor, mismo workspace, pero
    // calculada sin excluir al vecino. Con el alcance en la clave, no es
    // la misma entrada: no se sirve como si tuviera el nuevo alcance.
    let wide_key = snapshot_key_for(&parent, &[]);
    let scoped_key = snapshot_key_for(&parent, std::slice::from_ref(&neighbour));
    assert!(
        !wide_key.same_producer_as(&scoped_key),
        "cambiar la frontera invalida la entrada, con el mismo productor"
    );

    // La clave guardada con el ámbito vigente round-trips con su ámbito:
    // es la que la comparación posterior encuentra.
    let graph = CallGraph::new();
    let manifest = FileManifest::new(parent.clone());
    save_durable_snapshot(&db, &scoped_key, &graph, &manifest, &[], &[], &[]).expect("save");
    let (loaded_key, ..) = load_durable_snapshot(&db).expect("the snapshot loads");
    assert_eq!(loaded_key, scoped_key);
    assert!(loaded_key.same_producer_as(&scoped_key));
    assert!(
        !loaded_key.same_producer_as(&wide_key),
        "y no se confunde con la entrada amplia anterior"
    );

    // Elegir el vecino como raíz es otra identidad: workspace y ámbito.
    let neighbour_key = snapshot_key_for(&neighbour, &[]);
    assert!(
        !scoped_key.same_producer_as(&neighbour_key),
        "una selección multirraíz intencional conserva identidades separadas"
    );
}

#[cfg(unix)]
#[test]
fn a_directory_the_walk_cannot_read_is_a_hole_never_a_boundary_exclusion() {
    use std::os::unix::fs::PermissionsExt as _;

    let tmp = tempfile::tempdir().expect("tempdir");
    let parent = tmp.path().join("parent");
    std::fs::create_dir_all(parent.join(".git")).expect(".git dir");
    write_source(&parent.join("src/parent.rs"), "parent_symbol");
    let locked = parent.join("locked");
    write_source(&locked.join("inside.rs"), "locked_symbol");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).expect("chmod 0o000");
    if std::fs::read_dir(&locked).is_ok() {
        // Root salta el DAC: el caso no se puede medir en esta máquina.
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755))
            .expect("restore perms");
        eprintln!("SKIP: root bypasses permissions; nothing to measure here");
        return;
    }

    let inventory = source_files::inventory(&parent);
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755))
        .expect("restore perms for cleanup");

    assert!(
        !inventory.errors.is_empty(),
        "un directorio ilegible es un error del recorrido, no una exclusión"
    );
    assert!(
        inventory.excluded_repositories.is_empty(),
        "la frontera no excluye por sospecha lo que no pudo comprobar: {:?}",
        inventory.excluded_repositories
    );
    assert!(
        !inventory
            .files
            .iter()
            .any(|f| f.path.ends_with("inside.rs")),
        "lo que no se pudo leer no se inventa como leído"
    );
}

#[cfg(unix)]
#[test]
fn a_symlink_to_a_neighbouring_checkout_is_never_walked() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let parent = tmp.path().join("parent");
    std::fs::create_dir_all(parent.join(".git")).expect(".git dir");
    write_source(&parent.join("src/parent.rs"), "parent_symbol");

    let outside = tmp.path().join("outside");
    write_source(&outside.join("hidden.rs"), "hidden_symbol");
    std::os::unix::fs::symlink(&outside, parent.join("linked")).expect("symlink dir");

    let inventory = source_files::inventory(&parent);
    assert!(
        !inventory
            .files
            .iter()
            .any(|f| f.path.ends_with("hidden.rs")),
        "nada tras un enlace se recorre, haya marcador o no"
    );
    assert!(
        inventory.excluded_repositories.is_empty(),
        "un enlace no es un repositorio anidado: {:?}",
        inventory.excluded_repositories
    );
}
