use super::*;
use crate::domain::dependency_inventory::{SourceFile, UnitInput, inventory_unit};

const MANIFEST: &str = "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\nserde = \"1\"\nlocal = { path = \"local\" }\n";

/// 2026-11-01T00:00:00Z
const GENERATED: i64 = 1_793_491_200;
const DAY: i64 = 86_400;

fn lock() -> String {
    format!(
        "version = 3\n\n[[package]]\nname = \"app\"\nversion = \"0.1.0\"\ndependencies = [\"local\", \"serde\", \"tokio\"]\n\n[[package]]\nname = \"local\"\nversion = \"0.2.0\"\n\n[[package]]\nname = \"serde\"\nversion = \"1.0.100\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum = \"{0}\"\n\n[[package]]\nname = \"tokio\"\nversion = \"1.2.3\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum = \"{0}\"\n",
        "a".repeat(64)
    )
}

fn units(with_lock: bool) -> Vec<WorkspaceInventory> {
    let file = |path: &str, text: String| SourceFile {
        path: path.into(),
        bytes: text.into_bytes(),
    };
    vec![inventory_unit(&UnitInput {
        root: String::new(),
        lock: with_lock.then(|| file("Cargo.lock", lock())),
        manifests: vec![file("Cargo.toml", MANIFEST.to_string())],
    })]
}

const INDEX: &str = r#"{"generated":"2026-11-01T00:00:00Z","versions":[
  {"name":"serde","vers":"1.0.100","yanked":true},
  {"name":"tokio","vers":"1.2.3","yanked":false}]}"#;

fn query(index: FeedSupply, now_unix: i64) -> IndexQuery {
    IndexQuery {
        index,
        expected_digest: None,
        max_age_days: Some(30),
        now_unix,
    }
}

fn bytes(text: &str) -> FeedSupply {
    FeedSupply::Bytes {
        origin: "index.json".into(),
        bytes: text.as_bytes().to_vec(),
    }
}

fn observe(query: &IndexQuery) -> YankedAnswer {
    observe_yanked(&units(true), query, 1 << 20)
}

fn of<'a>(answer: &'a YankedAnswer, name: &str) -> &'a YankedPackage {
    answer.units[0]
        .packages
        .iter()
        .find(|package| package.name == name)
        .expect("package is resolved")
}

#[test]
fn a_release_the_snapshot_lists_as_yanked_is_yanked() {
    let answer = observe(&query(bytes(INDEX), GENERATED + DAY));

    assert_eq!(of(&answer, "serde").state, YankedState::Yanked);
    assert!(of(&answer, "serde").reasons.is_empty());
    assert_eq!(answer.totals.yanked, 1);
}

#[test]
fn a_release_listed_as_not_yanked_in_a_fresh_snapshot_is_not_yanked() {
    let answer = observe(&query(bytes(INDEX), GENERATED + DAY));

    assert_eq!(of(&answer, "tokio").state, YankedState::NotYanked);
    assert_eq!(answer.index.freshness, FeedFreshness::Fresh);
}

#[test]
fn a_release_the_snapshot_does_not_list_is_unknown_never_not_yanked() {
    let index = r#"{"generated":"2026-11-01T00:00:00Z","versions":[{"name":"tokio","vers":"1.2.3","yanked":false}]}"#;

    let answer = observe(&query(bytes(index), GENERATED));

    let serde = of(&answer, "serde");
    assert_eq!(serde.state, YankedState::Unknown);
    assert_eq!(serde.reasons, vec![YankedReason::EntryAbsent]);
    assert_eq!(answer.totals.not_yanked, 1);
}

#[test]
fn a_stale_snapshot_makes_even_a_listed_release_unknown() {
    let answer = observe(&query(bytes(INDEX), GENERATED + 31 * DAY));

    assert_eq!(answer.index.freshness, FeedFreshness::Stale);
    for name in ["serde", "tokio"] {
        assert_eq!(of(&answer, name).state, YankedState::Unknown);
        assert_eq!(of(&answer, name).reasons, vec![YankedReason::IndexStale]);
    }
}

#[test]
fn an_undated_snapshot_under_a_window_is_unknown() {
    let index = r#"[{"name":"tokio","vers":"1.2.3","yanked":false}]"#;

    let answer = observe(&query(bytes(index), GENERATED));

    assert_eq!(answer.index.freshness, FeedFreshness::Undated);
    assert_eq!(of(&answer, "tokio").state, YankedState::Unknown);
}

#[test]
fn without_a_window_age_is_not_checked_and_the_listing_stands() {
    let mut asked = query(bytes(INDEX), GENERATED + 900 * DAY);
    asked.max_age_days = None;

    let answer = observe(&asked);

    assert_eq!(answer.index.freshness, FeedFreshness::Unchecked);
    assert_eq!(of(&answer, "tokio").state, YankedState::NotYanked);
}

#[test]
fn an_unreadable_entry_makes_that_release_unknown_and_spares_the_others() {
    let index = r#"{"generated":"2026-11-01T00:00:00Z","versions":[
      {"name":"serde","vers":"1.0.100","yanked":"maybe"},
      {"name":"tokio","vers":"1.2.3","yanked":false}]}"#;

    let answer = observe(&query(bytes(index), GENERATED));

    assert_eq!(of(&answer, "serde").state, YankedState::Unknown);
    assert_eq!(
        of(&answer, "serde").reasons,
        vec![YankedReason::EntryUnparseable]
    );
    assert_eq!(of(&answer, "tokio").state, YankedState::NotYanked);
    assert_eq!(answer.index.entries_rejected, 1);
}

#[test]
fn a_snapshot_that_does_not_parse_leaves_every_release_unknown() {
    let answer = observe(&query(bytes("{ not json"), GENERATED));

    assert_eq!(answer.index.status, FeedStatus::Malformed);
    assert_eq!(answer.totals.unknown, 2);
    assert_eq!(answer.totals.not_yanked, 0);
    assert_eq!(
        of(&answer, "serde").reasons,
        vec![YankedReason::IndexUnavailable]
    );
}

#[test]
fn an_absent_or_unreadable_snapshot_leaves_every_release_unknown() {
    for supply in [
        FeedSupply::Absent,
        FeedSupply::Unreadable {
            reason: "gone".into(),
        },
    ] {
        let answer = observe(&query(supply, GENERATED));

        assert_eq!(answer.totals.unknown, 2);
        assert_eq!(answer.totals.not_yanked, 0);
    }
}

#[test]
fn a_snapshot_that_is_not_the_pinned_digest_is_not_used() {
    let mut asked = query(bytes(INDEX), GENERATED);
    asked.expected_digest = Some(ContentDigest::from_bytes(b"something else"));

    let answer = observe(&asked);

    assert_eq!(answer.index.status, FeedStatus::DigestMismatch);
    assert!(answer.index.pinned);
    assert_eq!(answer.totals.yanked, 0);
    assert_eq!(answer.totals.unknown, 2);
}

#[test]
fn a_snapshot_matching_its_pinned_digest_is_used_and_anchored() {
    let digest = ContentDigest::from_bytes(INDEX.as_bytes());
    let mut asked = query(bytes(INDEX), GENERATED);
    asked.expected_digest = Some(digest.clone());

    let answer = observe(&asked);

    assert_eq!(answer.index.status, FeedStatus::Usable);
    assert_eq!(answer.index.digest.as_deref(), Some(digest.as_hex()));
    assert_eq!(of(&answer, "serde").state, YankedState::Yanked);
}

#[test]
fn a_package_outside_crates_io_is_not_evaluated() {
    let answer = observe(&query(bytes(INDEX), GENERATED));

    let local = of(&answer, "local");
    assert_eq!(local.state, YankedState::NotEvaluated);
    assert_eq!(local.reasons, vec![YankedReason::SourceNotInRegistry]);
}

#[test]
fn a_unit_without_a_lockfile_is_not_evaluated() {
    let answer = observe_yanked(&units(false), &query(bytes(INDEX), GENERATED), 1 << 20);

    assert_eq!(answer.totals.yanked, 0);
    assert_eq!(answer.totals.not_yanked, 0);
}
