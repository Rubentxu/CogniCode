//! The text rendering of the `find-usages` answer.

/// The text answer of `find-usages`, rendered and not printed.
///
/// One usage per line, `file:line:column: context`, with `def ` before the
/// declaration. An answer that did not cover the whole tree says so after the
/// usages and names each file it could not read: "no usages found" over a
/// file nobody could open is not a finding. Machine consumers use
/// `--format json`.
///
/// The core returns the text and the presenter writes it: a core that prints
/// its own answer can interleave it with the document a consumer is parsing.
pub(crate) fn render_text(
    out: &cognicode_core::interface::mcp::schemas::FindUsagesOutput,
) -> String {
    let mut text = String::new();
    let covered = out.coverage.status == "complete";
    if out.usages.is_empty() {
        text.push_str(if covered {
            "(no usages found)\n"
        } else {
            "(no usages found in what could be searched)\n"
        });
    }
    for u in &out.usages {
        let prefix = if u.is_definition { "def " } else { "    " };
        text.push_str(&format!(
            "{prefix}{file}:{line}:{col}: {ctx}\n",
            file = u.file,
            line = u.line,
            col = u.column,
            ctx = u.context,
        ));
    }
    if !covered {
        text.push_str(&format!("coverage: {}\n", out.coverage.status));
        for file in &out.coverage.skipped_files {
            text.push_str(&format!(
                "  not searched: {} ({})\n",
                file.path, file.reason
            ));
        }
    }
    if out.truncation_reason.is_some() {
        // The reason is in the line above (the file the search did not
        // reach carries it); what is missing here is the count.
        text.push_str(&format!(
            "  truncated: {} files left out\n",
            out.omitted.unwrap_or_default()
        ));
    }
    text
}
