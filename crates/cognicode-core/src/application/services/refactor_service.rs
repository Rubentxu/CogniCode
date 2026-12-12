//! Refactor Service - Handles refactoring operations

use crate::application::commands::RenameSymbolCommand;
use crate::application::dto::RefactorPreviewDto;
use crate::application::error::{AppError, AppResult};
use crate::application::services::analyze::Coverage;
use crate::domain::aggregates::Symbol;
use crate::domain::aggregates::call_graph::CallGraph;
use crate::domain::aggregates::call_graph::SymbolId;
use crate::domain::aggregates::refactor::{Refactor, RefactorKind, RefactorParameters, TextEdit};
use crate::domain::ports::refactor::{RefactorParser, RefactorStrategies, SourceEditor};
use crate::domain::ports::source_inventory::SourceInventoryPort;
use crate::domain::safety::{OperationType, SafetyOperation, SafetyValidator};
use crate::domain::traits::TextEdit as VfsTextEdit;
use crate::domain::value_objects::{IdentifierOccurrence, Language, Location, SourceRange};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Service for refactoring operations
///
/// The service composes use-cases: it decides what a refactor would do
/// and publishes the answer. It does not read a file, does not know
/// which grammar says what a statement is, and does not hold a
/// filesystem — those are the collaborators it is handed, and the
/// composition root is the one that names them.
pub struct RefactorService {
    /// The capability that reads a file and says what it declares.
    parser: Arc<dyn RefactorParser>,
    /// The capability that says what a refactor would do to a file.
    strategies: Arc<dyn RefactorStrategies>,
    /// The policy that says whether an operation may run.
    safety: Arc<dyn SafetyValidator>,
    /// The capability that applies an edit to a copy of a file.
    editor: Arc<dyn SourceEditor>,
    /// The capability that lists the source files of a tree.
    inventory: Arc<dyn SourceInventoryPort>,
}

/// El grafo con el que el refactor mide su impacto, y la base que el
/// preview declara (TASK-223).
///
/// El impacto de un rename no se calcula sobre un grafo construido
/// adrede: se calcula sobre el grafo que el análisis sostiene — el
/// mismo inventario de ficheros, los mismos ids, los mismos huecos que
/// las demás preguntas del workspace. La cobertura es el veredicto que
/// el dueño de esa decisión hizo sobre ese grafo, y viaja al preview
/// para que la respuesta diga de dónde salió.
pub struct RefactorBasis {
    /// El grafo del dueño del análisis.
    pub graph: Arc<CallGraph>,
    /// El veredicto del dueño de la cobertura sobre ese grafo: qué
    /// cubre y qué ficheros quedaron fuera.
    pub coverage: Coverage,
    /// La raíz del workspace sobre la que se construyó el grafo: la
    /// búsqueda de usos fuera del fichero recorre el mismo inventario
    /// de ficheros que construyó el grafo.
    pub workspace_root: PathBuf,
}

impl RefactorBasis {
    /// La palabra de la cobertura, en el vocabulario del dueño.
    fn coverage_state(&self) -> String {
        self.coverage
            .published_state()
            .published_label()
            .to_string()
    }

    /// Los ficheros que el árbol tiene y el grafo no leyó.
    fn unreadable_files(&self) -> Vec<String> {
        self.coverage
            .facts()
            .skipped
            .iter()
            .map(|s| s.path.clone())
            .collect()
    }
}

/// Los dependientes transitivos de un símbolo, en el orden en que el
/// recorrido los descubre, sin el símbolo mismo.
///
/// Es el recorrido por aristas exactas que ya hace
/// `CallGraph::find_all_dependents`, con dos diferencias que el
/// refactor necesita: devuelve un `Vec` (el orden se publica en el
/// resultado) y no cuenta al símbolo cuando un ciclo vuelve a él. El
/// grafo del análisis no tiene nodos falsos: cada llamada que sí se
/// resolvió es una arista entre ids reales, y una llamada que el
/// proyecto no sabe atribuir no es arista de nadie (es una referencia
/// pendiente, y así la publica la cobertura). El impacto de un cambio es
/// lo que queda fuera de él.
fn transitive_dependents(graph: &CallGraph, id: &SymbolId) -> Vec<SymbolId> {
    let mut result: Vec<SymbolId> = Vec::new();
    let mut to_visit: Vec<SymbolId> = vec![id.clone()];
    while let Some(current) = to_visit.pop() {
        for dependent in graph.dependents(&current) {
            if dependent == id {
                continue;
            }
            if !result.contains(dependent) {
                result.push(dependent.clone());
                to_visit.push(dependent.clone());
            }
        }
    }
    result
}

/// Whether `name` is admissible as a new identifier: non-empty, first
/// char alphabetic or `_`, rest alphanumeric or `_` (CGH-241). This is
/// the lexical gate only; a keyword passes it and is refused later by
/// the syntax check, with a distinct error.
pub(crate) fn is_admissible_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_alphabetic() && first != '_' {
        return false;
    }
    chars.all(|c| c.is_alphanumeric() || c == '_')
}

/// The distinct error for a new name that is not admissible (CGH-241).
pub(crate) fn invalid_new_name_error(new_name: &str) -> AppError {
    AppError::InvalidParameter(format!(
        "invalid new name '{new_name}': not an admissible identifier"
    ))
}

impl RefactorService {
    /// Creates a new RefactorService with the product's own collaborators.
    ///
    /// The adapters are chosen by the composition root
    /// ([`interface::composition`](crate::interface::composition)), which
    /// is the one place that says which implementation the product
    /// ships. This constructor asks for the product's own ones, so a
    /// caller that composes nothing still gets a service that refactors
    /// the way the product refactors.
    pub fn new() -> Self {
        Self::default()
    }

    /// A service with the given collaborators.
    ///
    /// The composition root is the caller: it is the one place that says
    /// which implementation the product ships, and this is the door that
    /// lets it say it without the application layer naming an adapter.
    pub fn with_ports(
        parser: Arc<dyn RefactorParser>,
        strategies: Arc<dyn RefactorStrategies>,
        safety: Arc<dyn SafetyValidator>,
        editor: Arc<dyn SourceEditor>,
        inventory: Arc<dyn SourceInventoryPort>,
    ) -> Self {
        Self {
            parser,
            strategies,
            safety,
            editor,
            inventory,
        }
    }

    /// Renames a symbol across the codebase
    ///
    /// This method:
    /// 1. Validates the rename operation with SafetyGate
    /// 2. Finds all occurrences of the symbol
    /// 3. Calculates the impact on the codebase
    /// 4. Returns a preview of the changes
    pub fn rename_symbol(
        &self,
        command: RenameSymbolCommand,
        basis: &RefactorBasis,
    ) -> AppResult<RefactorPreviewDto> {
        if !is_admissible_identifier(&command.new_name) {
            return Err(invalid_new_name_error(&command.new_name));
        }
        // First, find the symbol in the project graph
        let symbol = self.find_symbol(&command.old_name, &command.file_path)?;

        // The impact is measured on the graph the analysis holds — the
        // same one every other question of this workspace is answered
        // with (TASK-223). A symbol the graph does not name has no
        // impact answer: an empty one would pass "the graph is stale"
        // off as "nothing depends on it".
        let symbol_id = SymbolId::new(symbol.fully_qualified_name());
        if basis.graph.get_symbol(&symbol_id).is_none() {
            return Err(AppError::SymbolNotFound(format!(
                "the analysis graph does not hold '{}': rebuild the graph                  of the workspace before refactoring it",
                symbol.fully_qualified_name()
            )));
        }
        let impacted_symbols = transitive_dependents(&basis.graph, &symbol_id);
        let impacted_count = impacted_symbols.len();

        // Create the refactor
        let _refactor = Refactor::new(
            RefactorKind::Rename,
            symbol,
            RefactorParameters::new()
                .with_new_name(&command.new_name)
                .with_max_impact(10),
        );

        // Validate with SafetyGate
        let safety_op = SafetyOperation::new(OperationType::Rename, command.old_name.clone())
            .with_location(command.file_path.clone())
            .with_files_affected(1 + impacted_count / 5); // Estimate based on impact

        let safety_result = self.safety.validate(&safety_op);

        // Check if validation passed
        if !safety_result.is_safe {
            return Err(AppError::SafetyCheckFailed(
                safety_result
                    .violations
                    .iter()
                    .map(|v| v.message.clone())
                    .collect::<Vec<_>>()
                    .join(", "),
            ));
        }

        // A rename edits one file: a use elsewhere would be left behind.
        // The search walks the same inventory the graph was built from:
        // what `target/` or `.gitignore` decline is not a use (TASK-223).
        if let Some(other) =
            self.first_use_outside(&basis.workspace_root, &command.file_path, &command.old_name)
        {
            return Err(AppError::InvalidParameter(format!(
                "rename of '{}' refused: it is also used in {}, and rename only edits one file",
                command.old_name, other
            )));
        }

        // Find all occurrences and generate edits
        let occurrences = self.find_all_occurrences(&command.file_path, &command.old_name)?;

        // Build the preview
        let mut preview = RefactorPreviewDto::new(format!(
            "Rename '{}' to '{}' ({} occurrences found)",
            command.old_name,
            command.new_name,
            occurrences.len()
        ))
        .with_files(vec![command.file_path.clone()])
        .with_symbols(
            impacted_symbols
                .iter()
                .map(|id| id.as_str().to_string())
                .collect(),
        )
        .with_risk(format!(
            "{:?} risk ({} symbols impacted)",
            safety_result.risk_level, impacted_count
        ));

        preview.change_count = occurrences.len();
        preview.symbols_affected = vec![command.old_name.clone()];
        preview.coverage_state = basis.coverage_state();
        preview.unreadable_files = basis.unreadable_files();

        Ok(preview)
    }

    /// Changes a function's signature across the codebase
    ///
    /// This method:
    /// 1. Validates the signature change operation with SafetyGate
    /// 2. Finds all call sites of the function
    /// 3. Calculates the impact on the codebase
    /// 4. Returns a preview of the changes
    pub fn change_signature(
        &self,
        command: crate::application::commands::ChangeSignatureCommand,
        basis: &RefactorBasis,
    ) -> AppResult<RefactorPreviewDto> {
        use crate::domain::aggregates::symbol::{FunctionSignature, Parameter};

        // First, find the symbol in the project graph
        let symbol = self.find_symbol(&command.function_name, &command.file_path)?;

        // The impact is measured on the graph the analysis holds, on
        // exact edges (TASK-223). See rename_symbol.
        let symbol_id = SymbolId::new(symbol.fully_qualified_name());
        if basis.graph.get_symbol(&symbol_id).is_none() {
            return Err(AppError::SymbolNotFound(format!(
                "the analysis graph does not hold '{}': rebuild the graph                  of the workspace before refactoring it",
                symbol.fully_qualified_name()
            )));
        }
        let impacted_symbols = transitive_dependents(&basis.graph, &symbol_id);
        let impacted_count = impacted_symbols.len();

        // Build the new signature from the command
        let new_parameters: Vec<Parameter> = command
            .new_parameters
            .iter()
            .map(|p| Parameter::new(p.name.clone(), p.type_annotation.clone()))
            .collect();

        let _new_signature = FunctionSignature::new(new_parameters, None, false);

        // Create the refactor
        let _refactor = Refactor::new(
            RefactorKind::ChangeSignature,
            symbol.clone(),
            RefactorParameters::new()
                .with_skip_validation(false)
                .with_max_impact(10),
        );

        // Validate with SafetyGate
        let safety_op = SafetyOperation::new(
            OperationType::ChangeSignature,
            command.function_name.clone(),
        )
        .with_location(command.file_path.clone())
        .with_files_affected(1 + impacted_count / 5); // Estimate based on impact

        let safety_result = self.safety.validate(&safety_op);

        // Check if validation passed
        if !safety_result.is_safe {
            return Err(AppError::SafetyCheckFailed(
                safety_result
                    .violations
                    .iter()
                    .map(|v| v.message.clone())
                    .collect::<Vec<_>>()
                    .join(", "),
            ));
        }

        // Find all call sites and generate edits
        let occurrences = self.find_all_occurrences(&command.file_path, &command.function_name)?;

        // Build the preview
        let mut preview = RefactorPreviewDto::new(format!(
            "Change signature of '{}' ({} call sites found)",
            command.function_name,
            occurrences.len()
        ))
        .with_files(vec![command.file_path.clone()])
        .with_symbols(
            impacted_symbols
                .iter()
                .map(|id| id.as_str().to_string())
                .collect(),
        )
        .with_risk(format!(
            "{:?} risk ({} symbols impacted)",
            safety_result.risk_level, impacted_count
        ));

        preview.change_count = occurrences.len();
        preview.symbols_affected = vec![command.function_name.clone()];
        preview.coverage_state = basis.coverage_state();
        preview.unreadable_files = basis.unreadable_files();

        Ok(preview)
    }

    /// Moves a symbol to a different file/location
    ///
    /// This method:
    /// 1. Validates the move operation with SafetyGate
    /// 2. Finds the target symbol
    /// 3. Calculates the impact on the codebase
    /// 4. Returns a preview of the changes
    pub fn move_symbol(
        &self,
        command: crate::application::commands::MoveSymbolCommand,
        basis: &RefactorBasis,
    ) -> AppResult<RefactorPreviewDto> {
        use crate::domain::aggregates::RefactorKind;

        // First, find the symbol in the project graph
        let symbol = self.find_symbol(&command.symbol_name, &command.source_path)?;

        // The impact is measured on the graph the analysis holds, on
        // exact edges (TASK-223). See rename_symbol.
        let symbol_id = SymbolId::new(symbol.fully_qualified_name());
        if basis.graph.get_symbol(&symbol_id).is_none() {
            return Err(AppError::SymbolNotFound(format!(
                "the analysis graph does not hold '{}': rebuild the graph                  of the workspace before refactoring it",
                symbol.fully_qualified_name()
            )));
        }
        let impacted_symbols = transitive_dependents(&basis.graph, &symbol_id);
        let impacted_count = impacted_symbols.len();

        // Create the refactor
        let target_location = Location::new(
            command.target_path.clone(),
            0, // line will be determined by the strategy
            0, // column will be determined by the strategy
        );
        let _refactor = Refactor::new(
            RefactorKind::Move,
            symbol.clone(),
            RefactorParameters::new()
                .with_new_location(target_location)
                .with_skip_validation(false)
                .with_max_impact(10),
        );

        // Validate with SafetyGate
        let safety_op = SafetyOperation::new(OperationType::Move, command.symbol_name.clone())
            .with_location(command.source_path.clone())
            .with_files_affected(1 + impacted_count / 5);

        let safety_result = self.safety.validate(&safety_op);

        // Check if validation passed
        if !safety_result.is_safe {
            return Err(AppError::SafetyCheckFailed(
                safety_result
                    .violations
                    .iter()
                    .map(|v| v.message.clone())
                    .collect::<Vec<_>>()
                    .join(", "),
            ));
        }

        // Find all occurrences and generate edits
        let occurrences = self.find_all_occurrences(&command.source_path, &command.symbol_name)?;

        // Build the preview
        let mut preview = RefactorPreviewDto::new(format!(
            "Move '{}' from '{}' to '{}' ({} occurrences found)",
            command.symbol_name,
            command.source_path,
            command.target_path,
            occurrences.len()
        ))
        .with_files(vec![
            command.source_path.clone(),
            command.target_path.clone(),
        ])
        .with_symbols(
            impacted_symbols
                .iter()
                .map(|id| id.as_str().to_string())
                .collect(),
        )
        .with_risk(format!(
            "{:?} risk ({} symbols impacted)",
            safety_result.risk_level, impacted_count
        ));

        preview.change_count = occurrences.len();
        preview.symbols_affected = vec![command.symbol_name.clone()];
        preview.coverage_state = basis.coverage_state();
        preview.unreadable_files = basis.unreadable_files();

        Ok(preview)
    }

    /// Extracts a symbol (function/method) from the codebase
    ///
    /// This method:
    /// 1. Validates the extract operation with SafetyGate
    /// 2. Finds the target function
    /// 3. Uses ExtractStrategy to perform the extraction
    /// 4. Returns a preview of the changes
    pub fn extract_symbol(&self, file_path: &str, new_name: &str) -> AppResult<RefactorPreviewDto> {
        use crate::domain::aggregates::RefactorKind;

        // Find the symbol
        let symbol = self.find_symbol(new_name, file_path)?;

        // Detect language
        let language =
            Language::from_extension(Path::new(file_path).extension()).ok_or_else(|| {
                AppError::InvalidParameter(format!("Unsupported file type: {}", file_path))
            })?;

        // Create the refactor
        let _refactor = Refactor::new(
            RefactorKind::Extract,
            symbol.clone(),
            RefactorParameters::new()
                .with_extraction_target(new_name)
                .with_skip_validation(false)
                .with_max_impact(10),
        );

        // Validate with SafetyGate
        let safety_op = SafetyOperation::new(OperationType::Extract, new_name.to_string())
            .with_location(file_path.to_string())
            .with_files_affected(1);

        let safety_result = self.safety.validate(&safety_op);

        // Check if validation passed
        if !safety_result.is_safe {
            return Err(AppError::SafetyCheckFailed(
                safety_result
                    .violations
                    .iter()
                    .map(|v| v.message.clone())
                    .collect::<Vec<_>>()
                    .join(", "),
            ));
        }

        // Find extractable blocks
        let source = std::fs::read_to_string(file_path).map_err(|e| {
            AppError::InvalidParameter(format!("Failed to read {}: {}", file_path, e))
        })?;

        let blocks = self
            .strategies
            .extractable_blocks(language, &source, file_path)
            .map_err(|e| AppError::AnalysisError(format!("Failed to find blocks: {}", e)))?;

        let block_count = blocks.len();

        // Build the preview
        let mut preview = RefactorPreviewDto::new(format!(
            "Extract function '{}' ({} extractable blocks found)",
            new_name, block_count
        ))
        .with_files(vec![file_path.to_string()])
        .with_symbols(vec![new_name.to_string()])
        .with_risk(format!(
            "{:?} risk (1 file affected)",
            safety_result.risk_level
        ));

        preview.change_count = block_count;
        preview.symbols_affected = vec![new_name.to_string()];

        Ok(preview)
    }

    /// Extracts a block from the target symbol into a new function with the given name.
    ///
    /// Unlike `extract_symbol`, this method looks up the *target* (existing symbol)
    /// and uses *new_name* for the extracted function, which is the correct semantic.
    pub fn extract_symbol_with_target(
        &self,
        file_path: &str,
        target: &str,
        new_name: &str,
    ) -> AppResult<RefactorPreviewDto> {
        use crate::domain::aggregates::RefactorKind;

        // Find the EXISTING symbol (target), not the new name
        let symbol = self.find_symbol(target, file_path)?;

        // Detect language
        let language =
            Language::from_extension(Path::new(file_path).extension()).ok_or_else(|| {
                AppError::InvalidParameter(format!("Unsupported file type: {}", file_path))
            })?;

        // Create the refactor
        let _refactor = Refactor::new(
            RefactorKind::Extract,
            symbol.clone(),
            RefactorParameters::new()
                .with_extraction_target(new_name)
                .with_skip_validation(false)
                .with_max_impact(10),
        );

        // Validate with SafetyGate
        let safety_op = SafetyOperation::new(OperationType::Extract, target.to_string())
            .with_location(file_path.to_string())
            .with_files_affected(1);
        let safety_result = self.safety.validate(&safety_op);

        if !safety_result.is_safe {
            return Err(AppError::SafetyCheckFailed(
                safety_result
                    .violations
                    .iter()
                    .map(|v| v.message.clone())
                    .collect::<Vec<_>>()
                    .join(", "),
            ));
        }

        // Find extractable blocks
        let source = std::fs::read_to_string(file_path).map_err(|e| {
            AppError::InvalidParameter(format!("Failed to read {}: {}", file_path, e))
        })?;

        let blocks = self
            .strategies
            .extractable_blocks(language, &source, file_path)
            .map_err(|e| AppError::AnalysisError(format!("Failed to find blocks: {}", e)))?;

        let block_count = blocks.len();

        let mut preview = RefactorPreviewDto::new(format!(
            "Extract '{}' from '{}' ({} extractable blocks found)",
            new_name, target, block_count
        ))
        .with_files(vec![file_path.to_string()])
        .with_symbols(vec![target.to_string(), new_name.to_string()])
        .with_risk(format!(
            "{:?} risk (1 file affected)",
            safety_result.risk_level
        ));

        preview.change_count = block_count;
        preview.symbols_affected = vec![target.to_string()];

        Ok(preview)
    }

    /// Inlines a symbol (function/method) at its call sites
    ///
    /// This method:
    /// 1. Validates the inline operation with SafetyGate
    /// 2. Finds the target function and its call sites
    /// 3. Uses InlineStrategy to perform the inlining
    /// 4. Returns a preview of the changes
    pub fn inline_symbol(
        &self,
        file_path: &str,
        symbol_name: &str,
    ) -> AppResult<RefactorPreviewDto> {
        use crate::domain::aggregates::RefactorKind;

        // Find the symbol
        let symbol = self.find_symbol(symbol_name, file_path)?;

        // Detect language
        let language =
            Language::from_extension(Path::new(file_path).extension()).ok_or_else(|| {
                AppError::InvalidParameter(format!("Unsupported file type: {}", file_path))
            })?;

        // Create the refactor
        let _refactor = Refactor::new(
            RefactorKind::Inline,
            symbol.clone(),
            RefactorParameters::new()
                .with_skip_validation(false)
                .with_max_impact(10),
        );

        // Validate with SafetyGate
        let safety_op = SafetyOperation::new(OperationType::Inline, symbol_name.to_string())
            .with_location(file_path.to_string())
            .with_files_affected(1);

        let safety_result = self.safety.validate(&safety_op);

        // Check if validation passed
        if !safety_result.is_safe {
            return Err(AppError::SafetyCheckFailed(
                safety_result
                    .violations
                    .iter()
                    .map(|v| v.message.clone())
                    .collect::<Vec<_>>()
                    .join(", "),
            ));
        }

        // Find function definition and call sites
        let source = std::fs::read_to_string(file_path).map_err(|e| {
            AppError::InvalidParameter(format!("Failed to read {}: {}", file_path, e))
        })?;

        let _func_def = self
            .strategies
            .function_definition(language, &source, symbol_name)
            .map_err(|e| AppError::AnalysisError(format!("Failed to find function: {}", e)))?;

        let call_sites = self
            .strategies
            .call_sites(language, &source, symbol_name)
            .map_err(|e| AppError::AnalysisError(format!("Failed to find call sites: {}", e)))?;

        let call_count = call_sites.len();

        // Build the preview
        let mut preview = RefactorPreviewDto::new(format!(
            "Inline function '{}' ({} call sites found)",
            symbol_name, call_count
        ))
        .with_files(vec![file_path.to_string()])
        .with_symbols(vec![symbol_name.to_string()])
        .with_risk(format!(
            "{:?} risk (1 file affected)",
            safety_result.risk_level
        ));

        preview.change_count = call_count + 1; // +1 for removing the function definition
        preview.symbols_affected = vec![symbol_name.to_string()];

        Ok(preview)
    }

    /// Finds a symbol by name and file path
    fn find_symbol(&self, name: &str, file_path: &str) -> AppResult<Symbol> {
        // Read the source file
        let source = std::fs::read_to_string(file_path).map_err(|e| {
            AppError::InvalidParameter(format!("Failed to read {}: {}", file_path, e))
        })?;

        // Detect language
        let language =
            Language::from_extension(Path::new(file_path).extension()).ok_or_else(|| {
                AppError::InvalidParameter(format!("Unsupported file type: {}", file_path))
            })?;

        // Parse with the parser of the file's language
        let symbols = self
            .parser
            .symbols(language, &source, file_path)
            .map_err(|e| AppError::AnalysisError(format!("Failed to find symbols: {}", e)))?;

        // Find the matching symbol
        symbols
            .into_iter()
            .find(|s| s.name() == name)
            .ok_or_else(|| {
                AppError::SymbolNotFound(format!("Symbol '{}' not found in {}", name, file_path))
            })
    }

    /// Finds all occurrences of a symbol in a file
    fn find_all_occurrences(
        &self,
        file_path: &str,
        symbol_name: &str,
    ) -> AppResult<Vec<IdentifierOccurrence>> {
        let source = std::fs::read_to_string(file_path).map_err(|e| {
            AppError::InvalidParameter(format!("Failed to read {}: {}", file_path, e))
        })?;

        let language =
            Language::from_extension(Path::new(file_path).extension()).ok_or_else(|| {
                AppError::InvalidParameter(format!("Unsupported file type: {}", file_path))
            })?;

        let occurrences = self
            .parser
            .occurrences(language, &source, symbol_name)
            .map_err(|e| AppError::AnalysisError(format!("Failed to find occurrences: {}", e)))?;

        Ok(occurrences)
    }

    /// The first file of the workspace's source inventory, other than
    /// `file_path`, that uses `name`.
    ///
    /// The inventory —not a raw walk— decides what a use is: the same
    /// file set the graph was built from, so what `target/`, the hidden
    /// entries and the `.gitignore` decline cannot refuse a rename
    /// (TASK-223). The paths are compared canonically: the caller's
    /// `file_path` and the walk's arrive in whatever form each of them
    /// was given, and the same file under two names is still the same
    /// file.
    fn first_use_outside(
        &self,
        workspace_root: &Path,
        file_path: &str,
        name: &str,
    ) -> Option<String> {
        let own_canonical = std::fs::canonicalize(file_path).ok();
        for file in self.inventory.source_files(workspace_root) {
            let candidate = std::fs::canonicalize(&file.path).ok();
            if candidate.as_deref() == own_canonical.as_deref() {
                continue;
            }
            let Some(language) = file.language else {
                continue;
            };
            let Ok(source) = std::fs::read_to_string(&file.path) else {
                continue;
            };
            let Ok(found) = self.parser.occurrences(language, &source, name) else {
                continue;
            };
            if !found.is_empty() {
                return Some(file.path.to_string_lossy().to_string());
            }
        }
        None
    }

    /// Generates the actual text edits for a rename operation
    pub fn generate_rename_edits(
        &self,
        file_path: &str,
        old_name: &str,
        new_name: &str,
    ) -> AppResult<Vec<TextEdit>> {
        if !is_admissible_identifier(new_name) {
            return Err(invalid_new_name_error(new_name));
        }
        if old_name == new_name {
            return Ok(Vec::new());
        }
        let source = std::fs::read_to_string(file_path).map_err(|e| {
            AppError::InvalidParameter(format!("Failed to read {}: {}", file_path, e))
        })?;

        let language =
            Language::from_extension(Path::new(file_path).extension()).ok_or_else(|| {
                AppError::InvalidParameter(format!("Unsupported file type: {}", file_path))
            })?;

        let occurrences = self
            .parser
            .occurrences(language, &source, old_name)
            .map_err(|e| AppError::AnalysisError(format!("Failed to find occurrences: {}", e)))?;

        let edits: Vec<TextEdit> = occurrences
            .into_iter()
            .map(|occ| {
                TextEdit::new(
                    SourceRange::new(
                        Location::new(file_path, occ.line, occ.column),
                        Location::new(file_path, occ.line, occ.column + occ.length),
                    ),
                    new_name.to_string(),
                )
            })
            .collect();

        if !edits.is_empty() {
            self.validate_edits_syntax(file_path, &source, &edits)?;
        }
        Ok(edits)
    }

    /// Validates that proposed edits won't break syntax by applying them to a
    /// copy of the file and attempting to parse the result.
    ///
    /// Returns Ok(()) if the modified code parses successfully.
    /// Returns Err with details if the modified code has syntax errors.
    pub fn validate_edits_syntax(
        &self,
        file_path: &str,
        source: &str,
        edits: &[TextEdit],
    ) -> AppResult<()> {
        let language =
            Language::from_extension(Path::new(file_path).extension()).ok_or_else(|| {
                AppError::InvalidParameter(format!("Unsupported file type: {}", file_path))
            })?;

        // Convert our TextEdit to the editor's TextEdit
        let vfs_edits: Vec<VfsTextEdit> = edits
            .iter()
            .map(|edit| {
                // Calculate byte offsets from line/column
                let start_offset = self.line_column_to_offset(source, edit.range.start());
                let end_offset = self.line_column_to_offset(source, edit.range.end());
                VfsTextEdit {
                    range: (start_offset, end_offset),
                    new_text: edit.new_text.clone(),
                }
            })
            .collect();

        // Apply the edits to a copy of the file
        let modified_content = self
            .editor
            .apply(file_path, source, &vfs_edits)
            .map_err(|e| AppError::AnalysisError(format!("Failed to apply edits: {}", e)))?;

        // Parse the result to validate syntax. The boolean is consumed
        // (CGH-241): `Ok(false)` refuses the change, and a parser `Err`
        // propagates as its own failure — neither becomes success.
        let cleanly = self
            .parser
            .parses_cleanly(language, &modified_content)
            .map_err(|e| {
                AppError::AnalysisError(format!("Syntax validation failed: parser error: {}", e))
            })?;
        if !cleanly {
            return Err(AppError::AnalysisError(
                "Syntax validation failed: the refactored code does not parse cleanly".to_string(),
            ));
        }

        // CGH-241 r2: clean parsing is not enough. Tree-sitter lexes
        // a keyword placed at a definition name back as `identifier`
        // and reports no error (`def lambda():` parses clean), so the
        // edited-in word itself must not be a keyword token of the
        // file's grammar — the parser decides, per language.
        for edit in edits {
            let keyword = self
                .parser
                .is_keyword(language, &edit.new_text)
                .map_err(|e| {
                    AppError::AnalysisError(format!(
                        "Syntax validation failed: parser error: {}",
                        e
                    ))
                })?;
            if keyword {
                return Err(AppError::AnalysisError(format!(
                    "Syntax validation failed: '{}' is a keyword in {} and cannot be used as an identifier",
                    edit.new_text,
                    language.name()
                )));
            }
        }

        // CGH-241 r3: clean parsing plus the anonymous-keyword gate
        // still miss reserved words whose grammar kind is a NAMED
        // token (`self`/`mut`/`Self`, `None`, `true`, `void`/`int`
        // as `primitive_type`). Probed with the real parsers: at a
        // definition site tree-sitter lexes even those back as
        // `identifier`, so the renamed site's kind alone cannot
        // distinguish them there — but at sites where the kind does
        // change it must not, and the word's own reservation is a
        // grammar question. So: re-parse the edited content and
        // require the node now occupying each edited range to be
        // the same identifier kind the old name occupied there,
        // with the new text in it; and require the new word not to
        // be a reserved token of the grammar (the parser decides).
        // Any other outcome refuses the rename here, in the one
        // gate every announcing route (handler, twin, goals)
        // passes through via `generate_rename_edits`.
        let original_ranges: Vec<(usize, usize)> = edits
            .iter()
            .map(|edit| {
                (
                    self.line_column_to_offset(source, edit.range.start()) as usize,
                    self.line_column_to_offset(source, edit.range.end()) as usize,
                )
            })
            .collect();
        for (index, edit) in edits.iter().enumerate() {
            let (orig_start, orig_end) = original_ranges[index];
            // The editor applies ranges in the original coordinates
            // (descending), so an edit's position in the modified
            // content shifts by the net length change of every edit
            // that started before it.
            let shift: i64 = original_ranges
                .iter()
                .zip(edits.iter())
                .filter(|((start, _), _)| *start < orig_start)
                .map(|((start, end), other)| other.new_text.len() as i64 - (end - start) as i64)
                .sum();
            let new_start = (orig_start as i64 + shift).try_into().unwrap_or(usize::MAX);
            let new_end = new_start.saturating_add(edit.new_text.len());
            let text_ok = modified_content.get(new_start..new_end) == Some(edit.new_text.as_str());
            let original_kind = self
                .parser
                .node_kind_at(language, source, orig_start, orig_end)
                .map_err(|e| {
                    AppError::AnalysisError(format!(
                        "Syntax validation failed: parser error: {}",
                        e
                    ))
                })?;
            let edited_kind = self
                .parser
                .node_kind_at(language, &modified_content, new_start, new_end)
                .map_err(|e| {
                    AppError::AnalysisError(format!(
                        "Syntax validation failed: parser error: {}",
                        e
                    ))
                })?;
            let reserved = self
                .parser
                .is_reserved_word(language, &edit.new_text)
                .map_err(|e| {
                    AppError::AnalysisError(format!(
                        "Syntax validation failed: parser error: {}",
                        e
                    ))
                })?;
            if !text_ok || reserved || original_kind.is_none() || edited_kind != original_kind {
                return Err(AppError::InvalidParameter(format!(
                    "invalid new name '{}': it is not a valid identifier in this position in {}",
                    edit.new_text,
                    language.name()
                )));
            }
        }

        Ok(())
    }

    /// Converts a Location (line, column) to a byte offset in the source
    fn line_column_to_offset(&self, source: &str, location: &Location) -> u32 {
        let mut offset = 0u32;
        for (i, line) in source.lines().enumerate() {
            if i as u32 == location.line() {
                return offset + location.column().min(line.len() as u32);
            }
            offset += line.len() as u32 + 1; // +1 for newline
        }
        offset
    }

    /// Validates syntax of a file directly (used by validate_syntax handler)
    pub fn validate_file_syntax(&self, file_path: &str) -> AppResult<bool> {
        let source = std::fs::read_to_string(file_path).map_err(|e| {
            AppError::InvalidParameter(format!("Failed to read {}: {}", file_path, e))
        })?;

        let language =
            Language::from_extension(Path::new(file_path).extension()).ok_or_else(|| {
                AppError::InvalidParameter(format!("Unsupported file type: {}", file_path))
            })?;

        match self.parser.parses_cleanly(language, &source) {
            Ok(clean) => Ok(clean),
            Err(_) => Ok(false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::TempDir;

    /// La base de los tests: el grafo del dueño sobre el fixture.
    fn test_basis(dir: &TempDir) -> RefactorBasis {
        let service = crate::application::services::analysis_service::AnalysisService::new();
        let loaded = crate::application::graph_snapshot::load_or_build_graph(
            &service,
            dir.path(),
            None,
            None,
            false,
        )
        .unwrap();
        RefactorBasis {
            graph: loaded.graph,
            coverage: loaded.coverage,
            workspace_root: dir.path().to_path_buf(),
        }
    }

    /// P0-B regression guard: rename_symbol infers project_dir from
    /// `Path::new(&file_path).parent()`, and `build_minimal_graph` walks
    /// that directory recursively via `walkdir`. If a test puts the source
    /// file directly under `/tmp` (e.g. via `NamedTempFile`), the walk
    /// recursively traverses the entire `/tmp` tree, which is slow and
    /// noisy in a test environment. This test isolates the fixture under
    /// a `TempDir` whose only contents are the project file, so the walk
    /// stays bounded.
    #[test]
    fn test_rename_symbol_generates_preview() {
        let dir = TempDir::with_suffix("rename_symbol_test").unwrap();
        let project_dir = dir.path();
        let file_path = project_dir.join("sample.py");
        {
            let mut file = std::fs::File::create(&file_path).unwrap();
            writeln!(file, "def foo():").unwrap();
            writeln!(file, "    foo()").unwrap();
            writeln!(file, "    bar()").unwrap();
        }

        let service = RefactorService::new();
        let command = RenameSymbolCommand::new("foo", "baz", file_path.to_str().unwrap());

        let result = service.rename_symbol(command, &test_basis(&dir));
        assert!(result.is_ok(), "Rename should succeed: {:?}", result.err());

        let preview = result.unwrap();
        assert_eq!(
            preview.change_count, 2,
            "Should find 2 occurrences of 'foo'"
        );
        assert!(preview.description.contains("foo"));
        assert!(preview.description.contains("baz"));
    }

    /// Regression guard for P0-B: the rename_symbol fixture must not
    /// depend on unrelated contents of `/tmp`. We assert that the
    /// TempDir contains exactly the file we wrote, so any future
    /// regression that lets `build_minimal_graph` walk outside
    /// `file.parent()` would surface as additional walk-time work,
    /// but the fixture itself stays hermetic.
    #[test]
    fn test_rename_symbol_fixture_is_isolated() {
        let dir = TempDir::with_suffix("rename_symbol_isolated").unwrap();
        let project_dir = dir.path();
        let file_path = project_dir.join("sample.py");
        {
            let mut file = std::fs::File::create(&file_path).unwrap();
            writeln!(file, "def hello():").unwrap();
            writeln!(file, "    pass").unwrap();
        }
        // The directory must contain exactly one file: sample.py.
        let mut entries: Vec<_> = std::fs::read_dir(project_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        entries.sort();
        assert_eq!(
            entries.len(),
            1,
            "TempDir fixture should contain exactly one file, found: {:?}",
            entries
        );
        assert_eq!(entries[0], std::ffi::OsStr::new("sample.py"));
    }

    #[test]
    fn test_rename_symbol_not_found() {
        let dir = TempDir::with_suffix("rename_symbol_not_found").unwrap();
        let project_dir = dir.path();
        let file_path = project_dir.join("sample.py");
        {
            let mut file = std::fs::File::create(&file_path).unwrap();
            writeln!(file, "def hello():").unwrap();
            writeln!(file, "    pass").unwrap();
        }

        let service = RefactorService::new();
        let command = RenameSymbolCommand::new("nonexistent", "bar", file_path.to_str().unwrap());

        let result = service.rename_symbol(command, &test_basis(&dir));
        assert!(
            result.is_err(),
            "Rename should fail for non-existent symbol"
        );
    }

    #[test]
    fn rename_with_uses_in_other_files_is_refused() {
        let dir = TempDir::with_suffix("rename_other_files").unwrap();
        let file_path = dir.path().join("sample.py");
        std::fs::write(&file_path, "def foo():\n    pass\n").unwrap();
        std::fs::write(dir.path().join("other.py"), "foo()\n").unwrap();

        let err = RefactorService::new()
            .rename_symbol(
                RenameSymbolCommand::new("foo", "baz", file_path.to_str().unwrap()),
                &test_basis(&dir),
            )
            .unwrap_err();
        assert!(err.to_string().contains("other.py"), "{err}");
    }

    #[test]
    fn kotlin_rename_counts_the_simple_identifier_uses() {
        let dir = TempDir::with_suffix("rename_kotlin").unwrap();
        let file_path = dir.path().join("Sample.kt");
        std::fs::write(&file_path, "fun foo() {}\nfun main() { foo() }\n").unwrap();

        let preview = RefactorService::new()
            .rename_symbol(
                RenameSymbolCommand::new("foo", "baz", file_path.to_str().unwrap()),
                &test_basis(&dir),
            )
            .unwrap();
        assert_eq!(preview.change_count, 2);
    }

    #[test]
    fn test_generate_rename_edits() {
        let dir = TempDir::with_suffix("generate_rename_edits").unwrap();
        let project_dir = dir.path();
        let file_path = project_dir.join("sample.py");
        {
            let mut file = std::fs::File::create(&file_path).unwrap();
            writeln!(file, "def foo():").unwrap();
            writeln!(file, "    foo()").unwrap();
            writeln!(file, "    foo()").unwrap();
        }

        let service = RefactorService::new();
        let edits = service
            .generate_rename_edits(file_path.to_str().unwrap(), "foo", "bar")
            .unwrap();

        assert_eq!(edits.len(), 3, "Should generate 3 edits");
    }

    #[test]
    fn generate_rename_edits_invalid_new_name_is_distinct_error() {
        let dir = TempDir::with_suffix("generate_invalid_name").unwrap();
        let file_path = dir.path().join("sample.py");
        std::fs::write(&file_path, "def foo():\n    foo()\n").unwrap();
        let err = RefactorService::new()
            .generate_rename_edits(file_path.to_str().unwrap(), "foo", "not valid")
            .unwrap_err();
        assert!(
            matches!(err, AppError::InvalidParameter(_)),
            "invalid name must be InvalidParameter, got: {err:?}"
        );
        let msg = err.to_string();
        assert!(msg.contains("invalid new name"), "{msg}");
        assert!(msg.contains("not valid"), "{msg}");
        assert!(msg.contains("not an admissible identifier"), "{msg}");
        assert!(
            !msg.contains("Syntax validation failed"),
            "invalid-name error must be distinct from syntax error: {msg}"
        );
    }

    #[test]
    fn rename_symbol_invalid_new_name_is_distinct_error() {
        let dir = TempDir::with_suffix("rename_invalid_name").unwrap();
        let file_path = dir.path().join("sample.py");
        std::fs::write(&file_path, "def foo():\n    pass\n").unwrap();
        let err = RefactorService::new()
            .rename_symbol(
                RenameSymbolCommand::new("foo", "not valid", file_path.to_str().unwrap()),
                &test_basis(&dir),
            )
            .unwrap_err();
        assert!(
            matches!(err, AppError::InvalidParameter(_)),
            "invalid name must be InvalidParameter, got: {err:?}"
        );
        assert!(err.to_string().contains("invalid new name"), "{err}");
    }

    #[test]
    fn generate_rename_edits_syntax_breaking_name_is_rejected() {
        // `lambda` is lexically an identifier, so it passes the
        // invalid-name gate; substituted at the call site the real
        // parser answers `Ok(false)` (probed: a bare `def lambda()`
        // parses clean in tree-sitter-python, `lambda()` does not).
        let dir = TempDir::with_suffix("generate_syntax_break").unwrap();
        let file_path = dir.path().join("sample.py");
        std::fs::write(&file_path, "def foo():\n    foo()\n").unwrap();
        let err = RefactorService::new()
            .generate_rename_edits(file_path.to_str().unwrap(), "foo", "lambda")
            .unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("Syntax validation failed"), "{msg}");
        assert!(msg.contains("does not parse cleanly"), "{msg}");
        assert!(
            !msg.contains("invalid new name"),
            "syntax error must be distinct from invalid-name: {msg}"
        );
    }

    #[test]
    fn validate_edits_syntax_rejects_edits_that_do_not_parse_cleanly() {
        let dir = TempDir::with_suffix("validate_syntax_false").unwrap();
        let file_path = dir.path().join("sample.py");
        let source = "def foo():\n    pass\n\nfoo()\n";
        std::fs::write(&file_path, source).unwrap();
        let edits = vec![TextEdit::new(
            SourceRange::new(
                Location::new(file_path.to_str().unwrap(), 3, 0),
                Location::new(file_path.to_str().unwrap(), 3, 3),
            ),
            "lambda".to_string(),
        )];
        let err = RefactorService::new()
            .validate_edits_syntax(file_path.to_str().unwrap(), source, &edits)
            .unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("Syntax validation failed"), "{msg}");
        assert!(msg.contains("does not parse cleanly"), "{msg}");
    }

    /// CGH-241 r2 (probe with the real parser): tree-sitter lexes a
    /// keyword used as a definition name back as `identifier` and
    /// reports no error, so `parses_cleanly` alone published these
    /// renames as valid. Renaming a definition with no call sites to
    /// a keyword of its own language must be refused as a keyword.
    #[test]
    fn generate_rename_edits_definition_only_keyword_is_rejected() {
        let cases: Vec<(&str, &str, &str)> = vec![
            ("sample.py", "def foo():\n    pass\n", "lambda"),
            ("sample.py", "def foo():\n    pass\n", "class"),
            ("sample.py", "def foo():\n    pass\n", "return"),
            ("sample.rs", "fn foo() {}\n", "match"),
            ("sample.rs", "fn foo() {}\n", "fn"),
            ("sample.js", "function foo() {}\n", "class"),
            ("sample.go", "package p\nfunc foo() {}\n", "func"),
        ];
        for (file_name, source, new_name) in cases {
            let dir = TempDir::with_suffix("generate_keyword").unwrap();
            let file_path = dir.path().join(file_name);
            std::fs::write(&file_path, source).unwrap();
            let err = RefactorService::new()
                .generate_rename_edits(file_path.to_str().unwrap(), "foo", new_name)
                .unwrap_err();
            let msg = err.to_string();
            assert!(
                msg.contains("keyword") && msg.contains(new_name),
                "{file_name} foo->{new_name} must be refused as a keyword: {msg}"
            );
        }
    }

    /// CGH-241 r3 (reviewer probe, real service): reserved words
    /// whose grammar kind is a NAMED token (`self`/`mut`/`Self` in
    /// Rust, `None` in Python, `void`/`int` in Java/C) slip past
    /// `is_keyword`, which only sees anonymous kinds, and past
    /// `parses_cleanly`. At the renamed site they are no longer an
    /// identifier at all, so the rename must be refused with the
    /// position error — distinct from the syntax and anonymous
    /// keyword errors — and never publish edits.
    #[test]
    fn generate_rename_edits_named_token_reserved_word_is_rejected() {
        let cases: Vec<(&str, &str, &str)> = vec![
            ("sample.rs", "fn foo() {}\n", "self"),
            ("sample.rs", "fn foo() {}\n", "mut"),
            ("sample.rs", "fn foo() {}\n", "Self"),
            ("sample.py", "def foo():\n    pass\n", "None"),
            ("Sample.java", "class A { void foo() {} }\n", "void"),
            ("sample.c", "void foo() {}\n", "int"),
        ];
        for (file_name, source, new_name) in cases {
            let dir = TempDir::with_suffix("generate_named_token").unwrap();
            let file_path = dir.path().join(file_name);
            std::fs::write(&file_path, source).unwrap();
            let err = RefactorService::new()
                .generate_rename_edits(file_path.to_str().unwrap(), "foo", new_name)
                .unwrap_err();
            assert!(
                matches!(err, AppError::InvalidParameter(_)),
                "{file_name} foo->{new_name} must be InvalidParameter, got: {err:?}"
            );
            let msg = err.to_string();
            assert!(
                msg.contains("not a valid identifier in this position") && msg.contains(new_name),
                "{file_name} foo->{new_name} must be refused by position: {msg}"
            );
            assert!(
                !msg.contains("Syntax validation failed") && !msg.contains("is a keyword"),
                "{file_name} foo->{new_name} error must be distinct: {msg}"
            );
        }
    }

    /// CGH-241 r2: a word that is a keyword in one language may be a
    /// plain identifier in another (`lambda` in Rust, `match` in
    /// JavaScript); the per-language gate must keep those renames.
    #[test]
    fn generate_rename_edits_keyword_of_another_language_is_kept() {
        let cases: Vec<(&str, &str, &str)> = vec![
            ("sample.rs", "fn foo() {}\n", "lambda"),
            ("sample.js", "function foo() {}\n", "match"),
            ("sample.py", "def foo():\n    pass\n", "fn"),
        ];
        for (file_name, source, new_name) in cases {
            let dir = TempDir::with_suffix("generate_other_kw").unwrap();
            let file_path = dir.path().join(file_name);
            std::fs::write(&file_path, source).unwrap();
            let edits = RefactorService::new()
                .generate_rename_edits(file_path.to_str().unwrap(), "foo", new_name)
                .unwrap_or_else(|e| panic!("{file_name} foo->{new_name} must stay legal: {e}"));
            assert_eq!(edits.len(), 1, "{file_name} foo->{new_name}: {edits:?}");
        }
    }

    #[test]
    fn generate_rename_edits_identity_produces_no_edits() {
        let dir = TempDir::with_suffix("generate_identity").unwrap();
        let file_path = dir.path().join("sample.py");
        std::fs::write(&file_path, "def foo():\n    foo()\n    foo()\n").unwrap();
        let edits = RefactorService::new()
            .generate_rename_edits(file_path.to_str().unwrap(), "foo", "foo")
            .unwrap();
        assert!(
            edits.is_empty(),
            "identity rename must produce no effective edits: {edits:?}"
        );
    }
}
