//! The adapter that says what a refactor would do to a file.
//!
//! The strategies are the ones the product ships: the extract strategy
//! and the inline strategy, each built over the parser of the file's
//! language. The port asks in the domain's vocabulary; this is where
//! the strategies are chosen.

use std::sync::Arc;

use crate::domain::ports::refactor::RefactorStrategies;
use crate::domain::safety::SafetyGate;
use crate::domain::traits::refactor_strategy::RefactorError;
use crate::domain::value_objects::{
    ExtractableBlock, FunctionDefinition, Language, RefactorCallSite,
};
use crate::infrastructure::parser::TreeSitterParser;
use crate::infrastructure::refactor::{ExtractStrategy, InlineStrategy};

/// The strategies of the product, over tree-sitter.
#[derive(Clone)]
pub struct TreeSitterRefactorStrategies {
    /// The gate the strategies validate against.
    safety_gate: Arc<SafetyGate>,
}

impl TreeSitterRefactorStrategies {
    /// The strategies over the parser of `language`.
    pub fn new(safety_gate: Arc<SafetyGate>) -> Self {
        Self { safety_gate }
    }

    /// The parser of `language`, or the reason there is none.
    fn parser_for(&self, language: Language) -> Result<Arc<TreeSitterParser>, RefactorError> {
        TreeSitterParser::new(language)
            .map(Arc::new)
            .map_err(|e| RefactorError::PreparationFailed(e.to_string()))
    }
}

impl RefactorStrategies for TreeSitterRefactorStrategies {
    fn extractable_blocks(
        &self,
        language: Language,
        source: &str,
        file_path: &str,
    ) -> Result<Vec<ExtractableBlock>, RefactorError> {
        let parser = self.parser_for(language)?;
        let strategy = ExtractStrategy::new(parser, self.safety_gate.as_ref().clone());
        strategy.find_extractable_blocks(source, file_path)
    }

    fn extractable_blocks_in_function(
        &self,
        language: Language,
        source: &str,
        file_path: &str,
        function_name: &str,
    ) -> Result<Vec<ExtractableBlock>, RefactorError> {
        let parser = self.parser_for(language)?;
        let strategy = ExtractStrategy::new(parser, self.safety_gate.as_ref().clone());
        strategy.find_extractable_blocks_in_function(source, file_path, function_name)
    }

    fn function_definition(
        &self,
        language: Language,
        source: &str,
        name: &str,
    ) -> Result<Option<FunctionDefinition>, RefactorError> {
        let parser = self.parser_for(language)?;
        let strategy = InlineStrategy::new(parser, self.safety_gate.as_ref().clone());
        strategy.find_function_definition(source, name)
    }

    fn call_sites(
        &self,
        language: Language,
        source: &str,
        name: &str,
    ) -> Result<Vec<RefactorCallSite>, RefactorError> {
        let parser = self.parser_for(language)?;
        let strategy = InlineStrategy::new(parser, self.safety_gate.as_ref().clone());
        strategy.find_call_sites(source, name)
    }
}
