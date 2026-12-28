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
            // Any visibility (`mod x;`, `pub mod x;`, `pub(crate) mod x;`,
            // `pub(super) mod x;`, `pub(in ...) mod x;`) and any indentation
            // still declares the module: only the trimmed declaration counts.
            let Some(prefix) = line.strip_suffix(&needle) else {
                return false;
            };
            let prefix = prefix.trim();
            prefix.is_empty()
                || prefix == "pub"
                || (prefix.starts_with("pub(") && prefix.ends_with(')'))
        })
        .map(str::to_string)
        .collect()
}

fn source_files(dir: &std::path::Path) -> Vec<PathBuf> {
    let mut sources = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let entries = std::fs::read_dir(&current)
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", current.display()));
        for entry in entries {
            let path = entry.expect("readable dir entry").path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().and_then(|ext| ext.to_str()) == Some("rs") {
                sources.push(path);
            }
        }
    }
    sources.sort();
    sources
}

#[test]
fn the_fifty_previously_duplicated_sources_are_declared_once() {
    let bin_cogh = read("bin/cogh.rs");
    let bin_release = read("bin/release.rs");
    let sources: Vec<(String, String)> = source_files(&cli_src())
        .into_iter()
        .map(|path| {
            let name = path
                .strip_prefix(cli_src())
                .expect("source under src")
                .to_string_lossy()
                .replace('\\', "/");
            let text = std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
            (name, text)
        })
        .collect();

    for (module, owner) in [
        ("bundle_manifest", "cmd/mod.rs"),
        ("release_factory", "cmd/mod.rs"),
        ("skills", "lib.rs"),
    ] {
        let mut count = 0usize;
        let mut hits = Vec::new();
        for (name, text) in &sources {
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

    let help = Command::new(&cogh)
        .arg("--help")
        .output()
        .unwrap_or_else(|e| panic!("cannot run {} --help: {e}", cogh.display()));
    assert!(
        help.status.success(),
        "cogh --help failed: {}",
        String::from_utf8_lossy(&help.stderr)
    );
    let help_text = String::from_utf8_lossy(&help.stdout);
    for token in ["install", "uninstall", "setup", "doctor", "ide", "skills"] {
        assert!(
            help_text.contains(token),
            "cogh --help lost subcommand {token}: {help_text}"
        );
    }

    let install_help = Command::new(&cogh)
        .args(["install", "--help"])
        .output()
        .unwrap_or_else(|e| panic!("cannot run {} install --help: {e}", cogh.display()));
    assert!(
        install_help.status.success(),
        "cogh install --help failed: {}",
        String::from_utf8_lossy(&install_help.stderr)
    );
    let install_help_text = String::from_utf8_lossy(&install_help.stdout);
    assert!(
        install_help_text.contains("B6.W3"),
        "cogh install --help lost the published help text: {install_help_text}"
    );

    let release_help = Command::new(&release)
        .arg("--help")
        .output()
        .unwrap_or_else(|e| panic!("cannot run {} --help: {e}", release.display()));
    assert!(
        release_help.status.success(),
        "cognicode-release --help failed: {}",
        String::from_utf8_lossy(&release_help.stderr)
    );
    let release_help_text = String::from_utf8_lossy(&release_help.stdout);
    for token in ["platforms", "generate", "verify", "skills"] {
        assert!(
            release_help_text.contains(token),
            "cognicode-release --help lost subcommand {token}: {release_help_text}"
        );
    }

    let skills_help = Command::new(&release)
        .args(["skills", "--help"])
        .output()
        .unwrap_or_else(|e| panic!("cannot run {} skills --help: {e}", release.display()));
    assert!(
        skills_help.status.success(),
        "cognicode-release skills --help failed: {}",
        String::from_utf8_lossy(&skills_help.stderr)
    );
    let skills_help_text = String::from_utf8_lossy(&skills_help.stdout);
    assert!(
        skills_help_text.contains("MEDIDO 2026-10-03"),
        "cognicode-release skills --help lost the published help text: {skills_help_text}"
    );

    let cognicode_help = Command::new(&cognicode)
        .arg("--help")
        .output()
        .unwrap_or_else(|e| panic!("cannot run {} --help: {e}", cognicode.display()));
    assert!(
        cognicode_help.status.success(),
        "cognicode --help failed: {}",
        String::from_utf8_lossy(&cognicode_help.stderr)
    );
    let cognicode_help_text = String::from_utf8_lossy(&cognicode_help.stdout);
    assert!(
        cognicode_help_text.contains("Usage"),
        "cognicode --help lost its usage surface: {cognicode_help_text}"
    );
}
