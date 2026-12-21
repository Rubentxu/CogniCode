//! La frontera del workspace: qué subárbol es otro repositorio.
//!
//! La política vive en el dominio porque la obedecen capas que no
//! pueden depender de infraestructura: el recorrido del grafo
//! (`infrastructure::walk_policy` la reexporta y la aplica a sus
//! walkers), el scan de ingesta de la capa de aplicación y la admisión
//! de la interfaz. Una sola definición, o tres respuestas sobre el
//! mismo árbol.
//!
//! La regla (CGH-316, la misma admisión que FSQ-01 aplicó a find): un
//! directorio **bajo la raíz elegida** que lleva su propio marcador
//! `.git` —fichero o carpeta— es otro repositorio: un checkout vecino,
//! un submódulo, un worktree de otra raíz. No se recorre, sea cual sea
//! su nombre; la raíz elegida nunca se poda a sí misma.
//!
//! Este módulo no lee el contenido del marcador ni invoca a git: la
//! frontera es la presencia del marcador, no lo que señala.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Los repositorios anidados que un recorrido podó en la frontera, en
/// orden de descubrimiento.
///
/// Lo rellena [`prunes_as_nested_repository`] desde el `filter_entry`
/// de un walker, mientras el recorrido corre: podar y registrar son la
/// misma pasada, así que el caso común nunca paga un segundo recorrido
/// para saber dónde estaba su frontera.
pub type BoundaryExclusions = Arc<Mutex<Vec<PathBuf>>>;

/// Un recorder de [`BoundaryExclusions`] vacío.
pub fn new_boundary_exclusions() -> BoundaryExclusions {
    Arc::new(Mutex::new(Vec::new()))
}

/// Vacía un recorder: los repositorios podados, ordenados y sin
/// duplicados, para que dos recorridos del mismo árbol registren la
/// misma frontera.
pub fn take_boundary_exclusions(recorder: &BoundaryExclusions) -> Vec<PathBuf> {
    let mut taken = recorder
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    taken.sort();
    taken.dedup();
    taken
}

/// Si `dir` lleva un marcador de repositorio: una entrada `.git` que es
/// fichero (el puntero gitdir de un worktree o un submódulo) o carpeta
/// (los metadatos propios de un repositorio).
///
/// El contenido del marcador no se lee nunca. Una entrada que no es ni
/// lo uno ni lo otro —un enlace, un socket— no es un marcador que el
/// producto entienda, y se reporta en vez de adivinarse, como hacía la
/// admisión de FSQ-01. `NotFound` es la respuesta ordinaria para un
/// directorio dentro de un único repositorio.
pub fn repository_marker(dir: &Path) -> Result<bool, String> {
    match dir.join(".git").symlink_metadata() {
        Ok(meta) if meta.is_file() || meta.is_dir() => Ok(true),
        Ok(_) => Err("unexpected .git entry; select a repository root".into()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("cannot check repository boundary: {error}")),
    }
}

/// Si el recorrido debe detenerse en `path`, y registra la detención.
///
/// Un directorio bajo la raíz (depth > 0) con marcador propio es la
/// frontera: no se desciende, se llame como se llame. La raíz elegida
/// (depth 0) nunca se poda: elegirla es la decisión explícita del
/// llamante, y una raíz de repositorio es el caso común. Un directorio
/// cuyo marcador no se puede comprobar —permisos, una carrera— no se
/// poda por sospecha: el recorrido desciende y lo que no pueda hacer
/// ahí aflora como error del recorrido, un agujero en la cobertura,
/// nunca como una exclusión silenciosa.
pub fn prunes_as_nested_repository(
    path: &Path,
    depth: usize,
    is_dir: bool,
    recorder: &BoundaryExclusions,
) -> bool {
    if depth == 0 || !is_dir {
        return false;
    }
    match repository_marker(path) {
        Ok(true) => {
            recorder
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(path.to_path_buf());
            true
        }
        Ok(false) | Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_git_directory_and_a_git_file_are_both_markers_and_their_absence_is_not() {
        let tmp = tempfile::tempdir().unwrap();

        let as_dir = tmp.path().join("as_dir");
        std::fs::create_dir_all(as_dir.join(".git")).unwrap();
        assert!(repository_marker(&as_dir).expect("dir marker"));

        let as_file = tmp.path().join("as_file");
        std::fs::create_dir_all(&as_file).unwrap();
        std::fs::write(as_file.join(".git"), "gitdir: ../.git/worktrees/x\n").unwrap();
        assert!(repository_marker(&as_file).expect("file marker"));

        let plain = tmp.path().join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        assert!(!repository_marker(&plain).expect("no marker"));
    }

    #[test]
    fn a_nested_repository_is_pruned_and_recorded_but_the_root_never_is() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        let nested = root.join("packages/nested");
        std::fs::create_dir_all(nested.join(".git")).unwrap();
        let recorder = new_boundary_exclusions();

        // Depth 0 is the selected root: never pruned, marker or not.
        assert!(!prunes_as_nested_repository(&root, 0, true, &recorder));
        // A nested directory carrying its own marker is the boundary.
        assert!(prunes_as_nested_repository(&nested, 2, true, &recorder));
        // Files are never boundary candidates, marker sibling or not.
        assert!(!prunes_as_nested_repository(
            &nested.join("src.rs"),
            3,
            false,
            &recorder
        ));
        assert_eq!(take_boundary_exclusions(&recorder), vec![nested]);
    }
}
