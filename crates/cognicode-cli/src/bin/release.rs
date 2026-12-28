//! `cognicode-release` — release factory binary entry point.
//!
//! CGH-334: the clap surface and dispatch live once in the
//! `cognicode_cli` library (`cognicode_cli::release` and
//! `cognicode_cli::cmd`). Keeping this file a thin wrapper prevents the
//! shared release modules and their tests from being registered twice.

fn main() -> anyhow::Result<()> {
    cognicode_cli::release::main()
}
