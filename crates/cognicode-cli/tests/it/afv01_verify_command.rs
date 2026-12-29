//! AFV-01 — `cognicode verify-scalar` emits the verification report JSON
//! for one unambiguous symbol of a real Rust file. Without the
//! `smt-z3` build feature the report must state the missing
//! capability (`unsupported`), never a fabricated verdict; with it,
//! this same invocation proves the contract.

use std::process::Command;

fn cognicode() -> Command {
    Command::new(env!("CARGO_BIN_EXE_cognicode"))
}

#[test]
fn verify_emits_a_report_for_a_real_rust_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("step.rs");
    std::fs::write(
        &file,
        "pub fn step(x: i32) -> i32 { if x < 10 { x + 1 } else { x } }\n",
    )
    .expect("fixture");
    let output = cognicode()
        .arg("verify-scalar")
        .arg("--path")
        .arg(&file)
        .arg("--symbol")
        .arg("step")
        .arg("--pre")
        .arg("0 <= x && x < 10")
        .arg("--post")
        .arg("out > x && out <= 10")
        .output()
        .expect("cognicode verify-scalar must run");
    assert!(
        output.status.success(),
        "verify exited non-zero: stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let report: serde_json::Value =
        serde_json::from_str(&stdout).expect("verify stdout is one JSON document");
    assert_eq!(report["symbol"], "step");
    assert_eq!(report["profile"], "rust-scalar-v1");
    assert!(
        report["formula"]
            .as_str()
            .is_some_and(|f| f.contains("check-sat"))
    );
    assert_eq!(report["body_digest"].as_str().map(str::len), Some(64));
    assert_eq!(report["contract_digest"].as_str().map(str::len), Some(64));
    assert!(!report["spans"].as_array().expect("spans").is_empty());
    assert!(
        !report["assumptions"]
            .as_array()
            .expect("assumptions")
            .is_empty()
    );
    assert!(report["backend"].as_str().is_some());
    assert!(report["coverage"]["paths"].as_u64().is_some());
    let state = report["logical_state"].as_str().expect("logical_state");
    if cfg!(feature = "smt-z3") {
        assert_eq!(state, "proved_in_model", "stdout: {stdout}");
    } else {
        assert_eq!(state, "unsupported", "stdout: {stdout}");
    }
}
