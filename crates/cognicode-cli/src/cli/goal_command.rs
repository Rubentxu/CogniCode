//! La línea de órdenes de los goals: el árbol, el parseo y la ejecución.
//!
//! Los goals **no** son variantes de [`crate::cli::commands::CliCommand`]: el
//! registro los construye, y un enum los duplicaría —el nombre del goal, su
//! descripción y sus argumentos vivirían en dos sitios—. Por eso el parseo no
//! es `Cli::parse()` sino [`parse_cli`], que mira primero si lo que se
//! escribió es un goal.
//!
//! Lo que hay aquí es la proyección del goal a la terminal: el comando clap
//! lo construye el registro ([`crate::cli::goals_clap::clap_command`]), y lo
//! que se ejecuta es la misma implementación que ejecuta el MCP.

use clap::{CommandFactory, FromArgMatches};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::cli::commands::{Cli, CommandExecutor, Format};
use crate::cli::result::CommandOutput;
use cognicode_core::interface::goals::GoalSpec;

/// Lo que el parseo de la línea de órdenes encontró.
#[derive(Debug)]
pub enum ParsedCli {
    /// Un comando de siempre.
    Command(Cli),
    /// Un goal del registro, con los argumentos que su comando leyó.
    Goal {
        /// El goal que se pidió.
        goal: &'static GoalSpec,
        /// Los argumentos que leyó el comando clap del goal.
        arguments: clap::ArgMatches,
        /// El formato que pidió el llamante en la raíz.
        format: Format,
        /// Si el llamante pidió más detalle.
        verbose: bool,
    },
}

/// El árbol de comandos con los goals del registro encima.
///
/// El árbol se construye con los goals dentro, así que `cognicode --help`
/// los lista y `cognicode <goal> --help` explica el goal.
pub fn cli_command() -> clap::Command {
    Cli::command().subcommands(crate::cli::goals_clap::clap_commands())
}

/// Parsea la línea de órdenes, goals incluidos.
///
/// Un goal se resuelve antes que el enum: si lo que se escribió es un goal,
/// el enum no lo conoce, y `Cli::from_arg_matches` se quejaría de un
/// subcomando que no existe.
pub fn parse_cli() -> Result<ParsedCli, clap::Error> {
    let matches = cli_command().get_matches();
    if let Some((name, arguments)) = matches.subcommand()
        && let Some(goal) = cognicode_core::interface::goals::find(name)
    {
        // El formato lo elige el comando del goal, no la raiz: es la
        // convencion de los comandos que tienen su propia forma de
        // responder (`capabilities`, `doctor`, `find-usages`).
        let format = match arguments.get_one::<String>("format").map(String::as_str) {
            Some("json") => Format::Json,
            _ => Format::Text,
        };
        return Ok(ParsedCli::Goal {
            goal,
            arguments: arguments.clone(),
            format,
            verbose: matches.get_flag("verbose"),
        });
    }

    // `cognicode` sin subcomando es el goal `status`: la raíz del producto.
    // Es el goal que responde «qué ofrece este build y qué se ve del
    // workspace», y esa es la primera pregunta de quien llega.
    if matches.subcommand_name().is_none() {
        let format = match matches.get_one::<Format>("format") {
            Some(Format::Json) => Format::Json,
            _ => Format::Text,
        };
        let arguments =
            crate::cli::goals_clap::clap_command(&cognicode_core::interface::goals::STATUS)
                .get_matches_from(["status"]);
        return Ok(ParsedCli::Goal {
            goal: &cognicode_core::interface::goals::STATUS,
            arguments,
            format,
            verbose: matches.get_flag("verbose"),
        });
    }

    Ok(ParsedCli::Command(Cli::from_arg_matches(&matches)?))
}

impl CommandExecutor {
    /// Execute a goal from the registry, with the cache of the environment.
    ///
    /// The arguments arrive as the `ArgMatches` of the command clap built
    /// from the declaration, and the core reads them with the same struct the
    /// MCP reads: the flag in the terminal and the field on the wire are the
    /// same argument, and the answer is the same one.
    ///
    /// The terminal has no injected cache: it uses the one the environment
    /// names, the same one the rest of the product uses. Callers that need
    /// to choose where the product keeps what it derives call
    /// [`CommandExecutor::execute_goal_in_cache`].
    pub async fn execute_goal(
        goal: &GoalSpec,
        arguments: &clap::ArgMatches,
        workspace: &std::path::Path,
        format: Format,
    ) -> Result<CommandOutput, Box<dyn std::error::Error>> {
        let cache_root = cognicode_core::application::graph_cache::default_cache_root();
        Self::execute_goal_in_cache(goal, arguments, workspace, cache_root.as_deref(), format).await
    }

    /// Execute a goal from the registry, keeping what it derives under
    /// `cache_root`.
    ///
    /// `None` means no cache at all: a goal that reuses or persists prior
    /// work then says it could not, instead of guessing a place to write.
    pub async fn execute_goal_in_cache(
        goal: &GoalSpec,
        arguments: &clap::ArgMatches,
        workspace: &std::path::Path,
        cache_root: Option<&std::path::Path>,
        format: Format,
    ) -> Result<CommandOutput, Box<dyn std::error::Error>> {
        let values = crate::cli::goals_clap::arguments_from_matches(goal, arguments);
        // Every goal runs cancellable, not only the ones that used to
        // poll the flag themselves: the signal travels in the goal's
        // environment to the graph producer and to the goal's own
        // interrupt checks, under the same rules as the MCP surface.
        // The work runs on a blocking task either way —a goal that
        // never polls it still answers the signal with its result
        // discarded, exactly as the MCP dispatch does.
        let answer = run_cancellable_goal(
            goal.run,
            values.clone(),
            workspace,
            cache_root,
            tokio::signal::ctrl_c(),
        )
        .await?;

        let text = match format {
            // El mismo sobre que el MCP publica: el dueño del sobre es el
            // mismo en las dos superficies, así que la terminal y el cable no
            // pueden decir cosas distintas de la misma respuesta.
            Format::Json => {
                let context = cognicode_core::interface::hateoas::HandleContext {
                    workspace: workspace.to_string_lossy().to_string(),
                    snapshot: "none".to_string(),
                };
                let envelope = cognicode_core::interface::hateoas::envelope_for(
                    goal.name,
                    &values.as_object().cloned().unwrap_or_default(),
                    &answer,
                    &context,
                );
                serde_json::to_string_pretty(&envelope)?
            }
            Format::Text => (goal.render)(&answer),
        };
        Ok(CommandOutput::rendered(format!("{text}\n")))
    }
}

async fn run_cancellable_goal<F>(
    run: fn(
        &cognicode_core::interface::goals::GoalEnvironment,
        &serde_json::Value,
    ) -> Result<serde_json::Value, String>,
    values: serde_json::Value,
    workspace: &std::path::Path,
    cache_root: Option<&std::path::Path>,
    signal: F,
) -> Result<serde_json::Value, Box<dyn std::error::Error>>
where
    F: std::future::Future<Output = std::io::Result<()>> + Send + 'static,
{
    let cancellation = Arc::new(AtomicBool::new(false));
    let worker_cancellation = Arc::clone(&cancellation);
    let workspace = workspace.to_path_buf();
    let cache_root = cache_root.map(std::path::Path::to_path_buf);
    let mut task = tokio::task::spawn_blocking(move || {
        let context = cognicode_core::interface::goals::GoalEnvironment::new(
            &workspace,
            cache_root.as_deref(),
        )
        .with_cancellation(&worker_cancellation);
        run(&context, &values)
    });
    tokio::select! {
        biased;
        signal = cancel_on_signal(Arc::clone(&cancellation), signal) => {
            signal?;
            task.await
                .map_err(|error| -> Box<dyn std::error::Error> { error.into() })?
                .map_err(|error| -> Box<dyn std::error::Error> { error.into() })
        }
        result = &mut task => result
            .map_err(|error| -> Box<dyn std::error::Error> { error.into() })?
            .map_err(|error| -> Box<dyn std::error::Error> { error.into() }),
    }
}

async fn cancel_on_signal<F>(cancellation: Arc<AtomicBool>, signal: F) -> std::io::Result<()>
where
    F: std::future::Future<Output = std::io::Result<()>>,
{
    signal.await?;
    cancellation.store(true, Ordering::SeqCst);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cli_signal_cancels_pack_and_matches_mcp_at_the_same_point() {
        let workspace = tempfile::tempdir().expect("workspace");
        std::fs::create_dir_all(workspace.path().join("src")).expect("src");
        std::fs::write(
            workspace.path().join("src/lib.rs"),
            "pub fn run() { helper(); }\npub fn helper() {}\n",
        )
        .expect("source");
        let goal = cognicode_core::interface::goals::find("pack").expect("pack goal");
        let request = serde_json::json!({
            "symbols": ["run"],
            "mode": "diagnose",
            "expansion": "always"
        });

        // The signal is already standing when the goal starts: on
        // both surfaces the graph producer is never scheduled, and
        // both answers are the same cut —the terminal's signal and
        // the wire's token are the same flag under the same rules.
        let cli_failure =
            run_cancellable_goal(goal.run, request.clone(), workspace.path(), None, async {
                Ok(())
            })
            .await
            .expect_err("a withdrawn CLI caller does not get a pack");
        let cancellation = Arc::new(AtomicBool::new(true));
        let mcp_context = cognicode_core::interface::mcp::handlers::HandlerContext::builder()
            .with_working_dir(workspace.path())
            .with_cancellation_token(cancellation)
            .build();
        let mcp_failure = cognicode_core::interface::mcp::handlers::goal::handle_goal(
            &mcp_context,
            goal,
            request,
        )
        .await
        .expect_err("a withdrawn MCP caller does not get a pack");

        let cli_message = cli_failure.to_string();
        let mcp_message = mcp_failure.to_string();
        assert!(cli_message.contains("cause=cancelled"), "{cli_message}");
        assert!(mcp_message.contains("cause=cancelled"), "{mcp_message}");
        assert!(cli_message.contains("phase=inventory"), "{cli_message}");
        assert!(mcp_message.contains("phase=inventory"), "{mcp_message}");
    }

    #[tokio::test]
    async fn cli_signal_sets_the_shared_cancellation_flag() {
        let cancellation = Arc::new(AtomicBool::new(false));

        cancel_on_signal(Arc::clone(&cancellation), async { Ok(()) })
            .await
            .unwrap();

        assert!(cancellation.load(Ordering::SeqCst));
    }
}
