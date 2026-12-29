//! AFV-12 (CGH-370): Go profile conformance over the AFV-01 backend.
//!
//! The Go frontend (`go/types` + `go/ssa` helper) lowers pure scalar
//! Go functions into the same typed-body IR the Rust frontend
//! produces; the same contract checker and BMC engine decide them.
//! This corpus compares, case by case:
//!
//! - native Go execution (`go run` of an authorized harness) against
//!   concrete model evaluation of the lowered IR — arithmetic,
//!   branches/phis, booleans, widening conversions, guarded narrowing
//!   conversions, unsigned widths and `(scalar, nil error)` returns;
//! - declared subset semantics where Go wraps but the shared IR's
//!   checked operations guard: wrapping executions are outside the
//!   modelled paths (model evaluation is an overflow panic, native
//!   Go returns the wrapped value — both asserted, never conflated);
//! - BMC step fixtures equivalent to AFV-02 (range invariant,
//!   progress, `<=` mutant, inert return) through the same engine;
//! - gaps: goroutines, channels, maps, floats, loops, division,
//!   calls, slices, shifts and non-nil multi-results are refused as
//!   `Unsupported` with no body and no report (no coverage elevation).
//!
//! Tests that need the Go toolchain skip themselves loudly when `go`
//! is unavailable; the helper-build path is exercised for real here.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use cognicode_core::application::verification::verify_go_symbol;
use cognicode_core::domain::verification::port::{ProviderError, SourceFile};
use cognicode_core::domain::verification::{
    BmcSpec, BmcState, EvalError, GO_PROFILE_ID, GO_VERSION_PIN, GO_XTOOLS_VERSION_PIN,
    LanguageId, LogicalState, ScalarType, TypedBody,
    TypedBodyProvider, Value, check_bmc, eval_body, go_target_for_triple, parse_bmc_expr,
    registered_profiles,
};
use cognicode_core::infrastructure::verification::{
    GoScalarBodyProvider, GoTranslationMeta, default_solver, has_real_solver,
};

const TARGET: &str = "x86_64-unknown-linux-gnu";
const PKG: &str = "example.com/corpus";

const CORPUS_SRC: &str = r#"package corpus

func Add(x int32, y int32) int32 { return x + y }
func SubMul(x int32, y int32) int32 { return (x - y) * 2 }
func Step(used int32, limit int32) int32 {
	if used < limit {
		return used + 1
	}
	return used
}
func StepEdge(used int32, limit int32) int32 {
	if used <= limit {
		return used + 1
	}
	return used
}
func StepIdle(used int32, limit int32) int32 { return used }
func Negate(x int64) int64 { return -x }
func Both(a bool, b bool) bool { return (a && b) || !a }
func Widen(x int32) int64 { return int64(x) }
func Narrow(x int64) int32 { return int32(x) }
func OkAdd(x int32, y int32) (int32, error) { return x + y, nil }
func Inc8(x uint8) uint8 { return x + 1 }
func Pick(c bool, a int32, b int32) int32 {
	if c {
		return a
	}
	return b
}
"#;

const GAPS_SRC: &str = r#"package gaps

func helper(x int32) int32 { return x + 1 }
func Spawn(x int32) int32 {
	go func() {}()
	return x
}
func ChanRecv(ch chan int32) int32 { return <-ch }
func MapLookup(m map[string]int32, k string) int32 { return m[k] }
func FloatFn(x float64) float64 { return x + 1 }
func LoopFn(n int32) int32 {
	s := int32(0)
	for i := int32(0); i < n; i++ {
		s += i
	}
	return s
}
func DivFn(x int32, y int32) int32 { return x / y }
func RemFn(x int32, y int32) int32 { return x % y }
func CallFn(x int32) int32 { return helper(x) }
func SliceFn(s []int32) int32 { return s[0] }
func ShiftFn(x int32, y uint) int32 { return x << y }
func BoolPair(x int32) (int32, bool) { return x, x > 0 }
func MayErr(x int32) (int32, error) {
	if x < 0 {
		return 0, errNeg
	}
	return x, nil
}

var errNeg = errorString("neg")

type errorString string

func (e errorString) Error() string { return string(e) }
"#;

fn go_bin() -> Option<String> {
    if let Ok(bin) = std::env::var("COGNICODE_GO")
        && !bin.is_empty()
    {
        return Some(bin);
    }
    for candidate in ["go", "/home/linuxbrew/.linuxbrew/bin/go"] {
        let ok = Command::new(candidate)
            .arg("version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if ok {
            return Some(candidate.to_string());
        }
    }
    None
}

fn helper_bin() -> Option<PathBuf> {
    static BIN: OnceLock<Option<PathBuf>> = OnceLock::new();
    BIN.get_or_init(|| {
        let go = go_bin()?;
        let dir =
            std::env::temp_dir().join(format!("cognicode-go370-helper-{}", std::process::id()));
        std::fs::create_dir_all(&dir).ok()?;
        let out = dir.join("cognicode-go-frontend");
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("go-frontend");
        let status = Command::new(&go)
            .arg("build")
            .arg("-o")
            .arg(&out)
            .arg(".")
            .current_dir(&manifest)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .ok()?;
        if status.success() && out.exists() {
            Some(out)
        } else {
            None
        }
    })
    .clone()
}

/// Build the test body via the provider; returns None (skip) when the
/// Go toolchain/helper is unavailable in this environment.
fn load_meta(src: &str, symbol: &str) -> Option<(TypedBody, GoTranslationMeta)> {
    let bin = helper_bin()?;
    let provider = GoScalarBodyProvider::new(bin).with_target(TARGET);
    Some(
        provider
            .load_with_meta(
                &[SourceFile {
                    path: "corpus.go".to_string(),
                    text: src.to_string(),
                }],
                symbol,
            )
            .unwrap_or_else(|e| panic!("{symbol} must load into go-scalar-v1: {e}")),
    )
}

fn load(src: &str, symbol: &str) -> Option<TypedBody> {
    load_meta(src, symbol).map(|(body, _)| body)
}

fn inputs(pairs: &[(&str, i128, ScalarType)]) -> BTreeMap<String, Value> {
    pairs
        .iter()
        .map(|(k, v, ty)| (k.to_string(), Value::Int(*v, ty.clone())))
        .collect()
}

#[test]
fn profile_registry_publishes_go_with_pinned_versions() {
    let profiles = registered_profiles();
    let go = profiles
        .iter()
        .find(|p| p.language == LanguageId::Go)
        .expect("go profile registered");
    assert_eq!(go.profile_id, GO_PROFILE_ID);
    assert_eq!(
        LanguageId::from_profile(GO_PROFILE_ID),
        Some(LanguageId::Go)
    );
    assert_eq!(LanguageId::Go.profile_id(), GO_PROFILE_ID);
    assert_eq!(
        go_target_for_triple("x86_64-unknown-linux-gnu"),
        ("linux".to_string(), "amd64".to_string())
    );
}

#[test]
fn identity_resolution_and_snapshot_digest() {
    let Some((body, meta)) = load_meta(CORPUS_SRC, &format!("{PKG}.Step")) else {
        eprintln!("SKIP: go toolchain/helper unavailable");
        return;
    };
    assert_eq!(body.symbol, format!("{PKG}.Step"));
    assert_eq!(body.profile, GO_PROFILE_ID);
    assert_eq!(meta.go_version, GO_VERSION_PIN);
    assert_eq!(meta.x_tools_version, GO_XTOOLS_VERSION_PIN);
    assert_eq!(
        (meta.goos.as_str(), meta.goarch.as_str()),
        ("linux", "amd64")
    );
    assert!(
        meta.files
            .iter()
            .any(|(p, d)| p == "corpus.go" && d.len() == 64),
        "snapshot file digests: {:?}",
        meta.files
    );
    assert_eq!(body.params.len(), 2);
    assert_eq!(body.params[0].ty, ScalarType::I32);
    assert_eq!(body.return_type, ScalarType::I32);
    assert!(body.span.start_line >= 1, "real span, not synthesized");

    // Same snapshot, same identity: stable digest.
    let again = load(CORPUS_SRC, &format!("{PKG}.Step")).expect("reload");
    assert_eq!(again.body_digest, body.body_digest);

    // Changed function text: different digest (snapshot identity).
    let changed = CORPUS_SRC.replace("return used + 1", "return used + 2");
    let changed_body = load(&changed, &format!("{PKG}.Step")).expect("changed loads");
    assert_ne!(changed_body.body_digest, body.body_digest);

    // Bare name is not identity; wrong package is not found.
    let bin = helper_bin().expect("helper");
    let provider = GoScalarBodyProvider::new(bin).with_target(TARGET);
    let src = [
        SourceFile {
            path: "go.mod".to_string(),
            text: format!("module {PKG}\n\ngo 1.27\n"),
        },
        SourceFile {
            path: "corpus.go".to_string(),
            text: CORPUS_SRC.to_string(),
        },
    ];
    assert!(
        matches!(
            provider.load(&src, "Step"),
            Err(ProviderError::NotFound { .. })
        ),
        "bare name must not resolve"
    );
    assert!(
        matches!(
            provider.load(&src, "example.com/other.Step"),
            Err(ProviderError::NotFound { .. })
        ),
        "wrong package must not resolve"
    );
    assert!(
        matches!(
            provider.load(&src, &format!("{PKG}.Nope")),
            Err(ProviderError::NotFound { .. })
        ),
        "missing function must not resolve"
    );
}

#[test]
fn gaps_are_unsupported_without_body_or_report() {
    let Some(bin) = helper_bin() else {
        eprintln!("SKIP: go toolchain/helper unavailable");
        return;
    };
    let provider = GoScalarBodyProvider::new(&bin).with_target(TARGET);
    let src = [SourceFile {
        path: "gaps.go".to_string(),
        text: GAPS_SRC.to_string(),
    }];
    let solver = default_solver();
    for (func, needle) in [
        ("Spawn", "goroutine"),
        ("ChanRecv", "chan"),
        ("MapLookup", "outside"),
        ("FloatFn", "outside"),
        ("LoopFn", "outside"),
        ("DivFn", "outside"),
        ("RemFn", "outside"),
        ("CallFn", "call"),
        ("SliceFn", "outside"),
        ("ShiftFn", "outside"),
        ("BoolPair", "multiple results"),
        ("MayErr", "outside"),
    ] {
        let symbol = format!("example.com/gaps.{func}");
        let err = provider
            .load(&src, &symbol)
            .expect_err(&format!("{func} must be a gap"));
        match &err {
            ProviderError::Unsupported { construct, .. } => {
                assert!(
                    construct.to_lowercase().contains(needle),
                    "{func}: construct `{construct}` must mention `{needle}`"
                );
            }
            other => panic!("{func}: expected Unsupported gap, got {other:?}"),
        }
        // No report is produced for a gap: verification fails at load,
        // so no coverage (and no S4 compiler-IR claim) is elevated.
        let verdict = verify_go_symbol(
            &src,
            &symbol,
            "true",
            "out == out",
            TARGET,
            solver.as_ref(),
            5_000,
            &bin,
        );
        assert!(verdict.is_err(), "{func}: gap must not produce a report");
    }
}

const MAIN_SRC: &str = r#"package main

import (
	"fmt"
	"math"

	corpus "example.com/corpus"
)

func main() {
	fmt.Println("add_2_3", corpus.Add(2, 3))
	fmt.Println("add_neg5_5", corpus.Add(-5, 5))
	fmt.Println("submul_5_2", corpus.SubMul(5, 2))
	fmt.Println("submul_0_3", corpus.SubMul(0, 3))
	fmt.Println("addwrap", corpus.Add(math.MaxInt32, 1))
	fmt.Println("neg_min64", corpus.Negate(math.MinInt64))
	fmt.Println("neg_5", corpus.Negate(-5))
	fmt.Println("widen_min", corpus.Widen(math.MinInt32))
	fmt.Println("widen_max", corpus.Widen(math.MaxInt32))
	fmt.Println("narrow_neg1", corpus.Narrow(-1))
	fmt.Println("narrow_max32", corpus.Narrow(math.MaxInt32))
	fmt.Println("narrow_wrap2p32", corpus.Narrow(4294967296))
	fmt.Println("step_0_1", corpus.Step(0, 1))
	fmt.Println("step_1_1", corpus.Step(1, 1))
	fmt.Println("stepedge_1_1", corpus.StepEdge(1, 1))
	fmt.Println("stepidle_0_5", corpus.StepIdle(0, 5))
	fmt.Println("inc8_254", corpus.Inc8(254))
	fmt.Println("inc8_255", corpus.Inc8(255))
	fmt.Println("pick_t", corpus.Pick(true, 7, 9))
	fmt.Println("pick_f", corpus.Pick(false, 7, 9))
	v, err := corpus.OkAdd(20, 22)
	fmt.Println("okadd_v", v)
	fmt.Println("okadd_err", err == nil)
	fmt.Println("both_tt", corpus.Both(true, true))
	fmt.Println("both_tf", corpus.Both(true, false))
	fmt.Println("both_ft", corpus.Both(false, true))
	fmt.Println("both_ff", corpus.Both(false, false))
}
"#;

fn run_native() -> BTreeMap<String, String> {
    let go = go_bin().expect("go for native run");
    let dir = std::env::temp_dir().join(format!("cognicode-go370-native-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("cmd")).expect("native dir");
    std::fs::write(dir.join("go.mod"), format!("module {PKG}\n\ngo 1.27\n")).expect("go.mod");
    std::fs::write(dir.join("corpus.go"), CORPUS_SRC).expect("corpus.go");
    std::fs::write(dir.join("cmd").join("main.go"), MAIN_SRC).expect("main.go");
    let output = Command::new(&go)
        .args(["run", "./cmd"])
        .current_dir(&dir)
        .output()
        .expect("go run native harness");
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
fn native_execution_matches_model_including_overflow_subset() {
    if helper_bin().is_none() || go_bin().is_none() {
        eprintln!("SKIP: go toolchain/helper unavailable");
        return;
    }
    let native = run_native();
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

    // (label, symbol, inputs, model expects panic instead of a value)
    let cases: Vec<(&str, &str, BTreeMap<String, Value>, bool)> = vec![
        (
            "add_2_3",
            "Add",
            inputs(&[("x", 2, ScalarType::I32), ("y", 3, ScalarType::I32)]),
            false,
        ),
        (
            "add_neg5_5",
            "Add",
            inputs(&[("x", -5, ScalarType::I32), ("y", 5, ScalarType::I32)]),
            false,
        ),
        (
            "submul_5_2",
            "SubMul",
            inputs(&[("x", 5, ScalarType::I32), ("y", 2, ScalarType::I32)]),
            false,
        ),
        (
            "submul_0_3",
            "SubMul",
            inputs(&[("x", 0, ScalarType::I32), ("y", 3, ScalarType::I32)]),
            false,
        ),
        // Go wraps MaxInt32+1 to MinInt32; the model guards it out.
        (
            "addwrap",
            "Add",
            inputs(&[
                ("x", i32::MAX as i128, ScalarType::I32),
                ("y", 1, ScalarType::I32),
            ]),
            true,
        ),
        // Go: -MinInt64 wraps to MinInt64; the model guards it out.
        (
            "neg_min64",
            "Negate",
            inputs(&[("x", i64::MIN as i128, ScalarType::I64)]),
            true,
        ),
        (
            "neg_5",
            "Negate",
            inputs(&[("x", -5, ScalarType::I64)]),
            false,
        ),
        (
            "widen_min",
            "Widen",
            inputs(&[("x", i32::MIN as i128, ScalarType::I32)]),
            false,
        ),
        (
            "widen_max",
            "Widen",
            inputs(&[("x", i32::MAX as i128, ScalarType::I32)]),
            false,
        ),
        (
            "narrow_neg1",
            "Narrow",
            inputs(&[("x", -1, ScalarType::I64)]),
            false,
        ),
        (
            "narrow_max32",
            "Narrow",
            inputs(&[("x", i32::MAX as i128, ScalarType::I64)]),
            false,
        ),
        // Narrowing wrap: native truncates to 0; model guards it out.
        (
            "narrow_wrap2p32",
            "Narrow",
            inputs(&[("x", 4294967296, ScalarType::I64)]),
            true,
        ),
        (
            "step_0_1",
            "Step",
            inputs(&[("used", 0, ScalarType::I32), ("limit", 1, ScalarType::I32)]),
            false,
        ),
        (
            "step_1_1",
            "Step",
            inputs(&[("used", 1, ScalarType::I32), ("limit", 1, ScalarType::I32)]),
            false,
        ),
        (
            "stepedge_1_1",
            "StepEdge",
            inputs(&[("used", 1, ScalarType::I32), ("limit", 1, ScalarType::I32)]),
            false,
        ),
        (
            "stepidle_0_5",
            "StepIdle",
            inputs(&[("used", 0, ScalarType::I32), ("limit", 5, ScalarType::I32)]),
            false,
        ),
        (
            "inc8_254",
            "Inc8",
            inputs(&[("x", 254, ScalarType::U8)]),
            false,
        ),
        // uint8 wraps 255+1 to 0 natively; the model guards it out.
        (
            "inc8_255",
            "Inc8",
            inputs(&[("x", 255, ScalarType::U8)]),
            true,
        ),
        (
            "pick_t",
            "Pick",
            inputs(&[
                ("c", 1, ScalarType::Bool),
                ("a", 7, ScalarType::I32),
                ("b", 9, ScalarType::I32),
            ]),
            false,
        ),
        (
            "pick_f",
            "Pick",
            inputs(&[
                ("c", 0, ScalarType::Bool),
                ("a", 7, ScalarType::I32),
                ("b", 9, ScalarType::I32),
            ]),
            false,
        ),
        (
            "okadd_v",
            "OkAdd",
            inputs(&[("x", 20, ScalarType::I32), ("y", 22, ScalarType::I32)]),
            false,
        ),
    ];
    for (label, func, ins, expect_panic) in cases {
        let body = load(CORPUS_SRC, &format!("{PKG}.{func}")).expect("loads");
        let got = eval_body(&body, &ins);
        if expect_panic {
            assert!(
                matches!(got, Err(EvalError::PanicOverflow { .. })),
                "{label}: wrapping native execution must be a modelled overflow gap, got {got:?}"
            );
            // Native value is the documented wrap; record it exists.
            let _ = num(label);
        } else {
            let value = got.unwrap_or_else(|e| panic!("{label}: model must evaluate: {e}"));
            assert_eq!(value.as_int(), num(label), "{label}: native Go vs model");
        }
    }
    assert_eq!(num("addwrap"), i32::MIN as i128, "native Go wraps");
    assert_eq!(num("neg_min64"), i64::MIN as i128, "native Go wraps");
    assert_eq!(num("narrow_wrap2p32"), 0, "native Go truncates");
    assert_eq!(num("inc8_255"), 0, "native Go wraps uint8");
    assert!(boolean("okadd_err"), "native OkAdd error is nil");

    for (label, a, b) in [
        ("both_tt", true, true),
        ("both_tf", true, false),
        ("both_ft", false, true),
        ("both_ff", false, false),
    ] {
        let body = load(CORPUS_SRC, &format!("{PKG}.Both")).expect("loads");
        let ins = inputs(&[
            ("a", i128::from(a), ScalarType::Bool),
            ("b", i128::from(b), ScalarType::Bool),
        ]);
        let got = eval_body(&body, &ins).expect("bool model evals");
        assert_eq!(got.as_bool(), boolean(label), "{label}");
    }

    // (scalar, nil error) lowering is flagged in translation meta.
    let (_, meta) = load_meta(CORPUS_SRC, &format!("{PKG}.OkAdd")).expect("meta");
    assert!(meta.dropped_nil_error);
    let (_, narrow_meta) = load_meta(CORPUS_SRC, &format!("{PKG}.Narrow")).expect("meta");
    assert_eq!(narrow_meta.guarded_conversions, 1);
}

#[test]
fn contract_verdict_via_shared_backend_for_go() {
    let Some(bin) = helper_bin() else {
        eprintln!("SKIP: go toolchain/helper unavailable");
        return;
    };
    let src = [SourceFile {
        path: "corpus.go".to_string(),
        text: CORPUS_SRC.to_string(),
    }];
    let solver = default_solver();
    let proved = verify_go_symbol(
        &src,
        &format!("{PKG}.Step"),
        "0 <= used && used <= limit && 1 <= limit && limit <= 255",
        "((used < limit && out == used + 1) || (used == limit && out == used))",
        TARGET,
        solver.as_ref(),
        5_000,
        &bin,
    )
    .expect("go report produced");
    assert_eq!(proved.language, LanguageId::Go);
    assert_eq!(proved.profile, GO_PROFILE_ID);
    assert_eq!(proved.coverage.fragment, GO_PROFILE_ID);
    assert!(
        proved
            .coverage
            .overflow_model
            .contains("wrapping arithmetic"),
        "subset semantics declared: {}",
        proved.coverage.overflow_model
    );
    if has_real_solver() {
        assert_eq!(
            proved.logical_state,
            LogicalState::ProvedInModel,
            "{proved:?}"
        );
        let refuted = verify_go_symbol(
            &src,
            &format!("{PKG}.Step"),
            "used < limit",
            "out == used",
            TARGET,
            solver.as_ref(),
            5_000,
            &bin,
        )
        .expect("go refutation report");
        assert_eq!(refuted.logical_state, LogicalState::RefutedInModel);
        let witness = refuted.witness.expect("witness published for Go");
        assert!(witness.contains_key("used"), "witness: {witness:?}");
    } else {
        assert_eq!(proved.logical_state, LogicalState::Unsupported);
        assert_eq!(proved.backend, "none");
    }
}

fn bmc_spec(bound: usize, sufficiency: bool, step_property: Option<&str>) -> BmcSpec {
    BmcSpec {
        harness: "go-step".to_string(),
        bound,
        state_var: "used".to_string(),
        initial: parse_bmc_expr("used == 0").unwrap(),
        initial_text: "used == 0".to_string(),
        assumptions: parse_bmc_expr("1 <= limit && limit <= 255").unwrap(),
        assumptions_text: "1 <= limit && limit <= 255".to_string(),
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
        let Some(body) = load(CORPUS_SRC, &format!("{PKG}.Step")) else {
            eprintln!("SKIP: go unavailable");
            return;
        };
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
    }

    #[test]
    fn edge_mutant_le_detected_at_k2() {
        let Some(body) = load(CORPUS_SRC, &format!("{PKG}.StepEdge")) else {
            eprintln!("SKIP: go unavailable");
            return;
        };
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
        let Some(body) = load(CORPUS_SRC, &format!("{PKG}.StepIdle")) else {
            eprintln!("SKIP: go unavailable");
            return;
        };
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
        let Some(body) = load(CORPUS_SRC, &format!("{PKG}.Step")) else {
            eprintln!("SKIP: go unavailable");
            return;
        };
        // State cover (AFV-02 semantics): reaching used == limit at
        // step 2 is the progress witness for the good step.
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
    let Some(body) = load(CORPUS_SRC, &format!("{PKG}.Step")) else {
        eprintln!("SKIP: go unavailable");
        return;
    };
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
