//! AFV-13 — `cognicode verify-scalar --language kotlin` emits the
//! same verification report JSON for a Kotlin snapshot (fully
//! qualified identity, `kotlin-scalar-v1` profile, `language:
//! "kotlin"`). Without the `smt-z3` build feature the report must
//! state the missing capability (`unsupported`), never a fabricated
//! verdict; with it, the same invocation proves the contract
//! through the shared backend. No compiler/JVM bridge is executed
//! by this command: lowering is pure source analysis.
//!
//! A stale module configuration (compiler pin other than the
//! profile's `2.2.21`) and an out-of-profile function (loops) fail
//! loudly with no report.

use std::process::Command;

fn cognicode() -> Command {
    Command::new(env!("CARGO_BIN_EXE_cognicode"))
}

const KT_SRC: &str = r#"package corpus

fun step(used: Int, limit: Int): Int {
    if (used < limit) { return used + 1 }
    return used
}
"#;

fn write_snapshot(dir: &std::path::Path, src: &str, kotlin_version: &str) {
    std::fs::write(dir.join("Corpus.kt"), src).expect("Corpus.kt");
    std::fs::write(
        dir.join("cognicode.kotlin.json"),
        format!(
            "{{\"module\":\"corpus\",\"kotlinVersion\":\"{kotlin_version}\",\"jvmTarget\":\"17\",\"classpath\":[]}}"
        ),
    )
    .expect("cognicode.kotlin.json");
}

#[test]
fn verify_scalar_kotlin_emits_kotlin_profile_report() {
    let dir = tempfile::tempdir().expect("tempdir");
    write_snapshot(dir.path(), KT_SRC, "2.2.21");
    let output = cognicode()
        .arg("verify-scalar")
        .arg("--path")
        .arg(dir.path())
        .arg("--symbol")
        .arg("corpus.step")
        .arg("--language")
        .arg("kotlin")
        .arg("--pre")
        .arg("0 <= used && used <= limit && 1 <= limit && limit <= 255")
        .arg("--post")
        .arg("((used < limit && out == used + 1) || (used == limit && out == used))")
        .output()
        .expect("cognicode verify-scalar --language kotlin must run");
    assert!(
        output.status.success(),
        "verify-scalar --language kotlin exited non-zero: stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let report: serde_json::Value =
        serde_json::from_str(&stdout).expect("stdout is one JSON document");
    assert_eq!(report["symbol"], "corpus.step");
    assert_eq!(report["language"], "kotlin");
    assert_eq!(report["profile"], "kotlin-scalar-v1");
    assert_eq!(report["coverage"]["fragment"], "kotlin-scalar-v1");
    assert_eq!(report["body_digest"].as_str().map(str::len), Some(64));
    assert!(
        report["coverage"]["overflow_model"]
            .as_str()
            .is_some_and(|t| t.contains("wrapping")),
        "subset semantics must be declared: {stdout}"
    );
    let state = report["logical_state"].as_str().expect("logical_state");
    if cfg!(feature = "smt-z3") {
        assert_eq!(state, "proved_in_model", "stdout: {stdout}");
    } else {
        assert_eq!(state, "unsupported", "stdout: {stdout}");
    }
}

#[test]
fn verify_scalar_kotlin_gap_and_stale_pin_fail_loud() {
    // Out-of-profile loop body: loud gap, no report.
    let dir = tempfile::tempdir().expect("tempdir");
    write_snapshot(
        dir.path(),
        "package corpus\n\nfun spin(n: Int): Int { while (n > 0) { return n }; return 0 }\n",
        "2.2.21",
    );
    let output = cognicode()
        .arg("verify-scalar")
        .arg("--path")
        .arg(dir.path())
        .arg("--symbol")
        .arg("corpus.spin")
        .arg("--language")
        .arg("kotlin")
        .arg("--pre")
        .arg("true")
        .arg("--post")
        .arg("out == out")
        .output()
        .expect("verify-scalar kotlin gap must run");
    assert!(
        !output.status.success(),
        "loop function must be a loud gap, stdout: {}",
        String::from_utf8_lossy(&output.stdout)
    );

    // Stale module configuration: refused before any verdict.
    let output = cognicode()
        .arg("verify-scalar")
        .arg("--path")
        .arg(dir.path())
        .arg("--symbol")
        .arg("corpus.spin")
        .arg("--language")
        .arg("kotlin")
        .arg("--pre")
        .arg("true")
        .arg("--post")
        .arg("out == out")
        .output()
        .expect("verify-scalar kotlin stale must run");
    assert!(!output.status.success());
    write_snapshot(dir.path(), KT_SRC, "2.0.0");
    let output = cognicode()
        .arg("verify-scalar")
        .arg("--path")
        .arg(dir.path())
        .arg("--symbol")
        .arg("corpus.step")
        .arg("--language")
        .arg("kotlin")
        .arg("--pre")
        .arg("true")
        .arg("--post")
        .arg("out == out")
        .output()
        .expect("verify-scalar kotlin stale must run");
    assert!(
        !output.status.success(),
        "stale compiler pin must be refused, stdout: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    let stderr = String::from_utf8_lossy(&output.stderr).to_lowercase();
    assert!(
        stderr.contains("stale") || stderr.contains("2.2.21"),
        "stderr must name the stale pin: {stderr}"
    );
}
