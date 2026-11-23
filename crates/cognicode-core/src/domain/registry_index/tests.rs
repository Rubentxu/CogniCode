use super::*;

const LIMIT: usize = 1 << 20;

fn parse(text: &str) -> Result<ParsedIndex, FeedError> {
    parse_index(text.as_bytes(), LIMIT)
}

#[test]
fn an_object_snapshot_gives_each_version_its_state() {
    let parsed = parse(
        r#"{"generated":"2026-11-01T00:00:00Z","versions":[
        {"name":"serde","vers":"1.0.100","yanked":false,"cksum":"x"},
        {"name":"Foo_Bar","vers":"0.1.0","yanked":true}]}"#,
    )
    .expect("parsed");

    assert_eq!(
        parsed.state_of("serde", "1.0.100"),
        Some(EntryState::NotYanked)
    );
    assert_eq!(
        parsed.state_of("foo-bar", "0.1.0"),
        Some(EntryState::Yanked)
    );
    assert_eq!(parsed.state_of("serde", "1.0.101"), None);
    assert_eq!(parsed.generated.map(|(_, unix)| unix), Some(1_793_491_200));
}

#[test]
fn an_array_snapshot_has_no_generation_time() {
    let parsed = parse(r#"[{"name":"a","vers":"1.0.0","yanked":false}]"#).expect("parsed");

    assert!(parsed.generated.is_none());
    assert_eq!(parsed.entries_seen, 1);
}

#[test]
fn an_entry_with_a_non_boolean_yanked_is_unreadable_not_clean() {
    let parsed = parse(r#"[{"name":"a","vers":"1.0.0","yanked":"no"}]"#).expect("parsed");

    assert_eq!(parsed.state_of("a", "1.0.0"), Some(EntryState::Unreadable));
    assert_eq!(parsed.entries_rejected, 1);
}

#[test]
fn an_entry_without_a_name_is_only_counted() {
    let parsed = parse(r#"[{"vers":"1.0.0","yanked":false},7]"#).expect("parsed");

    assert!(parsed.entries.is_empty());
    assert_eq!(parsed.entries_rejected, 2);
}

#[test]
fn contradicting_copies_of_a_version_are_a_conflict() {
    let parsed = parse(
        r#"[{"name":"a","vers":"1.0.0","yanked":false},{"name":"a","vers":"1.0.0","yanked":true}]"#,
    )
    .expect("parsed");

    assert_eq!(parsed.state_of("a", "1.0.0"), Some(EntryState::Conflicting));
}

#[test]
fn identical_copies_of_a_version_agree() {
    let parsed = parse(
        r#"[{"name":"a","vers":"1.0.0","yanked":true},{"name":"a","vers":"1.0.0","yanked":true}]"#,
    )
    .expect("parsed");

    assert_eq!(parsed.state_of("a", "1.0.0"), Some(EntryState::Yanked));
}

#[test]
fn bytes_that_are_not_json_do_not_parse_and_do_not_echo_content() {
    let error = parse("secret {").expect_err("malformed");

    assert!(matches!(error, FeedError::Malformed { .. }));
    assert!(!error.to_string().contains("secret"));
}

#[test]
fn a_document_of_another_shape_is_not_a_snapshot() {
    assert_eq!(parse("42"), Err(FeedError::UnrecognisedShape));
    assert_eq!(
        parse(r#"{"versions":5}"#),
        Err(FeedError::UnrecognisedShape)
    );
    assert_eq!(
        parse(r#"{"generated":"yesterday","versions":[]}"#),
        Err(FeedError::UnrecognisedShape)
    );
}

#[test]
fn a_snapshot_over_the_byte_limit_is_refused() {
    let error = parse_index(b"[]", 1).expect_err("too large");

    assert!(matches!(error, FeedError::TooLarge { bytes: 2, limit: 1 }));
}
