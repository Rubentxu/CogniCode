//! The parser and the repository see the relations of a real file.
//!
//! This test used to live inside `application/services/analysis_service.rs`,
//! where it named the parser and the repository to exercise them. It
//! moved here when the service stopped building the graph itself: the
//! application layer names no adapter, and a test that needs one asks the
//! infrastructure for it in the place where naming an infrastructure is
//! allowed.
//!
//! What it pins: the parser finds the calls of a real source file, and
//! the repository that holds the relations takes them.

use cognicode_core::domain::traits::DependencyRepository;
use cognicode_core::domain::value_objects::Language;
use cognicode_core::infrastructure::graph::PetGraphStore;
use cognicode_core::infrastructure::parser::TreeSitterParser;

#[test]
fn test_debug_call_relationships_in_real_code() {
    let parser = TreeSitterParser::new(Language::Rust).unwrap();
    let real_file = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("src/application/services/analysis_service.rs");

    let source = std::fs::read_to_string(&real_file).expect("Should read real file");

    let relationships = parser
        .find_call_relationships(&source, &real_file.to_string_lossy())
        .expect("Should find relationships");

    println!(
        "[DEBUG] Found {} call relationships in analysis_service.rs",
        relationships.len()
    );

    for (i, (caller, callee)) in relationships.iter().take(20).enumerate() {
        println!("[DEBUG] {}. {} -> {}", i + 1, caller.name(), callee);
    }

    // Now test with a real PetGraphStore to see if edges get added
    let mut store = PetGraphStore::new();

    // Add symbols first
    for (caller, _) in &relationships {
        let caller_id = cognicode_core::domain::aggregates::call_graph::SymbolId::new(
            caller.fully_qualified_name(),
        );
        store
            .add_dependency(
                &caller_id,
                &caller_id,
                cognicode_core::domain::value_objects::DependencyType::Defines,
            )
            .ok();
    }

    let symbols_in_store = store.get_all_symbols();
    println!("[DEBUG] Symbols in store: {}", symbols_in_store.len());
    for (i, sym) in symbols_in_store.iter().take(10).enumerate() {
        println!(
            "[DEBUG]   {}. {} (fqn: {})",
            i + 1,
            sym.name(),
            sym.fully_qualified_name()
        );
    }

    // Now try to find a callee
    let callee_to_find = "WalkDir";
    let found = store
        .get_all_symbols()
        .into_iter()
        .find(|s| s.name() == callee_to_find);
    println!(
        "[DEBUG] Looking for '{}': found={}",
        callee_to_find,
        found.is_some()
    );
    if let Some(f) = found {
        println!(
            "[DEBUG]   Found: {} with fqn: {}",
            f.name(),
            f.fully_qualified_name()
        );
    }

    // Re-enabled by M0.12 (#[ignore] audit 2026-09-27):
    // this test parses analysis_service.rs (~3000+ lines) end-to-end
    // and verifies call relationships + symbol store integration.
    // Was #[ignore]d under "integration: parses 1400+ line real
    // source file" — but it is bounded (single file, ~0.1s) and
    // pins the contract that find_call_relationships + PetGraphStore
    // work on real source. Lesson 79.
    assert!(
        !relationships.is_empty(),
        "Should find at least some call relationships in real code (got {})",
        relationships.len()
    );
    assert!(
        !symbols_in_store.is_empty(),
        "PetGraphStore should hold ≥1 symbol after adding relationships (got {})",
        symbols_in_store.len()
    );
}
