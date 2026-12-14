//! `find-usages` agrega los homónimos: su búsqueda es por nombre.
//!
//! ## Lo que se mide
//!
//! Cuando dos declaraciones comparten nombre, la respuesta de
//! `find-usages` contiene los sitios de ambas: las dos definiciones y
//! los usos de cada una, sin separarlas. Es la semántica publicada del
//! comando (búsqueda AST por nombre, heurística): quien necesite la
//! relación de UNA declaración usa `find` —que publica el id de cada
//! una— con `trace --symbol-id`, no este agregado.
//!
//! ## Lo que tiene que seguir siendo verdad
//!
//! - cada declaración homónima aparece marcada como definición en su
//!   sitio;
//! - ningún sitio de la otra declaración se marca como definición de
//!   esta.

#![cfg(unix)]

use cognicode_core::application::services::analysis_service::{AnalysisService, UsageSearchParams};
use std::path::{Path, PathBuf};

const ONE: &str = "\
pub fn twin() -> u32 { 41 }

pub fn use_one() -> u32 { twin() }
";

const TWO: &str = "\
pub fn twin() -> u32 { 42 }

pub fn use_two() -> u32 { twin() }
";

fn tree() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().to_path_buf();
    let src = root.join("src");
    std::fs::create_dir_all(&src).expect("the directory is created");
    std::fs::write(src.join("one.rs"), ONE).expect("the file is written");
    std::fs::write(src.join("two.rs"), TWO).expect("the file is written");
    (dir, root)
}

#[test]
fn homonyms_are_answered_together_and_each_definition_is_marked() {
    let (_tmp, root) = tree();
    let service = AnalysisService::new();
    let search = service
        .find_symbol_usages_with_coverage(UsageSearchParams {
            project_dir: root.clone(),
            symbol_name: "twin".to_string(),
            include_declaration: true,
            context_lines: None,
            first_only_definition: false,
            budget: cognicode_core::application::analysis_basis::Budget::default(),
        })
        .expect("the search answers");

    let mut sites: Vec<(String, u32, bool)> = search
        .usages
        .iter()
        .map(|usage| {
            let file = Path::new(&usage.file)
                .file_name()
                .expect("every hit names a file")
                .to_string_lossy()
                .into_owned();
            (file, usage.line, usage.is_definition)
        })
        .collect();
    sites.sort();
    assert_eq!(
        sites,
        vec![
            ("one.rs".to_string(), 1, true),
            ("one.rs".to_string(), 3, false),
            ("two.rs".to_string(), 1, true),
            ("two.rs".to_string(), 3, false),
        ],
        "both homonyms and their call sites, aggregated by name: {sites:?}"
    );
}
