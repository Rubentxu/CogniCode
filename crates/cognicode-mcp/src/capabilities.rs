//! MCP tool capabilities declaration (PRF-ANA-01).
//!
//! Antes de este módulo, las 74 tool definitions en `rmcp_adapter.rs`
//! declaraban `stability`, `category`, `requires_graph`,
//! `requires_persistence`, `estimated_latency_ms` y `authority`,
//! pero **no** declaraban:
//!
//! - qué lenguajes soportan
//! - con qué precisión semántica (AST / LSP / heurística)
//!
//! El MUST de PRF-ANA-01 exige esta declaración. Esta tabla
//! `list_tool_capabilities()` es la **única autoridad** para resolver
//! "qué hace esta tool" en una consulta externa de capacidades.

use cognicode_core::infrastructure::parser::language_config::LanguageConfig;

/// Capacidades declaradas por una tool MCP.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCapabilities {
    /// Lenguajes efectivamente soportados. Slice vacío significa
    /// "language-agnostic".
    pub langs: &'static [&'static str],
    /// Cadena de precisión semántica: `"AST"`, `"LSP"`, `"LSP+AST"`,
    /// `"heuristic"`, `"compuesto"`, o `"n/a"` si no parsea código.
    pub precision: &'static str,
}

/// Lenguajes con parser tree-sitter realmente cableado.
///
/// La lista se **deriva** del registro de parsers, que es la autoridad:
/// un lenguaje está aquí porque tiene gramática compilada y su config en
/// el registro. Escribirla a mano era una segunda fuente de verdad, y las
/// dos se separaron: la lista anunciaba tres nombres que no son
/// lenguajes —`jsx` y `tsx` son extensiones de JavaScript y TypeScript,
/// `luau` es una extensión de Lua— y callaba doce que el producto sí
/// lee, con gramática compilada y config en el registro.
///
/// Se deriva con `LanguageConfig::language_ids()`, que devuelve el `id()`
/// de cada lenguaje registrado. El `id()` es la grafía que el producto
/// publica —la clave de la matriz de soporte—, y por eso vive en el
/// dominio: la identidad de un lenguaje es parte de lo que un lenguaje
/// es, y una segunda grafía en otro sitio es un segundo lenguaje.
///
/// Kotlin entra en esta lista cuando su gramática esté cableada en el
/// registro. No antes: un lenguaje que se anuncia y no se puede leer es
/// una promesa que el producto no puede cumplir.
pub fn tree_sitter_langs() -> &'static [&'static str] {
    static LANGS: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();
    LANGS.get_or_init(LanguageConfig::language_ids).as_slice()
}

/// Lenguajes con provider LSP nativo
/// (`LspIntelligenceProvider::language_from_file` en
/// `crates/cognicode-core/src/infrastructure/lsp/providers/lsp.rs`).
pub const LSP_SUPPORTED_LANGS: &[&str] = &["python", "rust", "javascript", "typescript"];

// ============================================================================
// Cap por tool — la "tabla" de capacidades.
// ============================================================================

/// Devuelve las capabilities declaradas de una tool por nombre.
///
/// Devuelve `Some(ToolCapabilities)` para las tools que declaran
/// capacidades, `None` para las desconocidas.
///
/// La tabla cubre **toda tool estable del catálogo** (`product/tools.json`),
/// esté o no compilada su feature en esta build: una tool estable cuya
/// feature está apagada sigue siendo una tool que el producto publica.
/// Si añades una tool estable y olvidas añadirla aquí,
/// `test_capabilities_matrix_for_stable_tools` falla con su nombre,
/// con las features por defecto — esa es la intención.
pub fn list_tool_capabilities(tool_name: &str) -> Option<ToolCapabilities> {
    let caps = match tool_name {
        // ----------------------------------------------------------------
        // Graph (call graph + traversal) — AST sobre call graph
        // ----------------------------------------------------------------
        "build_graph"
        | "build_call_subgraph"
        | "build_lightweight_index"
        | "get_call_hierarchy"
        | "analyze_impact"
        | "check_architecture"
        | "merge_graphs"
        | "graph_pagerank"
        | "graph_all_paths"
        | "graph_condensed"
        | "graph_god_nodes"
        | "graph_reduced"
        | "graph_feedback_arcs"
        | "graph_communities"
        | "graph_community_detail"
        | "graph_surprising_connections"
        | "graph_search_idf"
        | "get_per_file_graph"
        | "find_usages" => ToolCapabilities {
            langs: tree_sitter_langs(),
            precision: "AST",
        },

        // ----------------------------------------------------------------
        // Graph checkpoint / export — AST call graph → serialización
        // ----------------------------------------------------------------
        "graph_checkpoint" | "export_mermaid" | "export_callflow" => ToolCapabilities {
            langs: tree_sitter_langs(),
            precision: "AST",
        },

        // ----------------------------------------------------------------
        // Graph queries (sobre el grafo) — AST
        // ----------------------------------------------------------------
        "graph_query"
        | "graph_query_filtered"
        | "graph_explain"
        | "graph_insights"
        | "graph_suggest_questions" => ToolCapabilities {
            langs: tree_sitter_langs(),
            precision: "AST",
        },

        // ----------------------------------------------------------------
        // Navigation — LSP first, tree-sitter fallback
        // ----------------------------------------------------------------
        "go_to_definition"
        | "hover"
        | "find_references"
        | "rename_preview"
        | "get_implementors"
        | "get_type_references"
        | "trace_path" => ToolCapabilities {
            langs: LSP_SUPPORTED_LANGS,
            precision: "LSP+AST",
        },

        // ----------------------------------------------------------------
        // File / file_ops (tree-sitter AST directo)
        // ----------------------------------------------------------------
        "get_file_symbols" | "search_content" | "get_symbol_code" | "get_imports"
        | "get_entry_points" | "get_leaf_functions" | "get_members" | "get_complexity" => {
            ToolCapabilities {
                langs: tree_sitter_langs(),
                precision: "AST",
            }
        }

        // ----------------------------------------------------------------
        // Search (heuristic ranking sobre call graph)
        // ----------------------------------------------------------------
        "smart_search"
        | "nl_to_symbol"
        | "ask_about_code"
        | "find_pattern_by_intent"
        | "review_pr"
        | "interproc_summary"
        | "query_symbol_index" => ToolCapabilities {
            langs: tree_sitter_langs(),
            precision: "heuristic",
        },

        // ----------------------------------------------------------------
        // Quality (métricas + detection)
        // ----------------------------------------------------------------
        "cfg_per_function"
        | "dominators_cfg"
        | "detect_drift"
        | "detect_god_functions"
        | "detect_long_parameter_lists"
        | "get_hot_paths"
        | "get_graph_stats" => ToolCapabilities {
            langs: tree_sitter_langs(),
            precision: "AST",
        },

        // ----------------------------------------------------------------
        // Refactor — AST rename
        // ----------------------------------------------------------------
        "safe_refactor" => ToolCapabilities {
            langs: tree_sitter_langs(),
            precision: "AST",
        },
        "safe_refactor_preview" => ToolCapabilities {
            langs: tree_sitter_langs(),
            precision: "AST",
        },

        // ----------------------------------------------------------------
        // Composite (combina varias tools subordinadas)
        // ----------------------------------------------------------------
        "codebase_map" | "project_overview" | "project_insights" | "iac_query" | "solid_audit"
        | "slice_backward" | "slice_forward" => ToolCapabilities {
            langs: tree_sitter_langs(),
            precision: "compuesto",
        },

        // ----------------------------------------------------------------
        // View (language-agnostic, leen modelo)
        // ----------------------------------------------------------------
        "list_view_specs" | "read_view_spec" => ToolCapabilities {
            langs: &[],
            precision: "n/a",
        },

        // ----------------------------------------------------------------
        // File ops (language-agnostic)
        // ----------------------------------------------------------------
        "read_file" | "write_file" | "edit_file" | "list_files" => ToolCapabilities {
            langs: &[],
            precision: "n/a",
        },

        // ----------------------------------------------------------------
        // Contract (composite sobre AST)
        // ----------------------------------------------------------------
        "retrieve_and_verify" | "validate_contract" => ToolCapabilities {
            langs: tree_sitter_langs(),
            precision: "compuesto",
        },

        // ----------------------------------------------------------------
        // Evidence (language-agnostic): leen filas del almacén de
        // evidencia, no parsean código.
        // ----------------------------------------------------------------
        "list_evidence" | "search_evidence" => ToolCapabilities {
            langs: &[],
            precision: "n/a",
        },

        // ----------------------------------------------------------------
        // Security/dataflow (composite AST)
        // ----------------------------------------------------------------
        "taint_flow" => ToolCapabilities {
            langs: tree_sitter_langs(),
            precision: "compuesto",
        },

        // ----------------------------------------------------------------
        // Goals (TASK-82 / TASK-84) — la capa de goals: cada goal se
        // monta sobre un dueño, y declara lo que el dueño declara.
        // Los que sólo miran el workspace no parsean codigo; los que leen
        // el grafo o un fichero, lo leen con tree-sitter.
        // ----------------------------------------------------------------
        "status" | "context" => ToolCapabilities {
            langs: &[],
            precision: "n/a",
        },

        // Comparar y verificar revisiones lee hechos de Git y de los
        // snapshots guardados: no depende del lenguaje del código.
        "compare" | "verify" => ToolCapabilities {
            langs: &[],
            precision: "n/a",
        },

        // El pack de seguridad lee Terraform y Helm con sus propios
        // cargadores, no con las gramáticas del registro de lenguajes, así
        // que no anuncia lenguajes del registro: lo que cubre y lo que no lo
        // publica el propio informe, en su matriz de capacidades.
        "security" => ToolCapabilities {
            langs: &[],
            precision: "n/a",
        },

        // El preflight lee las revisiones con los mismos lectores que
        // `compare`; lo que un lector no reclama lo publica la respuesta como
        // `partial`.
        "preflight" => ToolCapabilities {
            langs: tree_sitter_langs(),
            precision: "AST",
        },

        // The dependency inventory reads Cargo.toml and Cargo.lock bytes with
        // its own parsers, not the language registry grammars.
        "dependencies" => ToolCapabilities {
            langs: &[],
            precision: "n/a",
        },

        // El paquete lee la instantánea del grafo y la fuente con los mismos
        // lectores tree-sitter que `inspect`.
        "pack" => ToolCapabilities {
            langs: tree_sitter_langs(),
            precision: "AST",
        },

        // The advisory correlation reads the lockfile bytes and a feed file; it
        // does not use the language registry grammars either.
        "advisories" => ToolCapabilities {
            langs: &[],
            precision: "n/a",
        },

        // The proposal walks the call graph of the tree: what it can read is
        // what the graph was built from, and the graph is tree-sitter AST.
        "vex" => ToolCapabilities {
            langs: tree_sitter_langs(),
            precision: "AST",
        },

        "find" | "inspect" | "trace" | "impact" | "overview" | "audit" | "change" => {
            ToolCapabilities {
                langs: tree_sitter_langs(),
                precision: "AST",
            }
        }

        // La receta (TASK-85) no parsea nada por su cuenta: corre otros
        // goals. Declara la unión de lo que sus pasos pueden leer, que es
        // lo que el producto sabe leer.
        "recipe" => ToolCapabilities {
            langs: tree_sitter_langs(),
            precision: "AST",
        },

        _ => return None,
    };
    Some(caps)
}

/// Lista de tools estables (no-experimental, no-gated) que deben tener
/// capabilities declaradas. Cualquier tool estable nueva que se añada
/// a `build_all_tools()` debe añadirse aquí también.
///
/// Construido dinámicamente desde las arms del match para evitar
/// drift. Si una tool estable NO aparece aquí, el test
/// `test_capabilities_matrix_for_stable_tools` falla.
pub fn stable_tool_names_with_capabilities() -> &'static [&'static str] {
    // Cada tool enumerada aquí DEBE resolver a `Some(...)` en
    // `list_tool_capabilities`. El set coincide con `build_all_tools()`
    // filtrado por stability == "stable" (ver test). Generado desde
    // script; cualquier cambio debe preservarse entre ejecuciones.
    &[
        // Graph stable (origen: rmcp_adapter.rs `cognicode_meta("stable", "...")`)
        "build_graph",
        "build_call_subgraph",
        "build_lightweight_index",
        "get_call_hierarchy",
        "analyze_impact",
        "check_architecture",
        "merge_graphs",
        "graph_pagerank",
        "graph_all_paths",
        "graph_condensed",
        "graph_god_nodes",
        "graph_reduced",
        "graph_feedback_arcs",
        "graph_communities",
        "graph_community_detail",
        "graph_surprising_connections",
        "graph_search_idf",
        "graph_checkpoint",
        "graph_query",
        "graph_query_filtered",
        "graph_explain",
        "graph_insights",
        "export_mermaid",
        "export_callflow",
        "get_per_file_graph",
        "find_usages",
        // Navigation stable
        "go_to_definition",
        "hover",
        "find_references",
        "rename_preview",
        "get_implementors",
        "get_type_references",
        "trace_path",
        // File stable
        "get_file_symbols",
        "search_content",
        "get_symbol_code",
        "get_imports",
        "get_entry_points",
        "get_leaf_functions",
        "get_members",
        "get_complexity",
        // Search stable
        "smart_search",
        "nl_to_symbol",
        "review_pr",
        "query_symbol_index",
        // Quality stable
        "detect_god_functions",
        "detect_long_parameter_lists",
        "get_hot_paths",
        // Refactor stable
        "safe_refactor",
        "safe_refactor_preview",
        // Composite stable
        "codebase_map",
        "solid_audit",
        // View stable
        "list_view_specs",
        "read_view_spec",
        // File ops stable
        "read_file",
        "write_file",
        "edit_file",
        "list_files",
        // Contract stable
        "retrieve_and_verify",
        "validate_contract",
        // Evidence stable
        "list_evidence",
        "search_evidence",
        // Goals stable (TASK-82 / TASK-84) — la capa de goals
        "status",
        "context",
        "find",
        "inspect",
        "trace",
        "impact",
        "overview",
        "audit",
        "change",
        "recipe",
        "compare",
        "verify",
        "security",
        "preflight",
        "dependencies",
        "pack",
        "advisories",
        "vex",
    ]
}

/// Devuelve un par (tool_name, capabilities) para todos los tools
/// estables. Es la fuente de la tabla de capacidades publicada en
/// `docs/roadmap/consumer-contracts/specs/CAPABILITIES-MATRIX.md`, cuya
/// lista de lenguajes la compara `sandbox/scripts/capabilities_drift_lint.py`.
pub fn all_stable_capabilities() -> Vec<(&'static str, ToolCapabilities)> {
    stable_tool_names_with_capabilities()
        .iter()
        .map(|n| {
            let caps = list_tool_capabilities(n)
                .unwrap_or_else(|| panic!("pineo: '{n}' debería tener caps declaradas"));
            (*n, caps)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Las tools estables del catálogo **completo**, no las de esta build.
    ///
    /// `build_all_tools()` publica sólo las tools cuya feature está activa:
    /// con las features por defecto faltan `validate_contract`,
    /// `list_evidence` y `search_evidence`, que son estables. Un guardián
    /// que recorre la build deja pasar justo lo que la build no compiló, y
    /// sólo falla en quien activa la feature. El catálogo (`product/tools.json`)
    /// es el dueño de la lista de tools y no depende de cómo se compiló el
    /// binario, así que el guardián lo lee a él.
    fn stable_tools_of_the_catalogue() -> std::collections::BTreeSet<String> {
        let stable: std::collections::BTreeSet<String> =
            cognicode_core::interface::catalog::load_tool_catalog()
                .into_iter()
                .filter(|tool| tool.stability == "stable")
                .map(|tool| tool.name)
                .collect();
        assert!(
            stable.len() > 40,
            "el catálogo completo tiene decenas de tools estables, no {}",
            stable.len()
        );
        stable
    }

    /// RED→GREEN pineando la invariante: cada tool estable
    /// (no `experimental`, no `gated`) DEBE tener capabilities
    /// declaradas con `precision` no-vacía, esté o no compilada su feature.
    #[test]
    fn test_capabilities_matrix_for_stable_tools() {
        for name in stable_tools_of_the_catalogue() {
            let caps = list_tool_capabilities(&name).unwrap_or_else(|| {
                panic!(
                    "PRF-ANA-01: tool estable '{name}' no tiene capabilities \
                     declaradas. Añade una entrada en \
                     list_tool_capabilities() para '{name}'."
                )
            });
            assert!(
                !caps.precision.is_empty(),
                "PRF-ANA-01: tool estable '{name}' tiene precision vacía"
            );
        }
    }

    /// Coverage check: la lista `stable_tool_names_with_capabilities()`
    /// debe intersectar exactamente con los nombres reales estables.
    /// Esto es el pineo de que la lista no tiene tools inexistentes.
    #[test]
    fn test_stable_tool_names_are_real() {
        let real_stable = stable_tools_of_the_catalogue();
        for declared in stable_tool_names_with_capabilities() {
            assert!(
                real_stable.contains(*declared),
                "PRF-ANA-01: '{declared}' está en stable_tool_names_with_capabilities() \
                 pero no existe como tool estable en build_all_tools()."
            );
        }
    }

    /// Navigator específico: go_to_definition LSP+AST en 4 lenguajes
    /// y nada más. Esto pinea el contrato LSP.
    #[test]
    fn test_navigation_tools_use_lsp_with_known_langs() {
        let caps = list_tool_capabilities("go_to_definition")
            .expect("go_to_definition debe tener capabilities");
        assert_eq!(caps.precision, "LSP+AST");
        assert!(caps.langs.contains(&"python"));
        assert!(caps.langs.contains(&"rust"));
        assert!(caps.langs.contains(&"javascript"));
        assert!(caps.langs.contains(&"typescript"));
        assert!(!caps.langs.contains(&"ruby"));
    }

    /// `list_tool_capabilities` no devuelve vacío para tools estables.
    #[test]
    fn test_all_stable_capabilities_resolve() {
        let all = all_stable_capabilities();
        assert!(
            all.len() > 40,
            "esperábamos >40 tools estables, obtuvimos {}",
            all.len()
        );
        for (name, caps) in all {
            assert!(!caps.precision.is_empty(), "{name} tiene precision vacío");
        }
    }

    /// L1.1.W1 — Simetría entre las DOS fuentes de capabilities.
    ///
    /// Estado actual (Post-PRF): existen dos autoridades paralelas para
    /// la lista de tools con capabilities declaradas:
    ///
    ///   1. `list_tool_capabilities(name)` — declaración (qué langs /
    ///      precision tiene CADA tool nombrada).
    ///   2. `stable_tool_names_with_capabilities()` — enumeración
    ///      estática del subset pineado.
    ///
    /// El test `test_capabilities_matrix_for_stable_tools` cruza (1) con
    /// la realidad MCP (`build_all_tools`). El test
    /// `test_stable_tool_names_are_real` cruza (2) con la realidad MCP.
    ///
    /// PERO nadie cruza (1) con (2): una tool declarada en (1) podría
    /// NO aparecer en (2) y nadie se entera; una tool en (2) podría
    /// NO tener arms en (1) (y fallaría `unwrap_or_else(panic)`).
    ///
    /// Este test cierra el hueco: el universo de tools en (2) debe
    /// coincidir exactamente con el conjunto de tools en (1) cuyo
    /// precision es no-vacía. Si difieren, hay drift entre las dos
    /// autoridades y la pineo de capabilities queda inconsistente.
    #[test]
    fn test_capabilities_declarations_match_pineo() {
        use std::collections::HashSet;

        // Universo (2): nombres pineados.
        let pineados: HashSet<&str> = stable_tool_names_with_capabilities()
            .iter()
            .copied()
            .collect();

        // Universo (1): nombres que list_tool_capabilities reconoce
        // con precision no-vacía.
        //
        // No usamos `all_stable_capabilities()` porque ese YA cruza
        // (1)∪(2) y enmascara el drift. Hacemos el cruce a mano.
        let declarados: HashSet<String> = {
            let mut s = HashSet::new();
            // El universo de candidatos viene de la propia tabla (1),
            // enumerando los arms del match. Truco: derivar de
            // `all_stable_capabilities` con panics relajados.
            //
            // PERO `all_stable_capabilities` usa (2) como filtro, y
            // queremos el opuesto: declarar (1) y ver qué NO está en (2).
            //
            // Solución: tomar las tools estables del catálogo completo y
            // ver cuáles resuelven `list_tool_capabilities(...) == Some`
            // con precision no-vacía. Esos son los "declarados (1) reales".
            for name in stable_tools_of_the_catalogue() {
                if let Some(caps) = list_tool_capabilities(&name)
                    && !caps.precision.is_empty()
                {
                    s.insert(name);
                }
            }
            s
        };

        // Tools declarados (1) que NO están pineados (2): deriva.
        let declarados_no_pineados: Vec<&String> = declarados
            .iter()
            .filter(|n| !pineados.contains(n.as_str()))
            .collect();

        // Tools pineados (2) que NO están declarados (1): deriva.
        let pineados_no_declarados: Vec<&&str> = pineados
            .iter()
            .filter(|n| !declarados.contains(**n))
            .collect();

        assert!(
            declarados_no_pineados.is_empty(),
            "PRF-ANA-01 / L1.1.W1: tools con capabilities declaradas pero \
             AUSENTES del pineo estable: {declarados_no_pineados:?}. \
             Añádelos a stable_tool_names_with_capabilities() o quítalos \
             de list_tool_capabilities()."
        );
        assert!(
            pineados_no_declarados.is_empty(),
            "PRF-ANA-01 / L1.1.W1: tools en pineo estable pero SIN \
             capabilities declaradas: {pineados_no_declarados:?}. \
             Añade una entrada en list_tool_capabilities() con precision \
             no-vacía para cada uno."
        );
    }
}
