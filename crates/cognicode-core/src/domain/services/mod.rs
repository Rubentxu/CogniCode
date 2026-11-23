//! Services module
//!
//! Domain services that encapsulate business logic.

mod call_graph_analyzer;
mod complexity;
mod confidence_rules;
#[cfg(feature = "multimodal")]
mod corroboration;
mod cycle_detector;
mod edge_attachment;
mod target_resolution;
mod test_conventions;

pub use call_graph_analyzer::{
    CallGraphAnalyzer, CallGraphComplexityReport, EntryPointAnalysis, HotPath, LeafFunctionAnalysis,
};
pub use complexity::{
    CFGNode, CFGNodeType, ComplexityCalculator, ComplexityReport, ComplexityRisk, DecisionPoint,
};
pub use confidence_rules::{
    CONSTRUCTION_CONFIDENCE, ConfidenceError, ConfidenceRules, ExtractionContext,
    MACRO_CALL_CONFIDENCE,
};
#[cfg(feature = "multimodal")]
pub use corroboration::{edge_score, provenance_weight, score_subgraph, target_score};
pub use cycle_detector::{Cycle, CycleDetectionResult, CycleDetector};
pub use edge_attachment::{attach_relations, attach_to_repository};
pub use target_resolution::resolve_target;
pub use test_conventions::{TestDeclaration, command_for, declaration_for, is_test};
