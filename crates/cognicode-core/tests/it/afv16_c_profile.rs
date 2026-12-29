//! AFV-16 (CGH-374): C profile conformance over the shared scalar
//! backend (same contract checker and BMC engine as Rust/Go/
//! Kotlin/Python).
//!
//! The C frontend is the Clang AST candidate
//! (`clang -ast-dump=json` subprocess): analysis only parses and
//! type-checks; no analyzed C code is compiled to an executable
//! or run. Native execution appears only here, as the test-harness
//! oracle over fixtures authored by this file, and only on inputs
//! where the C behaviour is defined:
//!
//! - concrete model evaluation vs native execution — arithmetic,
//!   integer promotions (`unsigned char`/`short` lifted to `int`),
//!   usual arithmetic conversions (signed/unsigned mixes, LP64
//!   `long`), casts (widening, guarded narrowing, `_Bool`),
//!   branches, ternary, compound assignment and boundary inputs
//!   that stay inside the signed range;
//! - UB validity oracle: signed overflow is undefined behaviour
//!   in C, so it is never executed as ground truth. An
//!   independent semantic oracle in this file (mathematical
//!   `i128` arithmetic plus representability in the result type)
//!   classifies every grid input as defined or UB; the model must
//!   return the mathematical value exactly on the defined inputs
//!   and `PanicOverflow` (a validity exclusion, never a value)
//!   exactly on the UB inputs. Unsigned wrap and value-changing
//!   conversions are defined in C but outside the certified
//!   subset: the oracle asserts the same exclusion there and the
//!   native wrapped value is never asserted as a model result;
//! - contract verdicts and BMC step fixtures (correct, `<=`
//!   mutant, inert return) through the shared backend, plus
//!   witness replay: a refutation witness is re-evaluated
//!   concretely over the original typed body and must violate
//!   the postcondition on a defined input;
//! - gaps: pointers, floats, loops, calls, division, shifts,
//!   aggregates, `void` returns, fall-off-the-end and
//!   uninitialized reads are refused as `Unsupported` (or a loud
//!   parse error) with no body and no report.
//!
//! Tests needing Clang skip themselves loudly when `clang` is
//! unavailable; the version pin is asserted against
//! `clang --version` when the toolchain is present.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Command;
use std::time::Instant;

use cognicode_core::application::verification::verify_c_symbol;
use cognicode_core::domain::verification::port::{ProviderError, SourceFile};
use cognicode_core::domain::verification::{
    BmcSpec, BmcState, C_CLANG_VERSION_PIN, C_PROFILE_ID, C_STD_PIN, EvalError, LanguageId,
    LogicalState, ScalarType, TypedBody, TypedBodyProvider, Value, c_target_for_triple, check_bmc,
    eval_body, parse_bmc_expr, registered_profiles,
};
use cognicode_core::infrastructure::verification::{
    CScalarBodyProvider, CTranslationMeta, default_solver, has_real_solver,
};

const TARGET: &str = "x86_64-unknown-linux-gnu";

const CORPUS_SRC: &str = r#"#include <stdint.h>

int add(int x, int y) { return x + y; }
int sub_mul(int x, int y) { return (x - y) * 2; }
int step(int used, int limit) {
    if (used < limit) {
        return used + 1;
    }
    return used;
}
int step_edge(int used, int limit) {
    if (used <= limit) {
        return used + 1;
    }
    return used;
}
int step_idle(int used, int limit) { return used; }
int negate(int x) { return -x; }
int neg_small(signed char x) { return -x; }
unsigned char char_wide(unsigned char a, unsigned char b) { return a + b; }
int promote_short(short a, short b) { return a + b; }
int lt_mixed(int x, unsigned int y) { return x < y; }
int cast_narrow(long x) { return (int)x; }
long widen(int x) { return x; }
long mix_ul(unsigned int a, long b) { return a + b; }
unsigned int inc_u32(unsigned int x) { return x + 1u; }
_Bool to_bool(int x) { return (_Bool)x; }
int to_int(_Bool b) { return b; }
_Bool both(_Bool a, _Bool b) { return (a && b) || !a; }
int pick(int c, int a, int b) { return c ? a : b; }
int classify(int n) {
    if (n < 0) {
        return -1;
    } else if (n == 0) {
        return 0;
    } else {
        return 1;
    }
}
int bump(int x) {
    int y = x;
    y += 5;
    return y;
}
"#;

const GAPS_SRC: &str = r#"static int helper(int x) { return x + 1; }

int deref_ptr(int *p) { return *p; }
double float_fn(double x) { return x + 1.0; }
int loop_fn(int n) {
    int s = 0;
    for (int i = 0; i < n; i++) {
        s += i;
    }
    return s;
}
int call_fn(int x) { return helper(x); }
int div_fn(int x, int y) { return x / y; }
int shift_fn(int x, unsigned int y) { return x << y; }
int bitand_fn(int x, int y) { return x & y; }
int array_fn(int a[]) { return a[0]; }
struct Point { int x; };
int struct_fn(struct Point p) { return p.x; }
void void_fn(int x) { (void)x; }
int falloff_fn(int x) {
    if (x > 0) {
        return x;
    }
}
int uninit_fn(int x) {
    int y;
    return y + x;
}
int incr_fn(int x) {
    x++;
    return x;
}
"#;

fn src(text: &str) -> Vec<SourceFile> {
    vec![SourceFile {
        path: "corpus.c".to_string(),
        text: text.to_string(),
    }]
}

fn clang_bin() -> Option<String> {
    if let Ok(bin) = std::env::var("COGNICODE_CLANG")
        && !bin.is_empty()
    {
        return Some(bin);
    }
    let ok = Command::new("clang")
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    ok.then(|| "clang".to_string())
}

fn provider() -> Option<CScalarBodyProvider> {
    clang_bin().map(|bin| CScalarBodyProvider::new(bin).with_target(TARGET))
}

fn load(text: &str, symbol: &str) -> Result<TypedBody, ProviderError> {
    let provider = provider().expect("clang required by load helper");
    provider.load(&src(text), symbol)
}

fn load_meta(
    provider: &CScalarBodyProvider,
    text: &str,
    symbol: &str,
) -> Result<(TypedBody, CTranslationMeta), ProviderError> {
    provider.load_with_meta(&src(text), symbol)
}

/// Seed model inputs from the body's own parameter types, so a
/// case cannot silently use the wrong machine width.
fn seed(body: &TypedBody, pairs: &[(&str, i128)]) -> BTreeMap<String, Value> {
    pairs
        .iter()
        .map(|(name, value)| {
            let ty = body
                .params
                .iter()
                .find(|p| p.name == *name)
                .unwrap_or_else(|| panic!("param {name} of {}", body.symbol))
                .ty
                .clone();
            (name.to_string(), Value::Int(*value, ty))
        })
        .collect()
}

#[test]
fn profile_registry_publishes_c_with_pinned_versions() {
    let profiles = registered_profiles();
    let c = profiles
        .iter()
        .find(|p| p.language == LanguageId::C)
        .expect("c profile registered");
    assert_eq!(c.profile_id, C_PROFILE_ID);
    assert_eq!(LanguageId::from_profile(C_PROFILE_ID), Some(LanguageId::C));
    assert_eq!(LanguageId::C.profile_id(), C_PROFILE_ID);
    assert_eq!(LanguageId::parse("c"), Some(LanguageId::C));
    let pin = c.toolchain_pin.as_deref().expect("c pin");
    assert!(pin.contains(C_CLANG_VERSION_PIN), "{pin}");
    assert!(pin.contains(C_STD_PIN), "{pin}");
    assert!(
        c.description.contains("validity guard"),
        "description declares UB handling: {}",
        c.description
    );
    assert!(
        c.description.contains("promotions"),
        "description declares promotions: {}",
        c.description
    );
    assert_eq!(
        c_target_for_triple("x86_64-unknown-linux-gnu"),
        ("x86_64-unknown-linux-gnu".to_string(), 64, true)
    );
    assert_eq!(
        c_target_for_triple("x86_64-pc-windows-msvc"),
        ("x86_64-pc-windows-msvc".to_string(), 32, true)
    );
    assert_eq!(
        c_target_for_triple("aarch64-apple-darwin"),
        ("aarch64-apple-darwin".to_string(), 64, false)
    );
}

#[test]
fn identity_resolution_target_model_and_snapshot_digest() {
    let Some(provider) = provider() else {
        eprintln!("SKIP: clang unavailable");
        return;
    };
    let (body, meta) = load_meta(&provider, CORPUS_SRC, "corpus.step").expect("qualified load");
    assert_eq!(body.symbol, "corpus.step");
    assert_eq!(body.profile, C_PROFILE_ID);
    assert_eq!(body.params.len(), 2);
    assert_eq!(body.params[0].ty, ScalarType::I32);
    assert_eq!(body.return_type, ScalarType::I32);
    assert_eq!(body.file, "corpus.c");
    let step_line = CORPUS_SRC
        .lines()
        .position(|l| l.starts_with("int step("))
        .expect("step def line")
        + 1;
    assert_eq!(body.span.start_line as usize, step_line);
    assert_eq!(body.params[0].span.start_line as usize, step_line);

    // The recorded target and the data model actually used.
    assert_eq!(meta.target, TARGET);
    assert_eq!(meta.clang_target, "x86_64-unknown-linux-gnu");
    assert_eq!(meta.long_width, 64);
    assert!(meta.char_signed);
    assert_eq!(meta.std, C_STD_PIN);
    assert!(
        meta.clang_version.contains(C_CLANG_VERSION_PIN),
        "clang pin {} must match the binary: {}",
        C_CLANG_VERSION_PIN,
        meta.clang_version
    );
    assert!(
        meta.files
            .iter()
            .any(|(p, d)| p == "corpus.c" && d.len() == 64),
        "snapshot digests: {:?}",
        meta.files
    );

    // Bare name resolves when unambiguous; same snapshot is the
    // same identity, changed text is a different digest.
    let bare = load(CORPUS_SRC, "step").expect("bare load");
    assert_eq!(bare.symbol, "corpus.step");
    assert_eq!(bare.body_digest, body.body_digest);
    let changed = CORPUS_SRC.replace("return used + 1;", "return used + 2;");
    let changed_body = load(&changed, "corpus.step").expect("changed loads");
    assert_ne!(changed_body.body_digest, body.body_digest);

    // Promotions and guarded casts are counted as cost evidence:
    // `signed char` negation promotes to int; `(int)long` narrows
    // under the guard; `unsigned char` addition promotes.
    let (_, neg_meta) =
        load_meta(&provider, CORPUS_SRC, "corpus.neg_small").expect("neg_small meta");
    assert!(
        neg_meta.promotions >= 1,
        "signed char promotion counted: {neg_meta:?}"
    );
    let (_, cast_meta) = load_meta(&provider, CORPUS_SRC, "corpus.cast_narrow").expect("cast meta");
    assert!(
        cast_meta.guarded_conversions >= 1,
        "narrowing cast guarded: {cast_meta:?}"
    );
    let (_, wide_meta) =
        load_meta(&provider, CORPUS_SRC, "corpus.char_wide").expect("char_wide meta");
    assert!(
        wide_meta.promotions >= 1,
        "unsigned char promotion counted: {wide_meta:?}"
    );

    // Widths come from the target model, not from the host:
    // under a windows (LLP64) triple `long` is 32 bits.
    let win =
        CScalarBodyProvider::new(clang_bin().expect("clang")).with_target("x86_64-pc-windows-msvc");
    let win_src = "long id_long(long x) { return x; }\nint id_int(int x) { return x; }\n";
    let (win_body, win_meta) =
        load_meta(&win, win_src, "id_long").expect("windows-target load needs no SDK headers");
    assert_eq!(win_meta.long_width, 32);
    assert_eq!(win_meta.clang_target, "x86_64-pc-windows-msvc");
    assert_eq!(win_body.params[0].ty, ScalarType::I32);
    assert_eq!(win_body.return_type, ScalarType::I32);

    // Missing/wrong identity is NotFound, never a guess.
    for symbol in ["other.step", "corpus.nope", "nope"] {
        assert!(
            matches!(
                load(CORPUS_SRC, symbol),
                Err(ProviderError::NotFound { .. })
            ),
            "{symbol} must be NotFound"
        );
    }

    // Two modules defining the same bare name: Ambiguous; the
    // qualified form still resolves exactly one.
    let two = vec![
        SourceFile {
            path: "a.c".to_string(),
            text: "int f(int x) { return x; }\n".to_string(),
        },
        SourceFile {
            path: "b.c".to_string(),
            text: "int f(int x) { return x + 1; }\n".to_string(),
        },
    ];
    assert!(matches!(
        provider.load(&two, "f"),
        Err(ProviderError::Ambiguous { .. })
    ));
    let qualified = provider.load(&two, "b.f").expect("qualified resolves");
    assert_eq!(qualified.symbol, "b.f");
}

#[test]
fn gaps_are_unsupported_without_body_or_report() {
    let Some(provider) = provider() else {
        eprintln!("SKIP: clang unavailable");
        return;
    };
    let _ = provider;
    let gaps = vec![SourceFile {
        path: "gaps.c".to_string(),
        text: GAPS_SRC.to_string(),
    }];
    for (func, needle) in [
        ("deref_ptr", "outside"),
        ("float_fn", "outside"),
        ("loop_fn", "loops are outside"),
        ("call_fn", "call without a contract"),
        ("div_fn", "is outside"),
        ("shift_fn", "is outside"),
        ("bitand_fn", "is outside"),
        ("array_fn", "outside"),
        ("struct_fn", "outside"),
        ("void_fn", "outside"),
        ("falloff_fn", "fall off"),
        ("uninit_fn", "indeterminate"),
        ("incr_fn", "outside"),
    ] {
        let symbol = format!("gaps.{func}");
        let loaded = provider.load(&gaps, &symbol);
        let err = loaded.expect_err(&format!("{func} must be a gap"));
        match &err {
            ProviderError::Unsupported { construct, .. } => {
                assert!(
                    construct.to_lowercase().contains(needle),
                    "{func}: construct `{construct}` must mention `{needle}`"
                );
            }
            other => panic!("{func}: expected Unsupported gap, got {other:?}"),
        }
        let verdict = verify_c_symbol(
            &gaps,
            &symbol,
            "true",
            "out == out",
            TARGET,
            default_solver().as_ref(),
            5_000,
        );
        assert!(verdict.is_err(), "{func}: gap must not produce a report");
    }

    // Syntactically broken C is a loud Parse error from the
    // Clang candidate, never a body.
    let err =
        load("int broken( { return 1; }\n", "broken").expect_err("broken source must not load");
    assert!(
        matches!(err, ProviderError::Parse { .. }),
        "expected Parse, got {err:?}"
    );
}

const RUNNER_SRC: &str = r#"#include <stdio.h>
#include <limits.h>

int add(int x, int y);
int sub_mul(int x, int y);
int step(int used, int limit);
int step_edge(int used, int limit);
int step_idle(int used, int limit);
int negate(int x);
int neg_small(signed char x);
unsigned char char_wide(unsigned char a, unsigned char b);
int promote_short(short a, short b);
int lt_mixed(int x, unsigned int y);
int cast_narrow(long x);
long widen(int x);
long mix_ul(unsigned int a, long b);
unsigned int inc_u32(unsigned int x);
_Bool to_bool(int x);
int to_int(_Bool b);
_Bool both(_Bool a, _Bool b);
int pick(int c, int a, int b);
int classify(int n);
int bump(int x);

int main(void) {
    printf("add_2_3 %lld\n", (long long)add(2, 3));
    printf("add_neg5_5 %lld\n", (long long)add(-5, 5));
    printf("add_maxm1_1 %lld\n", (long long)add(INT_MAX - 1, 1));
    printf("add_minp1_m1 %lld\n", (long long)add(INT_MIN + 1, -1));
    printf("submul_5_2 %lld\n", (long long)sub_mul(5, 2));
    printf("submul_0_3 %lld\n", (long long)sub_mul(0, 3));
    printf("step_0_1 %lld\n", (long long)step(0, 1));
    printf("step_1_1 %lld\n", (long long)step(1, 1));
    printf("step_maxm1_max %lld\n", (long long)step(INT_MAX - 1, INT_MAX));
    printf("stepedge_1_1 %lld\n", (long long)step_edge(1, 1));
    printf("stepidle_0_5 %lld\n", (long long)step_idle(0, 5));
    printf("negate_m5 %lld\n", (long long)negate(-5));
    printf("negate_minp1 %lld\n", (long long)negate(INT_MIN + 1));
    printf("negsmall_m128 %lld\n", (long long)neg_small(-128));
    printf("negsmall_127 %lld\n", (long long)neg_small(127));
    printf("charwide_200_50 %lld\n", (long long)char_wide(200, 50));
    printf("charwide_255_0 %lld\n", (long long)char_wide(255, 0));
    printf("promshort_30k %lld\n", (long long)promote_short(30000, 30000));
    printf("ltmix_0_1 %lld\n", (long long)lt_mixed(0, 1u));
    printf("ltmix_5_3 %lld\n", (long long)lt_mixed(5, 3u));
    printf("ltmix_3_3 %lld\n", (long long)lt_mixed(3, 3u));
    printf("castnarrow_100k %lld\n", (long long)cast_narrow(100000L));
    printf("castnarrow_m100k %lld\n", (long long)cast_narrow(-100000L));
    printf("castnarrow_max %lld\n", (long long)cast_narrow((long)INT_MAX));
    printf("widen_m5 %lld\n", (long long)widen(-5));
    printf("mixul_big_m1 %lld\n", (long long)mix_ul(4000000000u, -1L));
    printf("incu32_41 %lld\n", (long long)inc_u32(41u));
    printf("tobool_5 %lld\n", (long long)to_bool(5));
    printf("tobool_0 %lld\n", (long long)to_bool(0));
    printf("tobool_m3 %lld\n", (long long)to_bool(-3));
    printf("toint_t %lld\n", (long long)to_int(1));
    printf("toint_f %lld\n", (long long)to_int(0));
    printf("both_tt %lld\n", (long long)both(1, 1));
    printf("both_tf %lld\n", (long long)both(1, 0));
    printf("both_ft %lld\n", (long long)both(0, 1));
    printf("both_ff %lld\n", (long long)both(0, 0));
    printf("pick_t %lld\n", (long long)pick(1, 7, 9));
    printf("pick_f %lld\n", (long long)pick(0, 7, 9));
    printf("classify_neg %lld\n", (long long)classify(-7));
    printf("classify_zero %lld\n", (long long)classify(0));
    printf("classify_pos %lld\n", (long long)classify(9));
    printf("bump_10 %lld\n", (long long)bump(10));
    return 0;
}
"#;

fn run_native() -> BTreeMap<String, i128> {
    let clang = clang_bin().expect("clang for native run");
    let dir: PathBuf =
        std::env::temp_dir().join(format!("cognicode-c374-native-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("native dir");
    std::fs::write(dir.join("corpus.c"), CORPUS_SRC).expect("corpus.c");
    std::fs::write(dir.join("runner.c"), RUNNER_SRC).expect("runner.c");
    let exe = dir.join("runner");
    let build = Command::new(&clang)
        .args(["-std=c11", "-O0"])
        .arg(dir.join("corpus.c"))
        .arg(dir.join("runner.c"))
        .arg("-o")
        .arg(&exe)
        .output()
        .expect("clang native build");
    assert!(
        build.status.success(),
        "native build failed: {}",
        String::from_utf8_lossy(&build.stderr)
    );
    let output = Command::new(&exe).output().expect("native runner");
    assert!(
        output.status.success(),
        "native runner failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8_lossy(&output.stdout);
    let mut map = BTreeMap::new();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        if let (Some(k), Some(v)) = (parts.next(), parts.next()) {
            map.insert(
                k.to_string(),
                v.parse::<i128>()
                    .unwrap_or_else(|e| panic!("native {k} not an integer: {e}")),
            );
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    map
}

#[test]
fn native_execution_matches_model_on_defined_inputs_only() {
    if provider().is_none() {
        eprintln!("SKIP: clang unavailable");
        return;
    }
    let started = Instant::now();
    let native = run_native();
    // (label, symbol, inputs) — every input is defined C behaviour:
    // no signed overflow is ever executed natively in this corpus.
    type NativeCase<'a> = (&'a str, &'a str, Vec<(&'a str, i128)>);
    let cases: Vec<NativeCase<'_>> = vec![
        ("add_2_3", "add", vec![("x", 2), ("y", 3)]),
        ("add_neg5_5", "add", vec![("x", -5), ("y", 5)]),
        ("add_maxm1_1", "add", vec![("x", 2_147_483_646), ("y", 1)]),
        (
            "add_minp1_m1",
            "add",
            vec![("x", -2_147_483_647), ("y", -1)],
        ),
        ("submul_5_2", "sub_mul", vec![("x", 5), ("y", 2)]),
        ("submul_0_3", "sub_mul", vec![("x", 0), ("y", 3)]),
        ("step_0_1", "step", vec![("used", 0), ("limit", 1)]),
        ("step_1_1", "step", vec![("used", 1), ("limit", 1)]),
        (
            "step_maxm1_max",
            "step",
            vec![("used", 2_147_483_646), ("limit", 2_147_483_647)],
        ),
        ("stepedge_1_1", "step_edge", vec![("used", 1), ("limit", 1)]),
        ("stepidle_0_5", "step_idle", vec![("used", 0), ("limit", 5)]),
        ("negate_m5", "negate", vec![("x", -5)]),
        ("negate_minp1", "negate", vec![("x", -2_147_483_647)]),
        // Frontier promotion: -(-128) is defined in C because the
        // operand promotes to int before negation.
        ("negsmall_m128", "neg_small", vec![("x", -128)]),
        ("negsmall_127", "neg_small", vec![("x", 127)]),
        // Frontier promotion: unsigned char operands promote to
        // int, so 200 + 50 is int arithmetic, not u8 wrap.
        ("charwide_200_50", "char_wide", vec![("a", 200), ("b", 50)]),
        ("charwide_255_0", "char_wide", vec![("a", 255), ("b", 0)]),
        (
            "promshort_30k",
            "promote_short",
            vec![("a", 30_000), ("b", 30_000)],
        ),
        ("ltmix_0_1", "lt_mixed", vec![("x", 0), ("y", 1)]),
        ("ltmix_5_3", "lt_mixed", vec![("x", 5), ("y", 3)]),
        ("ltmix_3_3", "lt_mixed", vec![("x", 3), ("y", 3)]),
        ("castnarrow_100k", "cast_narrow", vec![("x", 100_000)]),
        ("castnarrow_m100k", "cast_narrow", vec![("x", -100_000)]),
        ("castnarrow_max", "cast_narrow", vec![("x", 2_147_483_647)]),
        ("widen_m5", "widen", vec![("x", -5)]),
        // LP64 usual conversions: unsigned int + long -> long.
        (
            "mixul_big_m1",
            "mix_ul",
            vec![("a", 4_000_000_000), ("b", -1)],
        ),
        ("incu32_41", "inc_u32", vec![("x", 41)]),
        ("tobool_5", "to_bool", vec![("x", 5)]),
        ("tobool_0", "to_bool", vec![("x", 0)]),
        ("tobool_m3", "to_bool", vec![("x", -3)]),
        ("toint_t", "to_int", vec![("b", 1)]),
        ("toint_f", "to_int", vec![("b", 0)]),
        ("both_tt", "both", vec![("a", 1), ("b", 1)]),
        ("both_tf", "both", vec![("a", 1), ("b", 0)]),
        ("both_ft", "both", vec![("a", 0), ("b", 1)]),
        ("both_ff", "both", vec![("a", 0), ("b", 0)]),
        ("pick_t", "pick", vec![("c", 1), ("a", 7), ("b", 9)]),
        ("pick_f", "pick", vec![("c", 0), ("a", 7), ("b", 9)]),
        ("classify_neg", "classify", vec![("n", -7)]),
        ("classify_zero", "classify", vec![("n", 0)]),
        ("classify_pos", "classify", vec![("n", 9)]),
        ("bump_10", "bump", vec![("x", 10)]),
    ];
    let mut matched = 0usize;
    for (label, func, pairs) in &cases {
        let body = load(CORPUS_SRC, &format!("corpus.{func}")).expect("loads");
        let got = eval_body(&body, &seed(&body, pairs))
            .unwrap_or_else(|e| panic!("{label}: model must evaluate a defined input: {e}"));
        assert_eq!(
            got.as_int(),
            *native
                .get(*label)
                .unwrap_or_else(|| panic!("native label {label} missing: {native:?}")),
            "{label}: native C vs model"
        );
        matched += 1;
    }
    eprintln!(
        "AFV-16 conformance: {matched} native-vs-model cases matched on defined inputs \
         (promotions, usual conversions, casts, branches, boundaries) in {:?}",
        started.elapsed()
    );
    assert_eq!(matched, cases.len());
}

/// Semantic validity oracle (independent of both the frontend
/// and native execution): mathematical `i128` value plus
/// representability in the C result type. Signed overflow is
/// UB in C — defined here purely as a predicate, never executed.
/// Unsigned wrap / value-changing conversions are defined C
/// behaviour outside the certified subset: the predicate is
/// representability, and the model must exclude those inputs
/// instead of returning the wrapped native value.
fn in_range(value: i128, ty: ScalarType) -> bool {
    let (min, max) = ty.range();
    value >= min && value <= max
}

fn assert_validity(func: &str, pairs: &[(&str, i128)], math: i128, result_ty: &ScalarType) {
    let body = load(CORPUS_SRC, &format!("corpus.{func}")).expect("loads");
    let defined = in_range(math, result_ty.clone());
    match eval_body(&body, &seed(&body, pairs)) {
        Ok(v) => {
            assert!(
                defined,
                "{func} {pairs:?}: model returned {v:?} for an invalid input (math {math})"
            );
            assert_eq!(v.as_int(), math, "{func} {pairs:?}: defined value");
        }
        Err(EvalError::PanicOverflow { .. }) => {
            assert!(
                !defined,
                "{func} {pairs:?}: model excluded a defined input (math {math} in {result_ty:?})"
            );
        }
        Err(other) => panic!("{func} {pairs:?}: unexpected eval outcome {other:?}"),
    }
}

#[test]
fn ub_is_a_validity_condition_checked_by_semantic_oracle_never_executed() {
    if provider().is_none() {
        eprintln!("SKIP: clang unavailable");
        return;
    }
    let i32t = ScalarType::I32;
    let i32_grid = [
        i32::MIN as i128,
        i32::MIN as i128 + 1,
        -1,
        0,
        1,
        i32::MAX as i128 - 1,
        i32::MAX as i128,
    ];
    let mut checked = 0usize;
    // add/sub_mul/negate: signed overflow (UB) iff the
    // mathematical result leaves the i32 range.
    for &x in &i32_grid {
        for &y in &i32_grid {
            assert_validity("add", &[("x", x), ("y", y)], x + y, &i32t);
            assert_validity("sub_mul", &[("x", x), ("y", y)], (x - y) * 2, &i32t);
            checked += 2;
        }
        assert_validity("negate", &[("x", x)], -x, &i32t);
        checked += 1;
    }
    // Promoted negation: every signed char input is defined
    // (the operand promotes to int first), including -128.
    for &x in &[-128i128, -1, 0, 1, 127] {
        assert_validity("neg_small", &[("x", x)], -x, &i32t);
        checked += 1;
    }
    // Narrowing cast (int)long: the profile admits exactly the
    // representable inputs; others are validity-excluded (in C
    // the conversion is implementation-defined, never UB here).
    for &x in &[
        i32::MIN as i128 - 1,
        i32::MIN as i128,
        -100_000,
        0,
        100_000,
        i32::MAX as i128,
        i32::MAX as i128 + 1,
        4_000_000_000,
    ] {
        assert_validity("cast_narrow", &[("x", x)], x, &i32t);
        checked += 1;
    }
    // Unsigned-char return conversion: promoted int sum must
    // fit u8 for the certified subset (native C would wrap).
    for &(a, b) in &[(0i128, 0i128), (200, 50), (255, 0), (200, 100), (255, 255)] {
        assert_validity("char_wide", &[("a", a), ("b", b)], a + b, &ScalarType::U8);
        checked += 1;
    }
    // Unsigned increment at UINT_MAX wraps natively (defined
    // C); the profile validity predicate excludes it.
    for &x in &[0i128, 41, u32::MAX as i128 - 1, u32::MAX as i128] {
        assert_validity("inc_u32", &[("x", x)], x + 1, &ScalarType::U32);
        checked += 1;
    }
    // Signed-to-unsigned usual conversion: a negative x has no
    // value-preserving unsigned representation, so the profile
    // excludes the input (C defines the modulo conversion; the
    // wrapped comparison result is declared outside the subset
    // and is never asserted as a model outcome). Non-negative
    // frontier cases are defined and literal above.
    let body = load(CORPUS_SRC, "corpus.lt_mixed").expect("lt loads");
    let neg = eval_body(&body, &seed(&body, &[("x", -1), ("y", 1)]));
    assert!(
        matches!(neg, Err(EvalError::PanicOverflow { .. })),
        "lt_mixed(-1, 1u) must be validity-excluded, got {neg:?}"
    );
    checked += 1;
    eprintln!("AFV-16 UB/validity oracle: {checked} grid inputs classified without executing UB");
    assert!(checked >= 128, "oracle grid must be substantial: {checked}");
}

fn parse_witness_int(text: &str) -> Option<i128> {
    let t = text.trim();
    if let Some(inner) = t.strip_prefix("(- ").and_then(|s| s.strip_suffix(')')) {
        inner.trim().parse::<i128>().ok().map(|v| -v)
    } else {
        t.parse::<i128>().ok()
    }
}

#[test]
fn contract_verdict_via_shared_backend_and_witness_replay() {
    if provider().is_none() {
        eprintln!("SKIP: clang unavailable");
        return;
    }
    let sources = src(CORPUS_SRC);
    let solver = default_solver();
    let proved = verify_c_symbol(
        &sources,
        "corpus.step",
        "0 <= used && used <= limit && 1 <= limit && limit <= 1000000",
        "((used < limit && out == used + 1) || (used == limit && out == used))",
        TARGET,
        solver.as_ref(),
        5_000,
    )
    .expect("c report produced");
    assert_eq!(proved.language, LanguageId::C);
    assert_eq!(proved.profile, C_PROFILE_ID);
    assert_eq!(proved.coverage.fragment, C_PROFILE_ID);
    assert!(
        proved
            .coverage
            .overflow_model
            .contains("undefined behaviour"),
        "UB semantics must be declared: {}",
        proved.coverage.overflow_model
    );
    assert!(
        proved
            .assumptions
            .iter()
            .any(|a| a.contains("i32") && a.contains("2147483647")),
        "machine bounds must be explicit: {:?}",
        proved.assumptions
    );

    if !has_real_solver() {
        assert_eq!(proved.logical_state, LogicalState::Unsupported);
        assert_eq!(proved.backend, "none");
        return;
    }
    assert_eq!(
        proved.logical_state,
        LogicalState::ProvedInModel,
        "{proved:?}"
    );

    // Mathematical integers need an overflow-freedom proof: with
    // a bounding precondition `out == x + y` is proved; at the
    // single UB point INT_MAX + 1 the precondition admits no
    // modelled input, so the verdict is Vacuous — the UB input
    // is never proved to return the wrapped value.
    let bounded = verify_c_symbol(
        &sources,
        "corpus.add",
        "0 <= x && x <= 1000000 && 0 <= y && y <= 1000000",
        "out == x + y",
        TARGET,
        solver.as_ref(),
        5_000,
    )
    .expect("bounded report");
    assert_eq!(bounded.logical_state, LogicalState::ProvedInModel);

    let ub_point = verify_c_symbol(
        &sources,
        "corpus.add",
        "x == 2147483647 && y == 1",
        "out == x + y",
        TARGET,
        solver.as_ref(),
        5_000,
    )
    .expect("ub point report");
    assert_eq!(
        ub_point.logical_state,
        LogicalState::Vacuous,
        "UB point must not be proved: {ub_point:?}"
    );

    // Refutation + replay over the original implementation: the
    // witness is a defined input of the C body, re-evaluated
    // concretely through the typed body (never by executing the
    // analyzed C), and it concretely violates the postcondition.
    let refuted = verify_c_symbol(
        &sources,
        "corpus.step",
        "used < limit",
        "out == used",
        TARGET,
        solver.as_ref(),
        5_000,
    )
    .expect("refutation report");
    assert_eq!(refuted.logical_state, LogicalState::RefutedInModel);
    let witness = refuted.witness.expect("witness published for C");
    let body = load(CORPUS_SRC, "corpus.step").expect("loads");
    let w_used = witness
        .get("used")
        .and_then(|v| parse_witness_int(v))
        .expect("witness used parses");
    let w_limit = witness
        .get("limit")
        .and_then(|v| parse_witness_int(v))
        .expect("witness limit parses");
    assert!(w_used < w_limit, "witness must satisfy pre: {witness:?}");
    let replayed = eval_body(&body, &seed(&body, &[("used", w_used), ("limit", w_limit)]))
        .expect("witness replay is a defined input");
    assert_ne!(
        replayed.as_int(),
        w_used,
        "replayed witness must violate `out == used`: {witness:?} -> {replayed:?}"
    );
    assert_eq!(replayed.as_int(), w_used + 1);

    // Vacuity control: contradictory precondition is Vacuous.
    let vacuous = verify_c_symbol(
        &sources,
        "corpus.add",
        "x > 5 && x < 0",
        "out == x + y",
        TARGET,
        solver.as_ref(),
        5_000,
    )
    .expect("vacuous report");
    assert_eq!(vacuous.logical_state, LogicalState::Vacuous);
}

fn bmc_spec(bound: usize, sufficiency: bool, step_property: Option<&str>) -> BmcSpec {
    BmcSpec {
        harness: "c-step".to_string(),
        bound,
        state_var: "used".to_string(),
        initial: parse_bmc_expr("used == 0").unwrap(),
        initial_text: "used == 0".to_string(),
        assumptions: parse_bmc_expr("1 <= limit && limit <= 1000000").unwrap(),
        assumptions_text: "1 <= limit && limit <= 1000000".to_string(),
        invariant: parse_bmc_expr("used >= 0 && used <= limit").unwrap(),
        invariant_text: "used >= 0 && used <= limit".to_string(),
        step_property: step_property.map(|t| parse_bmc_expr(t).unwrap()),
        step_property_text: step_property.map(str::to_string),
        covers: vec![],
        check_sufficiency: sufficiency,
    }
}

#[cfg_attr(not(feature = "smt-z3"), allow(dead_code))]
const PROGRESS: &str = "(used < limit && out == used + 1) || (used == limit && out == used)";

#[cfg(feature = "smt-z3")]
mod with_solver {
    use super::*;
    use cognicode_core::domain::verification::{CoverStatus, Sufficiency};
    use cognicode_core::infrastructure::verification::Z3InProcessSolver;

    fn z3() -> Z3InProcessSolver {
        Z3InProcessSolver::new(5_000)
    }

    #[test]
    fn goods_step_range_and_progress_prove() {
        let Some(provider) = provider() else {
            eprintln!("SKIP: clang unavailable");
            return;
        };
        let body = provider
            .load(&src(CORPUS_SRC), "corpus.step")
            .expect("loads");
        let report = check_bmc(
            &body,
            &bmc_spec(2, true, Some(PROGRESS)),
            &z3(),
            TARGET,
            5_000,
        );
        assert_eq!(
            report.state,
            BmcState::ProvedInModel,
            "{:?}",
            report.diagnostics
        );
        assert_eq!(report.sufficiency, Sufficiency::Proved);
        assert!(
            report.assumptions.iter().any(|a| a.contains("i32")),
            "BMC assumptions declare widths: {:?}",
            report.assumptions
        );
    }

    #[test]
    fn edge_mutant_le_detected_at_k2() {
        let Some(provider) = provider() else {
            eprintln!("SKIP: clang unavailable");
            return;
        };
        let body = provider
            .load(&src(CORPUS_SRC), "corpus.step_edge")
            .expect("loads");
        let report = check_bmc(&body, &bmc_spec(2, true, None), &z3(), TARGET, 5_000);
        assert_eq!(
            report.state,
            BmcState::RefutedInModel,
            "{:?}",
            report.diagnostics
        );
        let outs: Vec<i128> = report.trace.iter().filter_map(|t| t.state_out).collect();
        assert_eq!(
            outs,
            vec![1, 2],
            "range violation trace 0->1->2 over limit 1"
        );
    }

    #[test]
    fn inert_return_detected_by_progress() {
        let Some(provider) = provider() else {
            eprintln!("SKIP: clang unavailable");
            return;
        };
        let body = provider
            .load(&src(CORPUS_SRC), "corpus.step_idle")
            .expect("loads");
        let report = check_bmc(
            &body,
            &bmc_spec(1, false, Some(PROGRESS)),
            &z3(),
            TARGET,
            5_000,
        );
        assert_eq!(
            report.state,
            BmcState::RefutedInModel,
            "{:?}",
            report.diagnostics
        );
        assert_eq!(report.trace.len(), 1);
        assert_eq!(report.trace[0].state_out, Some(0));
    }

    #[test]
    fn progress_cover_reached_for_good_step() {
        let Some(provider) = provider() else {
            eprintln!("SKIP: clang unavailable");
            return;
        };
        let body = provider
            .load(&src(CORPUS_SRC), "corpus.step")
            .expect("loads");
        let mut spec = bmc_spec(2, false, None);
        spec.covers = vec![cognicode_core::domain::verification::BmcCoverSpec {
            name: "full".to_string(),
            expr: parse_bmc_expr("used == limit").unwrap(),
            expr_text: "used == limit".to_string(),
            at_step: 2,
        }];
        let report = check_bmc(&body, &spec, &z3(), TARGET, 5_000);
        assert_eq!(report.state, BmcState::Bounded, "{:?}", report.diagnostics);
        assert_eq!(report.covers.len(), 1);
        assert_eq!(report.covers[0].status, CoverStatus::Reached);
    }
}

#[test]
fn bmc_without_solver_is_honest_unsupported() {
    if provider().is_none() {
        eprintln!("SKIP: clang unavailable");
        return;
    }
    let body = load(CORPUS_SRC, "corpus.step").expect("loads");
    let solver = default_solver();
    let report = check_bmc(
        &body,
        &bmc_spec(1, false, None),
        solver.as_ref(),
        TARGET,
        5_000,
    );
    if has_real_solver() {
        assert_eq!(report.state, BmcState::Bounded, "{:?}", report.diagnostics);
    } else {
        assert_eq!(report.state, BmcState::Unsupported);
        assert_eq!(report.backend, "none");
    }
}

#[test]
fn analysis_executes_no_code() {
    let Some(provider) = provider() else {
        eprintln!("SKIP: clang unavailable");
        return;
    };
    let marker = std::env::temp_dir().join(format!("cognicode-c374-marker-{}", std::process::id()));
    let _ = std::fs::remove_file(&marker);
    let source = format!(
        "#include <stdlib.h>\n\
         __attribute__((constructor)) static void boom(void) {{ (void)system(\"touch {}\"); }}\n\
         int add(int x, int y) {{ return x + y; }}\n",
        marker.display()
    );
    let sources = vec![SourceFile {
        path: "corpus.c".to_string(),
        text: source,
    }];
    let body = provider.load(&sources, "corpus.add").expect("loads");
    let _ = eval_body(&body, &seed(&body, &[("x", 1), ("y", 2)]));
    assert!(
        !marker.exists(),
        "analysis must never execute analyzed C (marker {} exists)",
        marker.display()
    );
}
