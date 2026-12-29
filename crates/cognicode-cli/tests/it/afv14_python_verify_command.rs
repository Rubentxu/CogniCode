//! AFV-14 — `cognicode verify-scalar --language python` emits the
//! same verification report JSON for a Python snapshot (module
//! identity, `python-scalar-v1` profile, `language: "python"`,
//! mathematical-Int assumptions). Analysis is a pure tree-sitter
//! parse: no analyzed Python code is executed by this command.
//! Without the `smt-z3` build feature the report must state the
//! missing capability (`unsupported`), never a fabricated verdict;
//! with it, the same invocation proves the contract through the
//! shared backend. Out-of-profile functions (opaque calls, dynamic
//! dispatch, undemonstrated types) fail loud with no report.

use std::process::Command;

fn cognicode() -> Command {
    Command::new(env!("CARGO_BIN_EXE_cognicode"))
}

const PY_SRC: &str = r#"def step(used: int, limit: int) -> int:
    if used < limit:
        return used + 1
    return used
"#;

#[test]
fn verify_scalar_python_emits_python_profile_report() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join("corpus.py"), PY_SRC).expect("corpus.py");
    let output = cognicode()
        .arg("verify-scalar")
        .arg("--path")
        .arg(dir.path())
        .arg("--symbol")
        .arg("corpus.step")
        .arg("--language")
        .arg("python")
        .arg("--pre")
        .arg("0 <= used && used <= limit && 1 <= limit")
        .arg("--post")
        .arg("((used < limit && out == used + 1) || (used == limit && out == used))")
        .output()
        .expect("cognicode verify-scalar --language python must run");
    assert!(
        output.status.success(),
        "verify-scalar --language python exited non-zero: stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let report: serde_json::Value =
        serde_json::from_str(&stdout).expect("stdout is one JSON document");
    assert_eq!(report["symbol"], "corpus.step");
    assert_eq!(report["language"], "python");
    assert_eq!(report["profile"], "python-scalar-v1");
    assert_eq!(report["coverage"]["fragment"], "python-scalar-v1");
    assert_eq!(report["body_digest"].as_str().map(str::len), Some(64));
    assert!(
        report["coverage"]["overflow_model"]
            .as_str()
            .is_some_and(|t| t.contains("mathematical integer")),
        "Int semantics must be declared: {stdout}"
    );
    let assumptions = report["assumptions"].as_array().expect("assumptions array");
    assert!(
        assumptions
            .iter()
            .any(|a| a.as_str().is_some_and(|t| t.contains("unbounded"))),
        "unbounded Int assumptions must be published: {stdout}"
    );
    let formula = report["formula"].as_str().expect("formula");
    assert!(
        !formula.contains("(>= used"),
        "no machine bounds for Python int in query:\n{formula}"
    );
    assert!(
        !formula.contains("4294967295") && !formula.contains("2147483647"),
        "no u32/i32 bounds in query:\n{formula}"
    );
    let state = report["logical_state"].as_str().expect("logical_state");
    if cfg!(feature = "smt-z3") {
        assert_eq!(state, "proved_in_model", "stdout: {stdout}");
    } else {
        assert_eq!(state, "unsupported", "stdout: {stdout}");
    }
}

#[test]
fn verify_scalar_python_gap_function_fails_loud_not_report() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(
        dir.path().join("gaps.py"),
        "def call_fn(x: int) -> int:\n    return helper(x)\n",
    )
    .expect("gaps.py");
    let output = cognicode()
        .arg("verify-scalar")
        .arg("--path")
        .arg(dir.path())
        .arg("--symbol")
        .arg("gaps.call_fn")
        .arg("--language")
        .arg("python")
        .arg("--pre")
        .arg("true")
        .arg("--post")
        .arg("out == out")
        .output()
        .expect("cognicode verify-scalar --language python must run");
    assert!(
        !output.status.success(),
        "opaque-call function must be a loud gap, stdout: {}",
        String::from_utf8_lossy(&output.stdout)
    );
}

#[test]
fn verify_scalar_python_unknown_language_still_rejected() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join("corpus.py"), PY_SRC).expect("corpus.py");
    let output = cognicode()
        .arg("verify-scalar")
        .arg("--path")
        .arg(dir.path())
        .arg("--symbol")
        .arg("corpus.step")
        .arg("--language")
        .arg("klingon")
        .arg("--pre")
        .arg("true")
        .arg("--post")
        .arg("out == out")
        .output()
        .expect("cognicode verify-scalar must run");
    assert!(
        !output.status.success(),
        "unknown --language must fail, stdout: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stderr.contains("rust`, `go`, `kotlin` or `python`")
            || stdout.contains("rust`, `go`, `kotlin` or `python`"),
        "error must name the accepted languages: stderr={stderr} stdout={stdout}"
    );
}
