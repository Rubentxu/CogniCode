//! AFV-14 (CGH-372): Python profile conformance over the shared
//! scalar backend (same contract checker and BMC engine as Rust/Go).
//!
//! The Python frontend is a pure tree-sitter parse: analysis
//! executes no user code. Native Python execution appears only
//! here, as the test-harness oracle over safe fixtures authored by
//! this test file:
//!
//! - concrete model evaluation vs native execution — arithmetic,
//!   branches (incl. `elif`), booleans, augmented assignment,
//!   large exact integers beyond every machine width (`2**70`,
//!   `10**30`), and modelled exceptions (native raises vs model
//!   `Raised`);
//! - contract verdicts through the shared backend — mathematical
//!   `Int` with no machine bounds asserted, vacuity, and modelled
//!   raises reachable/unreachable under the precondition;
//! - BMC range/progress over the unbounded integer (no artificial
//!   upper bound on `limit`, unlike the fixed-width Go corpus);
//! - gaps: opaque calls, dynamic dispatch (attribute/subscript),
//!   undemonstrated types (unannotated/`str`/`float` params,
//!   unknown names, bool/int mixing, implicit `None`), division /
//!   modulo / power, loops, `try`, chained comparisons and
//!   decorated functions are refused as `Unsupported` (or a loud
//!   parse/identity error) with no body and no report;
//! - non-execution: a top-level side-effect call in the analyzed
//!   source leaves no marker file after load + verify, and a
//!   decorated function is refused without evaluating the decorator.
//!
//! Tests needing CPython skip themselves loudly when `python3` is
//! unavailable. The oracle pin is asserted against `python3
//! --version` when the toolchain is present.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Command;
use std::time::Instant;

use cognicode_core::application::verification::verify_python_symbol;
use cognicode_core::domain::verification::port::{ProviderError, SourceFile};
use cognicode_core::domain::verification::{
    BmcSpec, BmcState, EvalError, LanguageId, LogicalState, PYTHON_GRAMMAR_PIN, PYTHON_PROFILE_ID,
    PYTHON_VERSION_PIN, ScalarType, TypedBody, TypedBodyProvider, Value, check_bmc, eval_body,
    parse_bmc_expr, registered_profiles,
};
use cognicode_core::infrastructure::verification::{
    PythonScalarBodyProvider, default_solver, has_real_solver,
};

const TARGET: &str = "x86_64-unknown-linux-gnu";

const CORPUS_SRC: &str = r#"def add(x: int, y: int) -> int:
    return x + y


def sub_mul(x: int, y: int) -> int:
    return (x - y) * 2


def step(used: int, limit: int) -> int:
    if used < limit:
        return used + 1
    return used


def step_edge(used: int, limit: int) -> int:
    if used <= limit:
        return used + 1
    return used


def step_idle(used: int, limit: int) -> int:
    return used


def negate(x: int) -> int:
    return -x


def both(a: bool, b: bool) -> bool:
    return (a and b) or not a


def pick(c: bool, a: int, b: int) -> int:
    if c:
        return a
    return b


def checked(x: int) -> int:
    if x < 0:
        raise ValueError("neg")
    return x


def classify(n: int) -> int:
    if n < 0:
        return -1
    elif n == 0:
        return 0
    else:
        return 1


def bump(x: int) -> int:
    y = x
    y += 5
    return y
"#;

const GAPS_SRC: &str = r#"def helper(x: int) -> int:
    return x + 1


def call_fn(x: int) -> int:
    return helper(x)


def dispatch_fn(x: int) -> int:
    return x.real


def subscript_fn(xs: int) -> int:
    return xs[0]


def unannotated(x):
    return x + 1


def float_fn(x: float) -> float:
    return x + 1.0


def div_fn(x: int, y: int) -> int:
    return x // y


def mod_fn(x: int, y: int) -> int:
    return x % y


def pow_fn(x: int, y: int) -> int:
    return x ** y


def loop_fn(n: int) -> int:
    s = 0
    while s < n:
        s += 1
    return s


def str_fn(s: str) -> int:
    return 1


def none_fn(x: int) -> int:
    if x > 0:
        return x


def bool_mix(flag: bool) -> int:
    return flag + 1


def try_fn(x: int) -> int:
    try:
        raise ValueError
    except ValueError:
        return 0


def chained_fn(x: int) -> bool:
    return 0 < x < 10


def unknown_fn(x: int) -> int:
    return x + y


@register()
def decorated_fn(x: int) -> int:
    return x
"#;

fn src(text: &str) -> Vec<SourceFile> {
    vec![SourceFile {
        path: "corpus.py".to_string(),
        text: text.to_string(),
    }]
}

fn load(text: &str, symbol: &str) -> Result<TypedBody, ProviderError> {
    PythonScalarBodyProvider.load(&src(text), symbol)
}

fn inputs(pairs: &[(&str, i128, ScalarType)]) -> BTreeMap<String, Value> {
    pairs
        .iter()
        .map(|(k, v, ty)| (k.to_string(), Value::Int(*v, ty.clone())))
        .collect()
}

fn py_ints(pairs: &[(&str, i128)]) -> BTreeMap<String, Value> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), Value::Int(*v, ScalarType::PyInt)))
        .collect()
}

#[test]
fn profile_registry_publishes_python_with_pinned_versions() {
    let profiles = registered_profiles();
    let python = profiles
        .iter()
        .find(|p| p.language == LanguageId::Python)
        .expect("python profile registered");
    assert_eq!(python.profile_id, PYTHON_PROFILE_ID);
    assert_eq!(
        LanguageId::from_profile(PYTHON_PROFILE_ID),
        Some(LanguageId::Python)
    );
    assert_eq!(LanguageId::Python.profile_id(), PYTHON_PROFILE_ID);
    assert_eq!(LanguageId::parse("python"), Some(LanguageId::Python));
    let pin = python.toolchain_pin.as_deref().expect("python pin");
    assert!(pin.contains(PYTHON_VERSION_PIN), "{pin}");
    assert!(pin.contains(PYTHON_GRAMMAR_PIN), "{pin}");
    assert!(
        python.description.contains("mathematical"),
        "description declares Int semantics: {}",
        python.description
    );
    assert!(
        python.description.contains("no user code"),
        "description declares pure analysis: {}",
        python.description
    );
}

#[test]
fn identity_resolution_and_snapshot_digest() {
    let body = load(CORPUS_SRC, "corpus.step").expect("qualified load");
    assert_eq!(body.symbol, "corpus.step");
    assert_eq!(body.profile, PYTHON_PROFILE_ID);
    assert_eq!(body.params.len(), 2);
    assert_eq!(body.params[0].ty, ScalarType::PyInt);
    assert!(body.params[0].ty.is_unbounded());
    assert_eq!(body.return_type, ScalarType::PyInt);
    assert_eq!(body.file, "corpus.py");
    // Real span: the `def step` line of the corpus text.
    let step_line = CORPUS_SRC
        .lines()
        .position(|l| l.starts_with("def step("))
        .expect("step def line")
        + 1;
    assert_eq!(body.span.start_line as usize, step_line);
    assert_eq!(body.params[0].span.file, "corpus.py");
    assert_eq!(body.params[0].span.start_line as usize, step_line);

    // Bare name resolves when unambiguous.
    let bare = load(CORPUS_SRC, "step").expect("bare load");
    assert_eq!(bare.symbol, "corpus.step");
    assert_eq!(bare.body_digest, body.body_digest);

    // Changed function text: different digest (snapshot identity).
    let changed = CORPUS_SRC.replace("return used + 1", "return used + 2");
    let changed_body = load(&changed, "corpus.step").expect("changed loads");
    assert_ne!(changed_body.body_digest, body.body_digest);

    // Wrong module / missing function: NotFound, never a guess.
    assert!(matches!(
        load(CORPUS_SRC, "other.step"),
        Err(ProviderError::NotFound { .. })
    ));
    assert!(matches!(
        load(CORPUS_SRC, "corpus.nope"),
        Err(ProviderError::NotFound { .. })
    ));
    assert!(matches!(
        load(CORPUS_SRC, "nope"),
        Err(ProviderError::NotFound { .. })
    ));

    // Two modules defining the same bare name: Ambiguous; the
    // qualified form still resolves exactly one.
    let two = vec![
        SourceFile {
            path: "a.py".to_string(),
            text: "def f(x: int) -> int:\n    return x\n".to_string(),
        },
        SourceFile {
            path: "b.py".to_string(),
            text: "def f(x: int) -> int:\n    return x + 1\n".to_string(),
        },
    ];
    assert!(matches!(
        PythonScalarBodyProvider.load(&two, "f"),
        Err(ProviderError::Ambiguous { .. })
    ));
    let qualified = PythonScalarBodyProvider
        .load(&two, "b.f")
        .expect("qualified resolves");
    assert_eq!(qualified.symbol, "b.f");

    // Translation meta carries the pins and snapshot digests.
    let (_, meta) = PythonScalarBodyProvider
        .load_with_meta(&src(CORPUS_SRC), "corpus.checked")
        .expect("meta load");
    assert_eq!(meta.python_version, PYTHON_VERSION_PIN);
    assert_eq!(meta.grammar, PYTHON_GRAMMAR_PIN);
    assert_eq!(meta.module, "corpus");
    assert_eq!(meta.function, "checked");
    assert_eq!(meta.exceptions, vec!["ValueError".to_string()]);
    assert!(
        meta.files
            .iter()
            .any(|(p, d)| p == "corpus.py" && d.len() == 64),
        "snapshot digests: {:?}",
        meta.files
    );
}

#[test]
fn gaps_are_unsupported_without_body_or_report() {
    let solver = default_solver();
    for (func, needle) in [
        ("call_fn", "without a contract"),
        ("dispatch_fn", "dynamic dispatch"),
        ("subscript_fn", "outside"),
        ("unannotated", "not demonstrated"),
        ("float_fn", "not demonstrated"),
        ("div_fn", "outside"),
        ("mod_fn", "outside"),
        ("pow_fn", "outside"),
        ("loop_fn", "loops are outside"),
        ("str_fn", "not demonstrated"),
        ("none_fn", "fall off the end"),
        ("bool_mix", "exact `int`"),
        ("try_fn", "outside"),
        ("chained_fn", "chained"),
        ("unknown_fn", "not a demonstrated"),
        ("decorated_fn", "decorator"),
    ] {
        let symbol = format!("corpus.{func}");
        let err = load(GAPS_SRC, &symbol).expect_err(&format!("{func} must be a gap"));
        match &err {
            ProviderError::Unsupported { construct, .. } => {
                assert!(
                    construct.to_lowercase().contains(&needle.to_lowercase()),
                    "{func}: construct `{construct}` must mention `{needle}`"
                );
            }
            other => panic!("{func}: expected Unsupported gap, got {other:?}"),
        }
        // No report is produced for a gap: verification fails at
        // load, so no coverage is elevated.
        let verdict = verify_python_symbol(
            &src(GAPS_SRC),
            &symbol,
            "true",
            "out == out",
            TARGET,
            solver.as_ref(),
            5_000,
        );
        assert!(verdict.is_err(), "{func}: gap must not produce a report");
    }

    // A syntactically broken file is a loud Parse error, not a body.
    let err =
        load("def broken(:\n    return 1\n", "broken").expect_err("broken source must not load");
    assert!(
        matches!(err, ProviderError::Parse { .. }),
        "expected Parse, got {err:?}"
    );
}

fn python_bin() -> Option<String> {
    if let Ok(bin) = std::env::var("COGNICODE_PYTHON")
        && !bin.is_empty()
    {
        return Some(bin);
    }
    for candidate in ["python3", "python"] {
        let ok = Command::new(candidate)
            .arg("--version")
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

const RUNNER_SRC: &str = r#"import sys
sys.path.insert(0, sys.argv[1])
import corpus

print("add_2_3", corpus.add(2, 3))
print("add_neg5_5", corpus.add(-5, 5))
print("add_big70", corpus.add(1180591620717411303424, 1180591620717411303424))
print("add_1e30", corpus.add(1000000000000000000000000000000, 1))
print("submul_5_2", corpus.sub_mul(5, 2))
print("submul_0_3", corpus.sub_mul(0, 3))
print("neg_5", corpus.negate(-5))
print("neg_1e30", corpus.negate(-1000000000000000000000000000000))
print("step_0_1", corpus.step(0, 1))
print("step_1_1", corpus.step(1, 1))
print("step_big", corpus.step(36893488147419103232, 73786976294838206464))
print("stepedge_1_1", corpus.step_edge(1, 1))
print("stepidle_0_5", corpus.step_idle(0, 5))
print("classify_neg", corpus.classify(-7))
print("classify_zero", corpus.classify(0))
print("classify_pos", corpus.classify(9))
print("bump_10", corpus.bump(10))
print("pick_t", corpus.pick(True, 7, 9))
print("pick_f", corpus.pick(False, 7, 9))
print("checked_5", corpus.checked(5))
try:
    corpus.checked(-5)
    print("checked_neg5", "NO-RAISE")
except ValueError:
    print("checked_neg5", "EXC ValueError")
print("both_tt", corpus.both(True, True))
print("both_tf", corpus.both(True, False))
print("both_ft", corpus.both(False, True))
print("both_ff", corpus.both(False, False))
"#;

fn run_native() -> BTreeMap<String, String> {
    let python = python_bin().expect("python3 for native run");
    let dir: PathBuf =
        std::env::temp_dir().join(format!("cognicode-py372-native-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("native dir");
    std::fs::write(dir.join("corpus.py"), CORPUS_SRC).expect("corpus.py");
    std::fs::write(dir.join("runner.py"), RUNNER_SRC).expect("runner.py");
    let output = Command::new(&python)
        .arg(dir.join("runner.py"))
        .arg(&dir)
        .output()
        .expect("python3 native harness");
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
            let rest: Vec<&str> = parts.collect();
            let value = if rest.is_empty() {
                v.to_string()
            } else {
                format!("{v} {}", rest.join(" "))
            };
            map.insert(k.to_string(), value);
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    map
}

#[test]
fn native_execution_matches_model_including_large_int_and_exceptions() {
    let Some(python) = python_bin() else {
        eprintln!("SKIP: python3 unavailable");
        return;
    };
    // The oracle pin is the toolchain this corpus was measured with.
    let version_out = Command::new(&python)
        .arg("--version")
        .output()
        .expect("python3 --version");
    let version_text = String::from_utf8_lossy(&version_out.stdout);
    let version_text = version_text.trim();
    assert!(
        version_text.contains(PYTHON_VERSION_PIN),
        "oracle pin {PYTHON_VERSION_PIN} must match system python: {version_text}"
    );

    let started = Instant::now();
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
            Some("True") => true,
            Some("False") => false,
            other => panic!("native {label} not a bool: {other:?}"),
        }
    };

    const BIG70: i128 = 1_180_591_620_717_411_303_424; // 2**70
    const BIG30: i128 = 1_000_000_000_000_000_000_000_000_000_000; // 10**30
    let cases: Vec<(&str, &str, BTreeMap<String, Value>)> = vec![
        ("add_2_3", "add", py_ints(&[("x", 2), ("y", 3)])),
        ("add_neg5_5", "add", py_ints(&[("x", -5), ("y", 5)])),
        ("add_big70", "add", py_ints(&[("x", BIG70), ("y", BIG70)])),
        ("add_1e30", "add", py_ints(&[("x", BIG30), ("y", 1)])),
        ("submul_5_2", "sub_mul", py_ints(&[("x", 5), ("y", 2)])),
        ("submul_0_3", "sub_mul", py_ints(&[("x", 0), ("y", 3)])),
        ("neg_5", "negate", py_ints(&[("x", -5)])),
        ("neg_1e30", "negate", py_ints(&[("x", -BIG30)])),
        ("step_0_1", "step", py_ints(&[("used", 0), ("limit", 1)])),
        ("step_1_1", "step", py_ints(&[("used", 1), ("limit", 1)])),
        (
            "step_big",
            "step",
            py_ints(&[
                ("used", 36_893_488_147_419_103_232),  // 2**65
                ("limit", 73_786_976_294_838_206_464), // 2**66
            ]),
        ),
        (
            "stepedge_1_1",
            "step_edge",
            py_ints(&[("used", 1), ("limit", 1)]),
        ),
        (
            "stepidle_0_5",
            "step_idle",
            py_ints(&[("used", 0), ("limit", 5)]),
        ),
        ("classify_neg", "classify", py_ints(&[("n", -7)])),
        ("classify_zero", "classify", py_ints(&[("n", 0)])),
        ("classify_pos", "classify", py_ints(&[("n", 9)])),
        ("bump_10", "bump", py_ints(&[("x", 10)])),
        (
            "pick_t",
            "pick",
            inputs(&[
                ("c", 1, ScalarType::Bool),
                ("a", 7, ScalarType::PyInt),
                ("b", 9, ScalarType::PyInt),
            ]),
        ),
        (
            "pick_f",
            "pick",
            inputs(&[
                ("c", 0, ScalarType::Bool),
                ("a", 7, ScalarType::PyInt),
                ("b", 9, ScalarType::PyInt),
            ]),
        ),
        ("checked_5", "checked", py_ints(&[("x", 5)])),
    ];
    let mut matched = 0usize;
    for (label, func, ins) in &cases {
        let body = load(CORPUS_SRC, &format!("corpus.{func}")).expect("loads");
        let got =
            eval_body(&body, ins).unwrap_or_else(|e| panic!("{label}: model must evaluate: {e}"));
        assert_eq!(got.as_int(), num(label), "{label}: native Python vs model");
        matched += 1;
    }
    // No wrap anywhere: 2**70 + 2**70 is exactly 2**71 natively and
    // in the model — a u32/i64 model would have wrapped or refused.
    assert_eq!(num("add_big70"), 2 * BIG70);
    assert_eq!(num("add_1e30"), BIG30 + 1);

    // Modelled exception: native raises ValueError, model raises
    // the same named exception — asserted, never conflated.
    let checked_body = load(CORPUS_SRC, "corpus.checked").expect("checked loads");
    let model_neg = eval_body(&checked_body, &py_ints(&[("x", -5)]));
    assert_eq!(
        model_neg,
        Err(EvalError::Raised {
            exception: "ValueError".to_string()
        }),
        "model must raise modelled ValueError"
    );
    assert_eq!(
        native.get("checked_neg5").map(String::as_str),
        Some("EXC ValueError"),
        "native Python must raise ValueError: {native:?}"
    );
    matched += 1;

    for (label, a, b) in [
        ("both_tt", true, true),
        ("both_tf", true, false),
        ("both_ft", false, true),
        ("both_ff", false, false),
    ] {
        let body = load(CORPUS_SRC, "corpus.both").expect("loads");
        let ins = inputs(&[
            ("a", i128::from(a), ScalarType::Bool),
            ("b", i128::from(b), ScalarType::Bool),
        ]);
        let got = eval_body(&body, &ins).expect("bool model evals");
        assert_eq!(got.as_bool(), boolean(label), "{label}");
        matched += 1;
    }
    let elapsed = started.elapsed();
    eprintln!(
        "AFV-14 conformance: {matched} native-vs-model cases matched \
         (integer arithmetic incl. 2**70/10**30, branches/elif, bool, \
         modelled exception) in {elapsed:?}; python={version_text}"
    );
    assert_eq!(matched, cases.len() + 1 + 4);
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
fn contract_verdict_via_shared_backend_for_python() {
    let sources = src(CORPUS_SRC);
    let solver = default_solver();
    let proved = verify_python_symbol(
        &sources,
        "corpus.step",
        "0 <= used && used <= limit && 1 <= limit",
        "((used < limit && out == used + 1) || (used == limit && out == used))",
        TARGET,
        solver.as_ref(),
        5_000,
    )
    .expect("python report produced");
    assert_eq!(proved.language, LanguageId::Python);
    assert_eq!(proved.profile, PYTHON_PROFILE_ID);
    assert_eq!(proved.coverage.fragment, PYTHON_PROFILE_ID);
    assert!(
        proved
            .assumptions
            .iter()
            .any(|a| a.contains("mathematical integer, unbounded")),
        "Int assumptions must be explicit: {:?}",
        proved.assumptions
    );
    assert!(
        proved
            .coverage
            .overflow_model
            .contains("mathematical integer"),
        "Int semantics must be declared: {}",
        proved.coverage.overflow_model
    );
    // No machine bounds asserted for the unbounded variables: the
    // query declares them but never brackets them into a range.
    assert!(
        !proved.formula.contains("(>= used"),
        "no machine bound for `used` in query:\n{}",
        proved.formula
    );
    assert!(
        !proved
            .formula
            .contains("170141183460469231731687303715884105727"),
        "host i128 envelope must not leak into the query:\n{}",
        proved.formula
    );
    assert!(
        !proved.formula.contains("4294967295") && !proved.formula.contains("2147483647"),
        "no u32/i32 bounds in query:\n{}",
        proved.formula
    );

    if has_real_solver() {
        assert_eq!(
            proved.logical_state,
            LogicalState::ProvedInModel,
            "{proved:?}"
        );
        let refuted = verify_python_symbol(
            &sources,
            "corpus.step",
            "used < limit",
            "out == used",
            TARGET,
            solver.as_ref(),
            5_000,
        )
        .expect("python refutation report");
        assert_eq!(refuted.logical_state, LogicalState::RefutedInModel);
        let witness = refuted.witness.expect("witness published for Python");
        assert!(witness.contains_key("used"), "witness: {witness:?}");

        // Unbounded proof: holds for every mathematical integer,
        // far beyond i64/u32 — no machine bound exists to refute.
        let unbounded = verify_python_symbol(
            &sources,
            "corpus.add",
            "true",
            "out == x + y",
            TARGET,
            solver.as_ref(),
            5_000,
        )
        .expect("unbounded report");
        assert_eq!(unbounded.logical_state, LogicalState::ProvedInModel);

        // Vacuity control: contradictory precondition is Vacuous,
        // never proved.
        let vacuous = verify_python_symbol(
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

        // Modelled exception unreachable under Pre: proved, with
        // the exclusion stated in diagnostics.
        let guarded = verify_python_symbol(
            &sources,
            "corpus.checked",
            "0 <= x",
            "out == x",
            TARGET,
            solver.as_ref(),
            5_000,
        )
        .expect("guarded report");
        assert_eq!(guarded.logical_state, LogicalState::ProvedInModel);
        assert!(
            guarded
                .diagnostics
                .iter()
                .any(|d| d.contains("ValueError") && d.contains("unreachable")),
            "exception exclusion must be stated: {:?}",
            guarded.diagnostics
        );

        // Modelled exception reachable under Pre: refuted in total
        // form with a witness that concretely raises.
        let raising = verify_python_symbol(
            &sources,
            "corpus.checked",
            "true",
            "out == x",
            TARGET,
            solver.as_ref(),
            5_000,
        )
        .expect("raising report");
        assert_eq!(raising.logical_state, LogicalState::RefutedInModel);
        assert!(
            raising
                .diagnostics
                .iter()
                .any(|d| d.contains("ValueError") && d.contains("reachable")),
            "exception reachability must be stated: {:?}",
            raising.diagnostics
        );
        let witness = raising.witness.expect("raise witness");
        let wx = witness
            .get("x")
            .and_then(|v| parse_witness_int(v))
            .expect("witness x parses");
        assert!(wx < 0, "witness must reach the raise (x<0): {witness:?}");

        // Contradictory precondition on the raising function is
        // Vacuous, not refuted-by-exception.
        let vacuous_raise = verify_python_symbol(
            &sources,
            "corpus.checked",
            "x > 5 && x < 0",
            "out == x",
            TARGET,
            solver.as_ref(),
            5_000,
        )
        .expect("vacuous raise report");
        assert_eq!(vacuous_raise.logical_state, LogicalState::Vacuous);
    } else {
        assert_eq!(proved.logical_state, LogicalState::Unsupported);
        assert_eq!(proved.backend, "none");
    }
}

fn bmc_spec(bound: usize, sufficiency: bool, step_property: Option<&str>) -> BmcSpec {
    BmcSpec {
        harness: "python-step".to_string(),
        bound,
        state_var: "used".to_string(),
        initial: parse_bmc_expr("used == 0").unwrap(),
        initial_text: "used == 0".to_string(),
        // Unbounded above: the Python profile has no machine width,
        // so range/progress must hold for every exact integer limit.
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
    fn goods_step_range_and_progress_prove_unbounded() {
        let body = load(CORPUS_SRC, "corpus.step").expect("loads");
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
                .any(|a| a.contains("mathematical integer, unbounded")),
            "BMC assumptions declare Int: {:?}",
            report.assumptions
        );
    }

    #[test]
    fn edge_mutant_le_detected_at_k2() {
        let body = load(CORPUS_SRC, "corpus.step_edge").expect("loads");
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
        let body = load(CORPUS_SRC, "corpus.step_idle").expect("loads");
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
        let body = load(CORPUS_SRC, "corpus.step").expect("loads");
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
fn analysis_executes_no_user_code() {
    // A top-level side-effect call sits next to the function under
    // analysis. If analysis imported or executed the module, the
    // marker file would appear; the pure AST frontend must not
    // create it, even across a full verify.
    let dir: PathBuf =
        std::env::temp_dir().join(format!("cognicode-py372-noexec-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("noexec dir");
    let marker = dir.join("pwned.txt");
    let source = format!(
        "open({:?}, \"w\").write(\"boom\")\n\n\ndef inc(x: int) -> int:\n    return x + 1\n",
        marker.to_string_lossy().into_owned()
    );
    let sources = vec![SourceFile {
        path: "sidefx.py".to_string(),
        text: source,
    }];
    let body = PythonScalarBodyProvider
        .load(&sources, "sidefx.inc")
        .expect("inc loads despite module-level call");
    assert_eq!(body.symbol, "sidefx.inc");
    let solver = default_solver();
    let report = verify_python_symbol(
        &sources,
        "sidefx.inc",
        "true",
        "out == x + 1",
        TARGET,
        solver.as_ref(),
        5_000,
    )
    .expect("report produced");
    // Report exists (proved with a solver, unsupported without);
    // either way the marker must be absent: nothing executed.
    assert!(!report.symbol.is_empty());
    assert!(!marker.exists(), "analysis must never execute user code");
    let _ = std::fs::remove_dir_all(&dir);

    // Decorators are refused without evaluating them (`register`
    // is undefined; execution would fail loudly instead).
    let err =
        load(GAPS_SRC, "corpus.decorated_fn").expect_err("decorated function must be refused");
    assert!(
        matches!(err, ProviderError::Unsupported { .. }),
        "expected Unsupported decorator gap, got {err:?}"
    );
}

#[test]
fn conformance_cost_is_measured_and_bounded() {
    let started = Instant::now();
    let mut loads = 0usize;
    for func in [
        "add",
        "sub_mul",
        "step",
        "step_edge",
        "step_idle",
        "negate",
        "both",
        "pick",
        "checked",
        "classify",
        "bump",
    ] {
        load(CORPUS_SRC, &format!("corpus.{func}")).expect("corpus loads");
        loads += 1;
    }
    for func in ["call_fn", "div_fn", "loop_fn", "try_fn"] {
        assert!(load(GAPS_SRC, &format!("corpus.{func}")).is_err());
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
        ("corpus.checked", "0 <= x", "out == x"),
    ] {
        verify_python_symbol(
            &src(CORPUS_SRC),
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
        "AFV-14 cost: {loads} frontend loads + {reports} shared-backend \
         verifications (solver={}) in {elapsed:?}",
        solver.name()
    );
    assert!(
        elapsed.as_secs() < 30,
        "corpus analysis must stay bounded, took {elapsed:?}"
    );
}
