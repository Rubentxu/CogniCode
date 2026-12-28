//! CGH-334 — one owner for the shared CLI test registry, one wiring control
//! per binary entry.
//!
//! Before this change the same source files were compiled by several
//! targets of this crate: `bundle_manifest.rs` (28 tests) and
//! `release_factory.rs` (16 tests) via `#[path]` in both `bin/cogh.rs` and
//! `bin/release.rs`, and `skills.rs` (6 tests) via `bin/cogh.rs` and the
//! library. Fifty test cases were registered twice.
//!
//! The shared modules now live once under `src/cmd/` and the crate library
//! (`src/lib.rs`). The binary entries are thin wrappers over
//! `cognicode_cli::cogh::main` and `cognicode_cli::release::main`. These
//! checks fail if a binary re-declares a shared module or if either binary
//! stops answering its contract.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::common;

fn cli_src() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

fn read(rel: &str) -> String {
    let path = cli_src().join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()))
}

fn declarations_of(text: &str, module: &str) -> Vec<String> {
    let needle = format!("mod {module};");
    text.lines()
        .map(str::trim)
        .filter(|line| {
            // `pub mod x;`, `mod x;` and `#[cfg(test)] pub mod x;` all end in
            // the declaration, so the suffix is the declaration itself.
            let declaration = line.strip_prefix("pub ").unwrap_or(line);
            declaration == needle || line.ends_with(&format!("pub {needle}"))
        })
        .map(str::to_string)
        .collect()
}

#[test]
fn the_fifty_previously_duplicated_sources_are_declared_once() {
    let lib = read("lib.rs");
    let cmd_mod = read("cmd/mod.rs");
    let bin_cogh = read("bin/cogh.rs");
    let bin_release = read("bin/release.rs");

    for (module, owner) in [
        ("bundle_manifest", "cmd/mod.rs"),
        ("release_factory", "cmd/mod.rs"),
        ("skills", "lib.rs"),
    ] {
        let mut count = 0usize;
        let mut hits = Vec::new();
        for (name, text) in [
            ("lib.rs", &lib),
            ("cmd/mod.rs", &cmd_mod),
            ("bin/cogh.rs", &bin_cogh),
            ("bin/release.rs", &bin_release),
        ] {
            let decls = declarations_of(text, module);
            if !decls.is_empty() {
                count += decls.len();
                hits.push(format!("{name}: {}", decls.join(", ")));
            }
        }
        assert_eq!(
            count, 1,
            "shared module `{module}` must be declared exactly once (expected in {owner}); found {hits:?}"
        );
    }

    for (name, bin) in [("bin/cogh.rs", &bin_cogh), ("bin/release.rs", &bin_release)] {
        assert!(
            !bin.contains("#[path"),
            "{name} re-declares shared sources with #[path]; move the shared module to cmd/mod.rs instead:\n{bin}"
        );
        assert!(
            !bin.lines().any(|line| line.trim().starts_with("mod ")),
            "{name} declares modules of its own; shared modules belong to the crate library"
        );
    }
}

#[test]
fn each_binary_entry_is_wired_to_the_shared_library() {
    let bin_cogh = read("bin/cogh.rs");
    let bin_release = read("bin/release.rs");
    assert!(
        bin_cogh.contains("cognicode_cli::cogh::main()"),
        "the cogh entry must delegate to the library entry"
    );
    assert!(
        bin_release.contains("cognicode_cli::release::main()"),
        "the cognicode-release entry must delegate to the library entry"
    );

    let lib = read("lib.rs");
    for module in ["cmd", "cogh", "release"] {
        assert!(
            declarations_of(&lib, module).len() == 1,
            "the library must own the `{module}` module exactly once"
        );
    }
}

#[test]
fn each_binary_still_answers_its_published_contract() {
    let cogh = common::binary_path("cogh");
    let out = Command::new(&cogh)
        .arg("--version")
        .output()
        .unwrap_or_else(|e| panic!("cannot run {}: {e}", cogh.display()));
    assert!(
        out.status.success(),
        "cogh --version failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let version = String::from_utf8_lossy(&out.stdout);
    let first_line = version.lines().next().unwrap_or("").trim();
    assert!(
        first_line.starts_with("cogh "),
        "cogh --version must still report the binary contract; got: {version:?}"
    );

    let release = common::binary_path("cognicode-release");
    let out = Command::new(&release)
        .arg("platforms")
        .output()
        .unwrap_or_else(|e| panic!("cannot run {}: {e}", release.display()));
    assert!(
        out.status.success(),
        "cognicode-release platforms failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let platforms = String::from_utf8_lossy(&out.stdout);
    for token in ["x86_64-unknown-linux-gnu", "x86_64-unknown-linux-musl"] {
        assert!(
            platforms.lines().any(|line| line == token),
            "cognicode-release platforms lost {token}: {platforms}"
        );
    }

    let cognicode = common::binary_path("cognicode");
    let out = Command::new(&cognicode)
        .arg("--version")
        .output()
        .unwrap_or_else(|e| panic!("cannot run {}: {e}", cognicode.display()));
    assert!(
        out.status.success(),
        "cognicode --version failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}
