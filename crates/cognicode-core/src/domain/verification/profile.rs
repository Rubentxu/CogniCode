//! Language profiles of the scalar verification backend (AFV-12).
//!
//! One backend — contract vocabulary, typed-body IR, symbolic
//! execution, SMT normalization and every engine built on them
//! (scalar AFV-01, BMC AFV-02, modular AFV-03) — serves several
//! language frontends. A *profile* names the fragment one frontend
//! accepts plus the toolchain/version pin that frontend was
//! conformance-tested against. Reports carry the profile id and the
//! [`LanguageId`] so CLI, MCP and external consultative consumers
//! (e.g. Guard) can tell a Go verdict from a Rust one without a
//! second result vocabulary.
//!
//! Registered profiles:
//!
//! - `rust-scalar-v1` ([`super::types::PROFILE_ID`]): the original
//!   Rust scalar fragment over `syn`.
//! - `go-scalar-v1` ([`GO_PROFILE_ID`]): pure scalar Go functions
//!   lowered by the `go/types` + `go/ssa` frontend in
//!   `infrastructure::verification::go_frontend`. Functions using
//!   goroutines, channels, calls, loops or any other unmodelled
//!   construct are refused as gaps by that frontend and never reach
//!   the backend, so they cannot raise coverage.
//! - `kotlin-scalar-v1` ([`KOTLIN_PROFILE_ID`], AFV-13): pure scalar
//!   Kotlin functions lowered by the source frontend in
//!   `infrastructure::verification::kotlin_frontend` into the same
//!   IR. The K2/FIR analysis API is the documented candidate for a
//!   future compiler-grade frontend; the certified fragment here is
//!   conformance-tested against native `kotlinc` execution. No JVM
//!   bridge is executed by consumers of the report (Guard included):
//!   the compiler is a test/conformance oracle only.
//! - `python-scalar-v1` ([`PYTHON_PROFILE_ID`]): pure Python
//!   functions over the exact mathematical integer and `bool`,
//!   lowered by the pure tree-sitter frontend in
//!   `infrastructure::verification::python_frontend` (AFV-14).
//!   Analysis executes no user code; dynamic dispatch, calls
//!   without a contract and undemonstrated runtime types are
//!   refused as gaps, and explicit `raise` sites are modelled as
//!   exceptional paths — never as returns.
//! - `c-scalar-v1` ([`C_PROFILE_ID`], AFV-16): pure scalar C
//!   functions lowered from the Clang AST (`clang -ast-dump=json`,
//!   the candidate frontend) in
//!   `infrastructure::verification::c_frontend`, with integer
//!   promotions and usual arithmetic conversions modelled from
//!   the fixed target data model. Signed overflow is undefined
//!   behaviour: it is a validity guard, never a modelled result.
//!   C++ and pointer/memory fragments are separate evolutions.
//! - `typescript-scalar-v1` ([`TYPESCRIPT_PROFILE_ID`], AFV-15):
//!   the common TypeScript/JavaScript profile. Pure functions
//!   over `bigint` (exact), safe-integer `number` (the exact
//!   fragment only) and `boolean`, lowered by the pure
//!   tree-sitter frontend in
//!   `infrastructure::verification::typescript_frontend`.
//!   TypeScript annotations and JSDoc types are published as
//!   runtime *hypotheses*, never runtime guarantees; the
//!   TypeScript Compiler API is a candidate identity/type
//!   producer whose pinned resolution can be joined as a sidecar
//!   (`TypeScriptTranslationMeta::compiler_api`), and Node is
//!   the conformance oracle in tests only — analysis executes
//!   no user code. `NaN`/`Infinity`, coercions, loose equality,
//!   `null`/`undefined` values and dynamic patterns are gaps.

use serde::{Deserialize, Serialize};

use super::types::PROFILE_ID;

/// Profile identifier of the Go scalar fragment (AFV-12).
pub const GO_PROFILE_ID: &str = "go-scalar-v1";

/// Go toolchain pin the Go frontend conformance corpus was run
/// against (`go version` at corpus time).
pub const GO_VERSION_PIN: &str = "go1.27.5";

/// `golang.org/x/tools` pin providing `go/packages` and `go/ssa` in
/// the Go frontend module (`crates/cognicode-core/go-frontend`).
pub const GO_XTOOLS_VERSION_PIN: &str = "v0.54.0";

/// Default build tags of the Go profile: none. The frontend accepts
/// tags explicitly and records them in its translation output.
pub const GO_BUILD_TAGS: &[&str] = &[];

/// Profile identifier of the Kotlin scalar fragment (AFV-13).
pub const KOTLIN_PROFILE_ID: &str = "kotlin-scalar-v1";

/// Kotlin compiler pin the Kotlin profile conformance corpus was run
/// against: the last stable 2.2.x release (`kotlinc -version` reports
/// `kotlinc-jvm 2.2.21`).
pub const KOTLIN_VERSION_PIN: &str = "2.2.21";

/// SHA-256 (hex) of the official `kotlin-compiler-2.2.21.zip`
/// distribution from the JetBrains/kotlin `v2.2.21` release, verified
/// against the release's published `.sha256` file at download time.
/// The distribution is a conformance oracle only; it is never a
/// runtime dependency of the profile.
pub const KOTLIN_DISTRIBUTION_SHA256: &str =
    "a623871f1cd9c938946948b70ef9170879f0758043885bbd30c32f024e511714";

/// JDK pin the conformance corpus ran under (Temurin `java -version`
/// at corpus time): `kotlinc-jvm 2.2.21 (JRE 25.0.4.1+1-LTS)`.
pub const KOTLIN_JAVA_VERSION_PIN: &str = "25.0.4.1";

/// Default JVM target of the Kotlin profile when a module
/// configuration does not name one explicitly.
pub const KOTLIN_DEFAULT_JVM_TARGET: &str = "17";
/// Profile identifier of the Python scalar fragment (AFV-14).
pub const PYTHON_PROFILE_ID: &str = "python-scalar-v1";

/// CPython version the Python conformance corpus (native-execution
/// oracle in tests) was run against. The analysis frontend itself
/// never runs Python: it parses with tree-sitter (see
/// [`PYTHON_GRAMMAR_PIN`]), so this pin describes the oracle, not an
/// interpreter dependency of the analyzer.
pub const PYTHON_VERSION_PIN: &str = "3.15.3";

/// `tree-sitter-python` grammar pin of the Python frontend parser.
pub const PYTHON_GRAMMAR_PIN: &str = "tree-sitter-python 0.23.6";

/// Profile identifier of the C scalar fragment (AFV-16).
pub const C_PROFILE_ID: &str = "c-scalar-v1";

/// Clang version pin the C frontend conformance corpus was run
/// against (`clang --version` at corpus time). The frontend is a
/// subprocess candidate (`clang -ast-dump=json`); analysis never
/// executes the analyzed C code.
pub const C_CLANG_VERSION_PIN: &str = "23.1.8";

/// C standard dialect pin of the C profile frontend invocation.
pub const C_STD_PIN: &str = "c11";
/// Profile identifier of the common TypeScript/JavaScript scalar
/// fragment (AFV-15). One profile serves `.ts`/`.tsx` and
/// `.js`/`.jsx`/`.mjs`/`.cjs` sources: TypeScript is the annotated
/// spelling of the same runtime fragment, not a second semantics.
pub const TYPESCRIPT_PROFILE_ID: &str = "typescript-scalar-v1";

/// TypeScript Compiler API pin: the exact `typescript` npm package
/// version the candidate compiler-API producer (sidecar resolution)
/// was run against. Installed only in the harness `TMPDIR`; never
/// a runtime dependency of the analyzer.
///
/// Measured: the `typescript@7.1.2` JS package exposes no compiler
/// API at all (its entry exports only `version` fields; the native
/// port surfaces program APIs solely under
/// `@typescript/native-preview/unstable/*` in a dev build). The
/// candidate producer is therefore pinned to the last stable
/// classic-API line, 5.9.3 (`createProgram` + checker), and the
/// profile records that honestly instead of pretending a stable
/// TS7 API exists. Re-pin when a stable TS7 API ships.
pub const TYPESCRIPT_VERSION_PIN: &str = "5.9.3";

/// Node.js pin of the native-execution oracle corpus (`node
/// --version` at corpus time). Node is the oracle of the JS/TS
/// frontend in tests only; analysis runs no Node and no user code.
pub const NODE_VERSION_PIN: &str = "v25.9.0";

/// `tree-sitter-typescript` grammar pin of the TS frontend parser.
pub const TYPESCRIPT_GRAMMAR_PIN: &str = "tree-sitter-typescript 0.23.2";

/// `tree-sitter-javascript` grammar pin of the JS frontend parser.
pub const JAVASCRIPT_GRAMMAR_PIN: &str = "tree-sitter-javascript 0.23.1";

/// A source language whose scalar functions the backend can check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LanguageId {
    /// Rust (`rust-scalar-v1`, the original frontend).
    #[default]
    Rust,
    /// Go (`go-scalar-v1`, AFV-12).
    Go,
    /// Kotlin (`kotlin-scalar-v1`, AFV-13).
    Kotlin,
    /// Python (`python-scalar-v1`, AFV-14).
    Python,
    /// C (`c-scalar-v1`, AFV-16).
    C,
    /// TypeScript/JavaScript (`typescript-scalar-v1`, AFV-15): one
    /// common profile for both spellings of the runtime fragment.
    /// JavaScript sources publish under this same id — there is no
    /// separate JS semantics to publish.
    TypeScript,
}

impl LanguageId {
    /// Stable lowercase name published in reports.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Rust => "rust",
            Self::Go => "go",
            Self::Kotlin => "kotlin",
            Self::Python => "python",
            Self::C => "c",
            Self::TypeScript => "typescript",
        }
    }

    /// Parse a CLI/API language name (`rust`/`go`/`kotlin`/`python`/`c`/
    /// `typescript`, case-insensitive). `javascript`, `ts` and `js`
    /// are spellings of the same common profile (AFV-15) and parse
    /// to [`LanguageId::TypeScript`].
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "rust" => Some(Self::Rust),
            "go" => Some(Self::Go),
            "kotlin" => Some(Self::Kotlin),
            "python" => Some(Self::Python),
            "c" => Some(Self::C),
            "typescript" | "javascript" | "ts" | "js" => Some(Self::TypeScript),
            _ => None,
        }
    }

    /// The profile id this language publishes.
    #[must_use]
    pub fn profile_id(self) -> &'static str {
        match self {
            Self::Rust => PROFILE_ID,
            Self::Go => GO_PROFILE_ID,
            Self::Kotlin => KOTLIN_PROFILE_ID,
            Self::Python => PYTHON_PROFILE_ID,
            Self::C => C_PROFILE_ID,
            Self::TypeScript => TYPESCRIPT_PROFILE_ID,
        }
    }

    /// Language of a profile id. Unknown profiles conservatively
    /// map to Rust only when they are the Rust profile; anything
    /// else returns `None` so callers never guess.
    #[must_use]
    pub fn from_profile(profile: &str) -> Option<Self> {
        match profile {
            PROFILE_ID => Some(Self::Rust),
            GO_PROFILE_ID => Some(Self::Go),
            KOTLIN_PROFILE_ID => Some(Self::Kotlin),
            PYTHON_PROFILE_ID => Some(Self::Python),
            C_PROFILE_ID => Some(Self::C),
            TYPESCRIPT_PROFILE_ID => Some(Self::TypeScript),
            _ => None,
        }
    }
}

/// One registered language profile: the descriptor external
/// consumers (CLI/MCP/Guard) receive alongside coverage and witness.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LanguageProfile {
    /// Source language.
    pub language: LanguageId,
    /// Fragment profile identifier published in reports.
    pub profile_id: String,
    /// Human-readable fragment summary.
    pub description: String,
    /// Frontend toolchain name (e.g. `go/types+go/ssa`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frontend: Option<String>,
    /// Pinned frontend toolchain version, when the profile has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toolchain_pin: Option<String>,
}

/// Every profile the backend currently serves, in registration
/// order. This is the registry Guard/MCP consult: a language not
/// listed here has no profile and must not be assumed verifiable.
#[must_use]
pub fn registered_profiles() -> Vec<LanguageProfile> {
    vec![
        LanguageProfile {
            language: LanguageId::Rust,
            profile_id: PROFILE_ID.to_string(),
            description: "Rust scalar fragment: free functions/methods over i32/usize/bool/enum \
                          with checked arithmetic, if/match, no loops or calls"
                .to_string(),
            frontend: Some("syn".to_string()),
            toolchain_pin: None,
        },
        LanguageProfile {
            language: LanguageId::Go,
            profile_id: GO_PROFILE_ID.to_string(),
            description: "Go scalar fragment: pure free functions over bool/integer scalars \
                          (fixed widths from go/types for the target GOARCH), + - *, \
                          comparisons, &&/||/!, if/else, value-preserving or guarded \
                          conversions, single scalar result or (scalar, error) with nil \
                          error on every return. Goroutines, channels, maps/slices, \
                          calls, loops, floats and division are gaps, not modelled."
                .to_string(),
            frontend: Some("go/types+go/ssa".to_string()),
            toolchain_pin: Some(format!(
                "{GO_VERSION_PIN} + golang.org/x/tools {GO_XTOOLS_VERSION_PIN}"
            )),
        },
        LanguageProfile {
            language: LanguageId::Kotlin,
            profile_id: KOTLIN_PROFILE_ID.to_string(),
            description: "Kotlin scalar fragment: pure functions over Int/Long/Boolean (nullable only under a null check, elvis or narrowing), + - *, comparisons, &&/||/!, if/when branches, widening conversions identity and narrowing conversions guarded. Loops, calls, division, exceptions, collections and nullable results are gaps, not modelled. K2/FIR is the candidate compiler frontend; this fragment is conformance-tested against kotlinc 2.2.21 native execution and Guard never runs a JVM bridge."
                .to_string(),
            frontend: Some("kotlin-source (K2/FIR candidate)".to_string()),
            toolchain_pin: Some(format!(
                "kotlinc {KOTLIN_VERSION_PIN} (zip sha256 {KOTLIN_DISTRIBUTION_SHA256}) + JDK {KOTLIN_JAVA_VERSION_PIN}, jvmTarget default {KOTLIN_DEFAULT_JVM_TARGET}"
            )),
        },
        LanguageProfile {
            language: LanguageId::Python,
            profile_id: PYTHON_PROFILE_ID.to_string(),
            description: "Python scalar fragment: pure top-level functions over exact int \
                          (mathematical, unbounded: no wrap, no machine bounds) and bool, \
                          + - *, comparisons, and/or/not, if/else/elif, assignments and \
                          explicit raise sites modelled as exceptional paths. int/bool \
                          annotations are recorded assumptions about inputs, never \
                          runtime proofs. Dynamic dispatch (attributes/subscripts), calls \
                          without a contract, undemonstrated runtime types, loops, \
                          division/modulo/power, floats/strings/collections and implicit \
                          None returns are gaps, not modelled. Analysis executes no \
                          user code (pure tree-sitter AST)."
                .to_string(),
            frontend: Some(PYTHON_GRAMMAR_PIN.to_string()),
            toolchain_pin: Some(format!(
                "CPython {PYTHON_VERSION_PIN} oracle + {PYTHON_GRAMMAR_PIN}"
            )),
        },
        LanguageProfile {
            language: LanguageId::C,
            profile_id: C_PROFILE_ID.to_string(),
            description: "C scalar fragment (AFV-16): pure functions over _Bool/integer scalars with fixed target widths (char 8, short 16, int 32, long/long long per data model), integer promotions and usual arithmetic conversions, casts, + - *, comparisons, &&/||/!, unary -, if/else and ?: branches. Checked arithmetic at the common type: signed overflow is UB, modelled as a validity guard \
                          that excludes the input, never as an arbitrary result; unsigned wrap and value-changing conversions are likewise outside the certified subset (guarded encoding admits exactly the value-preserving inputs). Division/modulo, shifts, bitwise ops, pointers/memory, arrays, structs, calls, loops, floats and void returns are gaps, not modelled. Frontend is the Clang AST candidate (clang -ast-dump=json, std c11); analysis executes no analyzed code."
                .to_string(),
            frontend: Some("clang -ast-dump=json".to_string()),
            toolchain_pin: Some(format!("clang {C_CLANG_VERSION_PIN} + -std={C_STD_PIN}")),
        },
        LanguageProfile {
            language: LanguageId::TypeScript,
            profile_id: TYPESCRIPT_PROFILE_ID.to_string(),
            description: "TypeScript/JavaScript scalar fragment (common profile): pure \
                          top-level functions over `bigint` (exact unbounded integer), \
                          safe-integer `number` (integer-valued doubles in \
                          [-(2^53-1), 2^53-1] only, guarded on every intermediate) and \
                          `boolean`; + - *, comparisons, ===/!==, &&/||/!, if/else, \
                          ternary, assignments, single scalar return. Type annotations \
                          and JSDoc types are runtime hypotheses published in the \
                          report, never runtime guarantees. General `number` (fractions, \
                          NaN, Infinity, rounding beyond 2^53), number/bigint mixing, \
                          loose equality and every coercion, null/undefined values, calls, \
                          member access, loops and dynamic dispatch are gaps, not \
                          modelled. Analysis executes no user code (pure tree-sitter AST; \
                          the TypeScript Compiler API resolution is an optional pinned \
                          sidecar, and Node is the test oracle only)"
                .to_string(),
            frontend: Some(format!(
                "{TYPESCRIPT_GRAMMAR_PIN} + {JAVASCRIPT_GRAMMAR_PIN} \
                 (TypeScript Compiler API {TYPESCRIPT_VERSION_PIN} candidate sidecar)"
            )),
            toolchain_pin: Some(format!(
                "TypeScript {TYPESCRIPT_VERSION_PIN} + Node {NODE_VERSION_PIN} oracle + \
                 {TYPESCRIPT_GRAMMAR_PIN} / {JAVASCRIPT_GRAMMAR_PIN}"
            )),
        },
    ]
}

/// Map a Rust-style target triple to the `(GOOS, GOARCH)` pair the Go
/// frontend models machine widths for. Unknown components fall back
/// to `linux`/`amd64` — the recorded target in the report always
/// shows the triple the caller asked for, and the frontend output
/// records the GOOS/GOARCH it actually used.
#[must_use]
pub fn go_target_for_triple(triple: &str) -> (String, String) {
    let goos = if triple.contains("windows") {
        "windows"
    } else if triple.contains("darwin") {
        "darwin"
    } else if triple.contains("freebsd") {
        "freebsd"
    } else {
        "linux"
    };
    let goarch = if triple.contains("aarch64") || triple.contains("arm64") {
        "arm64"
    } else if triple.contains("i686") || triple.contains("i586") || triple.contains("x86_32") {
        "386"
    } else if triple.contains("riscv64") {
        "riscv64"
    } else if triple.contains("powerpc64") {
        "ppc64le"
    } else {
        "amd64"
    };
    (goos.to_string(), goarch.to_string())
}

/// Map a Rust-style target triple to the C frontend's
/// `(clang target triple, long width in bits, char is signed)`
/// data model (AFV-16). `long` is 64-bit on LP64 targets (Linux,
/// macOS) and 32-bit on ILP32/LLP64 targets (32-bit Linux,
/// Windows); plain `char` is unsigned on ARM/AArch64/RISC-V and
/// signed elsewhere. Unknown triples fall back to the host-like
/// LP64 model; the recorded target in the report always shows
/// the triple the caller asked for, and the frontend output
/// records the clang triple and widths it actually used.
#[must_use]
pub fn c_target_for_triple(triple: &str) -> (String, u32, bool) {
    let is_64bit = triple.is_empty()
        || triple.starts_with("x86_64")
        || triple.starts_with("aarch64")
        || triple.starts_with("powerpc64")
        || triple.starts_with("riscv64")
        || triple.starts_with("s390x")
        || triple.contains("64") && !triple.starts_with("i586") && !triple.starts_with("i686");
    let long_width = if triple.contains("windows") || !is_64bit {
        32
    } else {
        64
    };
    let char_signed = !(triple.starts_with("aarch64")
        || triple.starts_with("arm")
        || triple.starts_with("riscv")
        || triple.starts_with("powerpc"));
    let clang_triple = if triple.contains("-pc-windows-") {
        triple.to_string()
    } else if triple.contains("windows") {
        triple
            .replace("windows-gnu", "windows-msvc")
            .replace("windows", "pc-windows-msvc")
    } else if triple.contains("darwin") && !triple.contains("apple") {
        triple.replace("darwin", "apple-darwin")
    } else if triple.is_empty() {
        "x86_64-unknown-linux-gnu".to_string()
    } else {
        triple.to_string()
    };
    (clang_triple, long_width, char_signed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_covers_rust_go_kotlin_python_and_c_with_stable_ids() {
        let profiles = registered_profiles();
        assert_eq!(profiles.len(), 6);
        assert_eq!(profiles[0].profile_id, PROFILE_ID);
        assert_eq!(profiles[0].language, LanguageId::Rust);
        assert_eq!(profiles[1].profile_id, GO_PROFILE_ID);
        assert_eq!(profiles[1].language, LanguageId::Go);
        assert_eq!(profiles[2].profile_id, KOTLIN_PROFILE_ID);
        assert_eq!(profiles[2].language, LanguageId::Kotlin);
        assert_eq!(profiles[3].profile_id, PYTHON_PROFILE_ID);
        assert_eq!(profiles[3].language, LanguageId::Python);
        assert_eq!(profiles[4].profile_id, C_PROFILE_ID);
        assert_eq!(profiles[4].language, LanguageId::C);
        assert_eq!(profiles[5].profile_id, TYPESCRIPT_PROFILE_ID);
        assert_eq!(profiles[5].language, LanguageId::TypeScript);
        assert_eq!(LanguageId::from_profile(PROFILE_ID), Some(LanguageId::Rust));
        assert_eq!(
            LanguageId::from_profile(GO_PROFILE_ID),
            Some(LanguageId::Go)
        );
        assert_eq!(
            LanguageId::from_profile(KOTLIN_PROFILE_ID),
            Some(LanguageId::Kotlin)
        );
        assert_eq!(
            LanguageId::from_profile(PYTHON_PROFILE_ID),
            Some(LanguageId::Python)
        );
        assert_eq!(LanguageId::from_profile(C_PROFILE_ID), Some(LanguageId::C));
        assert_eq!(LanguageId::from_profile("kotlin-scalar-v9"), None);
        assert_eq!(LanguageId::from_profile("python-scalar-v9"), None);
        assert_eq!(LanguageId::from_profile("c-scalar-v9"), None);
        assert_eq!(LanguageId::C.profile_id(), C_PROFILE_ID);
        assert_eq!(LanguageId::C.as_str(), "c");
        assert_eq!(LanguageId::parse("C"), Some(LanguageId::C));
        assert_eq!(
            LanguageId::from_profile(TYPESCRIPT_PROFILE_ID),
            Some(LanguageId::TypeScript)
        );
        assert_eq!(LanguageId::from_profile("typescript-scalar-v9"), None);
        let pin = profiles[2].toolchain_pin.as_deref().expect("kotlin pin");
        assert!(pin.contains(KOTLIN_VERSION_PIN), "{pin}");
        assert!(pin.contains(KOTLIN_DISTRIBUTION_SHA256), "{pin}");
        assert!(pin.contains(KOTLIN_JAVA_VERSION_PIN), "{pin}");
        let pin = profiles[1].toolchain_pin.as_deref().expect("go pin");
        assert!(pin.contains(GO_VERSION_PIN), "{pin}");
        assert!(pin.contains(GO_XTOOLS_VERSION_PIN), "{pin}");
        let python_pin = profiles[3].toolchain_pin.as_deref().expect("python pin");
        assert!(python_pin.contains(PYTHON_VERSION_PIN), "{python_pin}");
        assert!(python_pin.contains(PYTHON_GRAMMAR_PIN), "{python_pin}");
        let c_pin = profiles[4].toolchain_pin.as_deref().expect("c pin");
        assert!(c_pin.contains(C_CLANG_VERSION_PIN), "{c_pin}");
        assert!(c_pin.contains(C_STD_PIN), "{c_pin}");
        assert!(
            profiles[4].description.contains("validity guard"),
            "c description declares UB handling: {}",
            profiles[4].description
        );
        let ts_pin = profiles[5]
            .toolchain_pin
            .as_deref()
            .expect("typescript pin");
        assert!(ts_pin.contains(TYPESCRIPT_VERSION_PIN), "{ts_pin}");
        assert!(ts_pin.contains(NODE_VERSION_PIN), "{ts_pin}");
        assert!(ts_pin.contains(TYPESCRIPT_GRAMMAR_PIN), "{ts_pin}");
        assert!(ts_pin.contains(JAVASCRIPT_GRAMMAR_PIN), "{ts_pin}");
    }

    #[test]
    fn triple_mapping_records_goos_goarch() {
        assert_eq!(
            go_target_for_triple("x86_64-unknown-linux-gnu"),
            ("linux".to_string(), "amd64".to_string())
        );
        assert_eq!(
            go_target_for_triple("aarch64-apple-darwin"),
            ("darwin".to_string(), "arm64".to_string())
        );
        assert_eq!(LanguageId::parse("Go"), Some(LanguageId::Go));
        assert_eq!(LanguageId::parse("Kotlin"), Some(LanguageId::Kotlin));
        assert_eq!(LanguageId::parse("rust"), Some(LanguageId::Rust));
        assert_eq!(LanguageId::parse("python"), Some(LanguageId::Python));
        assert_eq!(LanguageId::Python.as_str(), "python");
        assert_eq!(
            LanguageId::parse("TypeScript"),
            Some(LanguageId::TypeScript)
        );
        assert_eq!(
            LanguageId::parse("javascript"),
            Some(LanguageId::TypeScript)
        );
        assert_eq!(LanguageId::parse("ts"), Some(LanguageId::TypeScript));
        assert_eq!(LanguageId::parse("js"), Some(LanguageId::TypeScript));
        assert_eq!(LanguageId::TypeScript.as_str(), "typescript");
        assert_eq!(LanguageId::TypeScript.profile_id(), TYPESCRIPT_PROFILE_ID);
    }

    #[test]
    fn c_triple_mapping_records_data_model() {
        assert_eq!(
            c_target_for_triple("x86_64-unknown-linux-gnu"),
            ("x86_64-unknown-linux-gnu".to_string(), 64, true)
        );
        assert_eq!(
            c_target_for_triple("aarch64-apple-darwin"),
            ("aarch64-apple-darwin".to_string(), 64, false)
        );
        assert_eq!(
            c_target_for_triple("x86_64-pc-windows-msvc"),
            ("x86_64-pc-windows-msvc".to_string(), 32, true)
        );
        assert_eq!(
            c_target_for_triple("i686-unknown-linux-gnu"),
            ("i686-unknown-linux-gnu".to_string(), 32, true)
        );
    }
}
