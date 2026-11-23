//! `cognicode advisories-fetch`: the explicit, opt-in refresh of the pinned
//! OSV feed that the `advisories` goal reads from a file.
//!
//! The network is off unless the operator passes `--network`. Without it the
//! command stops before any HTTP client is built, so no socket can be
//! opened. With it, one HTTPS GET of the public archive of the named
//! ecosystem is made; what the request carries is decided by
//! [`SnapshotRequest`] and contains nothing from the workspace.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::cli::result::CommandOutput;
use cognicode_core::application::advisory_snapshot::{
    FeedTransport, MAX_ARCHIVE_BYTES, SnapshotRequest, StoredSnapshot, fetch_snapshot,
};
use cognicode_core::domain::advisory_matching::FeedLimits;

/// How long a fetch may take before it counts as failed.
const TIMEOUT: Duration = Duration::from_secs(120);

/// The HTTP transport: used only when the operator enabled the network.
struct HttpTransport {
    client: reqwest::blocking::Client,
}

impl HttpTransport {
    fn new() -> Result<Self, String> {
        let client = reqwest::blocking::Client::builder()
            .timeout(TIMEOUT)
            .user_agent(concat!("cognicode/", env!("CARGO_PKG_VERSION")))
            // The archive is served in place; a redirect is not followed.
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| format!("cannot build the HTTP client: {e}"))?;
        Ok(Self { client })
    }
}

impl FeedTransport for HttpTransport {
    fn get(&self, request: &SnapshotRequest) -> Result<Vec<u8>, String> {
        let response = self
            .client
            .get(request.url())
            .send()
            .map_err(|e| e.without_url().to_string())?;
        if !response.status().is_success() {
            return Err(format!("the server answered {}", response.status()));
        }
        let expected = response.content_length();
        let mut body = Vec::new();
        response
            .take(MAX_ARCHIVE_BYTES as u64 + 1)
            .read_to_end(&mut body)
            .map_err(|e| format!("the download was interrupted: {e}"))?;
        if body.len() > MAX_ARCHIVE_BYTES {
            return Err(format!("the archive is above {MAX_ARCHIVE_BYTES} bytes"));
        }
        if expected.is_some_and(|n| n != body.len() as u64) {
            return Err("the download is shorter than announced".to_string());
        }
        Ok(body)
    }
}

/// The arguments of `cognicode advisories-fetch`.
#[derive(Debug, clap::Args)]
pub struct FetchArgs {
    /// Allow this command to open a network connection
    #[arg(long)]
    network: bool,
    /// The OSV ecosystem whose archive is fetched
    #[arg(long, default_value = "crates.io")]
    ecosystem: String,
    /// Directory the snapshot and its digest record are stored in
    #[arg(long, default_value = ".")]
    output_dir: PathBuf,
}

impl FetchArgs {
    /// Runs the refresh; a failure ends the process with a non-zero code.
    pub fn execute(&self) -> CommandOutput {
        let (text, ok) = run(
            self.network,
            &self.ecosystem,
            &self.output_dir,
            chrono::Utc::now().timestamp(),
        );
        CommandOutput::Rendered {
            text,
            exit_code: if ok { None } else { Some(1) },
        }
    }
}

/// Runs the refresh. Returns the text to print and whether it succeeded.
///
/// `network` is the operator's explicit consent; without it nothing is
/// attempted and the failure says how to enable it.
pub fn run(network: bool, ecosystem: &str, directory: &Path, now_unix: i64) -> (String, bool) {
    if !network {
        return (
            "advisories-fetch: the network is off by default; nothing was fetched. \
             Pass --network to download the OSV archive of the ecosystem.\n"
                .to_string(),
            false,
        );
    }
    let outcome = SnapshotRequest::new(ecosystem)
        .map_err(|e| e.to_string())
        .and_then(|request| {
            let transport = HttpTransport::new()?;
            fetch_snapshot(
                &transport,
                &request,
                directory,
                now_unix,
                &FeedLimits::default(),
            )
            .map_err(|e| e.to_string())
        });
    match outcome {
        Ok(stored) => (rendered(&stored), true),
        Err(reason) => (
            format!(
                "advisories-fetch failed: {reason}. The previous snapshot, if any, is unchanged.\n"
            ),
            false,
        ),
    }
}

fn rendered(stored: &StoredSnapshot) -> String {
    format!(
        "stored {} ({} records, {} bytes)\ndigest {}\nretrieved {}\nrecord {}\n\
         use it with the advisories goal: --feed <path> --expected-digest {}\n",
        stored.paths.feed.display(),
        stored.meta.records,
        stored.meta.bytes,
        stored.meta.digest,
        stored.meta.retrieved_at,
        stored.paths.meta.display(),
        stored.meta.digest
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_the_network_option_nothing_is_attempted_and_it_is_not_a_success() {
        let dir = tempfile::tempdir().unwrap();

        let (text, ok) = run(false, "crates.io", dir.path(), 0);

        assert!(!ok);
        assert!(text.contains("--network"));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn an_invalid_ecosystem_fails_before_any_client_is_built() {
        let dir = tempfile::tempdir().unwrap();

        let (text, ok) = run(true, "../etc", dir.path(), 0);

        assert!(!ok);
        assert!(text.contains("invalid ecosystem"));
    }
}
