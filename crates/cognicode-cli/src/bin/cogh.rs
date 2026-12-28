//! `cogh` — CogniCode version manager binary entry point.
//!
//! CGH-334: all command logic and shared modules live once in the
//! `cognicode_cli` library (`cognicode_cli::cogh` and `cognicode_cli::cmd`).
//! Keeping this file a thin wrapper prevents the shared test sources from
//! being compiled and registered a second time in the bin target.

fn main() -> anyhow::Result<()> {
    cognicode_cli::cogh::main()
}
