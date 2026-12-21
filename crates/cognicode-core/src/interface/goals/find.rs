//! El goal `find`: dónde está un símbolo.
//!
//! Resuelve un nombre a los sitios donde está declarado. Es la pregunta del
//! homónimo: el mismo nombre puede estar en dos ficheros, y un goal que
//! devolviera sólo uno publicaría media verdad.
//!
//! ## De quién es la respuesta
//!
//! De la índices del servicio: el goal no cuenta los símbolos por su cuenta,
//! pregunta al dueño y publica lo que dijo.

mod scope;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

use crate::domain::value_objects::NameComparison;
use crate::infrastructure::graph::source_files::inventory;
use crate::interface::coverage::CoverageInfo;
use crate::interface::goals::GoalEnvironment;
use crate::interface::goals::common::{GoalBasis, coverage_line, graph_basis};

#[derive(Debug, Clone, Deserialize, Serialize, schemars::JsonSchema)]
/// Input for the `find` goal
pub struct FindInput {
    /// The name of the symbol to find
    pub symbol: String,
}

/// La respuesta del goal `find`.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GoalFind {
    /// Una línea que resume la respuesta.
    pub summary: String,
    /// La versión del esquema de esta respuesta.
    pub schema_version: String,
    /// El goal que contesta.
    pub goal: String,
    /// El nombre que se buscó.
    pub symbol: String,
    /// Los sitios donde el nombre está declarado.
    pub locations: Vec<FoundSymbol>,
    /// Cómo se comparó el nombre buscado con las declaraciones que
    /// responde.
    ///
    /// La comparación es del lenguaje de cada declaración: un lenguaje que
    /// distingue mayúsculas sólo contesta con la declaración escrita
    /// como el nombre buscado, y uno que las pliega contesta con todas
    /// las declaraciones del nombre plegado. La palabra es sobre la
    /// respuesta: `exact` dice que todas las declaraciones que publica
    /// están escritas como el nombre buscado, y `case-insensitive` que
    /// alguna contesta sólo porque el lenguaje que la escribió pliega la
    /// grafía. Sin ella, un recuento de declaraciones se lee como el
    /// recuento del nombre buscado, y no lo es.
    pub comparison: NameComparison,
    /// What the graph this answer was computed over covers. An empty list
    /// over a tree with unread files is not the same answer as an empty
    /// list over a tree that was read whole.
    pub coverage: CoverageInfo,
    /// What the graph was built from, when the load kept it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub basis: Option<GoalBasis>,
}

/// Un sitio donde el nombre está declarado.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FoundSymbol {
    /// El nombre con el que el símbolo está declarado.
    ///
    /// Es el nombre de la declaración, no el que se buscó: en un lenguaje
    /// que pliega la grafía, `ok` responde a `Ok`, y publicar el nombre
    /// buscado sería publicar una declaración que no está ahí.
    pub name: String,
    /// El tipo del símbolo, con el nombre que le da el dominio.
    pub kind: String,
    /// La identidad en el grafo de esta declaración, cuando el grafo la
    /// conoce: la misma que `inspect` publica para el mismo símbolo.
    /// Ausente si el índice respondió una declaración que el grafo en
    /// mano no contiene, en vez de una identidad inventada.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// El fichero donde está declarado.
    pub file: String,
    /// La línea (contada desde uno).
    pub line: u32,
    /// La columna (contada desde uno).
    pub column: u32,
}

/// La respuesta del goal `find` para ese símbolo.
pub fn find(ctx: &GoalEnvironment, symbol: &str) -> Result<GoalFind, String> {
    scope::admit(ctx.workspace, ctx.cancellation.map(|flag| flag.as_ref()))?;
    let graph = ctx.graph()?;
    let built = &graph.graph;
    // La identidad de una declaracion vive en el grafo, no en el indice:
    // cada sitio del indice se casa con el simbolo del grafo declarado en
    // el mismo sitio. Sin pareja en el grafo no se publica identidad.
    let mut ids_by_place: std::collections::HashMap<(String, u32, String, String), String> =
        std::collections::HashMap::new();
    for (id, found) in built.graph.symbol_ids() {
        let place = found.location();
        ids_by_place.insert(
            (
                place.file().to_string(),
                place.line(),
                found.name().to_string(),
                found.kind().to_string(),
            ),
            id.as_str().to_string(),
        );
    }
    let locations: Vec<FoundSymbol> = graph
        .service
        .find_symbol(symbol, ctx.workspace)
        .locations
        .into_iter()
        .map(|location| {
            let id = ids_by_place.get(&(
                location.file.clone(),
                location.line,
                location.name.clone(),
                location.symbol_kind.to_string(),
            ));
            FoundSymbol {
                name: location.name.clone(),
                kind: location.symbol_kind.to_string(),
                id: id.cloned(),
                file: location.file.clone(),
                line: location.line + 1,
                column: location.column + 1,
            }
        })
        .collect();

    let comparison = NameComparison::of(symbol, locations.iter().map(|l| l.name.as_str()));

    let summary = if locations.is_empty() {
        let mut text = format!("`{symbol}` is not in the project's symbols.");
        text.push_str(&unindexed_note(ctx.workspace));
        text
    } else {
        format!("`{symbol}` is declared in {} place(s).", locations.len())
    };

    Ok(GoalFind {
        summary,
        schema_version: "cognicode.goal.find/v1".to_string(),
        goal: "find".to_string(),
        symbol: symbol.to_string(),
        locations,
        comparison,
        coverage: CoverageInfo::of(&built.coverage),
        basis: graph_basis(ctx.workspace, built),
    })
}

/// Lo que una respuesta vacía no puede afirmar: los tipos que el índice no
/// lee en los lenguajes del proyecto. Vacío si no falta ninguno.
fn unindexed_note(workspace: &Path) -> String {
    let mut gaps: Vec<String> = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for file in inventory(workspace).source_files() {
        let Some(language) = file.language else {
            continue;
        };
        let kinds = language.unread_class_kinds();
        if kinds.is_empty() || !seen.insert(language.name()) {
            continue;
        }
        gaps.push(format!("{} ({})", language.name(), kinds.join(", ")));
    }
    if gaps.is_empty() {
        return String::new();
    }
    format!(
        " The answer is not complete: these declarations are not indexed: {}.",
        gaps.join("; ")
    )
}

/// La implementación del goal: lee sus argumentos y devuelve su respuesta.
pub fn run(ctx: &GoalEnvironment, arguments: &Value) -> Result<Value, String> {
    let input: FindInput = serde_json::from_value(arguments.clone())
        .map_err(|error| format!("the arguments of the goal `find` are not valid: {error}"))?;
    let answer = find(ctx, &input.symbol)?;
    serde_json::to_value(answer)
        .map_err(|error| format!("the answer of the goal `find` is not serialisable: {error}"))
}

/// La respuesta del goal `find` en texto.
pub fn render(answer: &Value) -> String {
    let found: GoalFind = serde_json::from_value(answer.clone())
        .expect("the answer of the goal `find` is the answer its own type describes");
    let mut text = String::new();
    text.push_str(&found.summary);
    text.push('\n');
    text.push_str(&format!("  comparison: {}\n", found.comparison.as_str()));
    for location in &found.locations {
        text.push_str(&format!(
            "  {}:{}:{} {} ({})\n",
            location.file, location.line, location.column, location.name, location.kind
        ));
    }
    text.push_str(&coverage_line(&found.coverage));
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_refuses_ambiguous_parent_before_loading_a_graph() {
        for directory_marker in [false, true] {
            let dir = tempfile::tempdir().expect("root");
            let child = dir.path().join("visible").join("checkout");
            std::fs::create_dir_all(&child).expect("checkout");
            let marker = child.join(".git");
            if directory_marker {
                std::fs::create_dir(&marker).expect("repository");
            } else {
                std::fs::write(&marker, "gitdir: ../git/worktrees/detached\n").expect("worktree");
            }
            std::fs::write(child.join("lib.rs"), "pub struct Journey;").expect("source");
            let cache = tempfile::tempdir().expect("cache");
            let parent = GoalEnvironment::new(dir.path(), Some(cache.path()));
            let error = find(&parent, "Journey").expect_err("ambiguous root");
            assert!(error.contains("nested repository"));
            assert!(
                std::fs::read_dir(cache.path())
                    .expect("cache")
                    .next()
                    .is_none()
            );
            let answer = find(&GoalEnvironment::new(&child, None), "Journey").expect("root");
            assert_eq!(answer.locations.len(), 1);
        }
    }

    #[test]
    fn find_uses_the_same_ignores_as_the_graph_and_preserves_a_directory_named_wt() {
        let dir = tempfile::tempdir().expect("root");
        let root = dir.path();
        std::fs::create_dir_all(root.join("ignored/.git")).expect("ignored");
        std::fs::create_dir_all(root.join(".muse/checkout/.git")).expect("hidden");
        std::fs::create_dir_all(root.join("wt")).expect("ordinary sources");
        std::fs::write(root.join(".gitignore"), "/ignored/\n").expect("ignore");
        std::fs::write(root.join("wt/lib.rs"), "pub struct Journey;").expect("source");
        let answer = find(&GoalEnvironment::new(root, None), "Journey").expect("loose tree");
        assert_eq!(answer.locations.len(), 1);
    }

    #[test]
    fn find_scope_limits_admit_the_exact_boundary_and_reject_one_more() {
        let dir = tempfile::tempdir().expect("root");
        let root = dir.path();
        for index in 0..scope::ENTRY_LIMIT {
            std::fs::write(root.join(format!("entry-{index:05}.txt")), "").expect("entry");
        }
        scope::admit(root, None).expect("exactly at the entry limit");
        std::fs::write(root.join("entry-overflow.txt"), "").expect("entry");
        let error =
            find(&GoalEnvironment::new(root, None), "Journey").expect_err("over the entry limit");
        assert!(error.contains("entries"), "{error}");

        let dir = tempfile::tempdir().expect("root");
        let source = dir.path().join("big.rs");
        let file = std::fs::File::create(&source).expect("source");
        file.set_len(scope::SOURCE_BYTES).expect("sparse size");
        drop(file);
        scope::admit(dir.path(), None).expect("exactly at the byte limit");
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(&source)
            .expect("source");
        file.set_len(scope::SOURCE_BYTES + 1).expect("sparse size");
        drop(file);
        let error = find(&GoalEnvironment::new(dir.path(), None), "Journey")
            .expect_err("over the byte limit");
        assert!(error.contains("source bytes"), "{error}");
    }

    #[test]
    fn find_checks_cancellation_before_accessing_a_marked_workspace() {
        let root = tempfile::tempdir().expect("root");
        std::fs::create_dir(root.path().join(".git")).expect("repository");
        let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let ctx = GoalEnvironment::new(root.path(), None).with_cancellation(&flag);
        let error = find(&ctx, "Journey").expect_err("already cancelled");
        assert!(error.contains("cancelled"));
    }

    #[test]
    fn find_answers_each_repository_root_with_only_its_own_symbols() {
        let dir = tempfile::tempdir().expect("root");
        let main = dir.path().join("main");
        let copy = dir.path().join("copy");
        std::fs::create_dir_all(main.join(".git")).expect("main repository");
        std::fs::create_dir_all(&copy).expect("copy");
        std::fs::write(copy.join(".git"), "gitdir: ../git/worktrees/copy\n").expect("worktree");
        std::fs::write(main.join("lib.rs"), "pub struct Alpha;").expect("source");
        std::fs::write(copy.join("lib.rs"), "pub struct Beta;").expect("source");

        let in_main = find(&GoalEnvironment::new(&main, None), "Alpha").expect("main root");
        assert_eq!(in_main.locations.len(), 1);
        assert_eq!(in_main.locations[0].name, "Alpha");
        let foreign_in_main = find(&GoalEnvironment::new(&main, None), "Beta").expect("main root");
        assert!(foreign_in_main.locations.is_empty());

        let in_copy = find(&GoalEnvironment::new(&copy, None), "Beta").expect("copy root");
        assert_eq!(in_copy.locations.len(), 1);
        assert_eq!(in_copy.locations[0].name, "Beta");
        let foreign_in_copy = find(&GoalEnvironment::new(&copy, None), "Alpha").expect("copy root");
        assert!(foreign_in_copy.locations.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn find_does_not_follow_a_symlinked_repository_in_an_unmarked_tree() {
        let dir = tempfile::tempdir().expect("root");
        let root = dir.path().join("loose");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&root).expect("loose root");
        std::fs::create_dir_all(outside.join(".git")).expect("linked repository");
        std::fs::write(outside.join("lib.rs"), "pub struct Journey;").expect("linked source");
        std::fs::write(root.join("lib.rs"), "pub struct Helper;").expect("source");
        std::os::unix::fs::symlink(&outside, root.join("linked")).expect("symlink");

        let journeys = find(&GoalEnvironment::new(&root, None), "Journey").expect("loose tree");
        assert!(journeys.locations.is_empty());
        let helpers = find(&GoalEnvironment::new(&root, None), "Helper").expect("loose tree");
        assert_eq!(helpers.locations.len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn find_refuses_an_unmarked_tree_it_cannot_read_fully() {
        use std::os::unix::fs::PermissionsExt;

        struct RestorePermissions(std::path::PathBuf, std::fs::Permissions);
        impl Drop for RestorePermissions {
            fn drop(&mut self) {
                let _ = std::fs::set_permissions(&self.0, self.1.clone());
            }
        }

        let dir = tempfile::tempdir().expect("root");
        let root = dir.path();
        let sealed = root.join("sealed");
        std::fs::create_dir_all(&sealed).expect("sealed directory");
        std::fs::write(sealed.join("lib.rs"), "pub struct Journey;").expect("source");
        let guard = RestorePermissions(
            sealed.clone(),
            std::fs::metadata(&sealed).expect("metadata").permissions(),
        );
        std::fs::set_permissions(&sealed, std::fs::Permissions::from_mode(0o000))
            .expect("seal directory");
        // The probe must fail here: a caller that can still read the sealed
        // directory (root) would make this test pass vacuously.
        assert_eq!(
            std::fs::read_dir(&sealed)
                .expect_err("sealed directory must not read")
                .kind(),
            std::io::ErrorKind::PermissionDenied
        );

        let error =
            find(&GoalEnvironment::new(root, None), "Journey").expect_err("unreadable tree");
        assert!(
            error.contains("cannot check repository boundary"),
            "{error}"
        );
        drop(guard);
    }

    #[test]
    fn a_symbol_that_is_not_there_says_so() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("main.rs"), "fn main() {}").expect("write");

        let answer =
            find(&GoalEnvironment::new(dir.path(), None), "nowhere").expect("the goal answers");

        assert!(answer.locations.is_empty());
        assert!(answer.summary.contains("not in the project's symbols"));
    }

    #[test]
    fn a_declared_type_is_found_or_the_answer_does_not_claim_completeness() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join("lib.rs"),
            "pub enum SurfaceProfile { A, B }\npub struct Cfg { pub p: SurfaceProfile }\n",
        )
        .expect("write");

        for name in ["SurfaceProfile", "Cfg"] {
            let answer =
                find(&GoalEnvironment::new(dir.path(), None), name).expect("the goal answers");
            assert!(
                !answer.locations.is_empty(),
                "`{name}` is declared in lib.rs but find says: {}",
                answer.summary
            );
        }
    }

    #[test]
    fn an_empty_answer_names_the_kinds_the_index_does_not_read() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join("a.c"),
            "typedef int T;\nint f(void){return 0;}\n",
        )
        .expect("write");

        let answer =
            find(&GoalEnvironment::new(dir.path(), None), "nowhere").expect("the goal answers");

        assert!(answer.locations.is_empty());
        assert!(
            answer.summary.contains("not indexed") && answer.summary.contains("C"),
            "an empty answer over a language with unread kinds must say so: {}",
            answer.summary
        );
    }

    #[test]
    fn an_empty_answer_over_a_fully_read_language_does_not_hedge() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("k.kt"), "class K\n").expect("write");

        let answer =
            find(&GoalEnvironment::new(dir.path(), None), "nowhere").expect("the goal answers");

        assert!(
            !answer.summary.contains("not indexed"),
            "{}",
            answer.summary
        );
    }

    #[test]
    fn a_symbol_that_is_there_says_where() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("main.rs"), "fn helper() {}\nfn main() {}").expect("write");

        let answer =
            find(&GoalEnvironment::new(dir.path(), None), "helper").expect("the goal answers");

        assert_eq!(answer.locations.len(), 1);
        assert!(answer.locations[0].file.ends_with("main.rs"));
        assert_eq!(answer.locations[0].line, 1);
    }

    #[test]
    fn the_text_says_what_the_search_covered() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("main.rs"), "fn helper() {}\nfn main() {}").expect("write");
        let ask = |dir: &Path| {
            let environment = GoalEnvironment::new(dir, None);
            let arguments = serde_json::json!({ "symbol": "helper" });
            render(&run(&environment, &arguments).expect("answers"))
        };

        let whole = ask(dir.path());
        assert!(whole.ends_with("  coverage: complete\n"), "{whole}");

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/nowhere", dir.path().join("link.rs")).expect("symlink");
            let partial = ask(dir.path());
            assert!(
                partial.ends_with("  coverage: partial (1 file(s) unreadable)\n"),
                "a search over a tree it could not read whole says so: {partial}"
            );
        }
    }
}
