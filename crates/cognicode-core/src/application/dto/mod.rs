//! Data Transfer Objects - DTOs for application layer
//!
//! This module provides transport-neutral DTOs that decouple the application
//! layer from specific interface protocols (MCP, REST, gRPC, etc.).

pub mod analysis;
pub mod common;
pub mod file_ops;
pub mod impact_dto;
pub mod refactor_dto;
pub mod symbol_dto;

pub use analysis::*;
pub use common::*;
pub use file_ops::*;
pub use impact_dto::{
    ClusterDto, ClusterResultDto, CycleDto, ExplainHopDto, ExplainResultDto, ImpactDto,
    PathResultDto, SccDto, SubgraphEdgeDto, SubgraphResultDto,
};
pub use refactor_dto::{RefactorPlanDto, RefactorPreviewDto, ValidationResultDto};
pub use symbol_dto::{SymbolDto, SymbolLocationDto};
