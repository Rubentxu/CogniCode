//! AFV-12 — `cognicode verify-scalar --language go` emits the same
//! verification report JSON for a Go snapshot (package identity,
//! `go-scalar-v1` profile, `language: "go"`). Without the `smt-z3`
//! build feature the report must state the missing capability
//! (`unsupported`), never a fabricated verdict; with it, the same
//! invocation proves the contract through the shared backend.
//!
//! The test builds the `go/types`+`go/ssa` helper from
//! `crates/cognicode-core/go-frontend` and skips itself when no Go
//! toolchain is available.

use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;

fn cognicode() -> Command {
    Command::new(env!("CARGO_BIN_EXE_cognicode"))
}

fn go_bin() -> Option<String> {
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
            std::env::temp_dir().join(format!("cognicode-go370-cli-helper-{}", std::process::id()));
        std::fs::create_dir_all(&dir).ok()?;
        let out = dir.join("cognicode-go-frontend");
        let manifest =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../cognicode-core/go-frontend");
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

const GO_SRC: &str = r#"package corpus

func Step(used int32, limit int32) int32 {
	if used < limit {
		return used + 1
	}
	return used
}
"#;

#[test]
fn verify_scalar_go_emits_go_profile_report() {
    let Some(helper) = helper_bin() else {
        eprintln!("SKIP: go toolchain/helper unavailable");
        return;
    };
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(
        dir.path().join("go.mod"),
        "module example.com/corpus\n\ngo 1.27\n",
    )
    .expect("go.mod");
    std::fs::write(dir.path().join("corpus.go"), GO_SRC).expect("corpus.go");
    let output = cognicode()
        .arg("verify-scalar")
        .arg("--path")
        .arg(dir.path())
        .arg("--symbol")
        .arg("example.com/corpus.Step")
        .arg("--language")
        .arg("go")
        .arg("--go-frontend-bin")
        .arg(&helper)
        .arg("--pre")
        .arg("0 <= used && used <= limit && 1 <= limit && limit <= 255")
        .arg("--post")
        .arg("((used < limit && out == used + 1) || (used == limit && out == used))")
        .output()
        .expect("cognicode verify-scalar --language go must run");
    assert!(
        output.status.success(),
        "verify-scalar --language go exited non-zero: stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let report: serde_json::Value =
        serde_json::from_str(&stdout).expect("stdout is one JSON document");
    assert_eq!(report["symbol"], "example.com/corpus.Step");
    assert_eq!(report["language"], "go");
    assert_eq!(report["profile"], "go-scalar-v1");
    assert_eq!(report["coverage"]["fragment"], "go-scalar-v1");
    assert_eq!(report["body_digest"].as_str().map(str::len), Some(64));
    assert!(
        report["coverage"]["overflow_model"]
            .as_str()
            .is_some_and(|t| t.contains("wrapping arithmetic")),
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
fn verify_scalar_go_gap_function_fails_loud_not_report() {
    let Some(helper) = helper_bin() else {
        eprintln!("SKIP: go toolchain/helper unavailable");
        return;
    };
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(
        dir.path().join("go.mod"),
        "module example.com/corpus\n\ngo 1.27\n",
    )
    .expect("go.mod");
    std::fs::write(
        dir.path().join("corpus.go"),
        "package corpus\n\nfunc Spawn(x int32) int32 {\n\tgo func() {}()\n\treturn x\n}\n",
    )
    .expect("corpus.go");
    let output = cognicode()
        .arg("verify-scalar")
        .arg("--path")
        .arg(dir.path())
        .arg("--symbol")
        .arg("example.com/corpus.Spawn")
        .arg("--language")
        .arg("go")
        .arg("--go-frontend-bin")
        .arg(&helper)
        .arg("--pre")
        .arg("true")
        .arg("--post")
        .arg("out == out")
        .output()
        .expect("cognicode verify-scalar --language go must run");
    assert!(
        !output.status.success(),
        "goroutine function must be a loud gap, stdout: {}",
        String::from_utf8_lossy(&output.stdout)
    );
}
