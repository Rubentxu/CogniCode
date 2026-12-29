//! AFV-03 — `cognicode verify-modular` consumes the declarative
//! manifest, runs the modular use case, and emits one JSON
//! document (per-callee reports + caller report with obligations).
//! Without the `smt-z3` build feature every state must say so
//! (`unsupported`), never a fabricated verdict.
//!
//! The manifest JSON below is written by hand in the manifest
//! vocabulary (`application::modular_verification`); deriving
//! `Serialize` for those types in this test crate overflows the
//! compiler's trait recursion limit against rmcp's blanket
//! `Serializer` impl (E0275), so the fixture stays literal JSON.

use std::process::Command;

const LAB_PRE: &str = "1 <= limit && limit <= 255 && 0 <= used && used <= limit";
const PROGRESS_POST: &str = "((used < limit && out == used + 1) || (used == limit && out == used))";

fn cognicode() -> Command {
    Command::new(env!("CARGO_BIN_EXE_cognicode"))
}

fn var(name: &str) -> serde_json::Value {
    serde_json::json!({"kind": "var", "name": name})
}

fn params() -> serde_json::Value {
    serde_json::json!([
        {"name": "used", "ty": "i32"},
        {"name": "limit", "ty": "i32"}
    ])
}

fn good_step_body() -> serde_json::Value {
    // if used < limit { used + 1 } else { used }
    serde_json::json!({
        "symbol": "step",
        "params": params(),
        "return_type": "i32",
        "body": [{
            "kind": "if",
            "cond": {"kind": "bin", "op": "lt",
                     "lhs": var("used"), "rhs": var("limit"), "width": null},
            "then": [{"kind": "return", "expr": {"kind": "bin", "op": "add",
                       "lhs": var("used"), "rhs": {"kind": "int", "value": 1},
                       "width": "i32"}}],
            "else_": [{"kind": "return", "expr": var("used")}]
        }]
    })
}

fn caller_body() -> serde_json::Value {
    serde_json::json!({
        "symbol": "advance",
        "params": params(),
        "return_type": "i32",
        "body": [{"kind": "return", "expr": var("r")}]
    })
}

fn manifest(expected_digest: Option<&str>) -> serde_json::Value {
    let mut call = serde_json::json!({
        "result": "r",
        "callee": "step",
        "args": ["used", "limit"]
    });
    if let Some(digest) = expected_digest {
        call["expected_digest"] = serde_json::Value::String(digest.to_string());
    }
    serde_json::json!({
        "caller": {"body": caller_body(), "pre": LAB_PRE, "post": PROGRESS_POST},
        "callees": [{"body": good_step_body(), "pre": LAB_PRE, "post": PROGRESS_POST}],
        "calls": [call]
    })
}

fn run_manifest(manifest: &serde_json::Value) -> (bool, serde_json::Value) {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("manifest.json");
    std::fs::write(&path, manifest.to_string()).expect("manifest file");
    let output = cognicode()
        .arg("verify-modular")
        .arg("--manifest")
        .arg(&path)
        .output()
        .expect("cognicode verify-modular must run");
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let value: serde_json::Value =
        serde_json::from_str(&stdout).unwrap_or_else(|_| panic!("stdout not JSON: {stdout}"));
    (output.status.success(), value)
}

#[test]
fn verify_modular_emits_callee_and_caller_reports() {
    let (ok, value) = run_manifest(&manifest(None));
    assert!(ok, "verify-modular must exit 0 when reports were produced");
    let callees = value["callees"].as_array().expect("callees");
    assert_eq!(callees.len(), 1);
    assert_eq!(callees[0]["symbol"], "step");
    assert_eq!(value["caller"]["caller_symbol"], "advance");
    let obligations = value["caller"]["obligations"]
        .as_array()
        .expect("obligations");
    assert_eq!(obligations.len(), 1);
    assert_eq!(obligations[0]["callee"], "step");
    let caller_state = value["caller"]["logical_state"].as_str().expect("state");
    let callee_state = callees[0]["logical_state"].as_str().expect("callee state");
    if cfg!(feature = "smt-z3") {
        assert_eq!(callee_state, "proved_in_model");
        assert_eq!(caller_state, "proved_in_model", "value: {value}");
        assert_eq!(obligations[0]["state"], "established");
        assert_eq!(
            obligations[0]["read_set"],
            serde_json::json!(["limit", "used"])
        );
    } else {
        // No proved callee, hence no summary and no read-set to
        // publish: the obligation says unknown_callee honestly.
        assert_eq!(callee_state, "unsupported");
        assert_eq!(caller_state, "unsupported", "value: {value}");
        assert_eq!(obligations[0]["state"], "unknown_callee");
    }
}

#[test]
fn verify_modular_reports_a_stale_pin_as_invalidated() {
    let zeros = "0".repeat(64);
    let (ok, value) = run_manifest(&manifest(Some(&zeros)));
    assert!(ok);
    if cfg!(feature = "smt-z3") {
        assert_eq!(value["caller"]["obligations"][0]["state"], "invalidated");
        assert_ne!(value["caller"]["logical_state"], "proved_in_model");
    } else {
        // Without a proved callee there is no summary to
        // invalidate against: the callee is unknown, honestly.
        assert_eq!(value["caller"]["obligations"][0]["state"], "unknown_callee");
    }
}

#[test]
fn verify_modular_propagates_a_malformed_manifest_as_non_zero() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("broken.json");
    std::fs::write(&path, "{not json").expect("broken manifest");
    let output = cognicode()
        .arg("verify-modular")
        .arg("--manifest")
        .arg(&path)
        .output()
        .expect("cognicode verify-modular must run");
    assert!(
        !output.status.success(),
        "malformed manifest must exit non-zero"
    );
}
