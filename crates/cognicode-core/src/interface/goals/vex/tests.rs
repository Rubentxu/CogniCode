use super::*;
use crate::domain::vex::VexStatus;
use std::process::Command;

fn git(root: &Path, args: &[&str]) {
    let none = root.join("no-git-configuration");
    let output = Command::new("git")
        .env("PATH", "/usr/bin:/bin")
        .arg("-C")
        .arg(root)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", &none)
        .env("GIT_CONFIG_SYSTEM", &none)
        .output()
        .expect("git is installed");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

const MANIFEST: &str =
    "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\nvuln-lib = \"1.0.0\"\n";

const LOCK: &str = "version = 3\n\n[[package]]\nname = \"app\"\nversion = \"0.1.0\"\ndependencies = [\"vuln-lib\"]\n\n[[package]]\nname = \"vuln-lib\"\nversion = \"1.0.0\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum = \"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"\n";

const FEED: &str = r#"[
  {"id":"RUSTSEC-2099-0001","modified":"2099-01-10T00:00:00Z","summary":"a flaw",
   "affected":[{"package":{"ecosystem":"crates.io","name":"vuln-lib"},
     "ranges":[{"type":"SEMVER","events":[{"introduced":"1.0.0"},{"fixed":"1.0.1"}]}]}]}
]"#;

/// 2099-01-10T00:00:00Z, the `modified` of the record of `FEED`.
const PUBLISHED: i64 = 4071686400;

/// A repository that tracks a vulnerable package and holds its code; the
/// feed is written but not tracked.
fn repository() -> tempfile::TempDir {
    let directory = tempfile::tempdir().expect("repository");
    let root = directory.path();
    git(root, &["init", "--quiet"]);
    git(root, &["config", "user.name", "CogniCode tests"]);
    git(root, &["config", "user.email", "tests@example.invalid"]);
    std::fs::create_dir_all(root.join("app/src")).expect("app");
    std::fs::create_dir_all(root.join("vuln-lib/src")).expect("package");
    std::fs::write(root.join("Cargo.toml"), MANIFEST).expect("manifest");
    std::fs::write(root.join("Cargo.lock"), LOCK).expect("lock");
    std::fs::write(root.join("app/src/main.rs"), "fn main() {}\n").expect("app");
    std::fs::write(
        root.join("vuln-lib/src/lib.rs"),
        "pub fn parse(input: &str) -> usize { input.len() }\n",
    )
    .expect("package");
    git(root, &["add", "-A"]);
    git(root, &["commit", "--quiet", "-m", "base"]);
    std::fs::write(root.join("feed.json"), FEED).expect("feed");
    directory
}

fn input() -> VexInput {
    serde_json::from_value(serde_json::json!({ "feed": "feed.json" }))
        .expect("every argument has a default")
}

/// The four things a `not_affected` statement needs.
fn the_four() -> VexInput {
    VexInput {
        justification_policy: Some("release-policy/v1".to_string()),
        justification_rule: Some(
            "a package whose vulnerable code is not in the execute path".to_string(),
        ),
        justification_citation: Some("docs/release-policy.md#execute-path".to_string()),
        artifact_digest: Some("e".repeat(64)),
        authorization_token: Some("operator-token".to_string()),
        authorized_by: Some("operator".to_string()),
        authorization_issued_at: Some(PUBLISHED),
        ..input()
    }
}

#[test]
fn the_answer_is_a_candidate_and_never_a_clean_bill() {
    let repo = repository();

    let answer = vex_at(repo.path(), None, &input(), PUBLISHED).expect("answer");

    assert_eq!(answer.schema_version, "cognicode.goal.vex/v1");
    assert_eq!(answer.goal, "vex");
    assert!(
        answer
            .limits
            .iter()
            .any(|limit| limit.contains("never a clean bill")),
        "{:?}",
        answer.limits
    );
    assert!(
        answer
            .vex
            .proposals
            .iter()
            .all(|proposal| proposal.status != VexStatus::NotAffected),
        "without the four, no proposal says not_affected"
    );
}

#[test]
fn the_proposal_names_the_package_the_advisory_and_the_reach() {
    let repo = repository();

    let answer = vex_at(repo.path(), None, &input(), PUBLISHED).expect("answer");

    let proposal = answer
        .vex
        .proposals
        .iter()
        .find(|proposal| proposal.package.name == "vuln-lib")
        .expect("the package the feed covers has a proposal");
    assert_eq!(proposal.package.version, "1.0.0");
    assert_eq!(proposal.advisory.id, "RUSTSEC-2099-0001");
    assert_eq!(proposal.status, VexStatus::UnderInvestigation);
    assert!(!proposal.basis.snapshot.workspace.is_empty());
    assert!(proposal.basis.feed_digest.is_some());
    assert!(proposal.basis.lock_digest.is_some());
}

#[test]
fn the_documents_carry_no_signature_and_no_mark_of_the_agent() {
    let repo = repository();

    let answer = vex_at(repo.path(), None, &input(), PUBLISHED).expect("answer");

    for document in [&answer.openvex, &answer.cyclonedx] {
        let text = serde_json::to_string(document).expect("document");
        assert!(!text.contains("signature"), "{text}");
        assert!(!text.contains("agent"), "{text}");
        assert!(!text.contains("author"), "{text}");
        assert!(!text.contains("llm"), "{text}");
    }
    assert!(
        answer.openvex["@id"]
            .as_str()
            .expect("id")
            .starts_with("urn:sha256:")
    );
}

#[test]
fn the_authorisation_is_what_unlocks_a_not_affected_statement() {
    let repo = repository();

    let without = vex_at(repo.path(), None, &input(), PUBLISHED).expect("answer");
    let with = vex_at(repo.path(), None, &the_four(), PUBLISHED).expect("answer");

    let status_of = |answer: &GoalVex| {
        answer
            .vex
            .proposals
            .iter()
            .find(|proposal| proposal.package.name == "vuln-lib")
            .map(|proposal| proposal.status)
    };

    assert_eq!(status_of(&without), Some(VexStatus::UnderInvestigation));
    assert_eq!(
        status_of(&with),
        Some(VexStatus::NotAffected),
        "the four —justification, evidence, authorisation and digest— are what say not_affected"
    );
}

#[test]
fn an_issued_token_that_is_stale_authorises_nothing() {
    let repo = repository();
    let mut ask = the_four();
    ask.authorization_issued_at = Some(PUBLISHED - 10 * 86_400);

    let answer = vex_at(repo.path(), None, &ask, PUBLISHED).expect("answer");

    let proposal = answer
        .vex
        .proposals
        .iter()
        .find(|proposal| proposal.package.name == "vuln-lib")
        .expect("proposal");
    assert!(proposal.authorization.is_none());
    assert_eq!(proposal.status, VexStatus::UnderInvestigation);
}

#[test]
fn the_rendering_names_the_package_the_advisory_and_the_state() {
    let repo = repository();

    let answer = vex_at(repo.path(), None, &input(), PUBLISHED).expect("answer");
    let value = serde_json::to_value(&answer).expect("value");

    let text = render(&value);

    assert!(text.contains("vuln-lib"), "{text}");
    assert!(text.contains("RUSTSEC-2099-0001"), "{text}");
    assert!(text.contains("under_investigation"), "{text}");
}
