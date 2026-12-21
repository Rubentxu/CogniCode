//! El handler de un goal: la declaración del registro, con el workspace de
//! la sesión.
//!
//! Un goal no es una tool con un brazo de su propio: es una declaración en
//! el registro ([`crate::interface::goals`]) que dice cómo se implementa.
//! Este handler es el puente —le da a la implementación el workspace de la
//! sesión y los argumentos del cable, y devuelve su respuesta—.
//!
//! La misma implementación es la que llama el CLI, así que el sobre que ve
//! un cliente MCP y el sobre que ve quien escribe en la terminal son el
//! mismo.

use super::{HandlerContext, HandlerError, HandlerResult};
use crate::interface::goals::{GoalEnvironment, GoalSpec};
use crate::interface::project_graph::GraphSession;
use std::path::Path;

/// Ejecuta un goal del registro y devuelve su respuesta.
///
/// La implementación de un goal es síncrona y puede bloquear (Git, disco,
/// grafo). Se ejecuta en el pool de bloqueo y no en el worker asíncrono:
/// dentro del worker, el plazo del despacho no puede observarse hasta que el
/// trabajo termina, así que un goal lento respondía tarde y con su resultado
/// como si la ventana se hubiera respetado. Fuera del worker, el plazo corta
/// la llamada; la tarea del pool no se aborta y su resultado se descarta, que
/// es lo que la respuesta de timeout ya declara.
///
/// TASK-82.
pub async fn handle_goal(
    ctx: &HandlerContext,
    goal: &GoalSpec,
    arguments: serde_json::Value,
) -> HandlerResult<serde_json::Value> {
    // El contexto de la sesión es el contexto del goal: el workspace que se
    // analiza y dónde guarda el producto lo que deriva de él.
    let workspace = ctx.working_dir().to_path_buf();
    let cache_root = ctx.cache_root().map(Path::to_path_buf);
    // What the server already keeps for its other tools is what a goal
    // shares between calls: the published graph with its manifest, and the
    // ranking statistics of that snapshot.
    let session = GraphSession::new(
        ctx.analysis_service().clone(),
        ctx.get_graph_store(),
        ctx.ranking_stats_cache(),
    );
    let cancellation = ctx.cancellation_token().clone();
    let run = goal.run;
    tokio::task::spawn_blocking(move || {
        let context = GoalEnvironment::new(&workspace, cache_root.as_deref())
            .with_session(&session)
            .with_cancellation(&cancellation);
        run(&context, &arguments)
    })
    .await
    .map_err(|error| HandlerError::Internal(format!("the goal task did not finish: {error}")))?
    .map_err(HandlerError::InvalidInput)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    #[tokio::test]
    async fn cancelled_mcp_pack_is_cut_before_building_the_graph() {
        let workspace = tempfile::tempdir().expect("workspace");
        std::fs::create_dir_all(workspace.path().join("src")).expect("src");
        std::fs::write(
            workspace.path().join("src/lib.rs"),
            "pub fn run() { helper(); }\npub fn helper() {}\n",
        )
        .expect("source");
        let cancellation = Arc::new(AtomicBool::new(true));
        let ctx = HandlerContext::builder()
            .with_working_dir(workspace.path())
            .with_cancellation_token(cancellation)
            .build();
        let goal = crate::interface::goals::find("pack").expect("pack goal");

        // The withdrawal is already standing when the goal starts:
        // the graph producer is never scheduled, and the answer is
        // the cut —phase, cause, work used— not a partial pack built
        // on a graph nobody was left to receive. A withdrawal that
        // lands during the expansion, with the graph already loaded,
        // still keeps the anchors selected before it (the pack's own
        // cancelled expansion).
        let failure = handle_goal(
            &ctx,
            goal,
            serde_json::json!({
                "symbols": ["run"],
                "mode": "diagnose",
                "expansion": "always"
            }),
        )
        .await
        .expect_err("a withdrawn caller does not get a pack");

        let message = failure.to_string();
        assert!(message.contains("cause=cancelled"), "{message}");
        assert!(message.contains("phase=inventory"), "{message}");
    }
}
