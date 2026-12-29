//! AFV-10 — `cognicode verify-loop` is the consumable differential
//! proof: the real CLI checks a real `while`-loop file and emits the
//! report JSON (state, termination axis, pending obligations,
//! per-VC checks, evidence). Without `smt-z3` the report must state
//! `unsupported`, never a fabricated verdict.

use std::process::Command;

fn cognicode() -> Command {
    Command::new(env!("CARGO_BIN_EXE_cognicode"))
}

const GOOD_SRC: &str = "pub fn count_double(n: usize) -> usize { let mut i: usize = 0; let mut acc: usize = 0; while i < n { acc += 2; i += 1; } acc }\n";
const MUTANT_SRC: &str = "pub fn count_double(n: usize) -> usize { let mut i: usize = 0; let mut acc: usize = 0; while i <= n { acc += 2; i += 1; } acc }\n";

fn count_double_mutant_native(n: usize) -> usize {
    let mut i: usize = 0;
    let mut acc: usize = 0;
    while i <= n {
        acc += 2;
        i += 1;
    }
    acc
}

fn run_loop(
    dir: &std::path::Path,
    file_name: &str,
    src: &str,
    invariant: &str,
    bound: Option<&str>,
) -> serde_json::Value {
    let file = dir.join(file_name);
    std::fs::write(&file, src).expect("fixture");
    let mut cmd = cognicode();
    cmd.arg("verify-loop")
        .arg("--path")
        .arg(&file)
        .arg("--symbol")
        .arg("count_double")
        .arg("--pre")
        .arg("n <= 10")
        .arg("--invariant")
        .arg(invariant)
        .arg("--variant")
        .arg("n - i")
        .arg("--post")
        .arg("out == 2 * n")
        .arg("--harness")
        .arg("loop_check");
    if let Some(k) = bound {
        cmd.arg("--bound").arg(k);
    }
    let output = cmd.output().expect("cognicode verify-loop must run");
    assert!(
        output.status.success(),
        "verify-loop exited non-zero: stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_str(&String::from_utf8_lossy(&output.stdout))
        .expect("verify-loop stdout is one JSON document")
}

fn termination_is_proved(report: &serde_json::Value) -> bool {
    let term = &report["termination"];
    term == "proved" || term["kind"] == "proved"
}

#[test]
fn verify_loop_good_proved_mutant_refuted_at_exit_and_shallow_bound_insufficient() {
    let dir = tempfile::tempdir().expect("tempdir");
    let good = run_loop(
        dir.path(),
        "good.rs",
        GOOD_SRC,
        "i <= n && acc == 2 * i",
        None,
    );
    let mutant = run_loop(
        dir.path(),
        "mutant.rs",
        MUTANT_SRC,
        "i <= n + 1 && acc == 2 * i",
        None,
    );
    let shallow = run_loop(
        dir.path(),
        "good2.rs",
        GOOD_SRC,
        "i <= n && acc == 2 * i",
        Some("2"),
    );
    for report in [&good, &mutant, &shallow] {
        assert_eq!(report["harness"], "loop_check");
        assert_eq!(report["profile"], "rust-loop-v1");
        assert!(report["evidence"]["elapsed_ms"].as_u64().is_some());
        assert!(!report["checks"].as_array().expect("checks").is_empty());
    }
    if cfg!(feature = "smt-z3") {
        assert_eq!(good["state"], "proved_in_model", "good: {good}");
        assert!(termination_is_proved(&good), "good termination: {good}");
        assert_eq!(good["bound"], serde_json::Value::Null);
        assert_eq!(mutant["state"], "refuted_in_model", "mutant: {mutant}");
        assert_eq!(mutant["pending"][0], "exit_post", "mutant: {mutant}");
        // Differential oracle: the Kani witness n = 0 reproduces
        // natively (mutant returns 2, the postcondition demands 0).
        let n: usize = mutant["witness"]["n"]
            .as_str()
            .expect("n witness")
            .parse()
            .expect("n parses");
        assert_eq!(count_double_mutant_native(n), 2 * n + 2);
        assert_eq!(shallow["state"], "insufficient_bound", "shallow: {shallow}");
        assert_eq!(shallow["bound"], 2);
        assert!(
            shallow["scope"]
                .as_str()
                .expect("scope")
                .contains("bounded(k=2)"),
            "shallow scope: {shallow}"
        );
        assert!(!termination_is_proved(&shallow), "shallow: {shallow}");
    } else {
        assert_eq!(good["state"], "unsupported", "good: {good}");
        assert_eq!(mutant["state"], "unsupported", "mutant: {mutant}");
        assert_eq!(shallow["state"], "unsupported", "shallow: {shallow}");
    }
}
