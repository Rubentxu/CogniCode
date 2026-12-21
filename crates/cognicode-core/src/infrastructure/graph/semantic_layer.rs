//! The semantic layer: what a language's own reader makes of a file.
//!
//! Some languages have a reader that understands their domain: HCL has
//! Terraform blocks, YAML has Ansible plays. That reader is the authority
//! for those languages, and it is the only one that can name a declaration
//! the way the tools that ask about those declarations do.
//!
//! Two paths build a graph — the per-file cache and the product's own
//! builder — and they used to disagree about which reader they consulted.
//! One of them asked the tree-sitter parser directly and answered with
//! generic names, so the same repository produced two different graphs and
//! the product asked about names the graph had never heard of. This module
//! is the single place that asks the domain reader, so both paths answer
//! the same thing.
//!
//! And the answer says what happened. A reader that ran, a reader that does
//! not apply to this file, and a reader that fell over are three different
//! facts, and a consumer that cannot tell them apart reads a failure as a
//! file that declares nothing. The outcome is what tells them apart.
//!
//! It is also where a file is read whole: the graph builders, and the
//! reparse of a file that changed, read a file through `read_file_facts`.
//! Two readers of the same bytes that did not agree would publish two
//! graphs, so there is one.

use std::collections::HashMap;
use std::path::Path;

use crate::application::ingest::types::{FileFacts, FileRelation, SemanticOutcome, TargetRef};
use crate::domain::aggregates::GraphNode;
use crate::domain::aggregates::call_graph::{CallGraph, SymbolId};
use crate::domain::aggregates::symbol::Symbol;
use crate::domain::findings::digest::sha256_raw;
use crate::domain::services::ExtractionContext;
use crate::domain::traits::ParseError;
use crate::domain::value_objects::{
    Declaration, DependencyType, EdgeWeight, Location, NodeKind, PendingClass, PendingReference,
    SymbolKind,
};
use crate::infrastructure::graph::per_file_graph::content_hash_64;
use crate::infrastructure::ingest::extractor::{HandlerOutcome, extract_file_with_outcome};
use crate::infrastructure::parser::Language;
use crate::infrastructure::parser::TreeSitterParser;
use crate::infrastructure::parser::language_config::LanguageConfig;
use crate::infrastructure::parser::supertype::{SupertypeSource, declaration_named};

/// What the domain reader makes of one file.
///
/// The reader of the language is the authority for that language, and this
/// is where it is asked. The answer carries what happened: the reader
/// declared something, the reader does not apply to this file, or the reader
/// fell over and the cause says why.
///
/// The last case is the one that used to be lost. A reader that fell over
/// left a file without declarations behind, which is what a file that
/// declares nothing also leaves behind, and the consumer fell back to the
/// generic reader as if the file had simply said nothing. Now the failure
/// is told apart from the absence, and the consumer can say it.
pub fn semantic_facts(language: Language, source: &str, file_path: &str) -> SemanticOutcome {
    semantic_facts_of(LanguageConfig::for_language(language), source, file_path)
}

/// What the given reader makes of one file.
///
/// The reader is a parameter because a reader is what decides what a file
/// means, and a caller that holds one —the registry, or a test that needs a
/// reader that fails— must be able to hand it over.
pub fn semantic_facts_of(
    config: &LanguageConfig,
    source: &str,
    file_path: &str,
) -> SemanticOutcome {
    // A language without a reader of its own is answered by the generic
    // reader, and asking the tree before answering costs a parse that
    // nobody reads.
    if config.semantic_handler.is_none() {
        return SemanticOutcome::NotApplicable;
    }
    let (extracted, outcome) = extract_file_with_outcome(
        config,
        Path::new(file_path),
        source,
        &format!("{:016x}", content_hash_64(source.as_bytes())),
    );
    match outcome {
        // The language has no reader of its own: the generic reader is the
        // one that answers, and this file is not a fact about it.
        HandlerOutcome::Absent => return SemanticOutcome::NotApplicable,
        // The reader fell over. The file is not read, and the reason why is
        // the reader's own.
        HandlerOutcome::Failed(cause) => return SemanticOutcome::Failed(cause),
        HandlerOutcome::Ran => {}
    }
    // The reading itself did not come through: the tree was never built, or
    // the reader said the file is broken. Either way the file was not read,
    // and that is not the same as a file with nothing to declare.
    if let Some(cause) = extracted.error.as_deref() {
        return SemanticOutcome::Failed(cause.to_string());
    }

    // The reader's own identifier for a declaration and the identifier the
    // graph gives a symbol are different grammars, so the edges are
    // resolved through this map and not by comparing strings.
    let mut by_reader_id: HashMap<String, SymbolId> = HashMap::new();
    let mut symbols: Vec<Symbol> = Vec::new();

    for node in &extracted.nodes {
        // The graph carries what the file declares. A symbol of
        // programming is carried as a symbol; a declaration is carried as
        // a declaration, because that is what it is and the tools that
        // ask about infrastructure ask the graph, not the file. A node
        // kind that is neither has nowhere to go, and no place is
        // invented for it.
        let kind = match &node.kind {
            NodeKind::Symbol(kind) => *kind,
            NodeKind::Declaration => SymbolKind::Declaration,
            _ => continue,
        };
        // The node of the file itself is not a declaration. The readers
        // identify it by the source path, and the generic path does not
        // emit it as a symbol either: letting it in would give a
        // repository of infrastructure code one symbol more than any
        // other repository, and would let a file share a name with a
        // symbol in the index.
        if node.id.as_str() == file_path {
            continue;
        }
        let reader_id = node.id.as_str().to_string();
        // The generic reader emits the same declaration twice, once as
        // the block and once as the key that holds it. The reader's
        // identifier is the same in both, so the second one is dropped.
        if by_reader_id.contains_key(&reader_id) {
            continue;
        }
        // The declaration knows where it is: the reader put it there, and
        // the graph is where the tools that ask about it look.
        let mut symbol = Symbol::new(&node.label, kind, location_of(node, file_path));
        // The identity of a declaration is the one its reader gave it.
        // The graph identifies a symbol by its qualified name, and the one
        // that builds it is the generic one — file and symbol. Letting the
        // declaration pass for a generic one made the product ask for the
        // name its reader had given, and the graph answer that it had
        // never heard of it.
        symbol.set_fqn_override(&reader_id);
        // What the reader declared travels with the symbol. The reader is
        // the one that knows whether this block is a resource, a variable
        // or a play, and the graph is the only place from where the tools
        // that ask about the declaration can learn it.
        if let Some(declaration) = declaration_of(node) {
            symbol = symbol.with_declaration(declaration);
        }
        by_reader_id.insert(reader_id.clone(), SymbolId::new(&reader_id));
        symbols.push(symbol);
    }

    // A reader that exists but interpreted nothing says nothing. The
    // generic reader takes over in that case, and the file keeps its
    // symbols.
    if symbols.is_empty() {
        return SemanticOutcome::NotApplicable;
    }

    let mut identified: Vec<FileRelation> = Vec::new();
    let mut pending: Vec<PendingReference> = Vec::new();
    for edge in &extracted.edges {
        let Some(kind) = edge
            .kind
            .strip_prefix("dependency.")
            .and_then(|k| k.parse::<DependencyType>().ok())
        else {
            continue;
        };
        match &edge.target_ref {
            TargetRef::Resolved(target) => {
                let (Some(from), Some(to)) = (
                    by_reader_id.get(edge.source.as_str()),
                    by_reader_id.get(target.as_str()),
                ) else {
                    continue;
                };
                // The class the reader gave the edge travels with the
                // relation: the graph publishes it, and this is the last
                // place that still holds the reader's answer.
                identified.push(FileRelation {
                    caller: from.clone(),
                    callee: to.clone(),
                    weight: EdgeWeight::new(
                        kind,
                        ExtractionContext::from_provenance(edge.provenance, edge.confidence),
                    ),
                });
            }
            TargetRef::Unresolved(target) => {
                // A reference that names a declaration of the project is a
                // hole when it cannot be tied to one. A call is not: what
                // the code calls may live outside the project — a function
                // of another crate, a module of Ansible — and the graph
                // says nothing about the world outside it.
                //
                // The pending a call can leave behind is the one the
                // project declares and cannot tie to one of its
                // declarations, and this path cannot tell those two
                // apart: its reader names a callee it did not resolve, and
                // it has no index of the project to ask whether that name
                // is declared somewhere else. The generic path can tell —
                // it resolves the call against the project-wide index and
                // publishes the refusals that are holes — and the rule
                // that decides which refusals are worth reporting is the
                // domain's, so both routes apply the same one.
                //
                // What this path drops is a loss it does not measure: the
                // calls its reader could not resolve are neither published
                // as gaps nor counted. Recovering them is its own work,
                // because a lookup that could tell them apart would also
                // PROVE the ones that name a declaration of the project,
                // and those edges are not the edges the graph carries
                // today.
                if kind == DependencyType::Calls {
                    continue;
                }
                // The reference names something this file does not declare.
                // No edge is invented for it — nothing proves its far end —
                // but the reference is a fact about what the file says, and
                // the project may still be able to tie it to a declaration in
                // another file. Dropping it here would leave the consumer
                // with a graph that claims to know everything.
                let Some(source) = by_reader_id.get(edge.source.as_str()) else {
                    continue;
                };
                pending.push(PendingReference {
                    origin_file: file_path.to_string(),
                    origin_line: edge.line,
                    source: source.clone(),
                    target: target.clone(),
                    kind,
                    class: PendingClass::Unresolved,
                });
            }
        }
    }

    SemanticOutcome::Handled(FileFacts {
        symbols,
        identified,
        calls: Vec::new(),
        pending,
    })
}

/// Where the reader says the declaration is.
///
/// The reader counts the lines from one, the way the rest of the product
/// counts them, and the graph counts them from zero. A declaration that
/// carries no position carries the position nobody gave it: zero, which
/// says "nowhere in particular" instead of pointing at the first line of
/// the file.
fn location_of(node: &GraphNode, file_path: &str) -> Location {
    let properties = node.properties.as_object();
    let line = properties
        .and_then(|properties| properties.get("line"))
        .and_then(|value| value.as_str())
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or(0);
    let column = properties
        .and_then(|properties| properties.get("column"))
        .and_then(|value| value.as_str())
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or(0);
    Location::new(file_path, line.saturating_sub(1), column.saturating_sub(1))
}

/// The declaration a reader made, when it made one.
///
/// The reader names the kind of its declaration — and the type it carries,
/// when it carries one — in the properties of the node. A node that names
/// no declaration declares nothing in particular, and no declaration is
/// invented for it.
fn declaration_of(node: &GraphNode) -> Option<Declaration> {
    let properties = node.properties.as_object()?;
    let kind = properties
        .get(Declaration::KIND_PROPERTY)
        .and_then(|value| value.as_str())?;
    match properties
        .get(Declaration::TYPE_PROPERTY)
        .and_then(|value| value.as_str())
    {
        Some(resource_type) => Some(Declaration::with_type(kind, resource_type)),
        None => Some(Declaration::new(kind)),
    }
}

/// The facts of one file, shaped as a graph.
pub fn call_graph_from(facts: &FileFacts) -> CallGraph {
    let mut graph = CallGraph::new();
    for symbol in &facts.symbols {
        graph.add_symbol(symbol.clone());
    }
    for relation in &facts.identified {
        // The reader tied both ends, and both ends are symbols of the
        // file the reader read. The edge keeps the class the reader gave
        // the relation.
        let attached = graph.add_dependency_with_provenance(
            &relation.caller,
            &relation.callee,
            relation.weight.kind,
            relation.weight.context,
        );
        debug_assert!(
            attached.is_ok(),
            "the file graph holds both ends of the relation: {attached:?}"
        );
    }
    graph
}

/// PRF audit H-01 (F2.W9): SHA-256 of the file bytes, used as a
/// cache-invalidation key when (mtime, size) match but bytes may have
/// changed (e.g. editor rewrites without re-save metadata updates).
///
/// Returns a 32-byte digest; collision-resistance is the only property we
/// need (cache lookup, not security). The algorithm is the one of the digest
/// owner, so every content digest in the crate changes together.
pub fn compute_content_hash(source: &str) -> [u8; 32] {
    sha256_raw(source.as_bytes())
}

/// What one file declares, read the way the product reads it.
///
/// A language that has a reader of its own is read by that reader, so the
/// graph names a Terraform block or an Ansible task the way the tools that
/// ask about them do. Every other language is read the generic way, and a
/// file the generic reader cannot parse is an error the caller turns into a
/// skipped file.
///
/// A reader of its own that falls over is not a file that declares nothing:
/// the file was not read, and the caller turns that into a skipped file
/// with the reader's own reason.
pub fn read_file_facts(
    language: Language,
    source: &str,
    file_path: &str,
) -> Result<FileFacts, ParseError> {
    let config = LanguageConfig::for_language(language);
    read_file_facts_with(config, source, file_path)
}

/// What one file declares, read by the reader it is handed.
///
/// The reader is a parameter because the reader is what decides what the
/// file means, and a caller that holds one must be able to hand it over.
pub fn read_file_facts_with(
    config: &LanguageConfig,
    source: &str,
    file_path: &str,
) -> Result<FileFacts, ParseError> {
    match semantic_facts_of(config, source, file_path) {
        SemanticOutcome::Handled(facts) => return Ok(facts),
        // The reader does not apply to this file: the generic reader
        // answers it.
        SemanticOutcome::NotApplicable => {}
        // The reader fell over. The file was not read, and the reason why
        // is the reader's own: the caller turns this into a skipped file
        // with that reason, not into a file with nothing in it.
        SemanticOutcome::Failed(cause) => {
            return Err(ParseError::InvalidSource(format!("{file_path}: {cause}")));
        }
    }
    // The tree is parsed once and read twice: the symbols and the calls
    // come out of the very tree the soundness check looks at.
    let (parser, tree, symbols) = generic_parse(config, source, file_path)?;
    let calls = parser.find_call_sites_in_tree(&tree, source, file_path)?;
    // The parents the declarations of the file name. The walker of the
    // language owns what a parent is; the relations are what the file
    // states about its own declarations.
    let (identified, pending) =
        supertype_relations(config, &parser, &tree, source, file_path, &symbols);
    Ok(FileFacts {
        symbols,
        identified,
        calls,
        pending,
    })
}

/// What one file declares, without what it calls.
///
/// The declarations are the ones [`read_file_facts_with`] publishes —
/// the language's own reader when it has one, the generic reader
/// otherwise, and a file whose tree has error nodes is not read at
/// all — but nothing else is read out of the file: no call sites, no
/// relations, and nothing that needs the rest of the project. A
/// consumer that only has to answer "where is this declared?" pays
/// for the declarations and never for a graph.
pub fn read_file_declarations_with(
    config: &LanguageConfig,
    source: &str,
    file_path: &str,
) -> Result<Vec<Symbol>, ParseError> {
    match semantic_facts_of(config, source, file_path) {
        SemanticOutcome::Handled(facts) => Ok(facts.symbols),
        SemanticOutcome::NotApplicable => Ok(generic_parse(config, source, file_path)?.2),
        SemanticOutcome::Failed(cause) => {
            Err(ParseError::InvalidSource(format!("{file_path}: {cause}")))
        }
    }
}

/// What one file declares, without what it calls.
///
/// See [`read_file_declarations_with`]: the reader is the one the
/// product reads the file with, so the names, spellings, identities
/// and positions this answers with are the graph's, not a second
/// reader's.
pub fn read_file_declarations(
    language: Language,
    source: &str,
    file_path: &str,
) -> Result<Vec<Symbol>, ParseError> {
    let config = LanguageConfig::for_language(language);
    read_file_declarations_with(config, source, file_path)
}

/// The generic reader's parse of one file: the tree, sound or refused,
/// and the declarations it holds.
///
/// A tree with error nodes is a file the reader did not understand.
/// Publishing what a broken tree happens to hold would be a partial
/// answer dressed as a whole one, so the file is reported as not read
/// — the same thing the per-file route does with it. A grammar that
/// cannot be loaded is the same kind of fact: an error, never a
/// substitute grammar.
fn generic_parse(
    config: &LanguageConfig,
    source: &str,
    file_path: &str,
) -> Result<(TreeSitterParser, tree_sitter::Tree, Vec<Symbol>), ParseError> {
    let parser = TreeSitterParser::with_cache(config.language)?;
    let tree = parser.parse_tree(source)?;
    if TreeSitterParser::has_error_nodes(&tree) {
        return Err(ParseError::InvalidSource(format!(
            "Syntax errors in {file_path}"
        )));
    }
    let symbols = parser.find_all_symbols_in_tree(&tree, source, file_path)?;
    Ok((parser, tree, symbols))
}

/// The parents the declarations of a file name, as the relations they are.
///
/// A parent the file declares is a relation whose two ends are known; a
/// parent the file does not declare is a reference the project may still
/// be able to tie to a declaration in another file. A relation whose owner
/// the file does not declare —Rust's `impl Trait for Type` when the type
/// lives in another file— has no declaration to hang on, and it is not
/// published: a relation with no declaration is not a relation.
fn supertype_relations(
    config: &LanguageConfig,
    parser: &TreeSitterParser,
    tree: &tree_sitter::Tree,
    source: &str,
    file_path: &str,
    symbols: &[Symbol],
) -> (Vec<FileRelation>, Vec<PendingReference>) {
    let Some(walker) = config.type_ref_walker else {
        return (Vec::new(), Vec::new());
    };
    let folds_case = config.language.folds_case();
    let mut identified = Vec::new();
    let mut pending = Vec::new();
    for site in parser.find_supertype_sites_in_tree(tree, source, file_path, walker) {
        // The declaration that owns the relation: the node the walker
        // read, or the type it named — Rust's `impl Trait for Type`
        // names the trait in a block that declares nothing, so the
        // relation belongs to the type.
        let source = match &site.source {
            SupertypeSource::Declaration(id) => id.clone(),
            SupertypeSource::Named(owner) => match declaration_named(symbols, owner, folds_case) {
                Some(id) => id,
                None => continue,
            },
        };
        match declaration_named(symbols, &site.parent, folds_case) {
            Some(parent) => identified.push(FileRelation {
                caller: source,
                callee: parent,
                // A parent the file names is a relation read out of the
                // code.
                weight: EdgeWeight::direct(DependencyType::Inherits),
            }),
            None => pending.push(PendingReference {
                origin_file: file_path.to_string(),
                origin_line: Some(site.line),
                source,
                target: site.parent,
                kind: DependencyType::Inherits,
                class: PendingClass::Unresolved,
            }),
        }
    }
    (identified, pending)
}

#[cfg(test)]
mod reader_failure_tests {
    //! A reader of a language that falls over leaves the file unread.
    //!
    //! The consumer does not fall back to the generic reader: a file whose
    //! reader fell over was not read, and saying so is what keeps the hole
    //! visible in the coverage instead of publishing half a file.

    use super::read_file_facts_with;
    use crate::application::ingest::types::ExtractionResult;
    use crate::domain::traits::ParseError;
    use crate::domain::value_objects::Language;
    use crate::infrastructure::parser::language_config::HCL_CONFIG;
    use crate::infrastructure::parser::language_config::LanguageConfig;

    /// A reader that cannot read.
    fn a_reader_that_falls_over(
        _source_path: &str,
        _source_hash: &str,
        _source: &str,
        _tree: &tree_sitter::Tree,
        _result: &ExtractionResult,
    ) -> ExtractionResult {
        panic!("this reader cannot read what it was handed");
    }

    /// A reader that falls over is an error with its cause, not a file with
    /// nothing in it.
    #[test]
    fn a_reader_that_falls_over_is_an_error_with_its_cause() {
        let config = LanguageConfig {
            language: Language::Hcl,
            ts_language: HCL_CONFIG.ts_language,
            type_ref_walker: HCL_CONFIG.type_ref_walker,
            semantic_handler: Some(a_reader_that_falls_over),
        };

        match read_file_facts_with(&config, "resource \"a\" \"b\" {}\n", "main.tf") {
            Err(ParseError::InvalidSource(cause)) => assert!(
                cause.contains("this reader cannot read what it was handed"),
                "the error carries the reason the reader gave: {cause}"
            ),
            Err(other) => panic!("the failure is reported as a cause: {other:?}"),
            Ok(facts) => panic!(
                "a file whose reader fell over was read as {} symbols",
                facts.symbols.len()
            ),
        }
    }
}
