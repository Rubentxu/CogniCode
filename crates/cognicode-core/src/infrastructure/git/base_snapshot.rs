//! The base revision of a change, read through the Git SCM adapter.
//!
//! The change a pack is about starts at a revision: the commit before the
//! one under review, the merge base of a range, the head of the branch a
//! change is proposed against. That revision is a snapshot of its own,
//! and this adapter reads it as one: the tracked files it holds, the bytes
//! of each of them, and the graph those bytes describe.
//!
//! The graph is built with the readers the head is built with —the same
//! fact reader, the same project-wide index, the same resolver of calls
//! and the same resolution of the references no declaration was found
//! for— so a consumer of a deleted symbol is a consumer by the rule the
//! head uses. The revision is named in the answer, so nothing of the base
//! is ever read as a symbol of the head.
//!
//! A revision that cannot be read is said so: an empty base is not a base
//! without consumers.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::application::context_pack::change::base::BaseSnapshot;
use crate::application::context_pack::change::input::MAX_FILE_BYTES;
use crate::application::ingest::types::FileFacts;
use crate::domain::aggregates::call_graph::CallGraph;
use crate::domain::findings::digest::{DigestStream, sha256_hex};
use crate::domain::scm::{BlobRead, PathKey, RevisionHandle, RevisionReader, ScmError, SourceRef};
use crate::domain::value_objects::Language;
use crate::infrastructure::git::GitScmAdapter;
use crate::infrastructure::git::change_source::locate_repository;
use crate::infrastructure::git::scm_adapter::handle_from_sha;
use crate::infrastructure::graph::pending::resolve_pending_references;
use crate::infrastructure::graph::per_file_graph::GlobalSymbolIndex;
use crate::infrastructure::graph::reuse::{DeclaredFile, ReuseLedger, resolve};
use crate::infrastructure::graph::semantic_layer::{compute_content_hash, read_file_facts};

/// How many files are read in one batch.
const BATCH: usize = 64;

/// The base revision of a change, read from one Git repository.
#[derive(Debug, Clone)]
pub struct GitBaseSnapshot {
    scm: GitScmAdapter,
    /// The workspace the base snapshot is relative to; the paths of the
    /// graph are spelled the way the head spells them.
    workspace: PathBuf,
    /// The workspace relative to the top level of the repository,
    /// `/`-terminated; empty when the workspace is the top level.
    prefix: String,
    source: SourceRef,
}

impl GitBaseSnapshot {
    /// Binds the base snapshot to the workspace at `workspace`, which is
    /// either the top level of a Git repository or a directory inside one.
    ///
    /// The revision is read from the whole repository and then narrowed to
    /// the workspace, exactly as the change itself is: a file outside the
    /// workspace is not a file of this workspace.
    ///
    /// # Errors
    ///
    /// The workspace cannot be resolved to a directory.
    pub fn new(workspace: impl Into<PathBuf>) -> Result<Self, String> {
        let workspace = workspace.into();
        let canonical = workspace
            .canonicalize()
            .map_err(|error| format!("cannot resolve the workspace: {error}"))?;
        let (root, prefix) = locate_repository(&canonical);
        let source = SourceRef::new("git", &root.display().to_string())
            .map_err(|error| error.to_string())?;
        Ok(Self {
            scm: GitScmAdapter::new(root),
            workspace,
            prefix,
            source,
        })
    }

    /// Reads the base revision named by `revision`.
    ///
    /// The revision is a sha of a commit or of a tree —the empty tree of a
    /// root commit is one— and it is read as the tree it names.
    ///
    /// # Errors
    ///
    /// The revision cannot be resolved, or the repository does not hold it:
    /// a shallow clone without the history the change starts at.
    pub fn read(&self, revision: &str) -> Result<GitBaseRevision, String> {
        let sha = self.sha_of(revision)?;
        let handle = handle_from_sha(&sha).map_err(unavailable)?;
        let paths: Vec<PathKey> = self
            .scm
            .tracked_paths(&handle)
            .map_err(unavailable)?
            .into_iter()
            .filter(|path| path.as_str().starts_with(self.prefix.as_str()))
            .collect();
        let (files, not_read) = self.read_files(&handle, &paths);
        let digest = digest_of(&files);
        let contents: BTreeMap<String, String> = files
            .iter()
            .map(|file| (file.relative.clone(), file.digest.clone()))
            .collect();
        let graph = build_graph(files);
        Ok(GitBaseRevision {
            scm: self.scm.clone(),
            workspace: self.workspace.clone(),
            prefix: self.prefix.clone(),
            handle,
            revision: sha,
            digest,
            files: contents,
            graph: Arc::new(graph),
            not_read,
        })
    }

    /// The sha of the revision, or the revision itself when it is one.
    fn sha_of(&self, revision: &str) -> Result<String, String> {
        if is_sha(revision) {
            return Ok(revision.to_string());
        }
        self.scm
            .resolve(&self.source, revision)
            .map(|resolved| resolved.handle().as_str().to_string())
            .map_err(unavailable)
    }

    /// The bytes of every tracked file of the revision, and what the
    /// readers make of them.
    fn read_files(&self, handle: &RevisionHandle, paths: &[PathKey]) -> (Vec<BaseFile>, usize) {
        let mut files = Vec::new();
        let mut not_read = 0usize;
        for chunk in paths.chunks(BATCH) {
            let reads = self.scm.blobs_at(handle, chunk, MAX_FILE_BYTES);
            for (path, read) in chunk.iter().zip(reads) {
                let relative = path
                    .as_str()
                    .strip_prefix(self.prefix.as_str())
                    .unwrap_or_else(|| path.as_str())
                    .to_string();
                let bytes = match read {
                    Ok(BlobRead::Bytes(bytes)) => bytes,
                    Ok(BlobRead::TooLarge { .. }) | Err(_) => {
                        not_read += 1;
                        continue;
                    }
                };
                let Ok(source) = String::from_utf8(bytes) else {
                    not_read += 1;
                    continue;
                };
                let Some(language) = Language::from_extension(Path::new(&relative).extension())
                else {
                    continue;
                };
                let absolute = self.workspace.join(&relative);
                let facts = match read_file_facts(language, &source, &absolute.to_string_lossy()) {
                    Ok(facts) => facts,
                    Err(_) => {
                        not_read += 1;
                        continue;
                    }
                };
                files.push(BaseFile {
                    relative,
                    absolute,
                    digest: sha256_hex(source.as_bytes()),
                    hash: compute_content_hash(&source),
                    facts,
                });
            }
        }
        (files, not_read)
    }
}

/// The base snapshot of a change, read from one Git repository.
#[derive(Debug, Clone)]
pub struct GitBaseRevision {
    scm: GitScmAdapter,
    workspace: PathBuf,
    prefix: String,
    handle: RevisionHandle,
    revision: String,
    digest: String,
    files: BTreeMap<String, String>,
    graph: Arc<CallGraph>,
    /// How many files of the revision could not be read.
    pub not_read: usize,
}

impl BaseSnapshot for GitBaseRevision {
    fn revision(&self) -> &str {
        &self.revision
    }

    fn digest(&self) -> &str {
        &self.digest
    }

    fn files(&self) -> usize {
        self.files.len()
    }

    fn not_read(&self) -> usize {
        self.not_read
    }

    fn graph(&self) -> &CallGraph {
        &self.graph
    }

    fn relative_of(&self, file: &str) -> String {
        let path = Path::new(file);
        path.strip_prefix(&self.workspace)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/")
    }

    fn read(&self, relative: &str) -> Result<Vec<u8>, String> {
        let key = PathKey::new(&format!("{}{relative}", self.prefix))
            .map_err(|error| error.to_string())?;
        match self
            .scm
            .blobs_at(&self.handle, &[key], MAX_FILE_BYTES)
            .into_iter()
            .next()
        {
            Some(Ok(BlobRead::Bytes(bytes))) => Ok(bytes),
            Some(Ok(BlobRead::TooLarge { bytes })) => {
                Err(format!("{bytes} bytes, larger than {MAX_FILE_BYTES} bytes"))
            }
            Some(Err(error)) => Err(error.to_string()),
            None => Err("the read returned no answer".to_string()),
        }
    }

    fn digest_of(&self, relative: &str) -> Option<String> {
        self.files.get(relative).cloned()
    }
}

/// One file of the base snapshot, with what the readers made of it.
struct BaseFile {
    /// The path of the file, relative to the workspace.
    relative: String,
    /// The path of the file, as the head spells it.
    absolute: PathBuf,
    /// The digest of the bytes of the file.
    digest: String,
    /// The hash of the bytes of the file, as the ledger remembers it.
    hash: [u8; 32],
    /// What the readers say about the file.
    facts: FileFacts,
}

/// The digest of the sources of the base snapshot.
///
/// The rule is the one the manifest of the head follows: the path of every
/// file, its digest, and nothing else.
fn digest_of(files: &[BaseFile]) -> String {
    let mut entries: Vec<(&str, &str)> = files
        .iter()
        .map(|file| (file.relative.as_str(), file.digest.as_str()))
        .collect();
    entries.sort_by(|left, right| left.0.cmp(right.0));
    let mut stream = DigestStream::new();
    for (path, digest) in entries {
        stream.update(path.as_bytes());
        stream.update(b"\0");
        stream.update(digest.as_bytes());
        stream.update(b"\n");
    }
    stream.finish_hex()
}

/// The graph of the base snapshot.
///
/// It is built with the readers the head is built with: the same fact
/// reader, the same project-wide index, the same resolver of calls and
/// the same resolution of the references no declaration was found for. A
/// consumer of a deleted symbol is therefore a consumer by the rule the
/// head uses, and not by a rule of its own.
fn build_graph(files: Vec<BaseFile>) -> CallGraph {
    let mut graph = CallGraph::new();
    let mut index = GlobalSymbolIndex::new();
    let mut declared = Vec::new();
    let mut calls = Vec::new();
    let mut pending = Vec::new();
    let mut identified = Vec::new();

    for file in files {
        for symbol in &file.facts.symbols {
            let name = symbol.name().to_string();
            let id = graph.add_symbol(symbol.clone());
            index.insert(id, file.absolute.clone(), &name);
        }
        declared.push(DeclaredFile::of(
            file.absolute.to_string_lossy().into_owned(),
            file.hash,
            &file.facts.symbols,
        ));
        calls.extend(file.facts.calls.iter().cloned());
        pending.extend(file.facts.pending.iter().cloned());
        identified.extend(file.facts.identified.iter().cloned());
    }

    // The relations whose two ends are already identified go in first.
    for relation in identified {
        let _ = graph.add_dependency_with_provenance(
            &relation.caller,
            &relation.callee,
            relation.weight.kind,
            relation.weight.context,
        );
    }

    // The references no declaration was found for are looked up again now
    // that every symbol of every file is in the index.
    let resolution = resolve_pending_references(pending, &index);
    for (source, target, weight) in resolution.proven {
        let _ =
            graph.add_dependency_with_provenance(&source, &target, weight.kind, weight.context);
    }

    // The calls are resolved by name against the index, through the ledger
    // that says what the last build already proved. The ledger of the base
    // is empty: the base is read once, and nothing of it is kept.
    let mut ledger = ReuseLedger::new();
    let changes = ledger.changes(&declared);
    let resolution = resolve(&calls, &index, &ledger, &changes);
    for (source, target, weight) in resolution.edges {
        let _ =
            graph.add_dependency_with_provenance(&source, &target, weight.kind, weight.context);
    }
    graph
}

/// Whether the reference names a revision: forty hexadecimal characters.
fn is_sha(reference: &str) -> bool {
    reference.len() == 40 && reference.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn unavailable(error: ScmError) -> String {
    format!("the base revision is not available: {error}")
}
