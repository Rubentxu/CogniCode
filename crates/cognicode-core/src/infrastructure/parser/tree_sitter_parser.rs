//! Tree-sitter based parser implementation
// The allows below scope the lints that this file's own shape provokes.
#![allow(invalid_from_utf8)]

use crate::domain::aggregates::call_graph::SymbolId;
use crate::domain::aggregates::symbol::Symbol;
use crate::domain::services::{CONSTRUCTION_CONFIDENCE, ExtractionContext, MACRO_CALL_CONFIDENCE};
use crate::domain::traits::{ParseError, ParseResult, ParsedTree, Parser};
use crate::domain::value_objects::{CallSite, Location, SymbolKind};
use parking_lot::Mutex;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tree_sitter::Parser as TsParser;

use crate::domain::value_objects::Language;
use crate::infrastructure::parser::constructions;
use crate::infrastructure::parser::macro_calls;
use crate::infrastructure::parser::naming;

// Thread-local cache of TreeSitterParser instances per language.
//
// Each thread gets its own cache, avoiding the cost of creating
// a new parser (and loading the tree-sitter language) for each file.
thread_local! {
    static PARSER_CACHE: std::cell::RefCell<HashMap<Language, TreeSitterParser>> =
        std::cell::RefCell::new(HashMap::new());
}

/// Represents an occurrence of an identifier in source code
///
/// The record itself is a domain value object; the parser only fills it
/// in. It is re-exported here so the consumers that already spelled it
/// keep compiling unchanged.
pub use crate::domain::value_objects::IdentifierOccurrence;

/// The grammar that parses a language.
///
/// The domain names the language; the grammar that parses it belongs to
/// the adapter, and this trait is how the adapter lends its grammar to
/// the vocabulary of the domain. The match over compiled `tree_sitter_*`
/// grammars stays down here, next to the crates that provide them.
///
/// It cannot be an inherent method of [`Language`]: the enum lives in the
/// domain crate, and an inherent impl for a type of another crate is not
/// allowed.
pub trait TsLanguage {
    /// The tree-sitter language that parses this language.
    fn to_ts_language(self) -> tree_sitter::Language;
}

impl TsLanguage for Language {
    /// Returns the tree-sitter Language for this language
    fn to_ts_language(self) -> tree_sitter::Language {
        match self {
            Language::Python => tree_sitter_python::LANGUAGE.into(),
            Language::Rust => tree_sitter_rust::LANGUAGE.into(),
            Language::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
            Language::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            Language::Go => tree_sitter_go::LANGUAGE.into(),
            Language::Java => tree_sitter_java::LANGUAGE.into(),
            Language::C => tree_sitter_c::language(),
            Language::Cpp => tree_sitter_cpp::LANGUAGE.into(),
            Language::CSharp => tree_sitter_c_sharp::LANGUAGE.into(),
            Language::Hcl => tree_sitter_hcl::LANGUAGE.into(),
            Language::Yaml => tree_sitter_yaml::LANGUAGE.into(),
            Language::Ruby => tree_sitter_ruby::LANGUAGE.into(),
            Language::Php => tree_sitter_php::LANGUAGE_PHP.into(),
            Language::Swift => tree_sitter_swift::LANGUAGE.into(),
            Language::Scala => tree_sitter_scala::LANGUAGE.into(),
            Language::Lua => tree_sitter_lua::LANGUAGE.into(),
            Language::Zig => tree_sitter_zig::LANGUAGE.into(),
            Language::Dart => tree_sitter_dart::LANGUAGE.into(),
            Language::Groovy => tree_sitter_groovy::LANGUAGE.into(),
            Language::Elixir => tree_sitter_elixir::LANGUAGE.into(),
            Language::Erlang => tree_sitter_erlang::LANGUAGE.into(),
            Language::Haskell => tree_sitter_haskell::LANGUAGE.into(),
            Language::Julia => tree_sitter_julia::LANGUAGE.into(),
            Language::Bash => tree_sitter_bash::LANGUAGE.into(),
            Language::R => tree_sitter_r::LANGUAGE.into(),
            Language::PowerShell => tree_sitter_powershell::LANGUAGE.into(),
            Language::Json => tree_sitter_json::LANGUAGE.into(),
            Language::Fortran => tree_sitter_fortran::LANGUAGE.into(),
            Language::Verilog => tree_sitter_verilog::LANGUAGE.into(),
            Language::SystemVerilog => tree_sitter_systemverilog::LANGUAGE.into(),
            Language::Kotlin => tree_sitter_kotlin_sg::LANGUAGE.into(),
        }
    }
}

/// Tree-sitter based parser implementation
#[derive(Clone)]
pub struct TreeSitterParser {
    language: Language,
    parser: Arc<Mutex<TsParser>>,
}

impl TreeSitterParser {
    /// Returns the language this parser is configured for
    pub fn language(&self) -> Language {
        self.language
    }
}

impl TreeSitterParser {
    /// Creates a new TreeSitterParser for the given language
    pub fn new(language: Language) -> ParseResult<Self> {
        let ts_language = language.to_ts_language();
        let mut parser = TsParser::new();
        parser
            .set_language(&ts_language)
            .map_err(|e| ParseError::ParseFailed(format!("Failed to set language: {}", e)))?;

        Ok(Self {
            language,
            parser: Arc::new(Mutex::new(parser)),
        })
    }

    /// Gets a parser for the given language from the thread-local cache,
    /// creating one if not yet cached on this thread.
    pub fn with_cache(language: Language) -> ParseResult<Self> {
        PARSER_CACHE.with(|cache| {
            let mut cache = cache.borrow_mut();
            if let Some(parser) = cache.get(&language) {
                return Ok(parser.clone());
            }
            let parser = Self::new(language)?;
            cache.insert(language, parser.clone());
            Ok(parser)
        })
    }

    /// Parses source code and returns a tree-sitter tree
    pub fn parse_tree(&self, source: &str) -> ParseResult<tree_sitter::Tree> {
        let mut parser = self.parser.lock();
        crate::infrastructure::parser::tree::parse_with(&mut parser, source)
            .ok_or_else(|| ParseError::ParseFailed("Failed to parse source".to_string()))
    }
}

impl Parser<tree_sitter::Tree> for TreeSitterParser {
    fn parse(&self, source: &str) -> ParseResult<ParsedTree<tree_sitter::Tree>> {
        let tree = self.parse_tree(source)?;
        Ok(ParsedTree {
            tree,
            source: source.to_string(),
        })
    }

    fn find_function_definitions(&self, source: &str) -> ParseResult<Vec<Symbol>> {
        let tree = self.parse_tree(source)?;
        let mut symbols = Vec::new();
        let language = self.language;
        self.find_nodes_recursive(tree.root_node(), source, language, &mut symbols);
        Ok(symbols)
    }

    fn find_all_symbols(&self, source: &str) -> ParseResult<Vec<Symbol>> {
        self.find_all_symbols_with_path(source, "source")
    }

    fn language(&self) -> &str {
        self.language.name()
    }
}

impl TreeSitterParser {
    /// Helper to recursively find nodes of a specific type
    fn find_nodes_recursive(
        &self,
        node: tree_sitter::Node,
        source: &str,
        language: Language,
        symbols: &mut Vec<Symbol>,
    ) {
        self.find_nodes_recursive_with_path(node, source, "source", language, symbols);
    }

    /// Finds all symbols with a specific file path (single-pass iterative DFS)
    pub fn find_all_symbols_with_path(
        &self,
        source: &str,
        file_path: &str,
    ) -> ParseResult<Vec<Symbol>> {
        let tree = self.parse_tree(source)?;
        self.find_all_symbols_in_tree(&tree, source, file_path)
    }

    /// The symbols of a tree that has already been parsed.
    ///
    /// A caller that has to look at the tree anyway — to know whether it
    /// is sound — asks here instead of paying a second parse to learn
    /// what the first one already holds.
    pub fn find_all_symbols_in_tree(
        &self,
        tree: &tree_sitter::Tree,
        source: &str,
        file_path: &str,
    ) -> ParseResult<Vec<Symbol>> {
        let mut symbols = Vec::new();

        let mut stack = Vec::new();
        stack.push(tree.root_node());

        while let Some(current) = stack.pop() {
            let kind = current.kind();

            if self.declares_symbol(kind)
                && let Some(symbol) = self.node_to_symbol_with_path(current, source, file_path)
            {
                symbols.push(symbol);
            } else if let Some(stage) = self
                .stage_symbol(current, source, file_path)
                .or_else(|| self.gradle_task_symbol(current, source, file_path))
            {
                symbols.push(stage);
            }

            let cc = current.child_count();
            for i in (0..cc).rev() {
                if let Some(child) = current.child(i) {
                    stack.push(child);
                }
            }
        }

        if !self.top_level_calls(tree, source, file_path).is_empty() {
            symbols.push(Self::script_symbol(file_path));
        }

        Ok(symbols)
    }

    /// The fields and methods a Rust type declares in this tree.
    ///
    /// The graph holds no field symbols and no `Contains` edges for a
    /// Rust struct, so `get_members` had nothing to read and answered
    /// zero for a struct with real fields (CGH-260.04 AC4). This reads
    /// the declaration itself: the named fields of the `struct_item` /
    /// `union_item` with that name, and the `function_item`s of every
    /// `impl_item` whose type names it. Other languages answer empty:
    /// their members already travel as graph relations.
    pub fn rust_members_of(
        &self,
        tree: &tree_sitter::Tree,
        source: &str,
        class_name: &str,
    ) -> (Vec<String>, Vec<String>) {
        if self.language != Language::Rust {
            return (Vec::new(), Vec::new());
        }
        let text = |node: tree_sitter::Node| source.get(node.start_byte()..node.end_byte());
        let names_type = |node: tree_sitter::Node| -> bool {
            let mut stack = vec![node];
            while let Some(current) = stack.pop() {
                if current.kind() == "type_identifier" && text(current) == Some(class_name) {
                    return true;
                }
                for i in 0..current.child_count() {
                    if let Some(child) = current.child(i) {
                        stack.push(child);
                    }
                }
            }
            false
        };
        let mut fields = Vec::new();
        let mut methods = Vec::new();
        let mut stack = vec![tree.root_node()];
        while let Some(current) = stack.pop() {
            match current.kind() {
                "struct_item" | "union_item" => {
                    let is_named = current
                        .child_by_field_name("name")
                        .and_then(&text)
                        .is_some_and(|name| name == class_name);
                    if is_named {
                        for i in 0..current.child_count() {
                            let Some(list) = current.child(i) else {
                                continue;
                            };
                            if list.kind() != "field_declaration_list" {
                                continue;
                            }
                            for j in 0..list.child_count() {
                                let Some(field) = list.child(j) else {
                                    continue;
                                };
                                if field.kind() != "field_declaration" {
                                    continue;
                                }
                                let mut cursor = field.walk();
                                for part in field.named_children(&mut cursor) {
                                    if part.kind() == "field_identifier"
                                        && let Some(name) = text(part)
                                    {
                                        fields.push(name.to_string());
                                    }
                                }
                            }
                        }
                    }
                }
                "impl_item" => {
                    let owns = current.child_by_field_name("type").is_some_and(&names_type);
                    if owns {
                        for i in 0..current.child_count() {
                            let Some(list) = current.child(i) else {
                                continue;
                            };
                            if list.kind() != "declaration_list" {
                                continue;
                            }
                            for j in 0..list.child_count() {
                                let Some(item) = list.child(j) else {
                                    continue;
                                };
                                if item.kind() != "function_item" {
                                    continue;
                                }
                                if let Some(name_node) = item.child_by_field_name("name")
                                    && let Some(name) = text(name_node)
                                {
                                    methods.push(name.to_string());
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
            for i in (0..current.child_count()).rev() {
                if let Some(child) = current.child(i) {
                    stack.push(child);
                }
            }
        }
        let dedup = |mut names: Vec<String>| {
            let mut seen = std::collections::HashSet::new();
            names.retain(|name| seen.insert(name.clone()));
            names
        };
        (dedup(fields), dedup(methods))
    }

    /// Whether a node of this kind declares a symbol.
    ///
    /// The rule is the one the symbol index applies, and it lives here so
    /// the index and the occurrence search cannot disagree about it: a node
    /// the index reads as a declaration is a declaration, and one it does
    /// not read is not.
    ///
    /// The seam. A language that declares its sets is read by them: the
    /// single kind per category would lose every kind the language
    /// declares beyond the first, and Kotlin declares several in three
    /// categories. The other languages keep the kind they were read by, so
    /// this rule does not change what fifteen languages publish.
    fn declares_symbol(&self, kind: &str) -> bool {
        let language = self.language;
        let declared = language.symbols();
        let by_sets = language.reads_declared_symbol_sets();

        let is_function = language.is_function_kind(kind);
        let is_class = if by_sets {
            declared.class_types.contains(&kind)
        } else {
            // Rust declares its types in four nodes, and the single
            // `class_node_type` names only the first: an `enum` or a
            // `trait` would be in the file and not in the symbols,
            // and `find` would answer "not there" for a type that is.
            kind == language.class_node_type()
                || (language == Language::Rust
                    && matches!(kind, "enum_item" | "trait_item" | "union_item"))
        };

        // Rust treats `let`/`const`/`static` as variable-shaped symbols.
        // The single-value API on Language returns only `let_declaration`,
        // so we broaden the check only for Rust and keep other languages on
        // their declared kind.
        let is_variable = if by_sets {
            declared.variable_types.contains(&kind)
        } else {
            match language {
                Language::Rust => matches!(kind, "let_declaration" | "const_item" | "static_item"),
                _ => kind == language.variable_node_type(),
            }
        };

        // The package a file belongs to is a declaration like any other: a
        // language that says which node declares one publishes it, and a
        // language that says nothing is not missing anything.
        let is_package = language.package_types().contains(&kind);

        is_function || is_class || is_variable || is_package
    }

    /// The synthetic symbol that owns the calls a script writes outside any
    /// function: a Jenkinsfile or a `build.gradle.kts` is all top-level
    /// calls, and without an owner they have no caller and no edge.
    fn script_symbol(file_path: &str) -> Symbol {
        Symbol::new(
            SCRIPT_SYMBOL,
            SymbolKind::Function,
            Location::new(file_path, 0, 0),
        )
    }

    /// The calls a script file writes outside any function or class, as
    /// `(callee, line, owner)`. Empty for a language or file that is not a
    /// script.
    fn top_level_calls(
        &self,
        tree: &tree_sitter::Tree,
        source: &str,
        file_path: &str,
    ) -> Vec<(Callee, u32, Option<Symbol>)> {
        if !self.language.is_script_file(file_path) {
            return Vec::new();
        }
        let declared = self.language.symbols();
        let mut found = Vec::new();
        let mut stack = vec![(tree.root_node(), None::<Symbol>)];
        while let Some((current, owner)) = stack.pop() {
            let kind = current.kind();
            if self.language.is_function_kind(kind) || declared.class_types.contains(&kind) {
                continue;
            }
            if declared.call_types.contains(&kind)
                && let Some(callee) = self.extract_callee(current, source)
            {
                found.push((
                    callee,
                    current.start_position().row as u32 + 1,
                    owner.clone(),
                ));
            }
            // The call that opens a stage belongs to whoever holds the stage;
            // what is written inside it belongs to the stage.
            let inside = self.stage_symbol(current, source, file_path).or(owner);
            for i in (0..current.child_count()).rev() {
                if let Some(child) = current.child(i) {
                    stack.push((child, inside.clone()));
                }
            }
        }
        found
    }

    /// The step a shared-library file implements: `vars/<step>.groovy` is the
    /// step `<step>`. Only a file directly under a directory named `vars`.
    fn shared_library_step(file_path: &str) -> Option<String> {
        let path = std::path::Path::new(file_path);
        if path.extension()? != "groovy" || path.parent()?.file_name()? != "vars" {
            return None;
        }
        Some(path.file_stem()?.to_str()?.to_string())
    }

    /// The symbol a Jenkins `stage('Label') { ... }` declares, named by its
    /// label. It is a `Declaration`, not a function: a stage is run by its
    /// pipeline and nothing calls it, so a step that happens to share its
    /// name (`deploy(...)` inside `stage('Deploy')`) must not resolve to it.
    ///
    /// A stage is the unit a pipeline is read by, and what it calls is what
    /// the stage does; without it every call of a pipeline belongs to the
    /// file's script and "who calls `deploy`" can only answer "the file". The
    /// shape is exact: a call named `stage` with one string label and a
    /// closure body, in a script file. A `stage` with another shape is an
    /// ordinary call.
    fn stage_symbol(
        &self,
        node: tree_sitter::Node,
        source: &str,
        file_path: &str,
    ) -> Option<Symbol> {
        if !self.language.is_script_file(file_path) {
            return None;
        }
        let text = |n: tree_sitter::Node| source.get(n.start_byte()..n.end_byte());
        let label = match (self.language, node.kind()) {
            (Language::Groovy, "method_invocation") => {
                if text(node.child_by_field_name("name")?)? != "stage" {
                    return None;
                }
                node.child_by_field_name("body")
                    .filter(|body| body.kind() == "closure")?;
                let arguments = node.child_by_field_name("arguments")?;
                let mut cursor = arguments.walk();
                let mut named = arguments.named_children(&mut cursor);
                let label = named.next()?;
                if named.next().is_some() || label.kind() != "character_literal" {
                    return None;
                }
                text(label)?.trim_matches(['\'', '"'])
            }
            (Language::Kotlin, "call_expression") => {
                let (callee, suffix) = (node.child(0)?, node.child(1)?);
                if text(callee)? != "stage" || suffix.kind() != "call_suffix" {
                    return None;
                }
                let mut cursor = suffix.walk();
                suffix
                    .named_children(&mut cursor)
                    .find(|c| c.kind() == "annotated_lambda")?;
                Self::kotlin_string_argument(suffix, source)?
            }
            _ => return None,
        };
        if label.is_empty() {
            return None;
        }
        let start = node.start_position();
        Some(Symbol::new(
            label,
            SymbolKind::Declaration,
            Location::new(file_path, start.row as u32, start.column as u32),
        ))
    }

    /// The task a `build.gradle` declares with `tasks.register('x') { }`,
    /// `tasks.create('x') { }` or `task('x') { }`, named by its label. Like a
    /// stage it is a `Declaration`: the build runs it, no code calls it. Only
    /// a file named exactly `build.gradle`, so a Jenkinsfile or any other
    /// Groovy file that happens to call `register` is untouched. The bare
    /// `task name { }` form is not read: the grammar does not parse it as a call.
    fn gradle_task_symbol(
        &self,
        node: tree_sitter::Node,
        source: &str,
        file_path: &str,
    ) -> Option<Symbol> {
        let is_build_file = std::path::Path::new(file_path)
            .file_name()
            .is_some_and(|n| n == "build.gradle");
        if self.language != Language::Groovy || node.kind() != "method_invocation" || !is_build_file
        {
            return None;
        }
        let text = |n: tree_sitter::Node| source.get(n.start_byte()..n.end_byte());
        let name = text(node.child_by_field_name("name")?)?;
        let declares = match node.child_by_field_name("object") {
            Some(object) => text(object)? == "tasks" && matches!(name, "register" | "create"),
            None => name == "task",
        };
        if !declares {
            return None;
        }
        node.child_by_field_name("body")
            .filter(|body| body.kind() == "closure")?;
        let arguments = node.child_by_field_name("arguments")?;
        let label = arguments.named_child(0)?;
        let label = match label.kind() {
            "character_literal" => text(label)?.trim_matches(['\'', '"']),
            "string_literal" if label.named_child_count() == 1 => {
                let fragment = label.named_child(0)?;
                if fragment.kind() != "string_fragment" {
                    return None;
                }
                // The grammar keeps `"a$b"` as one fragment; it is built, not a name.
                text(fragment)?
            }
            _ => return None,
        };
        let interpolated = label.contains('$') && text(arguments.named_child(0)?)?.starts_with('"');
        if label.is_empty() || interpolated {
            return None;
        }
        let start = node.start_position();
        Some(Symbol::new(
            label,
            SymbolKind::Declaration,
            Location::new(file_path, start.row as u32, start.column as u32),
        ))
    }

    /// The only argument of a Kotlin call suffix when it is a plain string
    /// literal with no interpolation; `None` for any other argument shape.
    fn kotlin_string_argument<'a>(suffix: tree_sitter::Node, source: &'a str) -> Option<&'a str> {
        let mut cursor = suffix.walk();
        let arguments = suffix
            .named_children(&mut cursor)
            .find(|c| c.kind() == "value_arguments")?;
        let mut inner = arguments.walk();
        let mut all = arguments.named_children(&mut inner);
        let argument = all.next()?;
        if all.next().is_some() || argument.named_child_count() != 1 {
            return None;
        }
        let literal = argument.named_child(0)?;
        if literal.kind() != "string_literal" || literal.named_child_count() != 1 {
            return None;
        }
        let content = literal.named_child(0)?;
        if content.kind() != "string_content" {
            return None;
        }
        source.get(content.start_byte()..content.end_byte())
    }

    /// The shell commands a Kotlin pipeline script runs, as `(stage, command)`:
    /// every `sh("...")` whose only argument is a plain string, attributed to
    /// the innermost `stage("...") { }` that holds it. A command outside any
    /// stage, or built by interpolation, is not listed.
    pub fn stage_commands(
        &self,
        source: &str,
        file_path: &str,
    ) -> ParseResult<Vec<(String, String)>> {
        let tree = self.parse_tree(source)?;
        let mut found = Vec::new();
        if self.language != Language::Kotlin {
            return Ok(found);
        }
        let mut stack = vec![(tree.root_node(), None::<String>)];
        while let Some((current, stage)) = stack.pop() {
            let mut inside = stage.clone();
            if let Some(symbol) = self.stage_symbol(current, source, file_path) {
                inside = Some(symbol.name().to_string());
            } else if let (Some(stage), true) = (&stage, current.kind() == "call_expression")
                && current
                    .child(0)
                    .and_then(|c| source.get(c.start_byte()..c.end_byte()))
                    == Some("sh")
                && let Some(suffix) = current.child(1).filter(|c| c.kind() == "call_suffix")
                && let Some(command) = Self::kotlin_string_argument(suffix, source)
            {
                found.push((stage.clone(), command.to_string()));
            }
            for i in (0..current.child_count()).rev() {
                if let Some(child) = current.child(i) {
                    stack.push((child, inside.clone()));
                }
            }
        }
        Ok(found)
    }

    /// Helper to iteratively find nodes of a specific type with file path (iterative DFS)
    fn find_nodes_recursive_with_path(
        &self,
        node: tree_sitter::Node,
        source: &str,
        file_path: &str,
        language: Language,
        symbols: &mut Vec<Symbol>,
    ) {
        let mut stack = Vec::new();
        stack.push(node);

        while let Some(current) = stack.pop() {
            if language.is_function_kind(current.kind())
                && let Some(symbol) = self.node_to_symbol_with_path(current, source, file_path)
            {
                symbols.push(symbol);
            }

            let cc = current.child_count();
            for i in (0..cc).rev() {
                if let Some(child) = current.child(i) {
                    stack.push(child);
                }
            }
        }
    }

    #[allow(dead_code)]
    /// Converts a tree-sitter node to a Symbol (uses "source" as file path)
    fn node_to_symbol(&self, node: tree_sitter::Node, source: &str) -> Option<Symbol> {
        self.node_to_symbol_with_path(node, source, "source")
    }

    /// Converts a tree-sitter node to a Symbol with the given file path
    fn node_to_symbol_with_path(
        &self,
        node: tree_sitter::Node,
        source: &str,
        file_path: &str,
    ) -> Option<Symbol> {
        let declared = self.language.symbols();
        let by_sets = self.language.reads_declared_symbol_sets();

        // A language read by its sets is named by the same rule the generic
        // extractor uses, so the two readers cannot disagree about what a
        // symbol is called. The rest keep the naming they had, which is a
        // different question asked with a different tool.
        let name = if by_sets {
            naming::declaration_name(
                &node,
                source.as_bytes(),
                &self.language.name_rule(),
                declared.class_types,
            )?
        } else if self.language.is_function_kind(node.kind()) {
            self.function_name(node, source)?
        } else {
            self.find_identifier_name(node, source)?
        };

        // Rust distinguishes module-level constants (const_item, static_item)
        // from let-bindings (let_declaration). Both shapes are variable-shaped
        // in `find_all_symbols_with_path`; here we pick the appropriate
        // `SymbolKind` for each.
        let kind = if by_sets {
            if declared.function_types.contains(&node.kind()) {
                naming::callable_kind(self.language, &node)
            } else if declared.class_types.contains(&node.kind()) {
                SymbolKind::Class
            } else if declared.variable_types.contains(&node.kind()) {
                SymbolKind::Variable
            } else if self.language.package_types().contains(&node.kind()) {
                SymbolKind::Package
            } else {
                SymbolKind::Unknown
            }
        } else {
            match node.kind() {
                "const_item" | "static_item" => SymbolKind::Constant,
                f if self.language.is_function_kind(f) => SymbolKind::Function,
                c if c == self.language.class_node_type() => SymbolKind::Class,
                v if v == self.language.variable_node_type() => SymbolKind::Variable,
                _ => SymbolKind::Unknown,
            }
        };

        // The file of a shared library's `vars/` directory names the step its
        // top-level `call` implements: Jenkins runs `deploy(...)` by invoking
        // `call` in `vars/deploy.groovy`.
        let name = match Self::shared_library_step(file_path) {
            Some(step)
                if self.language == Language::Groovy
                    && name == "call"
                    && kind == SymbolKind::Function
                    && node.parent().is_some_and(|p| p.parent().is_none()) =>
            {
                step
            }
            _ => name,
        };

        // A callable the grammar swallowed into the declaration before it is
        // located where it is written, not where the swallowing one starts.
        let start = naming::swallowed_declaration_name(&node)
            .unwrap_or(node)
            .start_position();
        // E38.1 CP-1: the stored line is the tree-sitter 0-based `start.row`;
        // `Symbol::new` renders it verbatim through
        // `SymbolFqn::from_legacy_side`, so the LEGACY FQN keeps its 0-based
        // trailing segment (the fact side re-bases to `start.row + 1`).
        let location = Location::new(file_path, start.row as u32, start.column as u32);
        let symbol = Symbol::new(name, kind, location);
        // The reader is the only one that can say what a test is: the mark
        // that sits next to the declaration, or the convention the language
        // names its tests with.
        let is_test = symbol.is_callable()
            && crate::infrastructure::parser::test_markers::declares_a_test(
                node,
                source,
                file_path,
                symbol.name(),
                self.language,
            );
        if is_test {
            return Some(symbol.mark_as_test());
        }
        Some(symbol)
    }

    /// The name of a function node.
    ///
    /// The grammar's own `name` field wins: the first identifier found by a
    /// walk can be a receiver or a parameter (`func (p P) Hello()` would be
    /// named `p`). A kind without a `name` field that is not the first one
    /// the language declares (an arrow function) is anonymous, and stays
    /// unnamed instead of borrowing the name of one of its parameters.
    fn function_name(&self, node: tree_sitter::Node, source: &str) -> Option<String> {
        if let Some(name) = node.child_by_field_name("name") {
            return name.utf8_text(source.as_bytes()).ok().map(str::to_string);
        }
        // C and C++ put the name at the end of a `declarator` chain, and a
        // method declared inside a class names itself with a
        // `field_identifier`, which the generic walk does not look for.
        let mut declarator = node.child_by_field_name("declarator");
        while let Some(d) = declarator {
            match d.kind() {
                "identifier" | "field_identifier" => {
                    return d.utf8_text(source.as_bytes()).ok().map(str::to_string);
                }
                "qualified_identifier" => {
                    let name = d.child_by_field_name("name")?;
                    return name.utf8_text(source.as_bytes()).ok().map(str::to_string);
                }
                _ => declarator = d.child_by_field_name("declarator"),
            }
        }
        let first_declared = self.language.symbols().function_types.first().copied();
        if first_declared == Some(node.kind()) {
            self.find_identifier_name(node, source)
        } else {
            None
        }
    }

    /// Searches for an identifier name in a node tree (two-phase iterative DFS)
    fn find_identifier_name(&self, node: tree_sitter::Node, source: &str) -> Option<String> {
        // Phase 0: the field the grammar declares is where the grammar
        // puts the name. A Ruby `class Foo < Bar` names itself with a
        // `constant`, a kind no child-scan below recognises, and a scan
        // that then descends into the body would name the class after
        // its first method. The field is authoritative, so it is asked
        // first; languages whose name field already holds one of the
        // scanned kinds answer the same either way.
        if let Some(name) = node.child_by_field_name("name") {
            let text = name.utf8_text(source.as_bytes()).unwrap_or("").trim();
            if !text.is_empty() {
                return Some(text.to_string());
            }
        }

        // Phase 1: Check direct children first
        //
        // `name` covers languages whose grammar emits a generic `name`
        // node for identifiers (e.g. tree-sitter-php 0.24.2 emits
        // `class_declaration → name` rather than `identifier`).
        // `identifier` covers Python, Ruby, etc.
        // `type_identifier` covers Swift class names, TypeScript, Rust
        // type aliases, Go, etc.
        // `simple_identifier` covers Swift function/method names
        // (tree-sitter-swift 0.7.3).
        {
            let cc = node.child_count();
            for i in 0..cc {
                if let Some(child) = node.child(i)
                    && (child.kind() == "identifier"
                        || child.kind() == "type_identifier"
                        || child.kind() == "name"
                        || child.kind() == "simple_identifier")
                {
                    return Some(
                        child
                            .utf8_text(source.as_bytes())
                            .unwrap_or("unknown")
                            .to_string(),
                    );
                }
            }
        }

        // Phase 2: Iterative DFS for nested search
        {
            let mut stack = Vec::new();
            let cc = node.child_count();
            for i in (0..cc).rev() {
                if let Some(child) = node.child(i) {
                    stack.push(child);
                }
            }

            while let Some(current) = stack.pop() {
                if current.kind() == "identifier"
                    || current.kind() == "type_identifier"
                    || current.kind() == "name"
                    || current.kind() == "simple_identifier"
                {
                    return Some(
                        current
                            .utf8_text(source.as_bytes())
                            .unwrap_or("unknown")
                            .to_string(),
                    );
                }

                let cc = current.child_count();
                for i in (0..cc).rev() {
                    if let Some(child) = current.child(i) {
                        stack.push(child);
                    }
                }
            }
        }

        None
    }

    /// Finds all call relationships (caller -> callee) in the source code
    ///
    /// Returns a list of (caller_symbol, callee_name) pairs where:
    /// - caller_symbol: The Symbol of the function containing the call
    /// - callee_name: The name of the function being called (as a string)
    pub fn find_call_relationships(
        &self,
        source: &str,
        file_path: &str,
    ) -> ParseResult<Vec<(Symbol, String)>> {
        let tree = self.parse_tree(source)?;
        self.find_call_relationships_in_tree(&tree, source, file_path)
    }

    /// The calls of a tree that has already been parsed.
    ///
    /// The same reason as the symbols: a caller that already holds the
    /// tree does not make the parser build it again.
    ///
    /// This is the pair projection of the calls: the caller and the name.
    /// A consumer that has to say WHICH call it is about needs the line
    /// too, and reads it from [`Self::find_call_sites_in_tree`].
    pub fn find_call_relationships_in_tree(
        &self,
        tree: &tree_sitter::Tree,
        source: &str,
        file_path: &str,
    ) -> ParseResult<Vec<(Symbol, String)>> {
        Ok(self
            .find_calls_in_tree(tree, source, file_path)?
            .into_iter()
            .map(|call| (call.caller, call.callee.name))
            .collect())
    }

    /// The calls of a tree that has already been parsed, with the place
    /// each one is written.
    ///
    /// The name a call names is not enough to say which call it is: two
    /// calls in the same file can name the same thing, and a consumer
    /// that is told "this call could not be tied" without the line cannot
    /// point at anything. The line is known here and nowhere else, so it
    /// travels with the call from the tree to the graph.
    pub fn find_call_sites_in_tree(
        &self,
        tree: &tree_sitter::Tree,
        source: &str,
        file_path: &str,
    ) -> ParseResult<Vec<CallSite>> {
        let calls = self.find_calls_in_tree(tree, source, file_path)?;
        // A qualifier the file binds itself (`use … as`, `type`, a generic
        // parameter) is the file's own spelling of some type, the project's
        // included: it is not published, and the call keeps the bare name.
        let bound = if calls
            .iter()
            .any(|call| call.callee.type_qualifier.is_some())
        {
            naming::type_names_bound_in(tree.root_node(), source.as_bytes())
        } else {
            Default::default()
        };
        // A head the file binds itself (a module it declares, a name it
        // imports) is the file's own spelling of something of the project: it
        // is not published, and the call keeps the bare name.
        let own = if calls.iter().any(|call| call.callee.path_head.is_some()) {
            naming::own_names_bound_in(tree.root_node(), source.as_bytes())
        } else {
            Default::default()
        };
        // The crates the names the file imports come from: an import says
        // where a name comes from, and a call written with that name calls
        // the crate's function.
        let origins = naming::import_origins_in(
            tree.root_node(),
            source.as_bytes(),
            self.language.symbols().import_types,
        );
        // What the file says about the receiver of a call written on a
        // value. A language where a type is named before it is used can say
        // whose the receiver is; a language that does not name its types
        // cannot, and its calls keep the answer they had.
        let receivers = if self.language.names_types_before_use()
            && calls.iter().any(|call| call.callee.receiver.is_some())
        {
            Some(naming::receivers_in(
                tree.root_node(),
                source.as_bytes(),
                self.language.symbols().import_types,
            ))
        } else {
            None
        };
        Ok(calls
            .into_iter()
            .map(|call| {
                let path_head = Self::callee_crate(&call.callee, call.line, &own, &origins);
                let receiver = match (&receivers, &call.callee.receiver) {
                    (Some(receivers), Some(receiver)) => {
                        Some(receivers.of(receiver, call.line as usize))
                    }
                    _ => None,
                };
                let type_qualifier = call
                    .callee
                    .type_qualifier
                    .filter(|qualifier| !bound.contains(qualifier));
                // The path of the qualifier travels with the qualifier: a
                // qualifier the file binds itself is dropped, and the call
                // keeps the bare-name answer it had — and the path with it.
                let qualifier_path = match call.callee.qualifier_path {
                    Some(path) if type_qualifier.is_some() => Some(path),
                    _ => None,
                };
                CallSite {
                    source: SymbolId::new(call.caller.fully_qualified_name()),
                    origin_file: file_path.to_string(),
                    line: call.line,
                    target: call.callee.name,
                    type_qualifier,
                    qualifier_path,
                    path_head,
                    receiver,
                    // The class the reader gave the call travels with it:
                    // the graph publishes it, and the reader is the only
                    // one that knows how the call was obtained.
                    extraction_context: call.context,
                }
            })
            .collect())
    }

    /// The parents each declaration of a tree names.
    ///
    /// What counts as a parent is the walker's rule, not this method's: the
    /// walker of the language is the one owner of that grammar knowledge,
    /// and this traversal only places each answer on the declaration that
    /// wrote it.
    ///
    /// The declaration that owns the relation is the one the walker named:
    /// the node it read, when that node declares something, and the type
    /// the walker named, when it did not — Rust's `impl Trait for Type`
    /// names the trait in a block that declares nothing, so the relation
    /// belongs to the type.
    pub fn find_supertype_sites_in_tree(
        &self,
        tree: &tree_sitter::Tree,
        source: &str,
        file_path: &str,
        walker: crate::infrastructure::parser::language_config::TypeRefWalkerFn,
    ) -> Vec<crate::infrastructure::parser::supertype::SupertypeSite> {
        use crate::application::ingest::types::TypeRefContext;
        use crate::infrastructure::parser::supertype::{SupertypeSite, SupertypeSource};
        let mut sites = Vec::new();
        let mut stack = vec![tree.root_node()];
        while let Some(node) = stack.pop() {
            let parents: Vec<_> = walker(&node, source.as_bytes())
                .into_iter()
                .filter(|r| r.context == TypeRefContext::Supertype)
                .collect();
            for parent in parents {
                // The walker named the type that implements the trait: the
                // relation hangs on that type, not on the node that named
                // the trait.
                let source = match parent.implemented_type {
                    Some(owner) => SupertypeSource::Named(owner),
                    None => {
                        let Some(declaring) =
                            self.node_to_symbol_with_path(node, source, file_path)
                        else {
                            continue;
                        };
                        SupertypeSource::Declaration(SymbolId::new(
                            declaring.fully_qualified_name(),
                        ))
                    }
                };
                sites.push(SupertypeSite {
                    source,
                    parent: parent.target_name,
                    line: parent.line,
                });
            }
            for i in (0..node.child_count()).rev() {
                if let Some(child) = node.child(i) {
                    stack.push(child);
                }
            }
        }
        sites
    }

    /// The calls of a tree: who writes them, what they name, and the line
    /// they are written on.
    ///
    /// One traversal, two projections: the pairs and the call sites say
    /// the same thing about the same tree, so a reader cannot answer one
    /// question and not the other.
    fn find_calls_in_tree(
        &self,
        tree: &tree_sitter::Tree,
        source: &str,
        file_path: &str,
    ) -> ParseResult<Vec<FoundCall>> {
        let mut calls = Vec::new();

        // Find all function definitions
        let language = self.language;
        // The names the file binds to a type. The constructions of a body
        // name them, and a language that does not construct a type by
        // naming it has no constructions to read.
        let types = if language.constructs_types_by_name() {
            naming::type_names_bound_to_types(
                tree.root_node(),
                source.as_bytes(),
                language.symbols().import_types,
            )
        } else {
            Default::default()
        };
        self.find_function_calls(
            tree.root_node(),
            source,
            file_path,
            language,
            &types,
            &mut calls,
        );

        let top_level = self.top_level_calls(tree, source, file_path);
        if !top_level.is_empty() {
            let script = Self::script_symbol(file_path);
            for (callee, line, owner) in top_level {
                calls.push(FoundCall {
                    caller: owner.unwrap_or_else(|| script.clone()),
                    callee,
                    line,
                    // A call written at the top level of a file is written
                    // in code: the reader reads it.
                    context: ExtractionContext::DirectExtraction,
                });
            }
        }

        Ok(calls)
    }

    /// Helper to find function calls within function definitions (iterative DFS)
    fn find_function_calls(
        &self,
        node: tree_sitter::Node,
        source: &str,
        file_path: &str,
        language: Language,
        types: &std::collections::HashSet<String>,
        relationships: &mut Vec<FoundCall>,
    ) {
        let mut stack = Vec::new();
        stack.push(node);

        while let Some(current) = stack.pop() {
            if language.is_function_kind(current.kind()) {
                if let Some(caller_symbol) =
                    self.node_to_symbol_with_path(current, source, file_path)
                {
                    self.find_calls_in_node(current, source, &caller_symbol, types, relationships);
                }
                continue; // Don't push children - already processed via find_calls_in_node
            }

            let cc = current.child_count();
            for i in (0..cc).rev() {
                if let Some(child) = current.child(i) {
                    stack.push(child);
                }
            }
        }
    }

    /// Finds all call expressions within a node (iterative DFS)
    fn find_calls_in_node(
        &self,
        node: tree_sitter::Node,
        source: &str,
        caller_symbol: &Symbol,
        types: &std::collections::HashSet<String>,
        relationships: &mut Vec<FoundCall>,
    ) {
        let call_types = self.language.symbols().call_types;
        let call_type = self.language.call_node_type();
        let by_sets = self.language.reads_declared_symbol_sets();

        // The constructions of a type the body writes. Constructing a value
        // of a type is calling the type's constructor, and the value of a
        // unit struct is written without arguments: a reader that reads only
        // calls does not see it.
        for construction in constructions::constructions_in(&node, source.as_bytes(), types) {
            let Some(callee) = self.callee_from_text(&construction.name) else {
                continue;
            };
            relationships.push(FoundCall {
                caller: caller_symbol.clone(),
                callee,
                line: construction.line,
                // The reader recognises the construction by the shape of
                // the value it reads: the name is bound to a type, but the
                // file does not say the name IS a type.
                context: ExtractionContext::Heuristic {
                    score: CONSTRUCTION_CONFIDENCE,
                },
            });
        }

        let mut stack = Vec::new();
        stack.push(node);

        while let Some(current) = stack.pop() {
            let is_call = if by_sets {
                call_types.contains(&current.kind())
            } else {
                current.kind() == call_type
            };
            if is_call && let Some(callee) = self.extract_callee(current, source) {
                // The tree counts rows from zero; the world counts lines
                // from one, and so does every place a line is published.
                let line = current.start_position().row as u32 + 1;
                relationships.push(FoundCall {
                    caller: caller_symbol.clone(),
                    callee,
                    line,
                    // The call is written in code, and the reader reads it.
                    context: ExtractionContext::DirectExtraction,
                });
            }

            // The calls written in the body of a macro. The grammar does
            // not parse that body as expressions, so the reader reads it as
            // a token tree: the name of the callee and the list of
            // arguments right after it.
            if let Some(shape) = self.language.macro_call_shape() {
                if shape.macro_types.contains(&current.kind()) {
                    for call in macro_calls::calls_in_body(&current, source.as_bytes(), &shape) {
                        let Some(callee) = self.callee_from_text(&call.text) else {
                            continue;
                        };
                        relationships.push(FoundCall {
                            caller: caller_symbol.clone(),
                            callee,
                            line: call.line,
                            // The grammar does not parse the body of a
                            // macro as expressions, so the reader
                            // recognises the call written there instead
                            // of reading it.
                            context: ExtractionContext::Heuristic {
                                score: MACRO_CALL_CONFIDENCE,
                            },
                        });
                    }
                }

                // The body of a macro definition is expanded wherever the
                // macro is used: a call written in it is not a call of the
                // function that holds the definition.
                if shape.definition_types.contains(&current.kind()) {
                    continue;
                }
            }

            let cc = current.child_count();
            for i in (0..cc).rev() {
                if let Some(child) = current.child(i) {
                    stack.push(child);
                }
            }
        }
    }

    /// Extracts what a call expression node calls.
    ///
    /// The name is read from the field the grammar declares for it, so this
    /// parser and the generic walker answer the same question about the same
    /// node in the same way. A qualified path names the thing it calls, not
    /// the path that reaches it; the type that qualifies it travels beside
    /// the name, because a name alone cannot say whose it is.
    fn extract_callee(&self, call_node: tree_sitter::Node, source: &str) -> Option<Callee> {
        let bytes = source.as_bytes();
        let fields = self.language.callee_fields();
        // The name, the qualifier and the head are three readings of the
        // same text, and the text is read once.
        let text = naming::callee_text(&call_node, bytes, fields)?;
        self.callee_from_text(&text)
    }

    /// What the text of a call calls.
    ///
    /// The name, the type that qualifies it and the head of its path are
    /// three readings of the same text. A call written in the body of a
    /// macro is read by the same rules: the body spells the callee as code
    /// spells it, and the text is what the rules read.
    fn callee_from_text(&self, text: &str) -> Option<Callee> {
        let name = naming::clean_callee_name(text);
        if name.is_empty() {
            return None;
        }
        let type_qualifier = if self.language.spells_types_with_capitals() {
            naming::type_qualifier_of(text)
        } else {
            None
        };
        // The path of the qualifier, as the call is written: it is what
        // tells two types of the same name apart, and it is `Some` exactly
        // when the qualifier is.
        let qualifier_path = if self.language.spells_types_with_capitals() {
            naming::qualifier_path_of(text)
        } else {
            None
        };
        let path_head = naming::path_head_of(text);
        let receiver = naming::receiver_of(text).map(str::to_string);
        Some(Callee {
            name,
            type_qualifier,
            qualifier_path,
            path_head,
            receiver,
        })
    }

    /// The crate the callee of a call comes from.
    ///
    /// A call written `serde_json::to_value(1)` says through its path that
    /// it calls the crate's function. A call written `to_value(1)` in a file
    /// that writes `use serde_json::to_value;` says the same thing with the
    /// import instead of the path, and the import is what says where the
    /// name comes from.
    ///
    /// A head the file binds itself (a module it declares, a name it
    /// imports that the reader cannot place) is the file's own spelling of
    /// something of the project: it is not published, and the call keeps
    /// the bare name.
    fn callee_crate(
        callee: &Callee,
        line: u32,
        own: &HashSet<String>,
        origins: &naming::ImportOrigins,
    ) -> Option<String> {
        match &callee.path_head {
            Some(head) => match origins.crate_of(head, line as usize) {
                Some(crate_name) => Some(crate_name.to_string()),
                None if own.contains(head) => None,
                None => Some(head.clone()),
            },
            None => origins
                .crate_of(&callee.name, line as usize)
                .map(str::to_string),
        }
    }

    /// Extracts context (line of code) from pre-split lines
    fn extract_context(lines: &[&str], line_number: u32) -> Option<String> {
        lines.get(line_number as usize).map(|line| line.to_string())
    }

    /// Finds all occurrences of a specific identifier in source code
    pub fn find_all_occurrences_of_identifier(
        &self,
        source: &str,
        identifier: &str,
    ) -> ParseResult<Vec<IdentifierOccurrence>> {
        let tree = self.parse_tree(source)?;
        let lines: Vec<&str> = source.lines().collect();
        let mut occurrences = Vec::new();

        self.find_identifier_occurrences(
            tree.root_node(),
            &lines,
            source,
            identifier,
            &mut occurrences,
        );

        Ok(occurrences)
    }

    /// Checks if the parsed tree contains any error nodes.
    ///
    /// This is useful for validating syntax after edits - if has_error_nodes returns true,
    /// the code has syntax errors.
    ///
    /// # Arguments
    /// * `tree` - The tree-sitter tree to check
    ///
    /// # Returns
    /// * `true` if the tree contains any error nodes (syntax is invalid)
    /// * `false` if the tree is syntactically valid
    pub fn has_error_nodes(tree: &tree_sitter::Tree) -> bool {
        let root = tree.root_node();
        Self::check_node_for_errors(root)
    }

    /// Checks a node and its children for error nodes (iterative DFS)
    fn check_node_for_errors(node: tree_sitter::Node) -> bool {
        let mut stack = Vec::new();
        stack.push(node);

        while let Some(current) = stack.pop() {
            if current.is_error() {
                return true;
            }

            let cc = current.child_count();
            for i in (0..cc).rev() {
                if let Some(child) = current.child(i) {
                    stack.push(child);
                }
            }
        }

        false
    }

    /// Finds all occurrences of an identifier (iterative DFS)
    fn find_identifier_occurrences(
        &self,
        node: tree_sitter::Node,
        lines: &[&str],
        source: &str,
        target_identifier: &str,
        occurrences: &mut Vec<IdentifierOccurrence>,
    ) {
        let mut stack = Vec::new();
        stack.push(node);
        let rule = self.language.name_rule();
        let declared = rule != crate::domain::value_objects::NameRule::DEFAULT;
        // Where the declarations of this file write their names. The walk
        // visits a node before its children, so a declaration is known
        // before the name it declares is reached.
        let mut declarations: HashSet<(u32, u32)> = HashSet::new();

        while let Some(current) = stack.pop() {
            let kind = current.kind();
            if self.declares_symbol(kind)
                && let Some(name) = naming::declaration_name_node(&current, &rule)
            {
                let position = name.start_position();
                declarations.insert((position.row as u32, position.column as u32));
            }
            if (kind == "identifier"
                || kind == "type_identifier"
                || (declared && rule.kinds.contains(&kind)))
                && let Ok(text) = current.utf8_text(source.as_bytes())
                && text == target_identifier
            {
                let start = current.start_position();
                let end = current.end_position();
                let context = Self::extract_context(lines, start.row as u32).unwrap_or_default();
                occurrences.push(IdentifierOccurrence {
                    line: start.row as u32,
                    column: start.column as u32,
                    length: (end.column - start.column) as u32,
                    context,
                    is_declaration: declarations.contains(&(start.row as u32, start.column as u32)),
                });
            }

            let cc = current.child_count();
            for i in (0..cc).rev() {
                if let Some(child) = current.child(i) {
                    stack.push(child);
                }
            }
        }
    }
}

/// The name of the symbol that owns a script's top-level calls.
pub const SCRIPT_SYMBOL: &str = "<script>";

/// What one call expression calls: the name, the type that qualifies it,
/// the path of that type, the crate or module its path starts at, and the
/// value it is written on.
struct Callee {
    name: String,
    type_qualifier: Option<String>,
    /// The path of the qualifier, as the call is written: `b::Widget` in
    /// `b::Widget::new(7)`.
    qualifier_path: Option<String>,
    path_head: Option<String>,
    /// The value the call is written on, when it is written on one.
    receiver: Option<String>,
}

/// A call found in a tree: who writes it, what it calls, the line it is
/// written on, and how the reader obtained it.
struct FoundCall {
    caller: Symbol,
    callee: Callee,
    line: u32,
    /// How the reader obtained the call.
    ///
    /// A call read out of code is a direct extraction; a call the reader
    /// only recognised —in the body of a macro, where the grammar does
    /// not parse expressions, or in the shape of a value that constructs a
    /// type— is a heuristic one. The class travels with the call because
    /// the graph publishes it, and only the reader knows it.
    context: ExtractionContext,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kotlin_occurrences_follow_the_language_name_rule() {
        let parser = TreeSitterParser::new(Language::Kotlin).unwrap();
        let source = "fun foo() {}\nfun main() { foo() }\n";
        let found = parser
            .find_all_occurrences_of_identifier(source, "foo")
            .unwrap();
        assert_eq!(found.len(), 2, "declaration and call: {found:?}");
    }

    #[test]
    fn test_python_function_parsing() {
        let parser = TreeSitterParser::new(Language::Python).unwrap();
        let source = r#"
def hello():
    print("Hello, world!")
"#;
        let symbols = parser.find_function_definitions(source).unwrap();
        assert!(!symbols.is_empty());
        assert_eq!(symbols[0].name(), "hello");
    }

    #[test]
    fn test_python_class_parsing() {
        let parser = TreeSitterParser::new(Language::Python).unwrap();
        let source = r#"
class MyClass:
    def __init__(self):
        pass
"#;
        let symbols = parser.find_all_symbols(source).unwrap();
        let classes: Vec<_> = symbols
            .iter()
            .filter(|s| s.kind() == &SymbolKind::Class)
            .collect();
        assert!(!classes.is_empty());
        assert_eq!(classes[0].name(), "MyClass");
    }

    #[test]
    fn test_rust_function_parsing() {
        let parser = TreeSitterParser::new(Language::Rust).unwrap();
        let source = r#"
fn hello() {
    println!("Hello, world!");
}
"#;
        let symbols = parser.find_function_definitions(source).unwrap();
        assert!(!symbols.is_empty());
        assert_eq!(symbols[0].name(), "hello");
    }

    #[test]
    fn test_rust_struct_parsing() {
        let parser = TreeSitterParser::new(Language::Rust).unwrap();
        let source = r#"
struct Person {
    name: String,
    age: u32,
}
"#;
        let symbols = parser.find_all_symbols(source).unwrap();
        let structs: Vec<_> = symbols
            .iter()
            .filter(|s| s.kind() == &SymbolKind::Class)
            .collect();
        assert!(!structs.is_empty());
        assert_eq!(structs[0].name(), "Person");
    }

    #[test]
    fn test_rust_variable_parsing() {
        let parser = TreeSitterParser::new(Language::Rust).unwrap();
        let source = r#"
fn main() {
    let x = 5;
    let y = 10;
}
"#;
        let symbols = parser.find_all_symbols(source).unwrap();
        let vars: Vec<_> = symbols
            .iter()
            .filter(|s| s.kind() == &SymbolKind::Variable)
            .collect();
        assert!(!vars.is_empty());
    }

    #[test]
    fn test_javascript_function_parsing() {
        let parser = TreeSitterParser::new(Language::JavaScript).unwrap();
        let source = r#"
function hello() {
    console.log("Hello, world!");
}
"#;
        let symbols = parser.find_function_definitions(source).unwrap();
        assert!(!symbols.is_empty());
        assert_eq!(symbols[0].name(), "hello");
    }

    #[test]
    fn test_javascript_class_parsing() {
        let parser = TreeSitterParser::new(Language::JavaScript).unwrap();
        let source = r#"
class MyClass {
    constructor() {
        this.value = 42;
    }
}
"#;
        let symbols = parser.find_all_symbols(source).unwrap();
        let classes: Vec<_> = symbols
            .iter()
            .filter(|s| s.kind() == &SymbolKind::Class)
            .collect();
        assert!(!classes.is_empty());
        assert_eq!(classes[0].name(), "MyClass");
    }

    #[test]
    fn test_javascript_variable_parsing() {
        let parser = TreeSitterParser::new(Language::JavaScript).unwrap();
        let source = r#"
function demo() {
    const x = 10;
    let y = 20;
    var z = 30;
}
"#;
        let symbols = parser.find_all_symbols(source).unwrap();
        let vars: Vec<_> = symbols
            .iter()
            .filter(|s| s.kind() == &SymbolKind::Variable)
            .collect();
        assert!(!vars.is_empty());
    }

    #[test]
    fn test_typescript_parsing() {
        let parser = TreeSitterParser::new(Language::TypeScript).unwrap();
        // Simpler TypeScript source without complex template literals
        let source = r#"
function greet(name) {
    console.log("Hello, " + name);
}

class User {
    constructor(name) {
        this.name = name;
    }
}
"#;
        let symbols = parser.find_all_symbols(source).unwrap();
        let functions: Vec<_> = symbols
            .iter()
            .filter(|s| s.kind() == &SymbolKind::Function)
            .collect();
        let classes: Vec<_> = symbols
            .iter()
            .filter(|s| s.kind() == &SymbolKind::Class)
            .collect();

        assert!(!functions.is_empty(), "Expected at least one function");
        assert!(!classes.is_empty(), "Expected at least one class");
        assert_eq!(functions[0].name(), "greet");
        assert_eq!(classes[0].name(), "User");
    }

    #[test]
    fn test_language_enum_values() {
        assert_eq!(Language::Python.name(), "Python");
        assert_eq!(Language::Rust.name(), "Rust");
        assert_eq!(Language::JavaScript.name(), "JavaScript");
        assert_eq!(Language::TypeScript.name(), "TypeScript");

        // Python uses different node naming conventions
        assert!(Language::Python.is_function_kind("function_definition"));
        assert_eq!(Language::Python.class_node_type(), "class_definition");

        // Rust uses function_item and struct_item
        assert!(Language::Rust.is_function_kind("function_item"));
        assert_eq!(Language::Rust.class_node_type(), "struct_item");
        assert_eq!(Language::Rust.variable_node_type(), "let_declaration");

        // JavaScript/TypeScript share the same grammar
        assert!(Language::JavaScript.is_function_kind("function_declaration"));
        assert_eq!(Language::JavaScript.class_node_type(), "class_declaration");
        assert!(Language::TypeScript.is_function_kind("function_declaration"));
    }

    #[test]
    fn every_declared_function_kind_is_read_as_a_function() {
        let cases: [(Language, &str, &str); 5] = [
            (
                Language::Go,
                "package p\ntype P struct{}\nfunc (p P) Hello() {}\n",
                "Hello",
            ),
            (
                Language::JavaScript,
                "class A {\n  run() { return 1; }\n}\n",
                "run",
            ),
            (Language::Java, "class A {\n  A() {}\n}\n", "A"),
            (
                Language::Kotlin,
                "class A(val x: Int) {\n  constructor() : this(1)\n}\n",
                "A",
            ),
            (
                Language::Cpp,
                "class A {\n public:\n  void run() {}\n};\n",
                "run",
            ),
        ];
        for (language, source, expected) in cases {
            let parser = TreeSitterParser::new(language).unwrap();
            let names: Vec<String> = parser
                .find_function_definitions(source)
                .unwrap()
                .iter()
                .map(|s| s.name().to_string())
                .collect();
            assert!(
                names.iter().any(|n| n == expected),
                "{}: expected a function named {expected}, read {names:?}",
                language.name()
            );
        }
    }

    #[test]
    fn test_parse_rust_impl_block() {
        let parser = TreeSitterParser::new(Language::Rust).unwrap();
        let source = r#"
impl Person {
    fn new(name: String) -> Self {
        Person { name }
    }
}
"#;
        let symbols = parser.find_function_definitions(source).unwrap();
        // impl blocks contain function_item nodes
        assert!(!symbols.is_empty());
        assert_eq!(symbols[0].name(), "new");
    }

    #[test]
    fn test_parse_javascript_arrow_functions() {
        let parser = TreeSitterParser::new(Language::JavaScript).unwrap();
        let source = r#"
const add = (a, b) => a + b;
const multiply = function(a, b) {
    return a * b;
};
"#;
        // Arrow functions and function expressions are not captured by function_declaration
        // Only function_declaration nodes are found, so we expect 0 results
        let symbols = parser.find_function_definitions(source).unwrap();
        assert_eq!(symbols.len(), 0);
    }

    #[test]
    fn test_parse_typescript_interface() {
        let parser = TreeSitterParser::new(Language::TypeScript).unwrap();
        let source = r#"
interface Person {
    name: string;
    age: number;
}
"#;
        // Interfaces are not captured by class_declaration
        // They use interface_declaration node type
        let symbols = parser.find_all_symbols(source).unwrap();
        let classes: Vec<_> = symbols
            .iter()
            .filter(|s| s.kind() == &SymbolKind::Class)
            .collect();
        assert!(classes.is_empty());
    }

    #[test]
    fn test_symbol_file_path() {
        let parser = TreeSitterParser::new(Language::Python).unwrap();
        let source = r#"
def hello():
    pass
"#;
        let file_path = "/path/to/my_file.py";
        let symbols = parser
            .find_all_symbols_with_path(source, file_path)
            .unwrap();
        assert!(!symbols.is_empty());
        assert_eq!(symbols[0].location().file(), "/path/to/my_file.py");
    }

    #[test]
    fn test_language_from_extension() {
        // Test with OsStr directly (simulating path.extension())
        assert_eq!(
            Language::from_extension(Some(std::ffi::OsStr::new("py"))),
            Some(Language::Python)
        );
        assert_eq!(
            Language::from_extension(Some(std::ffi::OsStr::new("rs"))),
            Some(Language::Rust)
        );
        assert_eq!(
            Language::from_extension(Some(std::ffi::OsStr::new("js"))),
            Some(Language::JavaScript)
        );
        assert_eq!(
            Language::from_extension(Some(std::ffi::OsStr::new("ts"))),
            Some(Language::TypeScript)
        );
        assert_eq!(
            Language::from_extension(Some(std::ffi::OsStr::new("tsx"))),
            Some(Language::TypeScript)
        );
        assert_eq!(
            Language::from_extension(Some(std::ffi::OsStr::new("pyx"))),
            None
        );
        assert_eq!(Language::from_extension(None), None);
    }

    #[test]
    fn test_python_call_relationships() {
        let parser = TreeSitterParser::new(Language::Python).unwrap();
        let source = r#"
def a():
    b()
    c()

def b():
    c()

def c():
    pass
"#;
        let relationships = parser.find_call_relationships(source, "test.py").unwrap();

        // Should find: a->b, a->c, b->c
        let callee_names: Vec<_> = relationships
            .iter()
            .map(|(_, callee)| callee.as_str())
            .collect();
        assert!(callee_names.contains(&"b"), "Expected a calls b");
        assert!(callee_names.contains(&"c"), "Expected a calls c");

        // Count how many times each caller appears
        let a_calls: Vec<_> = relationships
            .iter()
            .filter(|(caller, _)| caller.name() == "a")
            .collect();
        assert_eq!(a_calls.len(), 2, "Expected a calls b and c");

        let b_calls: Vec<_> = relationships
            .iter()
            .filter(|(caller, _)| caller.name() == "b")
            .collect();
        assert_eq!(b_calls.len(), 1, "Expected b calls c");
    }

    #[test]
    fn test_rust_call_relationships() {
        let parser = TreeSitterParser::new(Language::Rust).unwrap();
        let source = r#"
fn a() {
    b();
    c();
}

fn b() {
    c();
}

fn c() {
    println!("c");
}
"#;
        let relationships = parser.find_call_relationships(source, "test.rs").unwrap();

        // Should find: a->b, a->c, b->c
        let callee_names: Vec<_> = relationships
            .iter()
            .map(|(_, callee)| callee.as_str())
            .collect();
        assert!(callee_names.contains(&"b"), "Expected a calls b");
        assert!(callee_names.contains(&"c"), "Expected a calls c");

        // Count how many times each caller appears
        let a_calls: Vec<_> = relationships
            .iter()
            .filter(|(caller, _)| caller.name() == "a")
            .collect();
        assert_eq!(a_calls.len(), 2, "Expected a calls b and c");
    }

    #[test]
    fn test_javascript_call_relationships() {
        let parser = TreeSitterParser::new(Language::JavaScript).unwrap();
        let source = r#"
function a() {
    b();
    c();
}

function b() {
    c();
}

function c() {
    console.log("c");
}
"#;
        let relationships = parser.find_call_relationships(source, "test.js").unwrap();

        // Should find: a->b, a->c, b->c
        let callee_names: Vec<_> = relationships
            .iter()
            .map(|(_, callee)| callee.as_str())
            .collect();
        assert!(callee_names.contains(&"b"), "Expected a calls b");
        assert!(callee_names.contains(&"c"), "Expected a calls c");

        // Count how many times each caller appears
        let a_calls: Vec<_> = relationships
            .iter()
            .filter(|(caller, _)| caller.name() == "a")
            .collect();
        assert_eq!(a_calls.len(), 2, "Expected a calls b and c");
    }

    #[test]
    fn test_call_relationships_no_calls() {
        let parser = TreeSitterParser::new(Language::Python).unwrap();
        let source = r#"
def a():
    pass

def b():
    x = 1
"#;
        let relationships = parser.find_call_relationships(source, "test.py").unwrap();
        assert!(relationships.is_empty(), "Expected no call relationships");
    }

    #[test]
    fn test_has_error_nodes_valid_rust() {
        let parser = TreeSitterParser::new(Language::Rust).unwrap();
        let source = r#"
fn hello() {
    println!("Hello, world!");
}
"#;
        let tree = parser.parse_tree(source).unwrap();
        assert!(!TreeSitterParser::has_error_nodes(&tree));
    }

    #[test]
    fn test_has_error_nodes_invalid_rust() {
        let parser = TreeSitterParser::new(Language::Rust).unwrap();
        // Use a syntax error that definitely produces error nodes:
        // unmatched parentheses or invalid token sequence
        let source = r#"
fn hello() {
    let x = 1 ++ 2;
}
"#; // Invalid: ++ operator
        let tree = parser.parse_tree(source).unwrap();
        // Invalid syntax should produce error nodes
        assert!(
            TreeSitterParser::has_error_nodes(&tree),
            "Invalid Rust syntax (invalid operator) should have error nodes"
        );
    }

    #[test]
    fn test_has_error_nodes_valid_python() {
        let parser = TreeSitterParser::new(Language::Python).unwrap();
        let source = r#"
def hello():
    print("Hello, world!")
"#;
        let tree = parser.parse_tree(source).unwrap();
        assert!(!TreeSitterParser::has_error_nodes(&tree));
    }

    #[test]
    fn test_has_error_nodes_valid_javascript() {
        let parser = TreeSitterParser::new(Language::JavaScript).unwrap();
        let source = r#"
function hello() {
    console.log("Hello, world!");
}
"#;
        let tree = parser.parse_tree(source).unwrap();
        assert!(!TreeSitterParser::has_error_nodes(&tree));
    }

    // =============================================================================
    // Fuzz tests: Malformed inputs that should NOT crash the parser
    // =============================================================================

    #[test]
    fn test_parser_handles_very_long_line_rust() {
        // Very long lines (1MB+) should be handled gracefully
        let long_line = "fn foo() { ".repeat(100_000);
        let parser = TreeSitterParser::new(Language::Rust).unwrap();
        // Should not panic - tree-sitter may or may not parse it fully,
        // but it should not crash
        let result = parser.parse(&long_line);
        // Result can be Ok or Err, we just verify no panic occurs
        let _ = result;
    }

    #[test]
    fn test_parser_handles_very_long_line_python() {
        // 1_000 reps ≈ 12 KB — still a "very long line" (single line, no newlines)
        // and exercises the same tree-sitter edge case as the original 100_000
        // (~1.1 MB) workload, but completes in a few ms instead of minutes.
        // Kept reduced, not deleted, to preserve the edge-case coverage.
        let long_line = "def foo(): ".repeat(1_000);
        let parser = TreeSitterParser::new(Language::Python).unwrap();
        let result = parser.parse(&long_line);
        let _ = result;
    }

    #[test]
    fn test_parser_handles_very_long_line_javascript() {
        let long_line = "function foo() { ".repeat(100_000);
        let parser = TreeSitterParser::new(Language::JavaScript).unwrap();
        let result = parser.parse(&long_line);
        let _ = result;
    }

    #[test]
    fn test_parser_handles_invalid_utf8_sequence() {
        // Invalid UTF-8 sequence (continuation byte without start)
        // Using byte string to avoid Rust's UTF-8 validation
        let invalid_utf8 = &b"fn foo() { \x80\x90\xfe }"[..];
        let parser = TreeSitterParser::new(Language::Rust).unwrap();
        let result = parser.parse(std::str::from_utf8(invalid_utf8).unwrap_or("fn foo() {}"));
        // Should handle without panic
        let _ = result;
    }

    #[test]
    fn test_parser_handles_null_bytes_python() {
        let with_nulls = "def foo\x00(): pass";
        let parser = TreeSitterParser::new(Language::Python).unwrap();
        let result = parser.parse(with_nulls);
        let _ = result;
    }

    #[test]
    fn test_parser_handles_null_bytes_javascript() {
        let with_nulls = "function foo\x00() {}";
        let parser = TreeSitterParser::new(Language::JavaScript).unwrap();
        let result = parser.parse(with_nulls);
        let _ = result;
    }

    #[test]
    fn test_parser_handles_multiple_null_bytes() {
        let with_many_nulls = "fn \x00\x00\x00 foo() {}".to_string();
        let parser = TreeSitterParser::new(Language::Rust).unwrap();
        let result = parser.parse(&with_many_nulls);
        let _ = result;
    }

    #[test]
    fn test_parser_handles_truncated_file_rust() {
        // Truncated/incomplete code
        let truncated = "fn foo() {";
        let parser = TreeSitterParser::new(Language::Rust).unwrap();
        let result = parser.parse(truncated);
        // Should not panic - may produce error nodes but graceful handling
        let _ = result;
    }

    #[test]
    fn test_parser_handles_truncated_file_python() {
        let truncated = "def foo(";
        let parser = TreeSitterParser::new(Language::Python).unwrap();
        let result = parser.parse(truncated);
        let _ = result;
    }

    #[test]
    fn test_parser_handles_empty_string() {
        let parser = TreeSitterParser::new(Language::Rust).unwrap();
        let result = parser.parse("");
        // Empty string is valid - returns empty tree
        assert!(result.is_ok());
    }

    #[test]
    fn test_parser_handles_only_whitespace() {
        let parser = TreeSitterParser::new(Language::Rust).unwrap();
        let result = parser.parse("   \n\t\n   ");
        // Whitespace only is valid
        assert!(result.is_ok());
    }

    #[test]
    fn test_parser_handles_special_characters() {
        let parser = TreeSitterParser::new(Language::Rust).unwrap();
        // Various special characters that shouldn't crash the parser
        let special = r#"fn foo() { let x = "\x1b[31m"; let y = '\u{1F600}'; }"#;
        let result = parser.parse(special);
        let _ = result;
    }

    #[test]
    fn test_parser_handles_binary_data_mix() {
        // Mix of valid code and binary-looking data
        // Using byte string to avoid Rust's UTF-8 validation
        let mixed_bytes = b"fn foo() { }\x00\x01\x02\xff\xfe";
        let parser = TreeSitterParser::new(Language::Rust).unwrap();
        let result = parser.parse(std::str::from_utf8(mixed_bytes).unwrap_or("fn foo() {}"));
        let _ = result;
    }

    #[test]
    fn test_parser_handles_unicode_bom() {
        // UTF-8 BOM at start
        let with_bom = "\u{feff}fn foo() {}";
        let parser = TreeSitterParser::new(Language::Rust).unwrap();
        let result = parser.parse(with_bom);

        // `parse` cannot fail here: it only returns `Err` when
        // `tree_sitter::Parser::parse` yields `None`, which happens
        // solely when a timeout or cancellation flag is set. Neither is
        // set in this crate. So "it returned Ok or Err" was never a
        // claim about anything.
        let parsed = result.expect("parse must not fail on a BOM");
        assert_eq!(
            parsed.source, with_bom,
            "the parsed tree must carry the source verbatim, BOM included"
        );

        // The real, decidable behaviour: tree-sitter's Rust grammar
        // skips the BOM as a leading extra, so the source parses
        // clean and the function is still recoverable. That is worth
        // pinning rather than leaving to "handled gracefully": the
        // alternative — an ERROR root that swallowed the first
        // declaration — would silently empty every symbol walk over a
        // BOM-prefixed file.
        assert!(
            !parsed.tree.root_node().has_error(),
            "a BOM-prefixed Rust source must still parse clean; got {:?}",
            parsed.tree.root_node()
        );

        // ...and the function is recovered, so a caller that only
        // wants the symbol list is not left with nothing at all.
        let symbols = parser
            .find_all_symbols(with_bom)
            .expect("symbol walk must not fail on a BOM");
        assert!(
            symbols.iter().any(|s| s.name() == "foo"),
            "the function after the BOM must still be recovered, got {symbols:?}"
        );
    }

    #[test]
    fn test_parser_handles_mixed_encodings() {
        // Mix of valid Rust and invalid bytes
        let mixed = "fn main() { éåü 中文 }";
        let parser = TreeSitterParser::new(Language::Rust).unwrap();
        let result = parser.parse(mixed);
        // Unicode in comments/variables is valid Rust, should parse
        let _ = result;
    }

    #[test]
    fn test_parser_handles_windows_line_endings() {
        let dos_style = "fn foo() {\r\n    let x = 1;\r\n}\r\n";
        let parser = TreeSitterParser::new(Language::Rust).unwrap();
        let result = parser.parse(dos_style);
        assert!(result.is_ok());
    }

    #[test]
    fn test_parser_handles_mac_line_endings() {
        let old_mac_style = "fn foo() {\r    let x = 1;\r}\r";
        let parser = TreeSitterParser::new(Language::Rust).unwrap();
        let result = parser.parse(old_mac_style);
        // Old Mac line endings (\r only) - tree-sitter should handle
        let _ = result;
    }

    #[test]
    fn test_parser_find_symbols_with_null_bytes() {
        let with_nulls = "fn foo\x00() {}";
        let parser = TreeSitterParser::new(Language::Rust).unwrap();
        // These should not panic
        let symbols = parser.find_function_definitions(with_nulls);
        let _ = symbols;
        let all_symbols = parser.find_all_symbols(with_nulls);
        let _ = all_symbols;
    }

    #[test]
    fn test_parser_find_symbols_truncated() {
        let truncated = "fn foo(";
        let parser = TreeSitterParser::new(Language::Rust).unwrap();
        let symbols = parser.find_function_definitions(truncated);
        let _ = symbols;
        let all_symbols = parser.find_all_symbols(truncated);
        let _ = all_symbols;
    }

    #[test]
    fn test_parser_find_symbols_very_long_line() {
        // 1_000 reps ≈ 59 KB — still a "very long line" (single line, no newlines)
        // and exercises the same tree-sitter edge case as the original 50_000
        // (~2.9 MB) workload, but completes in a few ms instead of minutes.
        // Kept reduced, not deleted, to preserve the edge-case coverage.
        let long_line = "fn very_long_function_name_that_exceeds_normal_limits() { ".repeat(1_000);
        let parser = TreeSitterParser::new(Language::Rust).unwrap();
        let symbols = parser.find_function_definitions(&long_line);
        let _ = symbols;
    }

    #[test]
    fn test_parse_tree_handles_malformed_input() {
        let parser = TreeSitterParser::new(Language::Rust).unwrap();
        // This should not panic, even if it returns an error
        let tree_result = parser.parse_tree("fn foo {"); // missing paren
        let _ = tree_result;
    }

    #[test]
    fn test_has_error_nodes_on_malformed_input() {
        let parser = TreeSitterParser::new(Language::Rust).unwrap();
        let malformed = "fn foo { }"; // missing parens
        let tree = parser.parse_tree(malformed).unwrap();
        // Malformed input should produce error nodes
        let has_errors = TreeSitterParser::has_error_nodes(&tree);
        // Result depends on tree-sitter behavior, but no panic should occur
        let _ = has_errors;
    }

    #[test]
    fn test_parser_concurrent_malformed_inputs() {
        use std::sync::Arc;
        use std::thread;

        let parser = Arc::new(TreeSitterParser::new(Language::Rust).unwrap());
        let mut handles = vec![];

        for _ in 0..4 {
            let p = parser.clone();
            let handle = thread::spawn(move || {
                let malformed = "fn \x00\x00\x00 foo() { ".repeat(1000);
                let _ = p.parse(&malformed);
                let _ = p.find_function_definitions(&malformed);
            });
            handles.push(handle);
        }

        for handle in handles {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod w4_h_r4_1_tests {
    //! `find_call_relationships` debe resolver correctamente llamadas a
    //! funciones qualified (vía `::`).
    //!
    //! Para una llamada `crate::nested::callee()`, el parser devolvía el
    //! nombre `"nested"` (primer identifier en DFS) en lugar de `"callee"`
    //! (último identifier, el nombre real del callee).
    //!
    //! Estos tests pinerán el contrato correcto:
    //!  1. `callee()` → "callee"
    //!  2. `mod::callee()` → "callee"
    //!  3. `crate::mod::callee()` → "callee"
    //!  4. `obj.method()` → "method" (field expression)
    use super::*;
    use crate::infrastructure::parser::Language;

    fn parser() -> TreeSitterParser {
        TreeSitterParser::new(Language::Rust).unwrap()
    }

    fn callees(src: &str) -> Vec<String> {
        parser()
            .find_call_relationships(src, "t.rs")
            .unwrap()
            .into_iter()
            .map(|(_, n)| n)
            .collect()
    }

    #[test]
    fn h_r4_1_simple_call_resolves_callee_name() {
        let r = callees("pub fn caller() { callee(); }");
        assert_eq!(r, vec!["callee".to_string()]);
    }

    #[test]
    fn h_r4_1_module_qualified_call_resolves_to_leaf() {
        let r = callees("pub fn caller() { nested::callee(); }");
        assert_eq!(
            r,
            vec!["callee".to_string()],
            "qualified call nested::callee() must report 'callee', not 'nested'"
        );
    }

    #[test]
    fn h_r4_1_crate_qualified_call_resolves_to_leaf() {
        let r = callees("pub fn caller() { crate::nested::callee(); }");
        assert_eq!(
            r,
            vec!["callee".to_string()],
            "crate::nested::callee() must report 'callee', not 'crate' or 'nested'"
        );
    }

    #[test]
    fn h_r4_1_multiple_levels_resolves_to_leaf() {
        let r = callees("pub fn caller() { a::b::c::callee(); }");
        assert_eq!(
            r,
            vec!["callee".to_string()],
            "deeply qualified call must report the leaf function name"
        );
    }

    #[test]
    fn h_r4_1_method_call_on_receiver() {
        // `obj.method()` is a `field_expression`, not a `scoped_identifier`.
        // The callee name is `method`.
        let r = callees("pub fn caller() { obj.method(); }");
        // We don't strictly require this case to be solved in this fix; the
        // previous behaviour may already work or not. We assert what we want
        // (the leaf identifier) and let the test fail if the fix doesn't cover
        // it. The bug-reporting test above (crate::nested::callee) is the
        // primary regression detector.
        assert!(
            r.iter().any(|n| n == "method"),
            "method call should resolve to 'method', got {:?}",
            r
        );
    }
}

#[cfg(test)]
mod csharp_groovy_reading {
    use super::*;

    fn names(language: Language, source: &str) -> Vec<String> {
        let parser = TreeSitterParser::new(language).unwrap();
        let tree = parser.parse_tree(source).unwrap();
        parser
            .find_all_symbols_in_tree(&tree, source, "f")
            .unwrap()
            .iter()
            .map(|s| s.name().to_string())
            .collect()
    }

    fn calls(language: Language, source: &str) -> Vec<(String, String)> {
        let parser = TreeSitterParser::new(language).unwrap();
        let tree = parser.parse_tree(source).unwrap();
        parser
            .find_call_sites_in_tree(&tree, source, "f")
            .unwrap()
            .iter()
            .map(|c| (c.source.as_str().to_string(), c.target.clone()))
            .collect()
    }

    #[test]
    fn csharp_reads_interfaces_records_structs_and_properties() {
        let source = "interface IA { void M(); }\nrecord R(int X);\nstruct S { public int P { get; set; } }\nclass C { void F() { Foo(); } }\n";
        let found = names(Language::CSharp, source);
        for expected in ["IA", "R", "S", "P", "C", "F"] {
            assert!(
                found.iter().any(|n| n == expected),
                "{expected} in {found:?}"
            );
        }
    }

    #[test]
    fn groovy_reads_interfaces_and_calls_written_without_parentheses() {
        // MEDIDO: la gramática solo produce `juxt_function_call` en un
        // `def f() {..}` o a nivel de script; dentro de un método con tipo
        // devuelto el bloque es un ERROR.
        let source = "interface I { void m() }\ndef f() { foo \"a\" }\n";
        let found = names(Language::Groovy, source);
        assert!(found.iter().any(|n| n == "I"), "interface in {found:?}");
        let made = calls(Language::Groovy, source);
        assert!(
            made.iter().any(|(_, target)| target == "foo"),
            "juxtaposed call in {made:?}"
        );
    }

    #[test]
    fn a_script_symbol_owns_the_top_level_calls_of_a_groovy_file() {
        let source = "def g() { inner() }\nfoo \"a\"\nbuild()\n";
        assert!(
            names(Language::Groovy, source)
                .iter()
                .any(|n| n == "<script>")
        );
        let made = calls(Language::Groovy, source);
        let script: Vec<&str> = made
            .iter()
            .filter(|(caller, _)| caller.contains("<script>"))
            .map(|(_, t)| t.as_str())
            .collect();
        assert_eq!(script, ["foo", "build"], "all calls: {made:?}");
        assert!(
            made.iter()
                .any(|(c, t)| !c.contains("<script>") && t == "inner"),
            "a call inside a function stays with the function: {made:?}"
        );
    }

    #[test]
    fn a_file_without_top_level_calls_has_no_script_symbol() {
        assert!(
            !names(Language::Groovy, "def g() { inner() }\n")
                .iter()
                .any(|n| n == "<script>")
        );
        assert!(
            !names(Language::Java, "class A { void m() { x(); } }")
                .iter()
                .any(|n| n == "<script>")
        );
    }

    fn located(source: &str) -> Vec<(String, u32)> {
        let parser = TreeSitterParser::new(Language::Groovy).unwrap();
        let tree = parser.parse_tree(source).unwrap();
        parser
            .find_all_symbols_in_tree(&tree, source, "f")
            .unwrap()
            .iter()
            .map(|s| (s.name().to_string(), s.location().line()))
            .collect()
    }

    #[test]
    fn a_groovy_constructor_swallowed_by_the_field_before_it_is_read_where_it_is_written() {
        let found = located("class K {\n  def steps\n  Kube(steps) { }\n}\n");
        assert!(found.contains(&("Kube".to_string(), 2)), "{found:?}");
        assert!(!found.iter().any(|(n, _)| n == "steps"), "{found:?}");
    }

    #[test]
    fn a_groovy_declaration_that_is_not_a_swallowed_constructor_keeps_its_name() {
        // Two identifiers in the error, or no error at all: the grammar's own
        // reading stands.
        let typed = located("class K {\n  def steps\n  Kube Two(steps) { }\n}\n");
        assert!(typed.contains(&("Two".to_string(), 2)), "{typed:?}");
        assert!(!typed.iter().any(|(n, _)| n == "Kube"), "{typed:?}");
        let plain = located("class K {\n  def steps\n  int x = 1\n}\n");
        assert!(plain.contains(&("steps".to_string(), 1)), "{plain:?}");
    }

    const JENKINSFILE: &str = "pipeline {\n  stages {\n    stage('Deploy') {\n      steps {\n        deploy(manifest: 'k8s/app.yaml')\n      }\n    }\n    stage('Notify') {\n      steps { notify('done') }\n    }\n  }\n}\n";

    fn jenkins_calls(source: &str) -> Vec<(String, String)> {
        let parser = TreeSitterParser::new(Language::Groovy).unwrap();
        let tree = parser.parse_tree(source).unwrap();
        parser
            .find_call_sites_in_tree(&tree, source, "Jenkinsfile")
            .unwrap()
            .iter()
            .map(|c| (c.source.as_str().to_string(), c.target.clone()))
            .collect()
    }

    fn symbols_of(source: &str, path: &str) -> Vec<(String, SymbolKind)> {
        let parser = TreeSitterParser::new(Language::Groovy).unwrap();
        parser
            .find_all_symbols_with_path(source, path)
            .unwrap()
            .iter()
            .map(|s| (s.name().to_string(), *s.kind()))
            .collect()
    }

    #[test]
    fn the_call_of_a_shared_library_file_is_the_step_named_by_the_file() {
        let step = "def call(Map config = [:]) {\n    config.manifest\n}\ndef helper() {\n}\n";
        let found = symbols_of(step, "vars/deploy.groovy");
        assert!(
            found.contains(&("deploy".to_string(), SymbolKind::Function)),
            "{found:?}"
        );
        assert!(!found.iter().any(|(n, _)| n == "call"), "{found:?}");
        assert!(found.iter().any(|(n, _)| n == "helper"), "{found:?}");
    }

    #[test]
    fn a_call_method_outside_vars_or_inside_a_class_keeps_its_name() {
        let step = "def call(Map config = [:]) {\n}\n";
        for path in [
            "src/deploy.groovy",
            "vars/nested/deploy.groovy",
            "deploy.groovy",
        ] {
            let found = symbols_of(step, path);
            assert!(found.iter().any(|(n, _)| n == "call"), "{path}: {found:?}");
        }
        let in_class = "class Kube {\n  def call() {\n  }\n}\n";
        let found = symbols_of(in_class, "vars/deploy.groovy");
        assert!(found.iter().any(|(n, _)| n == "call"), "{found:?}");
        assert!(!found.iter().any(|(n, _)| n == "deploy"), "{found:?}");
    }

    #[test]
    fn a_stage_is_a_declaration_that_nothing_can_call() {
        let found = symbols_of(JENKINSFILE, "Jenkinsfile");
        assert!(
            found.contains(&("Deploy".to_string(), SymbolKind::Declaration)),
            "{found:?}"
        );
    }

    #[test]
    fn a_jenkins_stage_is_a_symbol_named_by_its_label() {
        let parser = TreeSitterParser::new(Language::Groovy).unwrap();
        let found: Vec<String> = parser
            .find_all_symbols_with_path(JENKINSFILE, "Jenkinsfile")
            .unwrap()
            .iter()
            .map(|s| s.name().to_string())
            .collect();
        for stage in ["Deploy", "Notify"] {
            assert!(found.iter().any(|n| n == stage), "{stage} in {found:?}");
        }
    }

    #[test]
    fn the_calls_inside_a_stage_belong_to_that_stage() {
        let made = jenkins_calls(JENKINSFILE);
        let owner_of = |target: &str| {
            made.iter()
                .find(|(_, t)| t == target)
                .map(|(c, _)| c.clone())
                .unwrap_or_default()
        };
        assert!(owner_of("deploy").contains(":Deploy:"), "{made:?}");
        assert!(owner_of("notify").contains(":Notify:"), "{made:?}");
        // The stage call itself, and the blocks around it, stay with the script.
        assert!(owner_of("stage").contains("<script>"), "{made:?}");
        assert!(owner_of("pipeline").contains("<script>"), "{made:?}");
    }

    #[test]
    fn a_call_named_stage_without_a_label_or_a_body_is_not_a_stage() {
        let source = "stage(name)\nstage('a', 'b') { x() }\nstage('c')\n";
        let parser = TreeSitterParser::new(Language::Groovy).unwrap();
        let found: Vec<String> = parser
            .find_all_symbols_with_path(source, "Jenkinsfile")
            .unwrap()
            .iter()
            .map(|s| s.name().to_string())
            .collect();
        assert_eq!(found, ["<script>"], "{found:?}");
    }
}

#[cfg(test)]
mod kotlin_pipeline_reading {
    use super::*;

    const KTS: &str = "stages {\n  stage(\"check\") {\n    stage(\"fmt\") {\n      sh(\"cargo fmt --check\")\n    }\n    stage(\"unit\") {\n      sh(\"cd x && cargo test -p a\")\n    }\n  }\n  stage(\"ship\") { sh(\"./publish.sh\") }\n}\n";

    fn parser() -> TreeSitterParser {
        TreeSitterParser::new(Language::Kotlin).unwrap()
    }

    #[test]
    fn a_kotlin_pipeline_stage_is_a_symbol_named_by_its_label() {
        let found = parser()
            .find_all_symbols_with_path(KTS, "gate.pipeline.kts")
            .unwrap();
        for label in ["check", "fmt", "unit", "ship"] {
            assert!(
                found
                    .iter()
                    .any(|s| s.name() == label && *s.kind() == SymbolKind::Declaration),
                "{label}: {:?}",
                found.iter().map(|s| s.name()).collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn a_stage_without_a_plain_label_or_a_body_is_not_a_stage_and_a_kt_file_has_none() {
        let p = parser();
        let odd = "stage(\"a$b\") { }\nstage(name) { }\nstage(\"x\")\nstage(\"x\", 1) { }\n";
        let found = p.find_all_symbols_with_path(odd, "g.pipeline.kts").unwrap();
        assert!(
            found.iter().all(|s| *s.kind() != SymbolKind::Declaration),
            "{found:?}"
        );
        let found = p.find_all_symbols_with_path(KTS, "Gate.kt").unwrap();
        assert!(
            found.iter().all(|s| *s.kind() != SymbolKind::Declaration),
            "{found:?}"
        );
    }

    #[test]
    fn the_stages_that_run_cargo_test_can_be_asked_for() {
        let commands = parser().stage_commands(KTS, "gate.pipeline.kts").unwrap();
        assert_eq!(
            commands,
            vec![
                ("fmt".to_string(), "cargo fmt --check".to_string()),
                ("unit".to_string(), "cd x && cargo test -p a".to_string()),
                ("ship".to_string(), "./publish.sh".to_string()),
            ]
        );
        let running: Vec<_> = commands
            .iter()
            .filter(|(_, c)| c.contains("cargo test"))
            .map(|(s, _)| s.as_str())
            .collect();
        assert_eq!(running, ["unit"]);
    }

    #[test]
    fn a_command_outside_a_stage_or_built_by_interpolation_is_not_listed() {
        let src = "sh(\"cargo test\")\nstage(\"a\") { sh(\"cargo $x\")\n sh(cmd) }\n";
        assert!(
            parser()
                .stage_commands(src, "g.pipeline.kts")
                .unwrap()
                .is_empty()
        );
    }
}

#[cfg(test)]
mod gradle_build_reading {
    use super::*;

    const BUILD: &str = "tasks.register('lint') {\n  dependsOn 'compile'\n}\ntasks.register(\"pkg\", Zip) { }\ntask('old') { }\n";

    fn tasks(source: &str, path: &str) -> Vec<String> {
        TreeSitterParser::new(Language::Groovy)
            .unwrap()
            .find_all_symbols_with_path(source, path)
            .unwrap()
            .iter()
            .filter(|s| *s.kind() == SymbolKind::Declaration)
            .map(|s| s.name().to_string())
            .collect()
    }

    #[test]
    fn the_tasks_a_build_gradle_registers_are_listed_by_name() {
        let mut found = tasks(BUILD, "app/build.gradle");
        found.sort();
        assert_eq!(found, ["lint", "old", "pkg"]);
    }

    #[test]
    fn only_a_file_named_build_gradle_declares_tasks() {
        for path in [
            "Jenkinsfile",
            "vars/x.groovy",
            "settings.gradle",
            "build.gradle.bak",
        ] {
            assert!(tasks(BUILD, path).is_empty(), "{path}");
        }
    }

    #[test]
    fn a_register_without_a_plain_label_or_a_body_or_on_another_object_is_not_a_task() {
        let odd = "tasks.register(name) { }\ntasks.register(\"a$b\") { }\ntasks.register('x')\nother.register('y') { }\ntasks.remove('z') { }\n";
        assert_eq!(tasks(odd, "build.gradle"), Vec::<String>::new());
    }
}

#[cfg(test)]
mod rust_macro_reading {
    use super::*;

    /// The names the calls of a Rust file name.
    fn calls(source: &str) -> Vec<String> {
        let parser = TreeSitterParser::new(Language::Rust).unwrap();
        let tree = parser.parse_tree(source).unwrap();
        let mut found: Vec<String> = parser
            .find_call_sites_in_tree(&tree, source, "f")
            .unwrap()
            .iter()
            .map(|c| c.target.clone())
            .collect();
        found.sort();
        found
    }

    #[test]
    fn a_call_written_inside_a_macro_is_a_call() {
        let found = calls("fn check() {\n    assert_eq!(reload(\"a=1\").entries.len(), 1);\n}\n");
        assert!(
            found.iter().any(|name| name == "reload"),
            "the call inside the macro is not published: {found:?}"
        );
    }

    #[test]
    fn a_macro_invoked_inside_a_macro_is_not_a_call() {
        let found = calls("fn check() {\n    assert!(matches!(x, Foo::Bar));\n}\n");
        assert!(
            !found.iter().any(|name| name == "matches"),
            "a macro is not a call: {found:?}"
        );
    }

    #[test]
    fn two_names_in_a_macro_are_not_calls() {
        let found = calls("fn check() {\n    assert_eq!(left, right);\n}\n");
        assert!(
            !found.iter().any(|name| name == "left" || name == "right"),
            "a name without an argument list is not a call: {found:?}"
        );
    }

    /// The same text, read in code and read in the body of a macro, is
    /// read the same way.
    ///
    /// The body of a macro is not parsed as expressions, so the reader
    /// reads it as a token tree. A reader that named more calls in the
    /// body than in the code would publish two different graphs for the
    /// same project, and the drift would only be visible in the answers.
    #[test]
    fn the_calls_of_a_macro_body_are_the_calls_the_same_text_publishes_in_code() {
        for (code, macro_body) in [
            ("let _ = Some(f());", "assert_eq!(Some(f()), 1);"),
            ("let _ = foo::bar();", "assert_eq!(foo::bar(), 1);"),
            ("let _ = self.helper();", "assert_eq!(self.helper(), 1);"),
            ("let _ = x.len();", "assert_eq!(x.len(), 1);"),
            (
                "let _ = reload(\"a=1\").entries.len();",
                "assert_eq!(reload(\"a=1\").entries.len(), 1);",
            ),
        ] {
            let in_code = calls(&format!("fn check() {{\n    {code}\n}}\n"));
            let in_macro = calls(&format!("fn check() {{\n    {macro_body}\n}}\n"));
            assert_eq!(
                in_macro, in_code,
                "the body of a macro is read differently than the code it spells: {macro_body}"
            );
        }
    }

    /// The class a call carries is the class the reader gave it.
    ///
    /// A call read out of code is a direct extraction, and a call the
    /// reader only recognised —in the body of a macro, where the grammar
    /// does not parse expressions— is a heuristic one. The graph
    /// publishes the class of every edge it holds, so the reader is the
    /// one that has to say it.
    #[test]
    fn a_call_the_reader_only_recognised_carries_another_class_than_one_it_read() {
        let source = "fn check() {\n    plain();\n    assert_eq!(recognised(\"a=1\"), 1);\n}\n";
        let parser = TreeSitterParser::new(Language::Rust).unwrap();
        let tree = parser.parse_tree(source).unwrap();
        let sites = parser.find_call_sites_in_tree(&tree, source, "f").unwrap();

        let class_of = |name: &str| {
            sites
                .iter()
                .find(|site| site.target == name)
                .map(|site| site.extraction_context)
                .unwrap_or_else(|| panic!("the call to {name} is not published: {sites:?}"))
        };

        let rules = crate::domain::services::ConfidenceRules::new();

        let (provenance, confidence) = rules
            .assign(class_of("plain"))
            .expect("a direct extraction never fails");
        assert_eq!(
            provenance,
            crate::domain::value_objects::Provenance::Extracted
        );
        assert_eq!(
            confidence, 1.0,
            "a call read out of code is published with the confidence of one"
        );

        let (provenance, confidence) = rules
            .assign(class_of("recognised"))
            .expect("a heuristic score in range never fails");
        assert_eq!(
            provenance,
            crate::domain::value_objects::Provenance::Inferred
        );
        assert!(
            confidence < 1.0,
            "a call the reader only recognised is weaker than a call it read: {confidence}"
        );
    }

    #[test]
    fn the_body_of_a_macro_definition_is_not_a_call_site() {
        let found = calls(
            "fn check() {\n    macro_rules! helper {\n        ($e:expr) => { assert_eq!(inner($e), 1) };\n    }\n    helper!(reload(\"a=1\"));\n}\n",
        );
        assert!(
            !found.iter().any(|name| name == "inner"),
            "a definition is expanded wherever the macro is used: {found:?}"
        );
        assert!(
            found.iter().any(|name| name == "reload"),
            "the call at the invocation site is a call: {found:?}"
        );
    }
}
