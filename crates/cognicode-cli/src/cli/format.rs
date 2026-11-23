//! The output formats the command line publishes.
//!
//! They live together because they answer the same question — "how does
//! this command speak?" — and the answer belongs to one place.

use clap::ValueEnum;

/// T1-5.5 — Output format dispatch.
///
/// The bin (cognicode-cli) inspects `CommandOutput` together with this
/// value to decide text vs JSON. `Text` is the default and preserves
/// byte-identical output with the pre-T1-5.5 behavior; `Json` emits
/// the structured `*Result` via `serde_json::to_writer_pretty`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
#[clap(rename_all = "lower")]
pub enum Format {
    Text,
    Json,
}

/// Formato del envelope. `cbor` es canónico (lo consume el provider de
/// pipelinek-assurance); `json` es solo debug / inspeccion humana.
#[derive(clap::ValueEnum, Clone, Debug, PartialEq, Eq)]
pub enum ExportFormat {
    Cbor,
    Json,
}
