# SEAM — WorkspaceSession (medicion, no opinion)

- Herramienta: `python3 scripts/measure_workspace_session.py --write`
- Fichero medido: `crates/cognicode-core/src/application/workspace_session.rs`
- Lo que este gate compara: el mapa de grupos, los metodos publicos
  sin grupo y la caducidad del veredicto READY. El radio de impacto
  y el tamano de cada grupo se miden a demanda (el mismo comando sin
  argumentos) y no se versionan: derivan con cualquier consumidor y
  con cualquier linea anadida, y un numero versionado que deriva es
  un numero que miente.

La regla de extraccion (CGH-010 AC#2): un grupo solo se extrae
cuando este instrumento lo marca READY: cada metodo publico tiene
al menos un punto de caracterizacion y sus ayudantes privados no
estan compartidos con metodos de fuera. Lo demas es opinion.

| grupo | metodos | sin caracterizar | ayudantes compartidos | veredicto |
|---|---|---|---|---|
| lifecycle | 2 | — | — | READY |
| graph store | 6 | require_graph, ensure_graph_built | — | NO EXTRAER AUN |
| indexing | 4 | — | ensure_graph_built, ensure_semantic_search, held_graph, require_graph | NO EXTRAER AUN |
| files | 5 | resolve_path | — | NO EXTRAER AUN |
| search | 6 | semantic_search, map_kind_strings, map_kind_string | — | NO EXTRAER AUN |
| symbol queries | 7 | get_outline, get_complexity, ranked_symbols_ai | ensure_graph_built, get_hot_paths, require_graph, resolve_path | NO EXTRAER AUN |
| graph queries | 9 | get_call_hierarchy, export_mermaid | ensure_graph_built, held_graph, require_graph | NO EXTRAER AUN |
| architecture | 1 | — | ensure_graph_built, require_graph | NO EXTRAER AUN |
| refactoring | 6 | refactor_basis, move_symbol, extract_function, validate_syntax | resolve_path | NO EXTRAER AUN |
| lsp surface | 4 | go_to_definition, hover, find_references | resolve_path | NO EXTRAER AUN |
| agent insight | 5 | smart_overview, auto_diagnose, suggest_onboarding_plan, ask_about_code | check_architecture, ensure_graph_built, get_graph_stats, get_hot_paths, held_graph, query_symbol_index, require_graph, trace_path | NO EXTRAER AUN |

## Lectura

- Grupos READY para extraer hoy: lifecycle.
- Resto: sin caracterizacion suficiente o con ayudantes compartidos
  que hay que mover primero; extraerlos ahora romperiamos la
  fachada publica con un cambio que ningun test notaria.

