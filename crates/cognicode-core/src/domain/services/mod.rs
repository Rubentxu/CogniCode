//! Services module
//!
//! Domain services that encapsulate business logic.

pub mod call_graph_analyzer;
pub mod complexity;
pub mod confidence_rules;
pub mod cycle_detector;
pub mod edge_attachment;
pub mod target_resolution;
pub mod test_conventions;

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
pub use cycle_detector::{Cycle, CycleDetectionResult, CycleDetector};
pub use edge_attachment::{attach_relations, attach_to_repository};
pub use target_resolution::resolve_target;
pub use test_conventions::{TestDeclaration, command_for, declaration_for, is_test};
