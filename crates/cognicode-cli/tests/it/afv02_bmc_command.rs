//! AFV-02 — `cognicode verify-bmc` is the consumable differential
//! proof: the real CLI runs the bounded check over a real Rust file
//! and emits the report JSON (state, checks, replayed trace,
//! evidence). The test then executes the original implementations
//! (native twins) on the published witness: the oracle is native
//! execution, never the solver's say-so. Without `smt-z3` the
//! report must state `unsupported`, never a fabricated verdict.

use std::process::Command;

fn cognicode() -> Command {
    Command::new(env!("CARGO_BIN_EXE_cognicode"))
}

fn edge_native(used: i32, limit: i32) -> i32 {
    if used <= limit { used + 1 } else { used }
}

fn run_bmc(dir: &std::path::Path, file_name: &str, src: &str, bound: &str) -> serde_json::Value {
    let file = dir.join(file_name);
    std::fs::write(&file, src).expect("fixture");
    let output = cognicode()
        .arg("verify-bmc")
        .arg("--path")
        .arg(&file)
        .arg("--symbol")
        .arg("step")
        .arg("--state-var")
        .arg("used")
        .arg("--init")
        .arg("used == 0")
        .arg("--assumptions")
        .arg("1 <= limit && limit <= 255")
        .arg("--invariant")
        .arg("used >= 0 && used <= limit")
        .arg("--bound")
        .arg(bound)
        .arg("--harness")
        .arg("check_prefix")
        .output()
        .expect("cognicode verify-bmc must run");
    assert!(
        output.status.success(),
        "verify-bmc exited non-zero: stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_str(&String::from_utf8_lossy(&output.stdout))
        .expect("verify-bmc stdout is one JSON document")
}

#[test]
fn verify_bmc_differential_good_proved_edge_refuted_at_k2() {
    let dir = tempfile::tempdir().expect("tempdir");
    let good = run_bmc(
        dir.path(),
        "good.rs",
        "pub fn step(used: i32, limit: i32) -> i32 { if used < limit { used + 1 } else { used } }\n",
        "2",
    );
    let edge = run_bmc(
        dir.path(),
        "edge.rs",
        "pub fn step(used: i32, limit: i32) -> i32 { if used <= limit { used + 1 } else { used } }\n",
        "2",
    );
    // Attributable evidence/frontier present in both builds.
    for report in [&good, &edge] {
        assert_eq!(report["harness"], "check_prefix");
        assert_eq!(report["bound"], 2);
        assert!(report["evidence"]["elapsed_ms"].as_u64().is_some());
        // Decided-query count: >= 1 with a real backend, legitimately
        // 0 without one (unsupported: nothing was decided).
        assert!(report["coverage"]["queries"].as_u64().is_some());
        assert!(!report["checks"].as_array().expect("checks").is_empty());
        assert!(
            report["checks"]
                .as_array()
                .is_some_and(|cs| { cs.iter().all(|c| c["bound"] == 2 && c["kind"].is_string()) })
        );
    }
    if cfg!(feature = "smt-z3") {
        assert_eq!(good["state"], "proved_in_model", "good: {good}");
        assert_eq!(edge["state"], "refuted_in_model", "edge: {edge}");
        assert_eq!(edge["witness"]["limit"], "1");
        assert_eq!(edge["initial_state"], 0);
        let outs: Vec<i64> = edge["trace"]
            .as_array()
            .expect("trace")
            .iter()
            .filter_map(|t| t["state_out"].as_i64())
            .collect();
        assert_eq!(outs, vec![1, 2]);
        // Differential oracle: executing the original edge
        // implementation on the witness reproduces 0 -> 1 -> 2.
        let limit: i32 = edge["witness"]["limit"]
            .as_str()
            .expect("limit witness")
            .parse()
            .expect("limit parses");
        assert_eq!(edge_native(edge_native(0, limit), limit), 2);
        assert!(2 > limit);
    } else {
        assert_eq!(good["state"], "unsupported", "good: {good}");
        assert_eq!(edge["state"], "unsupported", "edge: {edge}");
    }
}

#[test]
fn verify_bmc_edge_at_k1_is_not_proved() {
    let dir = tempfile::tempdir().expect("tempdir");
    let edge = run_bmc(
        dir.path(),
        "edge.rs",
        "pub fn step(used: i32, limit: i32) -> i32 { if used <= limit { used + 1 } else { used } }\n",
        "1",
    );
    if cfg!(feature = "smt-z3") {
        // k=1 passes the prefix, but the refuted induction must
        // block promotion: bounded, never proved.
        assert_eq!(edge["state"], "bounded", "edge k1: {edge}");
        assert_eq!(edge["sufficiency"]["kind"], "refuted");
    } else {
        assert_eq!(edge["state"], "unsupported", "edge k1: {edge}");
    }
}
