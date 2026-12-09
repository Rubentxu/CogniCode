//! Build script: bake the analyzer's identity into the domain crate.
//!
//! The identity of the analyzer is the digest of the sources it is built
//! from, and it lives in the core's build script: the core is the crate
//! that computes, and the domain is the vocabulary it computes with. The
//! domain crate carries that identity in its snapshot vocabulary, so it
//! asks for the very same value instead of computing one of its own — two
//! digests would be two analyzers.
//!
//! The build script of the core is included by path, the same way the test
//! that checks the digest includes `analyzer_source.rs`: the list of
//! inputs and the way they are hashed have a single owner. A published
//! `cognicode-domain` cannot include a file from outside its package; the
//! identity has to move into the crate before it can be published on its
//! own.

#[allow(dead_code)]
#[path = "../cognicode-core/build.rs"]
mod analyzer_build;

use std::path::PathBuf;

fn main() {
    let package_dir = PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
    );
    // The analyzer's inputs are listed relative to the core's package: the
    // core is where the analyzer is built from.
    let core_dir = package_dir.join("../cognicode-core");
    analyzer_build::run(&core_dir);
}
