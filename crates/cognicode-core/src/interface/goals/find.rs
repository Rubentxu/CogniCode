//! The `find` goal: where a symbol is declared.
//!
//! It resolves a name to the places that declare it. The same name may be
//! declared in two files, and a goal that returned only one would publish
//! half the truth.
//!
//! ## Two contracts, one goal (CGH-314, FSQ-05)
//!
//! The ordinary invocation answers from the **declaration search** over the
//! sources (`find_declarations`): it inventories the tree once, reads each
//! selected source once, keeps only the matches, builds no graph, writes no
//! snapshot and does not touch the session. It publishes contract v2: the
//! declaration scope examined (`declarations`: files and bytes), the holes
//! of that search as declaration coverage (`coverage`: complete, or
//! partial with the unreadable files and their reasons), and the identity of
//! the bytes that produced the declarations
//! (`basis.source_manifest_digest`, the same digest the graph route
//! publishes for that tree) with `graph_source` absent because there is no
//! graph to name. Graph facts (references without a declaration, refused
//! relations) are not evaluated on this route and are declared as such
//! (`graph_coverage_evaluated: false`): never as a measured zero.
//! `truncated` is `false` because this contract applies no cap; a future
//! budget that truncates must set it.
//!
//! Whoever requires the graph coverage of the previous contract asks for
//! `include_graph_coverage: true` and receives exactly the previous (v1)
//! answer: the built or served graph, its measured coverage and its origin
//! (`graph_source: built | cache | daemon`), with `declarations` absent.
//! That is the documented compatible route for consumers of the previous
//! format; the new consumer reads v2 and tells "not declared in what was
//! read" from "declared nowhere" by the published coverage.
//!
//! ## Gaps, absences and errors
//!
//! An empty answer over holes says "not in the part of the tree that was
//! read" (a partial search); an empty answer with no holes is a measured
//! absence over the tree that was read, and the summary states which one it
//! is. Only an empty answer adds the note for languages with declaration
//! kinds the index does not read (`not indexed`); a non-empty answer does
//! not hedge. A source that cannot be read (I/O error, invalid UTF-8 or a
//! failed parse) does not fail the call: it is recorded as a hole
//! (`source_files::unreadable`) and the answer is `Ok` with a partial
//! `coverage` and a summary that says the search is partial — never a
//! silently complete list. Admission of the scope (an ambiguous nested
//! repository, entry or byte limit), a withdrawn request and an over-budget
//! source fail with an error (`budget.charge_file` cuts before the read),
//! and the search checks withdrawal before starting each read; a failed
//! scope admission or a cut never becomes a partial list read as absence.
//!
//! ## Retirement conditions
//!
//! The v1 compatibility route (`include_graph_coverage: true`,
//! `cognicode.goal.find/v1`) stays until no consumer requires measured
//! graph coverage; when that consumer set is empty, the flag and the v1
//! schema retire together. The v2 marker `graph_coverage_evaluated` retires
//! only when graph facts are evaluated or are absent from every consumer
//! contract; while an unevaluated graph fact may be published, the marker
//! keeps its empty list from reading as a proven zero. The v2 schema and
//! its `declarations` scope are the default contract and do not depend on
//! the compatibility route.

mod scope;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

use crate::application::services::analyze::{Coverage, CoverageFacts};
use crate::application::work_budget::GraphWorkBudget;
use crate::domain::aggregates::{Symbol, SymbolId};
use crate::domain::value_objects::{NameComparison, SymbolKind, SymbolLocation};
use crate::infrastructure::graph::lightweight_index::{
    DeclarationSearch, DeclarationSearchError, find_declarations_within, unindexed_language_gaps,
};
use crate::infrastructure::graph::source_files::inventory_within;
use crate::interface::coverage::CoverageInfo;
use crate::interface::goals::GoalEnvironment;
use crate::interface::goals::common::{GoalBasis, coverage_line, graph_basis, manifest_basis};

#[derive(Debug, Clone, Deserialize, Serialize, schemars::JsonSchema)]
/// Input for the `find` goal
pub struct FindInput {
    /// The name of the symbol to find
    pub symbol: String,
    /// Graph-coverage contract (v1) with measured coverage and origin.
    /// Default (false): declaration search, no graph (v2).
    #[serde(default)]
    pub include_graph_coverage: bool,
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
    /// What this answer was computed over. In the default contract (v2)
    /// it is the coverage of the declaration search: the files it could
    /// not read, with their reasons. In the graph contract (v1, opt-in)
    /// it is the coverage the graph build measured.
    pub coverage: CoverageInfo,
    /// What the graph was built from, when the load kept it. In v2 it
    /// dates the tree that was read and names no graph
    /// (`graph_source` absent): there is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub basis: Option<GoalBasis>,
    /// The declaration scope the answer was searched over: how many
    /// sources the search actually examined and their bytes. Present
    /// only in v2; the graph route examines no sources itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declarations: Option<DeclarationScope>,
    /// Whether the graph facts behind `coverage` (references without a
    /// declaration, relations the repository refused) were evaluated
    /// for this answer. `false` in v2: those counts were not measured,
    /// and an empty list there is "not evaluated", never a proven zero.
    /// A v1 payload, which predates the field, reads as `true`.
    #[serde(default = "default_true")]
    pub graph_coverage_evaluated: bool,
    /// Whether matches were left out by a budget. The declaration
    /// search applies no cap in this contract, so every pertinent
    /// match is published and this is `false`; a future budget that
    /// truncates must set it and say what was omitted rather than
    /// publish a partial list as whole.
    #[serde(default)]
    pub truncated: bool,
}

fn default_true() -> bool {
    true
}

/// How much of the tree the declaration search examined for this answer.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct DeclarationScope {
    /// How many selected sources were read for this answer.
    pub files_examined: usize,
    /// How many bytes those sources held.
    pub bytes_examined: u64,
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

/// La respuesta del goal `find` para ese símbolo, por defecto.
///
/// Busca las declaraciones desde las fuentes, sin construir el grafo:
/// ni snapshot se escribe ni la sesión se toca, así que una consulta de
/// relaciones posterior en la misma sesión ve el mismo grafo que en un
/// proceso limpio. Los huecos de la búsqueda son la cobertura publicada;
/// un vacío con huecos es «no está en lo leído» y uno sin huecos es una
/// ausencia medida, y el resumen lo dice en cada caso.
pub fn find(ctx: &GoalEnvironment, symbol: &str) -> Result<GoalFind, String> {
    let budget = request_budget(ctx);
    find_within(ctx, symbol, &budget)
}

/// El presupuesto efectivo de una llamada a `find`: el de la petición, con
/// su señal de retirada y los límites que comparte con el resto del producto.
fn request_budget(ctx: &GoalEnvironment) -> GraphWorkBudget {
    GraphWorkBudget::producer_default(
        ctx.cancellation
            .cloned()
            .unwrap_or_else(crate::application::work_budget::never_cancelled),
    )
}

/// La búsqueda de declaraciones (v2) dentro de un presupuesto de trabajo.
///
/// The budget travels to the scope admission, the inventory and each
/// source read: a withdrawal stops the private search at its next
/// checkpoint, and a cut is an error — never a partial list that could
/// read as a complete absence.
fn find_within(
    ctx: &GoalEnvironment,
    symbol: &str,
    budget: &GraphWorkBudget,
) -> Result<GoalFind, String> {
    scope::admit(ctx.workspace, budget)?;
    let search =
        find_declarations_within(ctx.workspace, symbol, budget).map_err(|error| match error {
            DeclarationSearchError::Io(error) => format!(
                "find: cannot search declarations in `{}`: {error}",
                ctx.workspace.display()
            ),
            DeclarationSearchError::Cut(cut) => {
                tracing::warn!("{cut}");
                cut.to_string()
            }
        })?;
    Ok(answer_from_search(ctx, symbol, search))
}

/// Assembles the v2 answer from the immutable base the search returned.
///
/// Reads no source: the declarations, their scope, the holes and the
/// manifest that dates the answer all come from the same reading. An edit
/// after that reading therefore cannot leave A's declarations dated with
/// B's bytes, and an empty answer does not walk the tree again for its
/// language note.
fn answer_from_search(ctx: &GoalEnvironment, symbol: &str, search: DeclarationSearch) -> GoalFind {
    let DeclarationSearch {
        locations: hits,
        base,
    } = search;
    let locations: Vec<FoundSymbol> = hits
        .iter()
        .map(|location| FoundSymbol {
            name: location.name.clone(),
            kind: location.symbol_kind.to_string(),
            id: (!location.id.is_empty()).then(|| location.id.clone()),
            file: location.file.clone(),
            line: location.line + 1,
            column: location.column + 1,
        })
        .collect();

    let comparison = NameComparison::of(symbol, locations.iter().map(|l| l.name.as_str()));

    let facts = CoverageFacts {
        skipped: base.holes.clone(),
        pending: Vec::new(),
        rejected: Vec::new(),
    };
    let partial = !facts.is_complete();
    let coverage = if partial {
        CoverageInfo::of(&Coverage::Partial(facts))
    } else {
        CoverageInfo::of(&Coverage::Complete)
    };

    let summary = if locations.is_empty() {
        let mut text = if partial {
            format!(
                "`{symbol}` is not in the part of the tree that was read; the search is \
                 partial ({} file(s) unreadable).",
                base.holes.len()
            )
        } else {
            format!("`{symbol}` is not in the project's symbols.")
        };
        text.push_str(&unindexed_note_from_gaps(&base.unindexed_gaps));
        text
    } else {
        format!("`{symbol}` is declared in {} place(s).", locations.len())
    };

    GoalFind {
        summary,
        schema_version: "cognicode.goal.find/v2".to_string(),
        goal: "find".to_string(),
        symbol: symbol.to_string(),
        locations,
        comparison,
        coverage,
        basis: Some(manifest_basis(ctx.workspace, &base.manifest)),
        declarations: Some(DeclarationScope {
            files_examined: base.files_examined,
            bytes_examined: base.bytes_examined,
        }),
        graph_coverage_evaluated: false,
        truncated: false,
    }
}

/// The place a declaration identity joins on: file, line, column,
/// declared name and kind. The column is part of the place: two
/// declarations of one name on one line are two places.
type PlaceKey<'a> = (&'a str, u32, u32, &'a str, SymbolKind);

fn hit_key(location: &SymbolLocation) -> PlaceKey<'_> {
    (
        &location.file,
        location.line,
        location.column,
        &location.name,
        location.symbol_kind,
    )
}

fn graph_key(found: &Symbol) -> PlaceKey<'_> {
    let at = found.location();
    (
        at.file(),
        at.line(),
        at.column(),
        found.name(),
        *found.kind(),
    )
}

/// Joins each hit to the identity of the graph symbol declared at
/// its place, when the graph has one there; a hit without a graph
/// symbol at its place keeps an absent identity.
///
/// CGH-312 (FSQ-03): the join map is sized by the hits and its keys
/// borrow the hits' strings, so a declaration the query did not
/// match allocates no key, clones no string and lends no identity.
/// With no hits the graph identities are not walked at all. With
/// hits the walk still visits every graph symbol once: what is
/// bounded here is the allocation of the join, not the traversal
/// of the graph the v1 contract already built.
fn ids_for_hits<'a>(
    hits: &'a [SymbolLocation],
    symbols: impl Iterator<Item = (&'a SymbolId, &'a Symbol)>,
) -> std::collections::HashMap<PlaceKey<'a>, Option<&'a str>> {
    let mut ids_by_place: std::collections::HashMap<_, Option<&'a str>> = hits
        .iter()
        .map(|location| (hit_key(location), None))
        .collect();
    if ids_by_place.is_empty() {
        return ids_by_place;
    }
    for (id, found) in symbols {
        if let Some(slot) = ids_by_place.get_mut(&graph_key(found)) {
            *slot = Some(id.as_str());
        }
    }
    ids_by_place
}

/// La respuesta v1 del goal `find`: la cobertura medida del grafo.
///
/// Es la vía compatible para quien exige los hechos de grafo del contrato
/// anterior (`include_graph_coverage: true`). Construye o sirve el grafo
/// del workspace como siempre y publica su cobertura y su origen; no
/// cambia la caché ni la sesión respecto del camino histórico.
///
/// The admission and the graph decision spend the same budget: the
/// declaration search is not run, and the graph producer receives the
/// caller's withdrawal under the shared producer limits.
fn find_with_graph_coverage_within(
    ctx: &GoalEnvironment,
    symbol: &str,
    budget: &GraphWorkBudget,
) -> Result<GoalFind, String> {
    scope::admit(ctx.workspace, budget)?;
    let graph = ctx.graph_within(budget)?;
    let built = &graph.graph;
    // La identidad de una declaracion vive en el grafo, no en el indice:
    // cada sitio del indice se casa con el simbolo del grafo declarado en
    // el mismo sitio. Sin pareja en el grafo no se publica identidad.
    let hits = graph.service.find_symbol(symbol, ctx.workspace).locations;
    let ids_by_place = ids_for_hits(&hits, built.graph.symbol_ids());
    let locations: Vec<FoundSymbol> = hits
        .iter()
        .map(|location| FoundSymbol {
            name: location.name.clone(),
            kind: location.symbol_kind.to_string(),
            id: ids_by_place
                .get(&hit_key(location))
                .copied()
                .flatten()
                .map(str::to_owned),
            file: location.file.clone(),
            line: location.line + 1,
            column: location.column + 1,
        })
        .collect();

    let comparison = NameComparison::of(symbol, locations.iter().map(|l| l.name.as_str()));

    let summary = if locations.is_empty() {
        let mut text = format!("`{symbol}` is not in the project's symbols.");
        text.push_str(&unindexed_note(ctx.workspace, budget)?);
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
        declarations: None,
        graph_coverage_evaluated: true,
        truncated: false,
    })
}

/// Lo que una respuesta vacía no puede afirmar: los tipos que el índice no
/// lee en los lenguajes del proyecto. Vacío si no falta ninguno.
///
/// La lista de huecos se deriva del inventario original de la búsqueda
/// (v2) o del inventario que hace la ruta v1; nunca se reconstruye desde
/// cero para responder a un vacío.
fn unindexed_note(workspace: &Path, budget: &GraphWorkBudget) -> Result<String, String> {
    let inventory = inventory_within(workspace, budget).map_err(|cut| cut.to_string())?;
    Ok(unindexed_note_from_gaps(&unindexed_language_gaps(
        inventory.source_files().filter_map(|file| file.language),
    )))
}

/// La nota que acompaña a un vacío, desde los huecos que la búsqueda
/// derivó de su único inventario.
fn unindexed_note_from_gaps(gaps: &[String]) -> String {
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
    // The arguments decide which work this call does and, with it, which
    // resources it may spend: v1 builds or serves the graph under the
    // producer budget, v2 reads declarations under the same effective
    // budget without building a graph.
    let budget = request_budget(ctx);
    let answer = if input.include_graph_coverage {
        find_with_graph_coverage_within(ctx, &input.symbol, &budget)?
    } else {
        find_within(ctx, &input.symbol, &budget)?
    };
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
    if let Some(scope) = &found.declarations {
        text.push_str(&format!(
            "  declarations: {} file(s) examined, {} byte(s)\n",
            scope.files_examined, scope.bytes_examined
        ));
    }
    if !found.graph_coverage_evaluated {
        text.push_str("  graph coverage: not evaluated\n");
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
        scope::admit(root, &GraphWorkBudget::unbounded()).expect("exactly at the entry limit");
        std::fs::write(root.join("entry-overflow.txt"), "").expect("entry");
        let error =
            find(&GoalEnvironment::new(root, None), "Journey").expect_err("over the entry limit");
        assert!(error.contains("entries"), "{error}");

        let dir = tempfile::tempdir().expect("root");
        let source = dir.path().join("big.rs");
        let file = std::fs::File::create(&source).expect("source");
        file.set_len(scope::SOURCE_BYTES).expect("sparse size");
        drop(file);
        scope::admit(dir.path(), &GraphWorkBudget::unbounded()).expect("exactly at the byte limit");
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

    /// CGH-314 (FSQ-05): the ordinary invocation answers from a
    /// declaration search. No graph is built (the cache stays empty),
    /// no `graph_source` is fabricated, and the graph facts this
    /// answer never evaluated are not presented as a measured zero.
    #[test]
    fn ordinary_find_answers_from_declarations_without_building_a_graph() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("main.rs"), "fn helper() {}\nfn main() {}").expect("write");
        let cache = tempfile::tempdir().expect("cache");
        let environment = GoalEnvironment::new(dir.path(), Some(cache.path()));

        let answer = run(&environment, &serde_json::json!({ "symbol": "helper" }))
            .expect("the goal answers");

        assert_eq!(answer["schema_version"], "cognicode.goal.find/v2");
        assert_eq!(
            answer["basis"]["graph_source"],
            serde_json::Value::Null,
            "no graph was built, so none is named: {answer}"
        );
        assert_eq!(answer["graph_coverage_evaluated"], false);
        assert!(
            answer["declarations"]["files_examined"]
                .as_u64()
                .is_some_and(|count| count >= 1),
            "the declaration scope is published: {answer}"
        );
        assert!(
            answer["locations"][0]["id"]
                .as_str()
                .is_some_and(|id| !id.is_empty()),
            "the location carries the declaration identity (CGH-266): {answer}"
        );
        assert!(
            std::fs::read_dir(cache.path())
                .expect("cache")
                .next()
                .is_none(),
            "the ordinary find built no graph and wrote no snapshot"
        );
    }

    /// CGH-314 (AC3): an ambiguity publishes every pertinent match —
    /// the search applies no cap, so nothing is silently truncated —
    /// and every location keeps the name and identity a previous
    /// consumer could link by.
    #[test]
    fn every_homonym_is_published_with_its_identity() {
        let dir = tempfile::tempdir().expect("tempdir");
        for name in ["a.rs", "b.rs", "c.rs"] {
            std::fs::write(dir.path().join(name), "pub struct Journey;\n").expect("write");
        }

        let answer =
            find(&GoalEnvironment::new(dir.path(), None), "Journey").expect("the goal answers");

        assert_eq!(answer.locations.len(), 3, "{answer:?}");
        assert!(!answer.truncated, "no match was left out: {answer:?}");
        assert!(
            answer
                .locations
                .iter()
                .all(|location| location.name == "Journey"
                    && location.id.as_deref().is_some_and(|id| !id.is_empty())),
            "every homonym carries its name and identity: {answer:?}"
        );
        let files: Vec<&str> = answer
            .locations
            .iter()
            .map(|location| location.file.as_str())
            .collect();
        let mut sorted = files.clone();
        sorted.sort();
        assert_eq!(files, sorted, "the matches arrive in path order");
    }

    /// CGH-314 (AC3): a zero over a tree that was only partially read
    /// says so, and reads differently from a measured absence over a
    /// tree that was read whole.
    #[test]
    fn a_partial_zero_differs_from_a_measured_absence() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("main.rs"), "fn main() {}\n").expect("write");

        let measured =
            find(&GoalEnvironment::new(dir.path(), None), "nowhere").expect("the goal answers");
        assert!(measured.locations.is_empty());
        assert_eq!(measured.coverage.status, "complete");
        assert!(
            measured.summary.contains("not in the project's symbols"),
            "a measured absence keeps its phrasing: {}",
            measured.summary
        );

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/nowhere", dir.path().join("link.rs")).expect("symlink");
            let partial =
                find(&GoalEnvironment::new(dir.path(), None), "nowhere").expect("the goal answers");
            assert!(partial.locations.is_empty());
            assert_eq!(partial.coverage.status, "partial");
            assert_eq!(partial.coverage.skipped_files.len(), 1);
            assert!(
                partial
                    .summary
                    .contains("not in the part of the tree that was read")
                    && partial.summary.contains("partial"),
                "a partial zero does not read as an absence: {}",
                partial.summary
            );
            assert!(
                !partial.summary.contains("not in the project's symbols"),
                "an absence is only claimed over what was read: {}",
                partial.summary
            );
        }
    }

    /// CGH-314 (AC2): who requires graph coverage asks for it and
    /// receives the previous contract — the measured graph coverage,
    /// its origin and the v1 schema — over the same locations.
    #[test]
    fn opt_in_graph_coverage_answers_the_previous_contract() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("main.rs"), "fn helper() {}\nfn main() {}").expect("write");
        let environment = GoalEnvironment::new(dir.path(), None);

        let answer = run(
            &environment,
            &serde_json::json!({ "symbol": "helper", "include_graph_coverage": true }),
        )
        .expect("the goal answers");

        assert_eq!(answer["schema_version"], "cognicode.goal.find/v1");
        assert_eq!(answer["graph_coverage_evaluated"], true);
        assert!(
            matches!(
                answer["basis"]["graph_source"].as_str(),
                Some("built" | "cache" | "daemon")
            ),
            "the graph route names where its graph came from: {answer}"
        );
        assert_eq!(answer["locations"].as_array().expect("locations").len(), 1);
        assert_eq!(answer["locations"][0]["name"], "helper");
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

    /// CGH-312 (FSQ-03, AC1): the association key carries the column.
    /// Two declarations with the same file, name, kind and line but
    /// different columns, each with its own reader identity, must
    /// join to their own identities — a key without the column would
    /// hand both hits whichever symbol the walk inserted last. A hit
    /// with no graph symbol at its place keeps an absent identity.
    #[test]
    fn the_identity_join_includes_the_column() {
        use crate::domain::aggregates::{Symbol, SymbolId};
        use crate::domain::value_objects::{Location, SymbolKind, SymbolLocation};

        let reader_symbol = |name: &str, line: u32, column: u32, id: &str| {
            let mut symbol = Symbol::new(
                name,
                SymbolKind::Function,
                Location::new("file.go", line, column),
            );
            symbol.set_fqn_override(id);
            (SymbolId::new(id), symbol)
        };
        let (id_one, at_three) = reader_symbol("Journey", 2, 3, "override-one");
        let (id_two, at_eleven) = reader_symbol("Journey", 2, 11, "override-two");
        let (id_foreign, foreign) = reader_symbol("Other", 9, 0, "foreign-id");
        let graph: Vec<(&SymbolId, &Symbol)> = vec![
            (&id_foreign, &foreign),
            (&id_one, &at_three),
            (&id_two, &at_eleven),
        ];

        let hit = |column: u32| {
            SymbolLocation::new("Journey", "file.go", 2, column, SymbolKind::Function)
        };
        let hits = [hit(3), hit(11), hit(50)];

        let joined = ids_for_hits(&hits, graph.into_iter());

        // The map is sized by the hits, not by the graph: the foreign
        // declaration allocated no entry and lent its identity to none.
        assert_eq!(joined.len(), hits.len());
        assert_eq!(
            joined.get(&hit_key(&hits[0])).copied().flatten(),
            Some("override-one"),
            "the declaration at column 3 carries its own reader identity"
        );
        assert_eq!(
            joined.get(&hit_key(&hits[1])).copied().flatten(),
            Some("override-two"),
            "the declaration at column 11 does not borrow the identity of column 3"
        );
        assert_eq!(
            joined.get(&hit_key(&hits[2])).copied().flatten(),
            None,
            "no graph symbol at column 50: the identity stays absent"
        );
    }

    /// CGH-312 (FSQ-03, AC2): a query with no hits does not walk the
    /// graph identities to make a join nobody will read.
    #[test]
    fn a_query_without_hits_does_not_walk_the_graph_identities() {
        use crate::domain::aggregates::{Symbol, SymbolId};
        use crate::domain::value_objects::{Location, SymbolKind};

        let mut symbol = Symbol::new(
            "Journey",
            SymbolKind::Function,
            Location::new("file.go", 2, 3),
        );
        symbol.set_fqn_override("override-one");
        let id = SymbolId::new("override-one");
        let pulls = std::cell::Cell::new(0usize);
        let graph = [(&id, &symbol)]
            .into_iter()
            .inspect(|_| pulls.set(pulls.get() + 1));

        let joined = ids_for_hits(&[], graph);

        assert!(joined.is_empty());
        assert_eq!(
            pulls.get(),
            0,
            "an empty answer iterated no graph identity for the join"
        );
    }

    /// CGH-322 (QMR-04, AC1): an edit A→B between reading and answering
    /// cannot publish A's declaration dated with B's bytes. The barrier is
    /// deterministic: the file is edited after the search returned the
    /// declarations read from A and before the answer's base is built.
    #[test]
    fn an_edit_between_reading_and_answering_keeps_declarations_and_basis_together() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("a.go");
        let source_a = "package p\ntype Journey struct{}\n";
        let source_b = "package p\n";
        std::fs::write(&path, source_a).expect("write A");
        let ctx = GoalEnvironment::new(dir.path(), None);

        let before = find(&ctx, "Journey").expect("the goal answers");
        assert_eq!(before.locations.len(), 1);
        let digest_a = before
            .basis
            .as_ref()
            .expect("the answer is dated")
            .source_manifest_digest
            .clone();

        let files_a = before.declarations.as_ref().expect("scope").files_examined;
        let bytes_a = before.declarations.as_ref().expect("scope").bytes_examined;

        let search = find_declarations_within(dir.path(), "Journey", &GraphWorkBudget::unbounded())
            .expect("the declaration search");
        assert_eq!(search.locations.len(), 1, "A's declaration was read");
        std::fs::write(&path, source_b).expect("write B");

        let mid = answer_from_search(&ctx, "Journey", search);
        assert_eq!(
            mid.locations.len(),
            1,
            "A's declaration is not erased by an edit after the read"
        );
        assert_eq!(mid.locations[0].name, "Journey");
        assert_eq!(
            mid.basis
                .as_ref()
                .expect("the answer is dated")
                .source_manifest_digest,
            digest_a,
            "the answer is dated by the bytes that produced the declarations, \
             not by the disk after the read"
        );
        let scope = mid.declarations.as_ref().expect("scope");
        assert_eq!(scope.files_examined, files_a);
        assert_eq!(scope.bytes_examined, bytes_a);

        let after = find(&ctx, "Journey").expect("the goal answers");
        assert!(
            after.locations.is_empty(),
            "the edit is seen by a new search"
        );
        let digest_b = after
            .basis
            .as_ref()
            .expect("the answer is dated")
            .source_manifest_digest
            .clone();
        assert_ne!(digest_b, digest_a, "an edit changes the digest");
    }

    /// CGH-322 (QMR-04, AC2): with or without matches, v2 inventories the
    /// tree once and opens each selected source at most once for content.
    #[test]
    fn find_inventories_once_and_reads_each_source_once_with_or_without_matches() {
        use crate::infrastructure::graph::source_files::probe;

        let dir = tempfile::tempdir().expect("tempdir");
        let journey = dir.path().join("journey.go");
        let noise = dir.path().join("noise.go");
        std::fs::write(&journey, "package p\ntype Journey struct{}\n").expect("journey.go");
        std::fs::write(&noise, "package p\nfunc helper() {}\n").expect("noise.go");
        let ctx = GoalEnvironment::new(dir.path(), None);

        for symbol in ["Journey", "nowhere"] {
            probe::reset();
            let answer = find(&ctx, symbol).expect("the goal answers");
            if symbol == "Journey" {
                assert_eq!(answer.locations.len(), 1, "the declaration is found");
            } else {
                assert!(answer.locations.is_empty(), "the absence is measured");
            }
            assert_eq!(
                probe::inventories(),
                1,
                "`{symbol}`: the tree must be inventoried once"
            );
            assert_eq!(
                probe::content_reads_of(&journey),
                1,
                "`{symbol}`: journey.go must be opened once for content"
            );
            assert_eq!(
                probe::content_reads_of(&noise),
                1,
                "`{symbol}`: noise.go must be opened once for content"
            );
            assert_eq!(
                probe::content_reads().len(),
                2,
                "`{symbol}`: only the two selected sources are opened"
            );
        }
    }

    /// CGH-322 (QMR-04): the digest the declaration search publishes from
    /// the bytes it read is the same digest the graph route publishes for
    /// the same tree.
    #[test]
    fn the_declaration_basis_digest_is_the_one_the_graph_route_publishes() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("main.rs"), "fn helper() {}\n").expect("write");

        let answer = find(&GoalEnvironment::new(dir.path(), None), "helper").expect("answers");
        let basis = answer.basis.expect("the answer is dated");
        assert_eq!(basis.graph_source, None);

        let (_service, built) =
            crate::interface::project_graph::service_with_graph(dir.path(), None)
                .expect("the graph of the same tree");
        let graph =
            crate::interface::goals::common::graph_basis(dir.path(), &built).expect("graph basis");
        assert_eq!(
            basis.source_manifest_digest, graph.source_manifest_digest,
            "the declaration view and the graph view date the same tree with the same digest"
        );
    }

    /// CGH-323 (AC1, AC2): a withdrawal during the declaration search
    /// stops it at the next checkpoint. No further source is read, and
    /// the partial read never becomes a success that could be read as a
    /// complete absence.
    #[test]
    fn a_withdrawal_during_the_search_starts_no_further_read_and_never_answers_absence() {
        use crate::application::analysis_basis::Budget;
        use crate::infrastructure::graph::source_files::probe;
        use std::sync::Arc;
        use std::sync::atomic::AtomicBool;

        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("a.go"), "package p\nfunc other() {}\n").expect("a.go");
        std::fs::write(dir.path().join("b.go"), "package p\nfunc helper() {}\n").expect("b.go");
        std::fs::write(
            dir.path().join("c.go"),
            "package p\ntype Journey struct{}\n",
        )
        .expect("c.go");

        probe::reset();
        // The withdrawal is set as soon as the first source has been
        // opened: the next checkpoint sees it before the next read.
        let budget = GraphWorkBudget::with_withdrawal(
            Budget::graph_producer_default(),
            Arc::new(|| probe::content_reads().len() >= 1),
        );
        let ctx = GoalEnvironment::new(dir.path(), None);

        let error = find_within(&ctx, "Journey", &budget)
            .expect_err("the cancelled search must not answer");
        let message = error.to_string();
        assert!(message.contains("cause=cancelled"), "{message}");
        assert!(message.contains("phase=parsing"), "{message}");
        assert_eq!(
            probe::content_reads().len(),
            1,
            "no read starts after the withdrawal is recognised: {:?}",
            probe::content_reads()
        );
        assert!(
            !message.contains("not in the project's symbols"),
            "a partial search must never read as a complete absence: {message}"
        );

        // The next query, with a healthy budget, is correct.
        probe::reset();
        let healthy = GraphWorkBudget::new(
            Budget::graph_producer_default(),
            Arc::new(AtomicBool::new(false)),
        );
        let answer = find_within(&ctx, "Journey", &healthy).expect("the next query answers");
        assert_eq!(answer.locations.len(), 1, "{answer:?}");
        assert_eq!(answer.locations[0].name, "Journey");
        assert_eq!(
            probe::content_reads().len(),
            3,
            "the healthy search read all three"
        );
    }

    /// CGH-323 (AC4): a v2 source over the per-file budget is refused
    /// before its content is reserved, and the exact bound is admitted.
    #[test]
    fn a_declaration_search_refuses_an_over_budget_file_before_reading_it() {
        use crate::application::analysis_basis::Budget;
        use crate::infrastructure::graph::source_files::probe;
        use std::sync::Arc;
        use std::sync::atomic::AtomicBool;

        let source = "package p\ntype Journey struct{}\n";
        let exact = source.len() as u64;
        for (content, limit, expect_ok) in [
            (source.to_string(), exact, true),
            (format!("{source} "), exact, false),
        ] {
            let dir = tempfile::tempdir().expect("tempdir");
            std::fs::write(dir.path().join("a.go"), &content).expect("a.go");
            probe::reset();
            let budget = GraphWorkBudget::new(
                Budget {
                    max_file_bytes: Some(limit),
                    ..Budget::graph_producer_default()
                },
                Arc::new(AtomicBool::new(false)),
            );
            let ctx = GoalEnvironment::new(dir.path(), None);
            let answer = find_within(&ctx, "Journey", &budget);
            match answer {
                Ok(found) => {
                    assert!(
                        expect_ok,
                        "limit {limit} must refuse {} bytes",
                        content.len()
                    );
                    assert_eq!(found.locations.len(), 1, "{found:?}");
                }
                Err(error) => {
                    assert!(
                        !expect_ok,
                        "limit {limit} must admit {} bytes: {error}",
                        content.len()
                    );
                    assert!(error.contains("file-too-large"), "{error}");
                    assert!(error.contains(&format!("limit={limit}")), "{error}");
                    assert!(
                        probe::content_reads().is_empty(),
                        "the over-budget file was opened before the bound refused it: {:?}",
                        probe::content_reads()
                    );
                }
            }
        }
    }

    /// CGH-323 (AC4): the v1 graph route charges every file before it
    /// is read, so the exact per-file bound is admitted and one more
    /// byte is refused as file-too-large before its content is read.
    #[test]
    fn a_graph_find_refuses_an_over_budget_file_before_reading_it() {
        use crate::application::analysis_basis::Budget;
        use crate::infrastructure::graph::source_files::probe;
        use std::sync::Arc;
        use std::sync::atomic::AtomicBool;

        let source = "package p\ntype Journey struct{}\n";
        let exact = source.len() as u64;
        for (content, limit, expect_ok) in [
            (source.to_string(), exact, true),
            (format!("{source} "), exact, false),
        ] {
            let dir = tempfile::tempdir().expect("tempdir");
            std::fs::create_dir(dir.path().join(".git")).expect("repository marker");
            std::fs::write(dir.path().join("a.go"), &content).expect("a.go");
            probe::reset();
            let budget = GraphWorkBudget::new(
                Budget {
                    max_file_bytes: Some(limit),
                    ..Budget::graph_producer_default()
                },
                Arc::new(AtomicBool::new(false)),
            );
            let ctx = GoalEnvironment::new(dir.path(), None);
            let answer = find_with_graph_coverage_within(&ctx, "Journey", &budget);
            match answer {
                Ok(found) => {
                    assert!(
                        expect_ok,
                        "limit {limit} must refuse {} bytes",
                        content.len()
                    );
                    assert_eq!(found.locations.len(), 1, "{found:?}");
                }
                Err(error) => {
                    assert!(
                        !expect_ok,
                        "limit {limit} must admit {} bytes: {error}",
                        content.len()
                    );
                    assert!(error.contains("file-too-large"), "{error}");
                    assert!(
                        probe::content_reads().is_empty(),
                        "the over-budget file was opened before the bound refused it: {:?}",
                        probe::content_reads()
                    );
                }
            }
        }
    }
}
