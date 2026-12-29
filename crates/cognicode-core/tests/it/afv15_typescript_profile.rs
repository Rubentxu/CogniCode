//! AFV-15 (CGH-373): common TypeScript/JavaScript profile
//! conformance over the shared scalar backend (same contract
//! checker and BMC engine as Rust/Go/Kotlin/Python).
//!
//! The JS/TS frontend is a pure tree-sitter parse: analysis
//! executes no user code, runs no Node and invokes no compiler.
//! Native execution and the TypeScript Compiler API appear only
//! here, as harness oracles over fixtures this file authors:
//!
//! - concrete model evaluation vs native Node execution — arithmetic,
//!   branches, booleans, `bigint` far beyond the safe-integer range,
//!   and the places where `number` and exact integers diverge
//!   (`9007199254740991 + 2` rounds; `(x + 2) - 2 === x` is false at
//!   `x = 2^53-1` natively, while the model leaves the fragment
//!   instead of proving the false path);
//! - contract verdicts through the shared backend — safe-range
//!   bounds asserted for `number`, none for `bigint`, vacuity at the
//!   fragment boundary (never an inapplicable proof), refutation
//!   witnesses;
//! - BMC range/progress over the safe-integer `step`, with the
//!   `<=` edge mutant and the inert return refuted;
//! - gaps: calls, member access, loose equality, number/bigint
//!   mixing, division, fractional/unsafe literals, `null` values,
//!   `NaN`, unannotated/optional/`string`/`any` parameters, loops,
//!   truthiness conditions and implicit `undefined` returns are
//!   refused as `Unsupported` (or a loud parse/identity error) with
//!   no body and no report;
//! - overlay: the same contract over the `.ts` spelling and the
//!   JSDoc `.js` spelling publishes the same profile, with spans
//!   naming each file;
//! - compiler-API sidecar: a pinned TypeScript Compiler API
//!   resolution joins by qualified identity or refuses loudly
//!   (version mismatch, missing symbol, type disagreement), and a
//!   live run against the harness script is exercised when
//!   `COGNICODE_TS_HARNESS_DIR` points at it.
//!
//! Tests needing Node skip themselves loudly when `node` is
//! unavailable. The oracle pin is asserted against the harness
//! output's `process.version`.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Command;
use std::time::Instant;

use cognicode_core::application::verification::{
    verify_typescript_symbol, verify_typescript_symbol_with_api,
};
use cognicode_core::domain::verification::port::{ProviderError, SourceFile};
use cognicode_core::domain::verification::{
    BmcSpec, BmcState, EvalError, JAVASCRIPT_GRAMMAR_PIN, JS_SAFE_INT_BOUND, LanguageId,
    LogicalState, NODE_VERSION_PIN, ScalarType, TYPESCRIPT_GRAMMAR_PIN, TYPESCRIPT_PROFILE_ID,
    TYPESCRIPT_VERSION_PIN, TypedBody, TypedBodyProvider, Value, check_bmc, eval_body,
    parse_bmc_expr, registered_profiles,
};
use cognicode_core::infrastructure::verification::{
    CompilerApiSidecar, TypeScriptScalarBodyProvider, default_solver, has_real_solver,
};

const TARGET: &str = "x86_64-unknown-linux-gnu";

const CORPUS_TS: &str = r#"export function add(x: number, y: number): number {
  return x + y;
}

export function subMul(x: number, y: number): number {
  return (x - y) * 2;
}

export function step(used: number, limit: number): number {
  if (used < limit) {
    return used + 1;
  }
  return used;
}

export function stepEdge(used: number, limit: number): number {
  if (used <= limit) {
    return used + 1;
  }
  return used;
}

export function stepIdle(used: number, limit: number): number {
  return used;
}

export function negate(x: number): number {
  return -x;
}

export function both(a: boolean, b: boolean): boolean {
  return (a && b) || !a;
}

export function pick(c: boolean, a: number, b: number): number {
  if (c) {
    return a;
  }
  return b;
}

export function classify(n: number): number {
  if (n < 0) {
    return -1;
  } else if (n === 0) {
    return 0;
  } else {
    return 1;
  }
}

export function bump(x: number): number {
  let y = x;
  y += 5;
  return y;
}

export const bigAdd = (a: bigint, b: bigint): bigint => {
  const s = a + b;
  return s;
};

export function bigStep(used: bigint, limit: bigint): bigint {
  if (used < limit) {
    return used + 1n;
  }
  return used;
}

export function roundtrip(x: number): boolean {
  return x + 2 - 2 === x;
}
"#;

const CORPUS_JS: &str = r#"/**
 * @param {number} x
 * @param {number} y
 * @returns {number}
 */
function add(x, y) {
  return x + y;
}

/**
 * @param {number} used
 * @param {number} limit
 * @returns {number}
 */
function step(used, limit) {
  if (used < limit) {
    return used + 1;
  }
  return used;
}

/**
 * @param {bigint} a
 * @param {bigint} b
 * @returns {bigint}
 */
const bigAdd = (a, b) => a + b;
"#;

const GAPS_TS: &str = r#"export function helper(x: number): number {
  return x + 1;
}

export function callFn(x: number): number {
  return helper(x);
}

export function memberFn(x: number): number {
  return x.toString;
}

export function looseFn(x: number): boolean {
  return x == 1;
}

export function mixedFn(a: bigint, b: number): bigint {
  return a + b;
}

export function divFn(x: number, y: number): number {
  return x / y;
}

export function modFn(x: number, y: number): number {
  return x % y;
}

export function fracFn(x: number): number {
  return x + 1.5;
}

export function unsafeLitFn(x: number): number {
  return x + 9007199254740993;
}

export function nullFn(x: number): number {
  return null;
}

export function optionalFn(x?: number): number {
  return 1;
}

export function stringFn(s: string): number {
  return 1;
}

export function anyFn(x: any): number {
  return 1;
}

export function nanFn(x: number): number {
  return x + NaN;
}

export function loopFn(n: number): number {
  let s = 0;
  while (s < n) {
    s += 1;
  }
  return s;
}

export function fallFn(x: number): number {
  if (x > 0) {
    return x;
  }
}

export function unaryPlusFn(x: number): number {
  return +x;
}

export function truthyFn(x: number): number {
  if (x) {
    return 1;
  }
  return 0;
}
"#;

fn src_ts(text: &str) -> Vec<SourceFile> {
    vec![SourceFile {
        path: "corpus.ts".to_string(),
        text: text.to_string(),
    }]
}

fn src_js(text: &str) -> Vec<SourceFile> {
    vec![SourceFile {
        path: "corpus.js".to_string(),
        text: text.to_string(),
    }]
}

fn load_ts(text: &str, symbol: &str) -> Result<TypedBody, ProviderError> {
    TypeScriptScalarBodyProvider::new().load(&src_ts(text), symbol)
}

fn inputs(pairs: &[(&str, i128, ScalarType)]) -> BTreeMap<String, Value> {
    pairs
        .iter()
        .map(|(k, v, ty)| (k.to_string(), Value::Int(*v, ty.clone())))
        .collect()
}

#[test]
fn profile_registry_publishes_typescript_with_pinned_versions() {
    let profiles = registered_profiles();
    let ts = profiles
        .iter()
        .find(|p| p.language == LanguageId::TypeScript)
        .expect("typescript profile registered");
    assert_eq!(ts.profile_id, TYPESCRIPT_PROFILE_ID);
    assert_eq!(TYPESCRIPT_PROFILE_ID, "typescript-scalar-v1");
    assert_eq!(
        LanguageId::from_profile(TYPESCRIPT_PROFILE_ID),
        Some(LanguageId::TypeScript)
    );
    assert_eq!(LanguageId::TypeScript.profile_id(), TYPESCRIPT_PROFILE_ID);
    // One common profile: both spellings parse to the same id.
    assert_eq!(
        LanguageId::parse("typescript"),
        Some(LanguageId::TypeScript)
    );
    assert_eq!(
        LanguageId::parse("javascript"),
        Some(LanguageId::TypeScript)
    );
    assert_eq!(LanguageId::parse("ts"), Some(LanguageId::TypeScript));
    assert_eq!(LanguageId::parse("js"), Some(LanguageId::TypeScript));
    let pin = ts.toolchain_pin.as_deref().expect("ts pin");
    assert!(pin.contains(TYPESCRIPT_VERSION_PIN), "{pin}");
    assert!(pin.contains(NODE_VERSION_PIN), "{pin}");
    assert!(pin.contains(TYPESCRIPT_GRAMMAR_PIN), "{pin}");
    assert!(pin.contains(JAVASCRIPT_GRAMMAR_PIN), "{pin}");
    assert!(
        ts.description.contains("safe-integer"),
        "description declares the exact fragment: {}",
        ts.description
    );
    assert!(
        ts.description.contains("hypotheses"),
        "description declares annotations as hypotheses: {}",
        ts.description
    );
    assert!(
        ts.description.contains("no user code"),
        "description declares pure analysis: {}",
        ts.description
    );
    assert_eq!(JS_SAFE_INT_BOUND, 9_007_199_254_740_991);
}

#[test]
fn identity_resolution_spans_and_hypotheses() {
    let body = load_ts(CORPUS_TS, "corpus.step").expect("qualified load");
    assert_eq!(body.symbol, "corpus.step");
    assert_eq!(body.profile, TYPESCRIPT_PROFILE_ID);
    assert_eq!(body.params.len(), 2);
    assert_eq!(body.params[0].ty, ScalarType::JsSafeInt);
    assert!(!body.params[0].ty.is_unbounded());
    assert_eq!(body.return_type, ScalarType::JsSafeInt);
    assert_eq!(body.file, "corpus.ts");
    let step_line = CORPUS_TS
        .lines()
        .position(|l| l.starts_with("export function step("))
        .expect("step def line")
        + 1;
    assert_eq!(body.span.start_line as usize, step_line);
    assert_eq!(body.params[0].span.file, "corpus.ts");
    assert_eq!(body.params[0].span.start_line as usize, step_line);

    // bigint is the exact unbounded kind; boolean is its own kind.
    let big = load_ts(CORPUS_TS, "corpus.bigAdd").expect("arrow const loads");
    assert_eq!(big.return_type, ScalarType::JsBigInt);
    assert!(big.params[0].ty.is_unbounded());
    let big_step = load_ts(CORPUS_TS, "corpus.bigStep").expect("bigint step loads");
    assert_eq!(big_step.return_type, ScalarType::JsBigInt);
    let flags = load_ts(CORPUS_TS, "corpus.both").expect("boolean loads");
    assert_eq!(flags.return_type, ScalarType::Bool);
    assert_eq!(flags.params[0].ty, ScalarType::Bool);

    // Bare name resolves when unambiguous; digest tracks text.
    let bare = load_ts(CORPUS_TS, "step").expect("bare load");
    assert_eq!(bare.symbol, "corpus.step");
    assert_eq!(bare.body_digest, body.body_digest);
    let changed = CORPUS_TS.replace("return used + 1", "return used + 2");
    let changed_body = load_ts(&changed, "corpus.step").expect("changed loads");
    assert_ne!(changed_body.body_digest, body.body_digest);

    // Wrong module / missing: NotFound, never a guess.
    for sym in ["other.step", "corpus.nope", "nope"] {
        assert!(
            matches!(load_ts(CORPUS_TS, sym), Err(ProviderError::NotFound { .. })),
            "{sym} must be NotFound"
        );
    }

    // Two modules, same bare name: Ambiguous; qualified resolves.
    let two = vec![
        SourceFile {
            path: "a.ts".to_string(),
            text: "export function f(x: number): number {\n  return x;\n}\n".to_string(),
        },
        SourceFile {
            path: "b.ts".to_string(),
            text: "export function f(x: number): number {\n  return x + 1;\n}\n".to_string(),
        },
    ];
    assert!(matches!(
        TypeScriptScalarBodyProvider::new().load(&two, "f"),
        Err(ProviderError::Ambiguous { .. })
    ));
    let qualified = TypeScriptScalarBodyProvider::new()
        .load(&two, "b.f")
        .expect("qualified resolves");
    assert_eq!(qualified.symbol, "b.f");

    // Meta: pins, grammar per spelling, compiler-API status and
    // the published runtime hypotheses.
    let (_, meta) = TypeScriptScalarBodyProvider::new()
        .load_with_meta(&src_ts(CORPUS_TS), "corpus.bigAdd")
        .expect("meta load");
    assert_eq!(meta.module, "corpus");
    assert_eq!(meta.function, "bigAdd");
    assert_eq!(meta.source_kind, "typescript");
    assert_eq!(meta.grammar, TYPESCRIPT_GRAMMAR_PIN);
    assert_eq!(meta.typescript_version, TYPESCRIPT_VERSION_PIN);
    assert_eq!(meta.node_version, NODE_VERSION_PIN);
    assert_eq!(meta.compiler_api_status, "not-supplied");
    assert_eq!(meta.module_kind, "unresolved");
    assert!(
        meta.hypotheses
            .iter()
            .any(|h| h.contains("parameter `a`") && h.contains("bigint")),
        "bigint hypothesis published: {:?}",
        meta.hypotheses
    );
    assert!(
        meta.files
            .iter()
            .any(|(p, d)| p == "corpus.ts" && d.len() == 64),
        "snapshot digests: {:?}",
        meta.files
    );

    // JS overlay: JSDoc types are the hypothesis source, the
    // profile id is the same common one, spans name the .js file.
    let js_body = TypeScriptScalarBodyProvider::new()
        .load(&src_js(CORPUS_JS), "corpus.step")
        .expect("js step loads via JSDoc");
    assert_eq!(js_body.profile, TYPESCRIPT_PROFILE_ID);
    assert_eq!(js_body.file, "corpus.js");
    assert_eq!(js_body.params[0].ty, ScalarType::JsSafeInt);
    let js_line = CORPUS_JS
        .lines()
        .position(|l| l.starts_with("function step("))
        .expect("js step line")
        + 1;
    assert_eq!(js_body.span.start_line as usize, js_line);
    let (_, js_meta) = TypeScriptScalarBodyProvider::new()
        .load_with_meta(&src_js(CORPUS_JS), "corpus.add")
        .expect("js meta");
    assert_eq!(js_meta.source_kind, "javascript");
    assert_eq!(js_meta.grammar, JAVASCRIPT_GRAMMAR_PIN);
    assert!(
        js_meta
            .hypotheses
            .iter()
            .any(|h| h.contains("JSDoc @param") && h.contains("safe integer")),
        "JSDoc hypothesis published: {:?}",
        js_meta.hypotheses
    );
}

#[test]
fn gaps_are_unsupported_without_body_or_report() {
    let solver = default_solver();
    for (func, needle) in [
        ("callFn", "not modelled"),
        ("memberFn", "not modelled"),
        ("looseFn", "loose equality"),
        ("mixedFn", "number/bigint"),
        ("divFn", "not modelled"),
        ("modFn", "not modelled"),
        ("fracFn", "fractional/exponent"),
        ("unsafeLitFn", "outside the safe-integer range"),
        ("nullFn", "null/undefined"),
        ("optionalFn", "optional parameter"),
        ("stringFn", "no modelled kind"),
        ("anyFn", "no modelled kind"),
        ("nanFn", "unknown name"),
        ("loopFn", "not modelled"),
        ("fallFn", "fall off the end"),
        ("unaryPlusFn", "unary `+`"),
        ("truthyFn", "truthiness"),
        ("helper", "OKMARKER"),
    ] {
        let symbol = format!("corpus.{func}");
        if needle == "OKMARKER" {
            load_ts(GAPS_TS, &symbol).expect("helper itself loads");
            continue;
        }
        let err = load_ts(GAPS_TS, &symbol).expect_err(&format!("{func} must be a gap"));
        match &err {
            ProviderError::Unsupported { construct, .. } => {
                assert!(
                    construct.to_lowercase().contains(&needle.to_lowercase()),
                    "{func}: construct `{construct}` must mention `{needle}`"
                );
            }
            other => panic!("{func}: expected Unsupported gap, got {other:?}"),
        }
        let verdict = verify_typescript_symbol(
            &src_ts(GAPS_TS),
            &symbol,
            "true",
            "out == out",
            TARGET,
            solver.as_ref(),
            5_000,
        );
        assert!(verdict.is_err(), "{func}: gap must not produce a report");
    }

    // Unannotated TS parameter (implicit any): undemonstrated.
    let err = load_ts("export function f(x) {\n  return x + 1;\n}\n", "corpus.f")
        .expect_err("unannotated param must be refused");
    assert!(
        matches!(&err, ProviderError::Unsupported { construct, .. } if construct.contains("undemonstrated")),
        "got {err:?}"
    );

    // Unannotated JS parameter without JSDoc: undemonstrated.
    let err = TypeScriptScalarBodyProvider::new()
        .load(&src_js("function f(x) {\n  return x + 1;\n}\n"), "corpus.f")
        .expect_err("undocumented JS param must be refused");
    assert!(
        matches!(&err, ProviderError::Unsupported { construct, .. } if construct.contains("undemonstrated")),
        "got {err:?}"
    );

    // Broken source: loud Parse error, not a body.
    let err = load_ts("export function broken(: number {\n", "broken")
        .expect_err("broken source must not load");
    assert!(
        matches!(err, ProviderError::Parse { .. }),
        "expected Parse, got {err:?}"
    );
}

fn node_bin() -> Option<String> {
    if let Ok(bin) = std::env::var("COGNICODE_NODE")
        && !bin.is_empty()
    {
        return Some(bin);
    }
    let ok = Command::new("node")
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    ok.then(|| "node".to_string())
}

const RUNNER_JS: &str = r#"function add(x, y) { return x + y; }
function step(used, limit) { if (used < limit) { return used + 1; } return used; }
function bigAdd(a, b) { const s = a + b; return s; }
function pick(c, a, b) { if (c) { return a; } return b; }
function roundtrip(x) { return x + 2 - 2 === x; }
const MAX = 9007199254740991;
console.log("node", process.version);
console.log("add_2_3", add(2, 3));
console.log("add_max_0", add(MAX, 0));
console.log("add_max_2", add(MAX, 2));
console.log("step_2_3", step(2, 3));
console.log("step_3_3", step(3, 3));
console.log("pick_t", pick(true, 7, 9));
console.log("pick_f", pick(false, 7, 9));
console.log("big_past_safe", String(bigAdd(9007199254740993n, 0n)));
console.log("big_huge", String(bigAdd(10n ** 30n, 1n)));
console.log("roundtrip_small", roundtrip(5));
console.log("roundtrip_max", roundtrip(MAX));
console.log("lit_9007199254740993_eq_2pow53", 9007199254740993 === 9007199254740992);
console.log("nan_eq_nan", NaN === NaN);
console.log("null_loose_undefined", null == undefined);
console.log("null_strict_undefined", null === undefined);
console.log("point1_point2_point3", (0.1 + 0.2) === 0.3);
try { bigAdd(1n, 2); console.log("mix_number_bigint", "NO-THROW"); }
catch (e) { console.log("mix_number_bigint", e.constructor.name); }
"#;

fn run_native() -> BTreeMap<String, String> {
    let node = node_bin().expect("node for native run");
    let dir: PathBuf =
        std::env::temp_dir().join(format!("cognicode-ts373-native-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("native dir");
    std::fs::write(dir.join("runner.mjs"), RUNNER_JS).expect("runner.mjs");
    let output = Command::new(&node)
        .arg(dir.join("runner.mjs"))
        .output()
        .expect("node native harness");
    assert!(
        output.status.success(),
        "native harness failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8_lossy(&output.stdout);
    let mut map = BTreeMap::new();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        if let (Some(k), Some(v)) = (parts.next(), parts.next()) {
            map.insert(k.to_string(), v.to_string());
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    map
}

#[test]
fn native_node_matches_model_and_delimits_the_fragment() {
    let Some(_node) = node_bin() else {
        eprintln!("SKIP: node unavailable");
        return;
    };
    let native = run_native();
    assert_eq!(
        native.get("node").map(String::as_str),
        Some(NODE_VERSION_PIN),
        "oracle pin must match harness node: {native:?}"
    );

    // Inside the fragment, model == native execution.
    let expect_eval = |symbol: &str, ins: BTreeMap<String, Value>| {
        let body = load_ts(CORPUS_TS, symbol).expect("corpus loads");
        eval_body(&body, &ins).expect("model evaluates inside fragment")
    };
    let v = |value: i128| Value::Int(value, ScalarType::JsSafeInt);
    let b = |value: i128| Value::Int(value, ScalarType::JsBigInt);
    assert_eq!(
        expect_eval(
            "corpus.add",
            inputs(&[
                ("x", 2, ScalarType::JsSafeInt),
                ("y", 3, ScalarType::JsSafeInt)
            ])
        ),
        v(5)
    );
    assert_eq!(native["add_2_3"], "5");
    assert_eq!(
        expect_eval(
            "corpus.add",
            inputs(&[
                ("x", JS_SAFE_INT_BOUND, ScalarType::JsSafeInt),
                ("y", 0, ScalarType::JsSafeInt)
            ])
        ),
        v(JS_SAFE_INT_BOUND)
    );
    assert_eq!(
        expect_eval(
            "corpus.step",
            inputs(&[
                ("used", 2, ScalarType::JsSafeInt),
                ("limit", 3, ScalarType::JsSafeInt)
            ])
        ),
        v(3)
    );
    assert_eq!(native["step_2_3"], "3");
    assert_eq!(
        expect_eval("corpus.pick", {
            let mut m = inputs(&[
                ("a", 7, ScalarType::JsSafeInt),
                ("b", 9, ScalarType::JsSafeInt),
            ]);
            m.insert("c".to_string(), Value::Bool(true));
            m
        }),
        v(7)
    );
    assert_eq!(native["pick_t"], "7");
    // bigint exactness past every machine width and past 2^53.
    assert_eq!(
        expect_eval(
            "corpus.bigAdd",
            inputs(&[
                ("a", 9_007_199_254_740_993i128, ScalarType::JsBigInt),
                ("b", 0, ScalarType::JsBigInt)
            ])
        ),
        b(9_007_199_254_740_993)
    );
    assert_eq!(native["big_past_safe"], "9007199254740993");
    assert_eq!(
        expect_eval(
            "corpus.bigAdd",
            inputs(&[
                (
                    "a",
                    1_000_000_000_000_000_000_000_000_000_000i128,
                    ScalarType::JsBigInt
                ),
                ("b", 1, ScalarType::JsBigInt)
            ])
        ),
        b(1_000_000_000_000_000_000_000_000_000_001)
    );
    assert_eq!(native["big_huge"], "1000000000000000000000000000001");

    // Divergence 1 (limits): natively MAX + 2 rounds DOWN to 2^53 —
    // a different integer than the mathematical 9007199254740993.
    // The model refuses to evaluate there (leaves the fragment).
    assert_eq!(native["add_max_2"], "9007199254740992");
    let add_body = load_ts(CORPUS_TS, "corpus.add").expect("add loads");
    let out_of_fragment = eval_body(
        &add_body,
        &inputs(&[
            ("x", JS_SAFE_INT_BOUND, ScalarType::JsSafeInt),
            ("y", 2, ScalarType::JsSafeInt),
        ]),
    );
    assert!(
        matches!(out_of_fragment, Err(EvalError::PanicOverflow { .. })),
        "model must leave the fragment at MAX+2, got {out_of_fragment:?}"
    );

    // Divergence 2 (roundtrip identity): mathematically
    // (x + 2) - 2 === x always; natively false at x = MAX.
    assert_eq!(native["roundtrip_small"], "true");
    assert_eq!(native["roundtrip_max"], "false");
    let rt_body = load_ts(CORPUS_TS, "corpus.roundtrip").expect("roundtrip loads");
    let rt_small = eval_body(&rt_body, &inputs(&[("x", 5, ScalarType::JsSafeInt)]))
        .expect("model evaluates roundtrip inside fragment");
    assert_eq!(rt_small, Value::Bool(true));
    let rt_max = eval_body(
        &rt_body,
        &inputs(&[("x", JS_SAFE_INT_BOUND, ScalarType::JsSafeInt)]),
    );
    assert!(
        matches!(rt_max, Err(EvalError::PanicOverflow { .. })),
        "model must not claim the divergent point, got {rt_max:?}"
    );

    // Corpus contrasts the gaps: coercions/equalities the exact
    // model refuses are real, observable native behaviours.
    assert_eq!(native["nan_eq_nan"], "false");
    assert_eq!(native["null_loose_undefined"], "true");
    assert_eq!(native["null_strict_undefined"], "false");
    assert_eq!(native["point1_point2_point3"], "false");
    assert_eq!(native["lit_9007199254740993_eq_2pow53"], "true");
    assert_eq!(native["mix_number_bigint"], "TypeError");
}

#[test]
fn contract_verdict_via_shared_backend_for_typescript() {
    let sources = src_ts(CORPUS_TS);
    let solver = default_solver();
    let proved = verify_typescript_symbol(
        &sources,
        "corpus.step",
        "0 <= used && used <= limit && 1 <= limit",
        "((used < limit && out == used + 1) || (used == limit && out == used))",
        TARGET,
        solver.as_ref(),
        5_000,
    )
    .expect("ts report produced");
    assert_eq!(proved.language, LanguageId::TypeScript);
    assert_eq!(proved.profile, TYPESCRIPT_PROFILE_ID);
    assert_eq!(proved.coverage.fragment, TYPESCRIPT_PROFILE_ID);
    assert!(
        proved
            .assumptions
            .iter()
            .any(|a| a.contains("safe-integer exact fragment")),
        "number hypothesis must be explicit: {:?}",
        proved.assumptions
    );
    assert!(
        proved
            .coverage
            .overflow_model
            .contains("safe-integer exact fragment"),
        "fragment limit must be declared: {}",
        proved.coverage.overflow_model
    );
    // Safe-range bounds ARE asserted for `number` inputs…
    let bound = JS_SAFE_INT_BOUND.to_string();
    assert!(
        proved.formula.contains(&bound),
        "safe bound asserted in query:\n{}",
        proved.formula
    );
    assert!(
        proved.formula.contains("(>= used") && proved.formula.contains("(<= used"),
        "number bounds bracket inputs:\n{}",
        proved.formula
    );

    // Overlay: same verdict from the JSDoc JavaScript spelling.
    let proved_js = verify_typescript_symbol(
        &src_js(CORPUS_JS),
        "corpus.step",
        "0 <= used && used <= limit && 1 <= limit",
        "((used < limit && out == used + 1) || (used == limit && out == used))",
        TARGET,
        solver.as_ref(),
        5_000,
    )
    .expect("js report produced");
    assert_eq!(proved_js.language, LanguageId::TypeScript);
    assert_eq!(proved_js.profile, TYPESCRIPT_PROFILE_ID);
    assert!(
        proved_js.spans.iter().all(|s| s.file == "corpus.js"),
        "overlay spans name the JS file: {:?}",
        proved_js.spans
    );

    if has_real_solver() {
        assert_eq!(
            proved.logical_state,
            LogicalState::ProvedInModel,
            "{proved:?}"
        );
        assert_eq!(proved_js.logical_state, LogicalState::ProvedInModel);

        let refuted = verify_typescript_symbol(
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
        let witness = refuted.witness.expect("witness published");
        assert!(witness.contains_key("used"), "witness: {witness:?}");

        // bigint unbounded proof: holds past 2^53 and past i64;
        // no bound is asserted for bigint variables.
        let big = verify_typescript_symbol(
            &sources,
            "corpus.bigAdd",
            "true",
            "out == a + b",
            TARGET,
            solver.as_ref(),
            5_000,
        )
        .expect("bigint report");
        assert_eq!(big.logical_state, LogicalState::ProvedInModel);
        assert!(
            big.assumptions
                .iter()
                .any(|a| a.contains("bigint") && a.contains("unbounded")),
            "bigint assumption explicit: {:?}",
            big.assumptions
        );
        assert!(
            !big.formula.contains("(>= a") && !big.formula.contains(&bound),
            "no bounds for bigint in query:\n{}",
            big.formula
        );

        // Fragment boundary: at x = MAX the roundtrip identity is
        // natively FALSE. The backend must not prove it there —
        // the modelled domain is empty under the guard, so the
        // verdict is Vacuous, never an inapplicable proof.
        let at_max = verify_typescript_symbol(
            &sources,
            "corpus.roundtrip",
            &format!("x == {bound}"),
            "out == true",
            TARGET,
            solver.as_ref(),
            5_000,
        )
        .expect("boundary report");
        assert_ne!(
            at_max.logical_state,
            LogicalState::ProvedInModel,
            "no inapplicable proof at the divergence point: {at_max:?}"
        );
        assert_eq!(at_max.logical_state, LogicalState::Vacuous, "{at_max:?}");
        assert!(
            at_max
                .coverage
                .overflow_model
                .contains("outside the modelled paths"),
            "boundary coverage declares the limit: {}",
            at_max.coverage.overflow_model
        );

        // Inside the fragment (guard satisfiable), the same
        // postcondition does prove — over the declared subset.
        let inside = verify_typescript_symbol(
            &sources,
            "corpus.roundtrip",
            "0 <= x && x <= 9007199254740989",
            "out == true",
            TARGET,
            solver.as_ref(),
            5_000,
        )
        .expect("inside-fragment report");
        assert_eq!(inside.logical_state, LogicalState::ProvedInModel);

        // Vacuity control: contradictory precondition is Vacuous.
        let vacuous = verify_typescript_symbol(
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
    } else {
        assert_eq!(proved.logical_state, LogicalState::Unsupported);
        assert_eq!(proved.backend, "none");
    }
}

const SIDECAR_JSON: &str = r#"{
  "compilerVersion": "5.9.3",
  "options": {"module": "esnext", "target": "es2022", "strict": true},
  "symbols": [
    {"qualified": "corpus.add", "name": "add", "file": "corpus.ts",
     "paramTypes": {"x": "number", "y": "number"}, "returnType": "number"},
    {"qualified": "corpus.step", "name": "step", "file": "corpus.ts",
     "paramTypes": {"used": "number", "limit": "number"}, "returnType": "number"},
    {"qualified": "corpus.bigAdd", "name": "bigAdd", "file": "corpus.ts",
     "paramTypes": {"a": "bigint", "b": "bigint"}, "returnType": "bigint"}
  ]
}"#;

#[test]
fn compiler_api_sidecar_join_and_loud_mismatches() {
    let api = CompilerApiSidecar::parse(SIDECAR_JSON).expect("sidecar parses");
    let provider = TypeScriptScalarBodyProvider::with_compiler_api(api);
    let (body, meta) = provider
        .load_with_meta(&src_ts(CORPUS_TS), "corpus.step")
        .expect("sidecar-joined load");
    assert_eq!(body.symbol, "corpus.step");
    assert_eq!(meta.compiler_api_status, "sidecar-joined");
    assert_eq!(
        meta.compiler_api_version.as_deref(),
        Some(TYPESCRIPT_VERSION_PIN)
    );
    assert_eq!(meta.module_kind, "esnext");
    assert_eq!(meta.compiler_target.as_deref(), Some("es2022"));
    assert_eq!(
        meta.compiler_config_digest.as_deref().map(str::len),
        Some(64)
    );

    // Verify through the application API with the sidecar JSON.
    let solver = default_solver();
    let report = verify_typescript_symbol_with_api(
        &src_ts(CORPUS_TS),
        "corpus.add",
        "true",
        "out == x + y",
        TARGET,
        solver.as_ref(),
        5_000,
        Some(SIDECAR_JSON),
    )
    .expect("sidecar verify produces a report");
    assert_eq!(report.profile, TYPESCRIPT_PROFILE_ID);

    // Missing symbol in sidecar: loud refusal, no silent downgrade.
    assert!(
        load_ts(CORPUS_TS, "corpus.negate").is_ok(),
        "control: without sidecar the same symbol loads"
    );
    let err = provider
        .load(&src_ts(CORPUS_TS), "corpus.negate")
        .expect_err("symbol absent from sidecar must refuse");
    assert!(
        matches!(&err, ProviderError::Unsupported { construct, .. } if construct.contains("not resolved by the supplied TypeScript")),
        "got {err:?}"
    );

    // Version mismatch against the pin: loud refusal.
    let wrong_version = SIDECAR_JSON.replace("5.9.3", "7.1.2");
    assert!(wrong_version.contains("7.1.2"));
    let api2 = CompilerApiSidecar::parse(&wrong_version).expect("parses");
    let err = TypeScriptScalarBodyProvider::with_compiler_api(api2)
        .load(&src_ts(CORPUS_TS), "corpus.step")
        .expect_err("version mismatch must refuse");
    assert!(
        matches!(&err, ProviderError::Unsupported { construct, .. } if construct.contains("does not match the pinned")),
        "got {err:?}"
    );

    // Param-type disagreement between sidecar and annotation.
    let disagree = SIDECAR_JSON.replace("\"x\": \"number\"", "\"x\": \"string\"");
    let api3 = CompilerApiSidecar::parse(&disagree).expect("parses");
    let err = TypeScriptScalarBodyProvider::with_compiler_api(api3)
        .load(&src_ts(CORPUS_TS), "corpus.add")
        .expect_err("type disagreement must refuse");
    assert!(
        matches!(&err, ProviderError::Unsupported { construct, .. } if construct.contains("disagrees with the syntactic")),
        "got {err:?}"
    );

    // Malformed sidecar JSON: loud parse refusal at the API edge.
    let solver = default_solver();
    let err = verify_typescript_symbol_with_api(
        &src_ts(CORPUS_TS),
        "corpus.add",
        "true",
        "out == x + y",
        TARGET,
        solver.as_ref(),
        5_000,
        Some("{not json"),
    )
    .expect_err("malformed sidecar must refuse");
    assert!(
        matches!(
            err,
            cognicode_core::application::verification::VerifyError::Provider(
                ProviderError::Parse { .. }
            )
        ),
        "got {err:?}"
    );
}

#[test]
fn live_compiler_api_sidecar_when_harness_present() {
    let Some(dir) = std::env::var_os("COGNICODE_TS_HARNESS_DIR") else {
        eprintln!("SKIP: COGNICODE_TS_HARNESS_DIR unset (live tsc sidecar harness)");
        return;
    };
    let Some(node) = node_bin() else {
        eprintln!("SKIP: node unavailable");
        return;
    };
    let dir = PathBuf::from(dir);
    let script = dir.join("resolve.mjs");
    if !script.exists() {
        eprintln!("SKIP: {} absent", script.display());
        return;
    }
    let work: PathBuf =
        std::env::temp_dir().join(format!("cognicode-ts373-sidecar-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).expect("sidecar work dir");
    std::fs::write(work.join("corpus.ts"), CORPUS_TS).expect("corpus.ts");
    let output = Command::new(&node)
        .arg(&script)
        .arg("corpus.ts")
        .current_dir(&work)
        .output()
        .expect("tsc sidecar script runs");
    assert!(
        output.status.success(),
        "sidecar script failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let api = CompilerApiSidecar::parse(&stdout).expect("live sidecar parses");
    let (_, meta) = TypeScriptScalarBodyProvider::with_compiler_api(api)
        .load_with_meta(&src_ts(CORPUS_TS), "corpus.bigAdd")
        .expect("live sidecar joins");
    assert_eq!(meta.compiler_api_status, "sidecar-joined");
    assert_eq!(
        meta.compiler_api_version.as_deref(),
        Some(TYPESCRIPT_VERSION_PIN)
    );
    let _ = std::fs::remove_dir_all(&work);
}

fn bmc_spec(bound: usize, sufficiency: bool, step_property: Option<&str>) -> BmcSpec {
    BmcSpec {
        harness: "ts-step".to_string(),
        bound,
        state_var: "used".to_string(),
        initial: parse_bmc_expr("used == 0").unwrap(),
        initial_text: "used == 0".to_string(),
        assumptions: parse_bmc_expr("1 <= limit").unwrap(),
        assumptions_text: "1 <= limit".to_string(),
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
        let body = load_ts(CORPUS_TS, "corpus.step").expect("loads");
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
            report
                .assumptions
                .iter()
                .any(|a| a.contains("safe-integer exact fragment")),
            "BMC assumptions declare the fragment: {:?}",
            report.assumptions
        );
    }

    #[test]
    fn edge_mutant_le_detected_at_k2() {
        let body = load_ts(CORPUS_TS, "corpus.stepEdge").expect("loads");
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
        let body = load_ts(CORPUS_TS, "corpus.stepIdle").expect("loads");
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
        let body = load_ts(CORPUS_TS, "corpus.step").expect("loads");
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
    let body = load_ts(CORPUS_TS, "corpus.step").expect("loads");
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
fn analysis_executes_no_user_code() {
    // A top-level side-effect call sits next to the function under
    // analysis. If analysis imported or executed the module, the
    // marker file would appear; the pure AST frontend must not
    // create it, even across a full verify. The function also has
    // an undefined callee (`boom`): execution would fail loudly.
    let dir: PathBuf =
        std::env::temp_dir().join(format!("cognicode-ts373-noexec-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("noexec dir");
    let marker = dir.join("pwned.txt");
    let source = format!(
        "require(\"fs\").writeFileSync({:?}, \"boom\");\n\
         /**\n * @param {{number}} x\n * @returns {{number}}\n */\n\
         function inc(x) {{\n  return x + 1;\n}}\n",
        marker.to_string_lossy().into_owned()
    );
    let sources = vec![SourceFile {
        path: "sidefx.js".to_string(),
        text: source,
    }];
    let body = TypeScriptScalarBodyProvider::new()
        .load(&sources, "sidefx.inc")
        .expect("inc loads despite module-level call");
    assert_eq!(body.symbol, "sidefx.inc");
    let solver = default_solver();
    let report = verify_typescript_symbol(
        &sources,
        "sidefx.inc",
        "true",
        "out == x + 1",
        TARGET,
        solver.as_ref(),
        5_000,
    )
    .expect("report produced");
    assert!(!report.symbol.is_empty());
    assert!(!marker.exists(), "analysis must never execute user code");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn conformance_cost_is_measured_and_bounded() {
    let started = Instant::now();
    let mut loads = 0usize;
    for func in [
        "add",
        "subMul",
        "step",
        "stepEdge",
        "stepIdle",
        "negate",
        "both",
        "pick",
        "classify",
        "bump",
        "bigAdd",
        "bigStep",
        "roundtrip",
    ] {
        load_ts(CORPUS_TS, &format!("corpus.{func}")).expect("corpus loads");
        loads += 1;
    }
    TypeScriptScalarBodyProvider::new()
        .load(&src_js(CORPUS_JS), "corpus.step")
        .expect("js overlay loads");
    loads += 1;
    for func in ["callFn", "looseFn", "mixedFn", "divFn", "loopFn", "fracFn"] {
        assert!(load_ts(GAPS_TS, &format!("corpus.{func}")).is_err());
        loads += 1;
    }
    let solver = default_solver();
    let mut reports = 0usize;
    for (symbol, pre, post) in [
        ("corpus.add", "true", "out == x + y"),
        (
            "corpus.step",
            "0 <= used && used <= limit && 1 <= limit",
            "((used < limit && out == used + 1) || (used == limit && out == used))",
        ),
        ("corpus.bigAdd", "true", "out == a + b"),
    ] {
        verify_typescript_symbol(
            &src_ts(CORPUS_TS),
            symbol,
            pre,
            post,
            TARGET,
            solver.as_ref(),
            5_000,
        )
        .expect("report produced");
        reports += 1;
    }
    let elapsed = started.elapsed();
    eprintln!(
        "AFV-15 cost: {loads} frontend loads + {reports} shared-backend \
         verifications (solver={}) in {elapsed:?}",
        solver.name()
    );
    assert!(
        elapsed.as_secs() < 30,
        "corpus analysis must stay bounded, took {elapsed:?}"
    );
}
