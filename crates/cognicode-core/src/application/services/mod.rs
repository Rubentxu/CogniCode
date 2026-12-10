//! Application Services module

pub mod analysis_service;
// Una escritura que deja el fichero entero o no lo deja: el temporal se
// crea en exclusiva, se borra si no se publica, y el contenido es durable
// antes de que el destino exista.
pub mod atomic_file_writer;
// CU-1.2 — producción del puerto `Analyze` sobre `AnalysisService`.
// B2.W1 dejó la firma; este módulo la implementa para las ops de grafo.
pub mod analytics_oracle_harness;
pub mod analyze;
pub mod context_compressor;
// Casar un patron contra el texto de un fichero, sin abrir ninguno.
pub mod content_search;
// Indice derivado de trigramas que decide que ficheros hay que leer.
// The store persists the domain `findings::detector_reuse` index, which
// is gated with the evidence kernel; the store is gated with it (CGH-218
// AC6a). Its consumers (`change_tracking::detector_runs`, the `compare`
// goal) are gated too.
#[cfg(feature = "evidence-kernel")]
pub mod detector_reuse_store;
pub mod indexed_search;
pub mod text_index;
// Cuando un corpus merece el indice, y cuando no: decision pura.
pub mod text_index_policy;
// Lo que el servicio recuerda de cada fichero leido (TASK-228).
pub mod file_facts_cache;
pub mod file_operations;
pub mod graph_analytics;
// Las preguntas del grafo, contestadas una vez (TASK-78).
pub mod graph_insights;
pub mod graph_operators;
pub mod graph_queries;
// La pregunta en palabras al grafo, contestada una vez.
pub mod graph_query;
pub mod impact_analysis;
pub mod impact_of;
// El glob que nombra quien llama, y los caminos que selecciona.
pub mod path_glob;
pub mod refactor_service;
pub mod relation_candidates;
// Lo que un recorrido no pudo leer, publicado como hueco (TASK-258).
pub mod unread_entries;
// La busqueda de usos de un simbolo y lo que cubrio.
pub mod usage_search;
// La verificacion de los candidatos recuperados y el presupuesto que la acota.
pub mod verification;
// El recorrido del árbol que hacen la búsqueda de contenido y la lista
// de ficheros, y el hilo en el que ocurren.
pub mod workspace_walk;
