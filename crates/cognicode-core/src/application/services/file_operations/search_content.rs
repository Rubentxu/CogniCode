//! Deterministic content search and its revision-bound continuation.

use super::*;
use crate::application::analysis_basis::Budget;
use crate::application::services::indexed_search::stamp_of;
use crate::domain::findings::digest::DigestStream;
use std::time::Duration;

/// The budget the product's own surfaces give the content search.
///
/// One number for the two of them: the CLI and the MCP answer the same
/// question about the same tree, and two numbers would be two answers to
/// the same question. The bound has two sides and the walk answers to
/// both: ten seconds is the time the search may take, and fifty
/// thousand files is the number of files it may read. Which of the two
/// stops a walk first depends on the corpus and on the machine: the time
/// side stops a walk over a big tree, and the file side stops a walk
/// over a tree of many small files.
///
/// **The numbers are the sibling tool's.** The usage search declares the
/// same bound for the same family of work — a walk over the corpus
/// (`application/services/usage_search.rs`): the content search is that
/// walk with a question over the content of the tree, and one job with
/// two numbers is two answers to the same question. Taking them is a
/// consistency fix, not an invention.
///
/// **The open policy question** is what corpus CogniCode commits to
/// serve, in files and in bytes: this bound is the answer that question
/// has today. Changing it is a one-line act, and the number is a promise
/// to the consumer — it is published in the answer and in the catalogue,
/// so the two can never disagree about it.
pub const SEARCH_CONTENT_BUDGET: Budget = Budget {
    max_elapsed: Some(Duration::from_secs(10)),
    max_entities: Some(50_000),
    ..Budget::UNLIMITED
};

/// The longest the search's work may take.
///
/// The window of the dispatch is derived from this number, so the window
/// and the work read the same one: the work answers within its bound,
/// and the window covers the bound.
pub fn worst_case() -> Duration {
    SEARCH_CONTENT_BUDGET.max_elapsed.unwrap_or_default()
}

/// The identity of the tree, from its metadata.
///
/// A cursor is bound to the tree it was issued for, and the revision is what
/// names that tree. It is computed from the files the walk saw and their
/// metadata — how big each one is and when it last changed — and never from
/// their content: a revision that had to open every file of the tree read
/// the whole corpus on every search, which is exactly what the text index
/// exists to avoid.
///
/// The revision is therefore about the tree, not about the answer: a file
/// that the answer leaves out (a binary, a file the glob filters away) still
/// counts, because a cursor that ignored it would survive a change that the
/// next page would see.
fn tree_revision(
    entries: &[ignore::DirEntry],
    root: &Path,
    bound: Option<&Bound>,
) -> Option<String> {
    let mut stream = DigestStream::new();
    for entry in entries {
        if bound.is_some_and(Bound::reached) {
            return None;
        }
        if !entry.file_type().is_some_and(|kind| kind.is_file()) {
            continue;
        }
        let name = entry
            .path()
            .strip_prefix(root)
            .unwrap_or(entry.path())
            .to_string_lossy();
        let metadata = entry.metadata().ok()?;
        let stamp = stamp_of(&metadata);
        stream.update((name.len() as u64).to_le_bytes());
        stream.update(name.as_bytes());
        stream.update(stamp.len.to_le_bytes());
        stream.update(stamp.modified_ns.to_le_bytes());
        stream.update(stamp.changed_ns.to_le_bytes());
    }
    Some(stream.finish_hex())
}

/// The identity of the tree as it is now: the same walk, taken again.
fn current_revision(walker: &WalkBuilder, root: &Path, bound: Option<&Bound>) -> Option<String> {
    let mut entries = Vec::new();
    for entry in walker.build() {
        if bound.is_some_and(Bound::reached) {
            return None;
        }
        entries.push(entry.ok()?);
    }
    entries.sort_by(|a, b| a.path().cmp(b.path()));
    tree_revision(&entries, root, bound)
}

impl FileOperationsService {
    /// The same search, with a bound the walk answers to.
    ///
    /// The walk stops when the bound passes, and the answer says that it
    /// stopped: a walk that was cut is not a walk that read everything, and
    /// the answer must not publish it as one. The hole it leaves says which
    /// bound was reached.
    pub(crate) fn search_content_until(
        &self,
        input: SearchContentRequest,
        bound: Option<Bound>,
    ) -> AppResult<SearchContentResult> {
        self.search_content_with_hook(input, bound, |_| {})
    }

    fn search_content_with_hook(
        &self,
        input: SearchContentRequest,
        bound: Option<Bound>,
        mut on_revision: impl FnMut(&str),
    ) -> AppResult<SearchContentResult> {
        let search_path = input
            .path
            .as_ref()
            .map(|p| self.validate_path(p))
            .unwrap_or_else(|| Ok(self.workspace_root.clone()))?;

        let max_results = input.max_results.unwrap_or(50);
        if max_results == 0 {
            return Err(AppError::InvalidParameter(
                "max_results must be greater than zero".into(),
            ));
        }
        if input.cursor.is_some() && input.offset.is_some() {
            return Err(AppError::InvalidParameter(
                "cursor and offset cannot be combined".into(),
            ));
        }
        let context_lines = input.context_lines.unwrap_or(2) as usize;
        let case_insensitive = input.case_insensitive.unwrap_or(false);
        let is_regex = input.regex.unwrap_or(true);

        // Validate regex pattern if regex mode is enabled
        if is_regex && let Err(msg) = Self::validate_regex_pattern(&input.pattern) {
            return Err(AppError::InvalidParameter(format!(
                "Invalid regex pattern: {}",
                msg
            )));
        }

        // Build walker with gitignore awareness
        //
        // `require_git(false)`: the `.gitignore` of a project is the
        // project's own declaration of what is out of bounds, and
        // whether somebody has run `git init` is not the project's
        // business. `ignore` applies the git rules only inside a
        // repository by default, so a tree that nobody has committed
        // yet was read whole. The law lives in
        // `infrastructure::walk_policy`; the application cannot name
        // that module (CR-06), so the setting whose default is the
        // wrong way round is written here.
        let mut walker = WalkBuilder::new(&search_path);
        walker
            .hidden(true)
            .git_ignore(true)
            .git_global(true)
            .parents(true)
            .require_git(false);

        let mut entries = Vec::new();
        let mut walk_errors = Vec::new();
        // Whether the bound stopped the walk, and the words that name the
        // side that stopped it. A walk that was stopped did not read the
        // whole tree, and the answer must not publish it as one.
        let mut cut: Option<String> = None;
        for result in walker.build() {
            if let Some(bound) = &bound
                && bound.time_reached()
            {
                cut = Some(bound.detail().to_string());
                break;
            }
            match result {
                Ok(entry) => {
                    // The walk answers to the file side of the bound too:
                    // the files it lists are the entities the work
                    // touches, and the walk stops when there are no more
                    // of them to list. The file that would be the next one
                    // is the one that is left out.
                    if let Some(bound) = &bound
                        && entry.file_type().is_some_and(|kind| kind.is_file())
                    {
                        if bound.entities_reached() {
                            cut = Some(bound.detail().to_string());
                            break;
                        }
                        bound.count_entity();
                    }
                    entries.push(entry)
                }
                Err(error) => walk_errors.push(error),
            }
        }
        entries.sort_by(|a, b| a.path().cmp(b.path()));

        // The revision is the identity of the tree a cursor is bound to, and
        // it is computed only when this call needs one: a request that
        // carries a cursor has to be checked against the tree the cursor was
        // issued for, and a truncated answer publishes a cursor that carries
        // the identity of the tree it was cut from. An answer that fits in
        // its limit publishes no cursor, and computes no revision at all.
        //
        // An incomplete walk has no cursor either: the tree it saw is not
        // the tree the answer is about.
        let revision = match input.cursor {
            Some(_) if walk_errors.is_empty() && !bound.as_ref().is_some_and(Bound::reached) => {
                let revision = tree_revision(&entries, Path::new(&search_path), bound.as_ref());
                if let Some(revision) = revision.as_deref() {
                    on_revision(revision);
                }
                revision
            }
            _ => None,
        };
        let definition = sha256_hex(
            format!(
                "{:?}",
                (
                    &search_path,
                    &input.pattern,
                    &input.file_glob,
                    is_regex,
                    case_insensitive,
                    context_lines
                )
            )
            .as_bytes(),
        );
        let start = if let Some(cursor) = &input.cursor {
            let parts: Vec<_> = cursor.split(':').collect();
            if parts.len() != 4 {
                return Err(AppError::InvalidParameter("invalid search cursor".into()));
            }
            // A cursor of the first version carries the hash of the content
            // of the tree; this one carries the hash of its metadata. The
            // two can never be equal, so that cursor cannot be continued:
            // saying so is more honest than calling it a tree that changed.
            match parts[0] {
                "v2" => {}
                "v1" => {
                    return Err(AppError::InvalidParameter(
                        "this search cursor was issued for a content-hash revision and cannot be \
                         continued: start the search again"
                            .into(),
                    ));
                }
                _ => return Err(AppError::InvalidParameter("invalid search cursor".into())),
            }
            if revision.as_deref() != Some(parts[1]) {
                return Err(AppError::InvalidParameter(
                    "search tree revision changed or could not be read".into(),
                ));
            }
            if parts[2] != definition {
                return Err(AppError::InvalidParameter(
                    "search cursor does not match the search definition".into(),
                ));
            }
            parts[3]
                .parse::<usize>()
                .map_err(|_| AppError::InvalidParameter("invalid search cursor offset".into()))?
        } else {
            input.offset.unwrap_or(0)
        };
        let limit = start.saturating_add(max_results).saturating_add(1);

        // Prepared once for the tree. A pattern that cannot match (an empty
        // literal) still walks, so the files are counted, and reads none.
        let pattern = ContentPattern::new(&input.pattern, is_regex, case_insensitive);
        let mut indexed = IndexedWalk::over(self.text_index.as_ref(), &input.pattern, is_regex);

        let mut matches = Vec::new();
        let mut files_scanned = 0;
        let mut unread: Vec<_> = walk_errors.iter().map(walk_failure).collect();
        // Whether the limit stopped the walk, and why it stopped it. The
        // walk that stops early did not cover the tree, and an answer that
        // says it did is the lie this product does not tell: the tree may
        // hold more matches, and the caller cannot know.
        let mut truncation: Option<String> = None;
        // One owner for the wording of the cut: the two places that stop
        // the walk publish the same sentence, so the answer names the same
        // limit wherever the walk was stopped.
        let truncation_reason = || {
            format!(
                "the search stopped at max_results={max_results}: the tree may hold more matches"
            )
        };

        // The entries are walked by reference: the revision a truncated
        // answer publishes is computed from them after the search.
        for entry in &entries {
            if matches.len() >= limit {
                truncation = Some(truncation_reason());
                break;
            }

            // The walk answers to a bound: when it passes, the walk stops
            // and the answer says that it stopped. A walk that reads the
            // whole tree of a big repository is the one part of this work
            // that nothing else bounds.
            //
            // Only the time side stops the reading: the file side stopped
            // the walk that listed the entries, and the entries it left
            // are the ones this loop reads.
            if let Some(bound) = &bound
                && bound.time_reached()
            {
                cut.get_or_insert_with(|| bound.detail().to_string());
                break;
            }

            if let Some(hole) = declined_symlink(entry) {
                unread.push(hole);
                continue;
            }

            let path = entry.path();
            if !path.is_file() {
                continue;
            }

            // Apply glob filter if provided
            if let Some(glob) = &input.file_glob
                && !path_matches_glob(path, glob)
            {
                continue;
            }

            files_scanned += 1;

            // Skip binary files
            if Self::is_binary_file(path) {
                continue;
            }

            let Some(pattern) = &pattern else {
                continue;
            };

            let content = match indexed.read_text(path, entry.metadata().ok().as_ref()) {
                FileRead::Text(content) => content,
                FileRead::Skipped | FileRead::NotText => continue,
                FileRead::Failed(error) => {
                    unread.push(read_failure(path, &error));
                    continue;
                }
            };

            // Search for pattern
            let search_matches = pattern.find_in(&content, context_lines);

            for (line_num, col, text, context) in search_matches {
                if matches.len() >= limit {
                    truncation = Some(truncation_reason());
                    break;
                }
                matches.push(ContentMatch {
                    file: path.to_string_lossy().to_string(),
                    line: line_num,
                    col,
                    text,
                    context,
                });
            }
        }

        if let Some(bound) = &bound
            && bound.time_reached()
        {
            cut.get_or_insert_with(|| bound.detail().to_string());
        }
        if let Some(reason) = &cut {
            unread.push(budget_cut(reason));
        }
        matches.sort_by(|a, b| (&a.file, a.line, a.col).cmp(&(&b.file, b.line, b.col)));
        let end = start.saturating_add(max_results);
        let has_more = matches.len() > end;
        if has_more {
            truncation = Some(truncation_reason());
        }
        // The tree may have changed while the search was reading it: the
        // page would then hold matches of two different trees. The revision
        // is about the metadata, so a change that keeps the size and the
        // timestamps of a file is not one this check can see.
        if let Some(before) = revision.as_ref()
            && !bound.as_ref().is_some_and(Bound::reached)
            && current_revision(&walker, Path::new(&search_path), bound.as_ref()).as_ref()
                != Some(before)
        {
            return Err(AppError::InvalidParameter(
                "search tree revision changed during search".into(),
            ));
        }
        let next_cursor =
            if has_more && unread.is_empty() && !bound.as_ref().is_some_and(Bound::reached) {
                // The answer is cut and the caller brought no cursor: the cursor
                // it will read carries the identity of the tree this search saw.
                let revision = revision.or_else(|| {
                    let revision = tree_revision(&entries, Path::new(&search_path), bound.as_ref());
                    if let Some(revision) = revision.as_deref() {
                        on_revision(revision);
                    }
                    revision
                });
                revision.map(|revision| format!("v2:{revision}:{definition}:{end}"))
            } else {
                None
            };
        let matches: Vec<_> = matches.into_iter().skip(start).take(max_results).collect();
        let total = matches.len();

        // The limit stopped the walk: the answer is about a part of the
        // tree, and it says so. The hole is what turns the coverage from
        // "complete" into "partial" — a search that stopped early did not
        // cover the tree it was asked about.
        if let Some(reason) = &truncation {
            unread.push(budget_cut(reason));
        }

        let complete = truncation.is_none() && unread.is_empty() && input.file_glob.is_none();
        let text_index = indexed.finish(Path::new(&search_path), complete);

        Ok(SearchContentResult {
            matches,
            total,
            files_scanned,
            unread,
            text_index,
            next_cursor,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infrastructure::parser::syntax_analysis::TreeSitterSyntaxAnalysis;
    use crate::infrastructure::verification::RustVerifier;
    use crate::interface::mcp::security::InputValidator;
    use std::sync::Arc;
    use std::time::Duration;

    /// A service over `root`, with the workspace it may read.
    fn service_over(root: &Path) -> FileOperationsService {
        FileOperationsService::new(
            root.to_string_lossy().to_string(),
            Arc::new(InputValidator::new().with_workspace(vec![root.to_path_buf()])),
            Arc::new(RustVerifier::new()),
            Arc::new(TreeSitterSyntaxAnalysis::new()),
        )
    }

    /// A search for a literal, with the limit that cuts it.
    fn request(max_results: usize) -> SearchContentRequest {
        let mut request = SearchContentRequest::new("beta");
        request.regex = Some(false);
        request.max_results = Some(max_results);
        request
    }

    /// The tree changed between the revision and the search: the page would
    /// hold matches of two trees, and the answer refuses it.
    #[test]
    fn mutation_between_revision_and_search_is_rejected() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        let path = root.join("a.rs");
        fs::write(&path, "beta beta").unwrap();
        let service = service_over(&root);

        // The first page is cut, so it publishes the cursor that binds the
        // search to this tree.
        let first = service
            .search_content_until(request(1), None)
            .expect("the first page answers");
        let cursor = first.next_cursor.expect("a cut page publishes a cursor");

        // The second page: the tree changes between the revision and the
        // search, and the answer says so instead of publishing a page of
        // two trees.
        let mut continuation = request(1);
        continuation.cursor = Some(cursor);
        let error = service
            .search_content_with_hook(continuation, None, |_| {
                fs::write(&path, "zeta beta").unwrap();
            })
            .unwrap_err();
        assert!(error.to_string().contains("revision"), "{error}");
    }

    /// A search that fits in its limit publishes no cursor, so it computes
    /// no revision: the tree is not measured for a token nobody reads.
    #[test]
    fn a_search_that_fits_in_its_limit_computes_no_revision() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        fs::write(root.join("a.rs"), "beta").unwrap();
        let service = service_over(&root);

        let mut revisions = 0;
        let result = service
            .search_content_with_hook(request(10), None, |_| revisions += 1)
            .expect("the search answers");
        assert_eq!(revisions, 0, "an answer with no cursor measures no tree");
        assert!(result.next_cursor.is_none());
    }

    /// The revision is about the metadata of the tree, not about its
    /// content: a file the search never opens does not stop the cursor from
    /// being published.
    #[test]
    fn the_revision_does_not_read_the_files_the_search_leaves_out() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        fs::write(root.join("a.rs"), "beta beta").unwrap();
        // A file the glob leaves out, and that cannot be opened at all.
        let sealed = root.join("sealed.txt");
        fs::write(&sealed, "beta").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&sealed, fs::Permissions::from_mode(0o000)).expect("sealed");
        }
        if fs::File::open(&sealed).is_ok() {
            // Running with a privilege that opens it anyway: nothing to see.
            return;
        }
        let service = service_over(&root);

        let mut query = request(1);
        query.file_glob = Some("*.rs".to_string());
        let result = service.search_content(query).expect("the search answers");
        assert!(
            result.next_cursor.is_some(),
            "a revision that reads no content binds the cursor over a file \
             that cannot be opened: {result:?}"
        );
    }

    /// The text index decides which files a search reads, and the revision
    /// does not undo that: the files the index discarded are not read, and
    /// the cursor is published all the same.
    #[test]
    fn the_revision_does_not_read_the_files_the_text_index_discarded() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        // The file that cannot hold a match comes first, so the walk reaches
        // it before the limit stops the search.
        fs::write(root.join("a_gamma.rs"), "gamma gamma").unwrap();
        fs::write(root.join("b_beta.rs"), "beta beta").unwrap();
        let service = service_over(&root).with_text_index(TextIndexConfig {
            quiet_period: Duration::ZERO,
            ..TextIndexConfig::default()
        });

        // The first search reads the whole tree and builds the index; the
        // second one is warm and the index discards the file that cannot
        // hold a match.
        service
            .search_content(request(10))
            .expect("the cold search");
        let result = service.search_content(request(1)).expect("the warm search");
        let report = result
            .text_index
            .as_ref()
            .expect("an indexed service reports");
        assert_eq!(report.skipped, 1, "the index discarded one file");
        assert!(
            result.next_cursor.is_some(),
            "the cursor is published over a tree the index did not read whole: {result:?}"
        );
    }
}
