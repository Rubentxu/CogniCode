//! CogniCode MCP server library — public surface for tests and shared
//! authentication primitives.
//!
//! This library target exposes the M3.5 Bearer-token auth helper so
//! unit tests can run against it without compiling the full
//! `cognicode-mcp-server` binary. The binary targets (`cognicode-mcp`,
//! `cognicode-mcp-server`, `mcp-client`) live alongside this library
//! in `src/main.rs`, `src/server.rs`, and `src/mcp_client.rs`.
//!
//! Public modules:
//!
//! - [`auth`] — M3.5 Bearer-token comparison (`check_bearer_token`).
//! - [`authority`] — what the server may serve: the announced surface
//!   intersected with the permitted posture.
//! - [`exposure`] — the rules that decide whether the HTTP transport may
//!   start, and on which address.
//! - [`request_limits`] — the ceiling and the deadline the HTTP transport
//!   reads a request body under.
//! - [`telemetry`] — the exact opt-in filter and initialization decision for
//!   the OTLP exporter.

pub mod auth;
pub mod authority;
pub mod cancellation;
pub mod capabilities;
mod dispatch;
pub mod exposure;
pub mod input_contracts;
pub mod link_trace;
pub mod output_contracts;
pub mod parameter_aliases;
pub mod presenter_bridge;
pub mod request_limits;
pub mod rmcp_adapter;
pub mod robustness;
pub mod status;
pub mod surface_tools;
pub mod telemetry;
pub mod tool_response;

#[cfg(test)]
mod mcp_roundtrip_tests;
