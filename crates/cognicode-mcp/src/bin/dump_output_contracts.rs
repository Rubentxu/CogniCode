//! Prints the output contracts the runtime derives, as JSON.
//!
//! The published catalogue (`crates/cognicode-core/product/tools.json`)
//! carries an `output_schema` for every tool that publishes a contract.
//! That schema is derived from the Rust type that serialises the answer
//! (`cognicode_mcp::output_contracts`), so a copy of it written by hand
//! is a second description of a shape — and the copy is the one that
//! rots: it can lose a field the type still carries, and nothing forces
//! it to follow.
//!
//! This binary is the derivation the catalogue is refreshed from. It
//! prints the derived contracts, and the script that owns the catalogue
//! (`scripts/product/sync_tool_catalog_with_the_capture.py`) mirrors them
//! into the published document and into the runtime capture.
//!
//! ```text
//! cargo run -p cognicode-mcp --bin dump_output_contracts > contracts.json
//! python3 scripts/product/sync_tool_catalog_with_the_capture.py \
//!     --output-contracts contracts.json
//! ```
//!
//! The contract that watches the result is
//! `crates/cognicode-mcp/tests/it/b2_w3_output_schema_contract.rs`: it
//! compares the published contract with the derived one, so a type that
//! changes turns the gate red until the catalogue is refreshed.

use cognicode_mcp::output_contracts::published_output_schemas;
use serde_json::{Map, Value};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut contracts: Map<String, Value> = Map::new();
    for (tool, schema) in published_output_schemas() {
        contracts.insert((*tool).to_string(), Value::Object(schema.clone()));
    }
    println!("{}", serde_json::to_string_pretty(&contracts)?);
    Ok(())
}
