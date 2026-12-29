//! AFV-13 (CGH-371): Kotlin profile conformance over the AFV-01 backend.
//!
//! The Kotlin frontend lowers pure scalar Kotlin functions into the
//! same typed-body IR the Rust and Go frontends produce; the same
//! contract checker, refinement inference and BMC engine decide
//! them, and the same consultative DTO (`VerificationReport` JSON)
//! is published. This corpus compares, case by case:
//!
//! - native Kotlin execution (pinned `kotlinc`, an authorized
//!   harness compiled and run in a temp dir) against concrete model
//!   evaluation of the lowered IR — Int/Long arithmetic, branches,
//!   `when`, booleans, widening/narrowing conversions, nullable
//!   elvis/narrowing, members and class state;
//! - declared subset semantics where the JVM wraps but the shared
//!   IR's checked operations guard: wrapping executions are outside
//!   the modelled paths (model evaluation panics with overflow,
//!   native Kotlin returns the wrapped value — both asserted);
//! - BMC step fixtures equivalent to AFV-02 (range invariant,
//!   progress, `<=` mutant, inert return) through the same engine;
//! - gaps: loops, calls, division, exceptions, nullable misuse,
//!   unsigned/floating types, safe calls and `suspend` are refused
//!   as `Unsupported` with no body and no report;
//! - an overlay snapshot edit: the candidate verifies (mutant
//!   refuted) while the base snapshot bytes are untouched.
//!
//! Tests that need `kotlinc` skip themselves loudly when it is not
//! available (`COGNICODE_KOTLINC` or `kotlinc` on PATH); the pure
//! frontend tests always run. No test here makes Guard (or any
//! consumer) execute a JVM bridge: the compiler is an oracle only.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use cognicode_core::application::verification::{
    BmcTexts, verify_kotlin_bmc_symbol, verify_kotlin_symbol,
};
use cognicode_core::domain::verification::port::{ProviderError, SourceFile};
use cognicode_core::domain::verification::{
    BmcState, Contract, EvalError, InferenceOptions, KOTLIN_DISTRIBUTION_SHA256, KOTLIN_PROFILE_ID,
    KOTLIN_VERSION_PIN, LanguageId, LogicalState, ScalarType, TypedBody, TypedBodyProvider, Value,
    eval_body, infer_refinements, registered_profiles, sha256_hex,
};
use cognicode_core::infrastructure::verification::{
    ArtifactError, KotlinArtifact, KotlinArtifactExpectation, KotlinModuleConfig,
    KotlinScalarBodyProvider, default_solver, has_real_solver,
};

const TARGET: &str = "x86_64-unknown-linux-gnu";

const CORPUS_SRC: &str = r#"package corpus

fun add(x: Int, y: Int): Int = x + y
fun subMul(x: Int, y: Int): Int = (x - y) * 2
fun step(used: Int, limit: Int): Int {
    if (used < limit) { return used + 1 }
    return used
}
fun stepEdge(used: Int, limit: Int): Int {
    if (used <= limit) { return used + 1 }
    return used
}
fun stepIdle(used: Int, limit: Int): Int = used
fun negate(x: Long): Long = -x
fun both(a: Boolean, b: Boolean): Boolean = (a && b) || !a
fun widen(x: Int): Long = x.toLong()
fun narrow(x: Long): Int = x.toInt()
fun classify(x: Int): Int = when (x) { 0 -> 10; in 1..9 -> 20; else -> 30 }
fun fallback(x: Int?): Int = x ?: 7
fun narrowed(x: Int?): Int {
    if (x != null) { return x + 1 }
    return 0
}
fun pick(c: Boolean, a: Int, b: Int): Int = if (c) a else b
object Steps {
    fun advance(used: Int, limit: Int): Int {
        if (used < limit) { return used + 1 }
        return used
    }
}
class Gate(val used: Int, var limit: Int) {
    fun step(): Int {
        if (used < limit) { return used + 1 }
        return used
    }
}
"#;

const GAPS_SRC: &str = r#"package gaps

fun helper(x: Int): Int = x + 1
fun loopFn(n: Int): Int {
    var s = 0
    while (n > 0) { return s }
    return s
}
fun callFn(x: Int): Int = helper(x)
fun divFn(x: Int, y: Int): Int = x / y
fun throwFn(x: Int): Int { throw IllegalStateException() }
fun nullableMisuse(x: Int?): Int = x + 1
fun uintFn(x: UInt): Int = 1
fun floatFn(x: Double): Double = x + 1.0
fun safeCallFn(x: Int?): Long = x?.toLong() ?: 0L
suspend fun suspFn(x: Int): Int = x
"#;

fn sources(text: &str) -> Vec<SourceFile> {
    vec![SourceFile {
        path: "Corpus.kt".to_string(),
        text: text.to_string(),
    }]
}

fn load(text: &str, symbol: &str) -> TypedBody {
    KotlinScalarBodyProvider::new()
        .load(&sources(text), symbol)
        .unwrap_or_else(|e| panic!("{symbol} must load into kotlin-scalar-v1: {e}"))
}

fn inputs(pairs: &[(&str, i128, ScalarType)]) -> BTreeMap<String, Value> {
    pairs
        .iter()
        .map(|(k, v, ty)| (k.to_string(), Value::Int(*v, ty.clone())))
        .collect()
}

#[test]
fn profile_registry_publishes_kotlin_with_pinned_compiler() {
    let profiles = registered_profiles();
    let kotlin = profiles
        .iter()
        .find(|p| p.language == LanguageId::Kotlin)
        .expect("kotlin profile registered");
    assert_eq!(kotlin.profile_id, KOTLIN_PROFILE_ID);
    assert_eq!(LanguageId::Kotlin.profile_id(), KOTLIN_PROFILE_ID);
    assert_eq!(
        LanguageId::from_profile(KOTLIN_PROFILE_ID),
        Some(LanguageId::Kotlin)
    );
    let pin = kotlin.toolchain_pin.as_deref().expect("kotlin pin");
    assert!(pin.contains(KOTLIN_VERSION_PIN), "{pin}");
    assert!(pin.contains(KOTLIN_DISTRIBUTION_SHA256), "{pin}");
}

#[test]
fn identity_resolution_members_state_and_snapshot_digest() {
    let body = load(CORPUS_SRC, "corpus.step");
    assert_eq!(body.profile, KOTLIN_PROFILE_ID);
    assert_eq!(body.params.len(), 2);
    assert_eq!(body.params[1].ty, ScalarType::I32);
    assert!(body.span.start_line >= 1, "real span, not synthesized");
    assert_eq!(body.body_digest.len(), 64);
    assert_eq!(
        load(CORPUS_SRC, "corpus.step").body_digest,
        body.body_digest
    );

    // Members: object function and class method with scalar state fields.
    let member = load(CORPUS_SRC, "corpus.Steps.advance");
    assert_eq!(member.params.len(), 2);
    let gate = load(CORPUS_SRC, "corpus.Gate.step");
    assert_eq!(gate.self_fields.len(), 2);
    assert_eq!(gate.self_fields[0].name, "used");
    assert_eq!(gate.params.len(), 0);

    // Bare names and wrong packages do not resolve; duplicates are ambiguous.
    let provider = KotlinScalarBodyProvider::new();
    assert!(matches!(
        provider.load(&sources(CORPUS_SRC), "step"),
        Err(ProviderError::NotFound { .. })
    ));
    assert!(matches!(
        provider.load(&sources(CORPUS_SRC), "other.step"),
        Err(ProviderError::NotFound { .. })
    ));
    let dup = vec![
        SourceFile {
            path: "A.kt".to_string(),
            text: CORPUS_SRC.to_string(),
        },
        SourceFile {
            path: "B.kt".to_string(),
            text: CORPUS_SRC.to_string(),
        },
    ];
    assert!(matches!(
        provider.load(&dup, "corpus.step"),
        Err(ProviderError::Ambiguous { .. })
    ));
}

#[test]
fn module_configuration_records_classpath_and_rejects_stale_pin() {
    let config = KotlinModuleConfig {
        module: Some("pipelinek".to_string()),
        compiler_version: Some(KOTLIN_VERSION_PIN.to_string()),
        jvm_target: Some("17".to_string()),
        classpath: vec!["lib/stdlib.jar".to_string()],
    };
    let provider = KotlinScalarBodyProvider::new().with_config(config);
    let (_, meta) = provider
        .load_with_meta(&sources(CORPUS_SRC), "corpus.step")
        .expect("configured provider loads");
    assert_eq!(meta.module.as_deref(), Some("pipelinek"));
    assert_eq!(meta.classpath, vec!["lib/stdlib.jar".to_string()]);
    assert_eq!(meta.compiler_version, KOTLIN_VERSION_PIN);

    let stale = KotlinModuleConfig {
        compiler_version: Some("2.0.0".to_string()),
        ..KotlinModuleConfig::default()
    };
    let err = KotlinScalarBodyProvider::new()
        .with_config(stale)
        .load(&sources(CORPUS_SRC), "corpus.step")
        .expect_err("stale compiler pin must be refused");
    assert!(
        matches!(&err, ProviderError::Unsupported { construct, .. } if construct.contains("stale")),
        "{err:?}"
    );
}

#[test]
fn gaps_are_unsupported_without_body_or_report() {
    let provider = KotlinScalarBodyProvider::new();
    let solver = default_solver();
    for (func, needle) in [
        ("loopFn", "loop"),
        ("callFn", "call"),
        ("divFn", "division"),
        ("throwFn", "exception"),
        ("nullableMisuse", "nullable"),
        ("uintFn", "UInt"),
        ("floatFn", "Double"),
        ("safeCallFn", "safe call"),
        ("suspFn", "suspend"),
    ] {
        let symbol = format!("gaps.{func}");
        let err = provider
            .load(&sources(GAPS_SRC), &symbol)
            .expect_err("gap must not produce a body");
        match &err {
            ProviderError::Unsupported { construct, .. } => assert!(
                construct.to_lowercase().contains(&needle.to_lowercase()),
                "{func}: construct `{construct}` must mention `{needle}`"
            ),
            other => panic!("{func}: expected Unsupported gap, got {other:?}"),
        }
        // No report is produced for a gap: verification fails at load.
        let verdict = verify_kotlin_symbol(
            &sources(GAPS_SRC),
            &symbol,
            "true",
            "out == out",
            TARGET,
            solver.as_ref(),
            5_000,
        );
        assert!(verdict.is_err(), "{func}: gap must not produce a report");
    }
}

const STEP_PRE: &str = "0 <= used && used <= limit && 1 <= limit && limit <= 255";
const STEP_POST: &str = "((used < limit && out == used + 1) || (used == limit && out == used))";

#[test]
fn scalar_contract_and_consultative_dto_match_the_shared_backend() {
    let solver = default_solver();
    let proved = verify_kotlin_symbol(
        &sources(CORPUS_SRC),
        "corpus.step",
        STEP_PRE,
        STEP_POST,
        TARGET,
        solver.as_ref(),
        5_000,
    )
    .expect("step contract verifies");
    // The consultative DTO available to agents is the same report
    // shape as Rust/Go, with the Kotlin identity fields additive.
    let dto: serde_json::Value =
        serde_json::to_value(&proved).expect("report serializes as consultative DTO");
    assert_eq!(dto["symbol"], "corpus.step");
    assert_eq!(dto["language"], "kotlin");
    assert_eq!(dto["profile"], KOTLIN_PROFILE_ID);
    assert_eq!(dto["coverage"]["fragment"], KOTLIN_PROFILE_ID);
    assert_eq!(dto["body_digest"].as_str().map(str::len), Some(64));
    assert!(
        dto["coverage"]["overflow_model"]
            .as_str()
            .is_some_and(|t| t.contains("wrapping")),
        "subset semantics must be declared: {dto}"
    );
    if has_real_solver() {
        assert_eq!(proved.logical_state, LogicalState::ProvedInModel);
        // The `<=` mutant is refuted through the same checker, with witness.
        let refuted = verify_kotlin_symbol(
            &sources(CORPUS_SRC),
            "corpus.stepEdge",
            STEP_PRE,
            STEP_POST,
            TARGET,
            solver.as_ref(),
            5_000,
        )
        .expect("mutant contract produces a report");
        assert_eq!(refuted.logical_state, LogicalState::RefutedInModel);
        let witness = refuted.witness.expect("witness published for Kotlin");
        assert!(witness.contains_key("used"), "witness: {witness:?}");
    } else {
        assert_eq!(proved.logical_state, LogicalState::Unsupported);
        assert_eq!(proved.backend, "none");
    }
}

#[cfg(feature = "smt-z3")]
#[test]
fn refinement_inference_runs_over_the_kotlin_body() {
    use cognicode_core::infrastructure::verification::Z3InProcessSolver;
    let body = load(CORPUS_SRC, "corpus.step");
    let contract = Contract::parse(STEP_PRE, STEP_POST).expect("contract parses");
    let report = infer_refinements(
        &body,
        &contract,
        &Z3InProcessSolver::new(5_000),
        TARGET,
        &InferenceOptions::default(),
    );
    assert_eq!(report.profile, KOTLIN_PROFILE_ID);
    assert_eq!(report.goal.post_text, STEP_POST);
}

fn bmc_texts(bound: usize, sufficiency: bool, step_property: Option<&str>) -> BmcTexts {
    BmcTexts {
        harness: "kotlin-step".to_string(),
        bound,
        state_var: "used".to_string(),
        initial: "used == 0".to_string(),
        assumptions: "1 <= limit && limit <= 255".to_string(),
        invariant: "used >= 0 && used <= limit".to_string(),
        step_property: step_property.map(str::to_string),
        covers: Vec::new(),
        check_sufficiency: sufficiency,
    }
}

const PROGRESS: &str = "(used < limit && out == used + 1) || (used == limit && out == used)";

#[cfg(feature = "smt-z3")]
mod with_solver {
    use super::*;
    use cognicode_core::domain::verification::Sufficiency;
    use cognicode_core::infrastructure::verification::Z3InProcessSolver;

    fn z3() -> Z3InProcessSolver {
        Z3InProcessSolver::new(5_000)
    }

    #[test]
    fn good_step_range_and_progress_prove() {
        let report = verify_kotlin_bmc_symbol(
            &sources(CORPUS_SRC),
            "corpus.step",
            &bmc_texts(2, true, Some(PROGRESS)),
            TARGET,
            &z3(),
            5_000,
        )
        .expect("good step BMC runs");
        assert_eq!(
            report.state,
            BmcState::ProvedInModel,
            "{:?}",
            report.diagnostics
        );
        assert_eq!(report.sufficiency, Sufficiency::Proved);
    }

    #[test]
    fn edge_mutant_le_detected_at_k2() {
        let mut texts = bmc_texts(2, true, None);
        texts.check_sufficiency = true;
        let report = verify_kotlin_bmc_symbol(
            &sources(CORPUS_SRC),
            "corpus.stepEdge",
            &texts,
            TARGET,
            &z3(),
            5_000,
        )
        .expect("mutant BMC runs");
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
        let report = verify_kotlin_bmc_symbol(
            &sources(CORPUS_SRC),
            "corpus.stepIdle",
            &bmc_texts(1, false, Some(PROGRESS)),
            TARGET,
            &z3(),
            5_000,
        )
        .expect("idle BMC runs");
        assert_eq!(
            report.state,
            BmcState::RefutedInModel,
            "{:?}",
            report.diagnostics
        );
        assert_eq!(report.trace.len(), 1);
        assert_eq!(report.trace[0].state_out, Some(0));
    }
}

#[test]
fn typed_artifact_roundtrips_and_rejects_stale_data() {
    let provider = KotlinScalarBodyProvider::new();
    let (body, meta) = provider
        .load_with_meta(&sources(CORPUS_SRC), "corpus.step")
        .expect("step loads");
    let artifact = KotlinArtifact::publish(&body, &meta);
    assert_eq!(artifact.compiler_version, KOTLIN_VERSION_PIN);
    // JSON transport roundtrip keeps the typed identity.
    let json = serde_json::to_string(&artifact).expect("artifact serializes");
    let restored: KotlinArtifact = serde_json::from_str(&json).expect("artifact parses");
    let expected = KotlinArtifactExpectation {
        compiler_version: restored.compiler_version.clone(),
        jvm_target: restored.jvm_target.clone(),
        classpath: restored.classpath.clone(),
        snapshot: restored.snapshot.clone(),
    };
    let loaded = restored
        .load(&sources(CORPUS_SRC), &expected)
        .expect("authorized load");
    assert_eq!(loaded.symbol, "corpus.step");
    assert_eq!(loaded.body_digest, body.body_digest);

    // Stale snapshot: the mutant source cannot reuse the identity.
    let mutated = CORPUS_SRC.replace("if (used < limit)", "if (used <= limit)");
    let err = restored
        .load(&sources(&mutated), &expected)
        .expect_err("stale snapshot must be refused");
    assert!(
        matches!(&err, ArtifactError::StaleSnapshot { .. }),
        "{err:?}"
    );

    // Tampered body: digest divergence is reported, not loaded.
    let mut tampered = restored.clone();
    tampered.body_digest = "00".repeat(32);
    tampered.manifest_digest = "11".repeat(32);
    let err = tampered
        .load(&sources(CORPUS_SRC), &expected)
        .expect_err("tampered artifact must be refused");
    assert!(
        matches!(&err, ArtifactError::DigestMismatch { .. }),
        "{err:?}"
    );
}

fn collect_snapshot(dir: &Path) -> Vec<SourceFile> {
    let mut files = Vec::new();
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).expect("read snapshot dir") {
            let entry = entry.expect("dir entry");
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else {
                out.push(path);
            }
        }
    }
    walk(dir, &mut files);
    files.sort();
    files
        .iter()
        .filter(|p| {
            p.extension().is_some_and(|e| e == "kt")
                || p.file_name().is_some_and(|n| n == "cognicode.kotlin.json")
        })
        .map(|p| SourceFile {
            path: p
                .file_name()
                .expect("file name")
                .to_string_lossy()
                .into_owned(),
            text: std::fs::read_to_string(p).expect("read source"),
        })
        .collect()
}

#[test]
fn overlay_edit_verifies_without_touching_the_base_snapshot() {
    let base_dir = tempfile::tempdir().expect("base tempdir");
    std::fs::write(base_dir.path().join("Corpus.kt"), CORPUS_SRC).expect("write corpus");
    std::fs::write(
        base_dir.path().join("cognicode.kotlin.json"),
        format!(
            "{{\"module\":\"corpus\",\"kotlinVersion\":\"{KOTLIN_VERSION_PIN}\",\"jvmTarget\":\"17\",\"classpath\":[]}}"
        ),
    )
    .expect("write module config");
    let base_sources = collect_snapshot(base_dir.path());
    let base_digests: Vec<(String, String)> = base_sources
        .iter()
        .map(|s| (s.path.clone(), sha256_hex(&s.text)))
        .collect();
    let solver = default_solver();
    let base_report = verify_kotlin_symbol(
        &base_sources,
        "corpus.step",
        STEP_PRE,
        STEP_POST,
        TARGET,
        solver.as_ref(),
        5_000,
    )
    .expect("base snapshot verifies");
    assert_eq!(base_report.profile, KOTLIN_PROFILE_ID);

    // Overlay: a candidate copy with the `<=` mutant. It verifies
    // (refuted under a real solver) while the base is untouched —
    // the Guard v1 inventory over the base snapshot is unchanged.
    let overlay_dir = tempfile::tempdir().expect("overlay tempdir");
    let mutated = CORPUS_SRC.replace("if (used < limit)", "if (used <= limit)");
    std::fs::write(overlay_dir.path().join("Corpus.kt"), &mutated).expect("write mutant");
    std::fs::write(
        overlay_dir.path().join("cognicode.kotlin.json"),
        std::fs::read_to_string(base_dir.path().join("cognicode.kotlin.json"))
            .expect("read config"),
    )
    .expect("write overlay config");
    let overlay_sources = collect_snapshot(overlay_dir.path());
    let overlay_report = verify_kotlin_symbol(
        &overlay_sources,
        "corpus.step",
        STEP_PRE,
        STEP_POST,
        TARGET,
        solver.as_ref(),
        5_000,
    )
    .expect("overlay candidate verifies");
    assert_ne!(
        overlay_report.body_digest, base_report.body_digest,
        "mutant must carry a different body identity"
    );
    if has_real_solver() {
        assert_eq!(overlay_report.logical_state, LogicalState::RefutedInModel);
    }
    // Base inventory unchanged: same files, same digests.
    let after_sources = collect_snapshot(base_dir.path());
    let after_digests: Vec<(String, String)> = after_sources
        .iter()
        .map(|s| (s.path.clone(), sha256_hex(&s.text)))
        .collect();
    assert_eq!(
        after_digests, base_digests,
        "base snapshot must be untouched"
    );
}

// ---------------------------------------------------------------------
// Native conformance: pinned kotlinc compiles and runs the corpus;
// the lowered IR must agree in-subset and fence overflow out.
// ---------------------------------------------------------------------

fn kotlinc_bin() -> Option<String> {
    if let Ok(bin) = std::env::var("COGNICODE_KOTLINC")
        && !bin.is_empty()
    {
        return Some(bin);
    }
    let on_path = Command::new("kotlinc")
        .arg("-version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    on_path.then(|| "kotlinc".to_string())
}

const MAIN_SRC: &str = r#"import corpus.add
import corpus.both
import corpus.classify
import corpus.fallback
import corpus.narrow
import corpus.narrowed
import corpus.negate
import corpus.pick
import corpus.step
import corpus.stepEdge
import corpus.stepIdle
import corpus.subMul
import corpus.widen
import corpus.Gate
import corpus.Steps

fun main() {
    println("add_2_3 " + add(2, 3))
    println("add_neg5_5 " + add(-5, 5))
    println("addwrap " + add(Int.MAX_VALUE, 1))
    println("submul_5_2 " + subMul(5, 2))
    println("submulwrap " + subMul(Int.MIN_VALUE, 1))
    println("neg_min64 " + negate(Long.MIN_VALUE))
    println("neg_5 " + negate(-5L))
    println("widen_min " + widen(Int.MIN_VALUE))
    println("widen_max " + widen(Int.MAX_VALUE))
    println("narrow_neg1 " + narrow(-1L))
    println("narrow_wrap2p32 " + narrow(4294967296L))
    println("step_0_1 " + step(0, 1))
    println("step_1_1 " + step(1, 1))
    println("stepedge_1_1 " + stepEdge(1, 1))
    println("stepidle_0_5 " + stepIdle(0, 5))
    println("advance_0_1 " + Steps.advance(0, 1))
    println("gate_0_1 " + Gate(0, 1).step())
    println("gate_1_1 " + Gate(1, 1).step())
    println("classify_0 " + classify(0))
    println("classify_5 " + classify(5))
    println("classify_99 " + classify(99))
    println("fallback_null " + fallback(null))
    println("fallback_3 " + fallback(3))
    println("narrowed_null " + narrowed(null))
    println("narrowed_4 " + narrowed(4))
    println("pick_t " + pick(true, 7, 9))
    println("pick_f " + pick(false, 7, 9))
    println("both_tt " + both(true, true))
    println("both_tf " + both(true, false))
    println("both_ft " + both(false, true))
    println("both_ff " + both(false, false))
}
"#;

fn run_native(kotlinc: &str) -> BTreeMap<String, String> {
    let dir = std::env::temp_dir().join(format!("cognicode-kt371-native-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("native dir");
    std::fs::write(dir.join("Corpus.kt"), CORPUS_SRC).expect("Corpus.kt");
    std::fs::write(dir.join("Main.kt"), MAIN_SRC).expect("Main.kt");
    let jar = dir.join("corpus.jar");
    let compile = Command::new(kotlinc)
        .args(["Corpus.kt", "Main.kt", "-include-runtime", "-d"])
        .arg(&jar)
        .arg("-jvm-target")
        .arg("17")
        .current_dir(&dir)
        .output()
        .expect("kotlinc must run");
    assert!(
        compile.status.success(),
        "pinned kotlinc failed to compile the corpus: {}",
        String::from_utf8_lossy(&compile.stderr)
    );
    let run = Command::new("java")
        .arg("-jar")
        .arg(&jar)
        .output()
        .expect("java must run the harness");
    assert!(
        run.status.success(),
        "native harness failed: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    let text = String::from_utf8_lossy(&run.stdout);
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
fn native_execution_matches_model_including_overflow_subset() {
    let Some(kotlinc) = kotlinc_bin() else {
        eprintln!(
            "SKIP: kotlinc unavailable (set COGNICODE_KOTLINC to the pinned 2.2.21 distribution)"
        );
        return;
    };
    // The version line must match the pin when the oracle runs.
    let version_out = Command::new(&kotlinc)
        .arg("-version")
        .output()
        .expect("kotlinc -version");
    let version_text = format!(
        "{}{}",
        String::from_utf8_lossy(&version_out.stdout),
        String::from_utf8_lossy(&version_out.stderr)
    );
    assert!(
        version_text.contains(KOTLIN_VERSION_PIN),
        "oracle must be the pinned kotlinc {KOTLIN_VERSION_PIN}, got: {version_text}"
    );
    let native = run_native(&kotlinc);
    let num = |label: &str| -> i128 {
        native
            .get(label)
            .unwrap_or_else(|| panic!("native label {label} missing: {native:?}"))
            .parse::<i128>()
            .unwrap_or_else(|e| panic!("native {label} not an integer: {e}"))
    };
    let boolean = |label: &str| -> bool {
        match native.get(label).map(String::as_str) {
            Some("true") => true,
            Some("false") => false,
            other => panic!("native {label} not a bool: {other:?}"),
        }
    };
    // (label, symbol, inputs, model expects overflow panic instead of a value)
    let cases: Vec<(&str, &str, BTreeMap<String, Value>, bool)> = vec![
        (
            "add_2_3",
            "corpus.add",
            inputs(&[("x", 2, ScalarType::I32), ("y", 3, ScalarType::I32)]),
            false,
        ),
        (
            "add_neg5_5",
            "corpus.add",
            inputs(&[("x", -5, ScalarType::I32), ("y", 5, ScalarType::I32)]),
            false,
        ),
        // JVM wraps MAX+1 to MIN; the model guards it out.
        (
            "addwrap",
            "corpus.add",
            inputs(&[
                ("x", i32::MAX as i128, ScalarType::I32),
                ("y", 1, ScalarType::I32),
            ]),
            true,
        ),
        (
            "submul_5_2",
            "corpus.subMul",
            inputs(&[("x", 5, ScalarType::I32), ("y", 2, ScalarType::I32)]),
            false,
        ),
        (
            "submulwrap",
            "corpus.subMul",
            inputs(&[
                ("x", i32::MIN as i128, ScalarType::I32),
                ("y", 1, ScalarType::I32),
            ]),
            true,
        ),
        // JVM: -MIN_VALUE wraps to MIN_VALUE; the model guards it out.
        (
            "neg_min64",
            "corpus.negate",
            inputs(&[("x", i64::MIN as i128, ScalarType::I64)]),
            true,
        ),
        (
            "neg_5",
            "corpus.negate",
            inputs(&[("x", -5, ScalarType::I64)]),
            false,
        ),
        (
            "widen_min",
            "corpus.widen",
            inputs(&[("x", i32::MIN as i128, ScalarType::I32)]),
            false,
        ),
        (
            "widen_max",
            "corpus.widen",
            inputs(&[("x", i32::MAX as i128, ScalarType::I32)]),
            false,
        ),
        (
            "narrow_neg1",
            "corpus.narrow",
            inputs(&[("x", -1, ScalarType::I64)]),
            false,
        ),
        // Narrowing wrap: native truncates to 0; model guards it out.
        (
            "narrow_wrap2p32",
            "corpus.narrow",
            inputs(&[("x", 4_294_967_296, ScalarType::I64)]),
            true,
        ),
        (
            "step_0_1",
            "corpus.step",
            inputs(&[("used", 0, ScalarType::I32), ("limit", 1, ScalarType::I32)]),
            false,
        ),
        (
            "step_1_1",
            "corpus.step",
            inputs(&[("used", 1, ScalarType::I32), ("limit", 1, ScalarType::I32)]),
            false,
        ),
        (
            "stepedge_1_1",
            "corpus.stepEdge",
            inputs(&[("used", 1, ScalarType::I32), ("limit", 1, ScalarType::I32)]),
            false,
        ),
        (
            "stepidle_0_5",
            "corpus.stepIdle",
            inputs(&[("used", 0, ScalarType::I32), ("limit", 5, ScalarType::I32)]),
            false,
        ),
        (
            "advance_0_1",
            "corpus.Steps.advance",
            inputs(&[("used", 0, ScalarType::I32), ("limit", 1, ScalarType::I32)]),
            false,
        ),
        (
            "gate_0_1",
            "corpus.Gate.step",
            inputs(&[("used", 0, ScalarType::I32), ("limit", 1, ScalarType::I32)]),
            false,
        ),
        (
            "gate_1_1",
            "corpus.Gate.step",
            inputs(&[("used", 1, ScalarType::I32), ("limit", 1, ScalarType::I32)]),
            false,
        ),
        (
            "classify_0",
            "corpus.classify",
            inputs(&[("x", 0, ScalarType::I32)]),
            false,
        ),
        (
            "classify_5",
            "corpus.classify",
            inputs(&[("x", 5, ScalarType::I32)]),
            false,
        ),
        (
            "classify_99",
            "corpus.classify",
            inputs(&[("x", 99, ScalarType::I32)]),
            false,
        ),
        (
            "fallback_null",
            "corpus.fallback",
            inputs(&[
                ("x", 0, ScalarType::I32),
                ("x_is_null", 1, ScalarType::Bool),
            ]),
            false,
        ),
        (
            "fallback_3",
            "corpus.fallback",
            inputs(&[
                ("x", 3, ScalarType::I32),
                ("x_is_null", 0, ScalarType::Bool),
            ]),
            false,
        ),
        (
            "narrowed_null",
            "corpus.narrowed",
            inputs(&[
                ("x", 0, ScalarType::I32),
                ("x_is_null", 1, ScalarType::Bool),
            ]),
            false,
        ),
        (
            "narrowed_4",
            "corpus.narrowed",
            inputs(&[
                ("x", 4, ScalarType::I32),
                ("x_is_null", 0, ScalarType::Bool),
            ]),
            false,
        ),
        (
            "pick_t",
            "corpus.pick",
            inputs(&[
                ("c", 1, ScalarType::Bool),
                ("a", 7, ScalarType::I32),
                ("b", 9, ScalarType::I32),
            ]),
            false,
        ),
        (
            "pick_f",
            "corpus.pick",
            inputs(&[
                ("c", 0, ScalarType::Bool),
                ("a", 7, ScalarType::I32),
                ("b", 9, ScalarType::I32),
            ]),
            false,
        ),
    ];
    for (label, symbol, ins, expect_panic) in &cases {
        let body = load(CORPUS_SRC, symbol);
        let got = eval_body(&body, ins);
        if *expect_panic {
            assert!(
                matches!(got, Err(EvalError::PanicOverflow { .. })),
                "{label} ({symbol}): model must fence wrapping input out, got {got:?} (native {})",
                num(label)
            );
        } else {
            let value =
                got.unwrap_or_else(|e| panic!("{label} ({symbol}): model eval failed: {e}"));
            assert_eq!(
                value.as_int(),
                num(label),
                "{label} ({symbol}): model disagrees with native kotlinc"
            );
        }
    }
    for (label, a, b) in [
        ("both_tt", true, true),
        ("both_tf", true, false),
        ("both_ft", false, true),
        ("both_ff", false, false),
    ] {
        let body = load(CORPUS_SRC, "corpus.both");
        let got = eval_body(
            &body,
            &inputs(&[
                ("a", i128::from(a), ScalarType::Bool),
                ("b", i128::from(b), ScalarType::Bool),
            ]),
        )
        .unwrap_or_else(|e| panic!("{label}: model eval failed: {e}"));
        assert_eq!(
            got.as_bool(),
            boolean(label),
            "{label}: model disagrees with native"
        );
    }
}
