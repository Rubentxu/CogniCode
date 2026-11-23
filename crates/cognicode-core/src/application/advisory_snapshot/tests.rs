use super::*;
use flate2::write::DeflateEncoder;
use flate2::{Compression, Crc};
use std::cell::Cell;

pub(crate) const RECORD_A: &str = r#"{"id":"RUSTSEC-2099-0001","modified":"2099-01-10T00:00:00Z","affected":[{"package":{"ecosystem":"crates.io","name":"serde"},"ranges":[{"type":"SEMVER","events":[{"introduced":"0"},{"fixed":"1.0.150"}]}]}]}"#;
const RECORD_B: &str = r#"{"id":"RUSTSEC-2099-0002","modified":"2099-01-11T00:00:00Z","affected":[{"package":{"ecosystem":"crates.io","name":"tokio"},"ranges":[{"type":"SEMVER","events":[{"introduced":"0"},{"fixed":"1.2.0"}]}]}]}"#;

/// Builds a ZIP archive; `deflate` picks the method of each entry.
pub(crate) fn zip(entries: &[(&str, &str, bool)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, body, deflate) in entries {
        let raw = body.as_bytes();
        let mut crc = Crc::new();
        crc.update(raw);
        let (method, data) = if *deflate {
            let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
            encoder.write_all(raw).unwrap();
            (8u16, encoder.finish().unwrap())
        } else {
            (0u16, raw.to_vec())
        };
        let offset = out.len() as u32;
        let header = |sig: u32, local: bool| {
            let mut h = sig.to_le_bytes().to_vec();
            if !local {
                h.extend_from_slice(&20u16.to_le_bytes());
            }
            h.extend_from_slice(&20u16.to_le_bytes());
            h.extend_from_slice(&0u16.to_le_bytes());
            h.extend_from_slice(&method.to_le_bytes());
            h.extend_from_slice(&[0; 4]);
            h.extend_from_slice(&crc.sum().to_le_bytes());
            h.extend_from_slice(&(data.len() as u32).to_le_bytes());
            h.extend_from_slice(&(raw.len() as u32).to_le_bytes());
            h.extend_from_slice(&(name.len() as u16).to_le_bytes());
            h.extend_from_slice(&0u16.to_le_bytes());
            if !local {
                h.extend_from_slice(&[0; 10]);
                h.extend_from_slice(&offset.to_le_bytes());
            }
            h.extend_from_slice(name.as_bytes());
            h
        };
        out.extend(header(0x0403_4b50, true));
        out.extend_from_slice(&data);
        central.extend(header(0x0201_4b50, false));
    }
    let cd_offset = out.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(central.len() as u32).to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&[0; 2]);
    out
}

struct Fake {
    reply: Result<Vec<u8>, String>,
    asked: Cell<usize>,
}

impl Fake {
    fn new(reply: Result<Vec<u8>, String>) -> Self {
        Self {
            reply,
            asked: Cell::new(0),
        }
    }
}

impl FeedTransport for Fake {
    fn get(&self, _: &SnapshotRequest) -> Result<Vec<u8>, String> {
        self.asked.set(self.asked.get() + 1);
        self.reply.clone()
    }
}

fn good_archive() -> Vec<u8> {
    zip(&[
        ("RUSTSEC-2099-0002.json", RECORD_B, true),
        ("RUSTSEC-2099-0001.json", RECORD_A, false),
        ("README.txt", "not a record", false),
    ])
}

fn fetch(fake: &Fake, dir: &Path, at: i64) -> Result<StoredSnapshot, AdvisorySnapshotError> {
    let request = SnapshotRequest::new("crates.io").unwrap();
    fetch_snapshot(fake, &request, dir, at, &FeedLimits::default())
}

#[test]
fn the_request_is_the_archive_url_of_the_ecosystem_and_nothing_else() {
    let request = SnapshotRequest::new("crates.io").unwrap();

    assert_eq!(
        request.url(),
        "https://osv-vulnerabilities.storage.googleapis.com/crates.io/all.zip"
    );
    assert_eq!(request.ecosystem(), "crates.io");
    // The value has exactly two fields, both derived from the ecosystem: no
    // other input can reach it.
    assert_eq!(
        format!("{request:?}"),
        "SnapshotRequest { ecosystem: \"crates.io\", url: \"https://osv-vulnerabilities.storage.googleapis.com/crates.io/all.zip\" }"
    );
}

#[test]
fn an_ecosystem_that_is_not_a_plain_name_builds_no_request() {
    for bad in [
        "",
        ".hidden",
        "a/b",
        "crates.io?name=serde",
        "../x",
        "a b",
        &"x".repeat(65),
    ] {
        assert!(
            matches!(
                SnapshotRequest::new(bad),
                Err(AdvisorySnapshotError::InvalidEcosystem(_))
            ),
            "{bad:?}"
        );
    }
}

#[test]
fn a_fetch_stores_the_feed_with_its_digest_and_retrieval_time() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Fake::new(Ok(good_archive()));

    let stored = fetch(&fake, dir.path(), 1_700_000_000).unwrap();

    let feed = fs::read(&stored.paths.feed).unwrap();
    assert_eq!(stored.meta.digest, digest_of(&feed));
    assert_eq!(stored.meta.records, 2);
    assert_eq!(stored.meta.retrieved_at_unix, 1_700_000_000);
    assert_eq!(stored.meta.retrieved_at, "2023-11-14T22:13:20+00:00");
    let on_disk: SnapshotMeta =
        serde_json::from_slice(&fs::read(&stored.paths.meta).unwrap()).unwrap();
    assert_eq!(on_disk, stored.meta);
    // Records are in name order and the file is a feed the goal reads.
    let text = String::from_utf8(feed).unwrap();
    assert!(text.find("0001").unwrap() < text.find("0002").unwrap());
    let parsed = parse_feed(text.as_bytes(), &FeedLimits::default()).unwrap();
    assert_eq!(parsed.records.len(), 2);
    assert_eq!(fake.asked.get(), 1);
}

#[test]
fn a_failed_fetch_keeps_the_previous_snapshot_and_reports_the_failure() {
    let dir = tempfile::tempdir().unwrap();
    let first = fetch(&Fake::new(Ok(good_archive())), dir.path(), 1).unwrap();
    let before = (
        fs::read(&first.paths.feed).unwrap(),
        fs::read(&first.paths.meta).unwrap(),
    );
    let truncated = good_archive()[..40].to_vec();
    let bad_checksum = {
        let mut z = good_archive();
        let at = z.iter().position(|&b| b == b'R').unwrap() + 30; // inside a stored entry
        z[at] ^= 0xFF;
        z
    };
    let replies = [
        Err("connection reset".to_string()),
        Ok(Vec::new()),
        Ok(truncated),
        Ok(bad_checksum),
        Ok(zip(&[("a.json", "{\"id\":1}", false)])),
        Ok(zip(&[("a.json", "[", false)])),
        Ok(zip(&[("README.txt", "x", false)])),
    ];

    for reply in replies {
        let outcome = fetch(&Fake::new(reply.clone()), dir.path(), 2);

        assert!(outcome.is_err(), "{reply:?} must not be a result");
        let after = (
            fs::read(&first.paths.feed).unwrap(),
            fs::read(&first.paths.meta).unwrap(),
        );
        assert_eq!(after, before);
    }
    let leftovers = fs::read_dir(dir.path()).unwrap().count();
    assert_eq!(leftovers, 2, "no temporary file is left behind");
}

#[test]
fn a_refresh_replaces_the_snapshot_and_its_record_together() {
    let dir = tempfile::tempdir().unwrap();
    fetch(&Fake::new(Ok(good_archive())), dir.path(), 1).unwrap();
    let newer = zip(&[("RUSTSEC-2099-0001.json", RECORD_A, true)]);

    let stored = fetch(&Fake::new(Ok(newer)), dir.path(), 2).unwrap();

    assert_eq!(stored.meta.records, 1);
    let meta: SnapshotMeta =
        serde_json::from_slice(&fs::read(&stored.paths.meta).unwrap()).unwrap();
    assert_eq!(
        meta.digest,
        digest_of(&fs::read(&stored.paths.feed).unwrap())
    );
    assert_eq!(meta.retrieved_at_unix, 2);
}

#[test]
fn an_oversized_feed_is_refused_not_truncated() {
    let limits = FeedLimits {
        max_bytes: 100,
        ..FeedLimits::default()
    };

    assert!(matches!(
        feed_from_archive(&good_archive(), &limits),
        Err(AdvisorySnapshotError::Archive(_))
    ));
}
