//! The doc comment that sits above a symbol.
//!
//! The reader of a source file is a pure function of the text: given the
//! file and the line a symbol starts on, it answers with the comment the
//! author wrote above it, or with nothing.
//!
//! It lived in `infrastructure::semantic::symbol_code`, next to the service
//! that caches symbol code, and `application` imported it from there to
//! build a DTO. Nothing about it touches a parser, a cache or a filesystem:
//! it is a fact about the text, and a fact about the text belongs to the
//! domain.
//!
//! `infrastructure::semantic::symbol_code` re-exports it, so the consumers
//! that already spelled it keep compiling unchanged.

// e30.1 clippy baseline reset: pre-existing lint debt (see fix/e30.1-clippy-baseline-reset)
// The debt travels with the code it belongs to: these five sites were
// written before the function had a home of its own, and the file that
// carried the reset is the file that carried the code.
#![allow(clippy::manual_strip)]

/// Extracts docstring/comments above a symbol
///
/// This function searches for doc comments (`///` for Rust, `#` for Python,
/// or `"""`/`'''` for Python docstrings) directly above the symbol's line.
///
/// # Arguments
/// * `source` - The full source code of the file
/// * `symbol_line` - The 1-indexed line number where the symbol is defined
///
/// # Returns
/// * `Some(String)` - The doc comment text if found
/// * `None` - No doc comment found above the symbol
pub fn extract_docstring(source: &str, symbol_line: u32) -> Option<String> {
    if symbol_line <= 1 {
        return None;
    }

    let lines: Vec<&str> = source.lines().collect();
    let symbol_idx = (symbol_line - 1) as usize;

    if symbol_idx >= lines.len() {
        return None;
    }

    let mut idx = symbol_idx;

    // Skip blank lines between docstring/comments and symbol
    while idx > 0 && lines[idx].trim().is_empty() {
        idx -= 1;
    }

    // Now idx points to the first non-blank line (0-indexed)
    // Check this line first - it might be a docstring or comment directly above the symbol
    let curr_line = lines[idx].trim();

    // Check for triple-quoted docstrings (Python) - might be at idx (docstring position)
    if curr_line.starts_with("\"\"\"") || curr_line.starts_with("'''") {
        let quote = if curr_line.starts_with("\"\"\"") {
            "\"\"\""
        } else {
            "'''"
        };

        // Single line docstring: """content""" or '''content'''
        if curr_line.ends_with(quote) && curr_line.len() > 6 {
            let start = quote.len();
            let end = curr_line.len() - quote.len();
            return Some(curr_line[start..end].trim().to_string());
        }

        // Multi-line docstring - search backwards for closing quote
        let mut doc_content = Vec::new();
        let mut doc_idx = idx;
        while doc_idx > 0 {
            let line = lines[doc_idx].trim();
            if line.ends_with(quote) {
                doc_content.push(line[..line.len() - quote.len()].to_string());
                doc_content.reverse();
                return Some(doc_content.join("\n"));
            }
            doc_content.push(line.to_string());
            doc_idx -= 1;
        }
        // If we didn't find closing quote, return what we have
        if !doc_content.is_empty() {
            doc_content.reverse();
            return Some(doc_content.join("\n"));
        }
    }

    // Check for single-line comment directly above (// or #)
    if curr_line.starts_with("//") || curr_line.starts_with("#") {
        let comment = if curr_line.starts_with("//") {
            &curr_line[2..]
        } else {
            &curr_line[1..]
        };
        return Some(comment.trim().to_string());
    }

    // Check the line below idx (idx-1 in 0-indexed terms) - might be a docstring/comment
    // This handles cases where the docstring/comment is one line above with no blanks
    if idx > 0 {
        let prev_line = lines[idx - 1].trim();

        // Check for triple-quoted docstrings on the line above
        if prev_line.starts_with("\"\"\"") || prev_line.starts_with("'''") {
            let quote = if prev_line.starts_with("\"\"\"") {
                "\"\"\""
            } else {
                "'''"
            };

            // Single line docstring
            if prev_line.ends_with(quote) && prev_line.len() > 6 {
                let start = quote.len();
                let end = prev_line.len() - quote.len();
                return Some(prev_line[start..end].trim().to_string());
            }

            // Multi-line docstring
            let mut doc_content = Vec::new();
            let mut doc_idx = idx - 1;
            while doc_idx > 0 {
                let line = lines[doc_idx].trim();
                if line.ends_with(quote) {
                    doc_content.push(line[..line.len() - quote.len()].to_string());
                    doc_content.reverse();
                    return Some(doc_content.join("\n"));
                }
                doc_content.push(line.to_string());
                doc_idx -= 1;
            }
            if !doc_content.is_empty() {
                doc_content.reverse();
                return Some(doc_content.join("\n"));
            }
        }

        // Single-line comment check on line above
        if prev_line.starts_with("//") || prev_line.starts_with("#") {
            let comment = if prev_line.starts_with("//") {
                &prev_line[2..]
            } else {
                &prev_line[1..]
            };
            return Some(comment.trim().to_string());
        }
    }

    // Look for consecutive comment lines (Rust /// doc comments)
    let mut comment_block: Vec<&str> = Vec::new();
    let mut check_idx = idx;

    // Collect consecutive comment lines going backwards
    while check_idx > 0 {
        let line = lines[check_idx - 1].trim();
        if line.starts_with("//") || line.starts_with("#") {
            // Skip shebang
            if line.starts_with("#!") {
                check_idx -= 1;
                continue;
            }
            let comment_content = if line.starts_with("//") {
                &line[2..]
            } else {
                &line[1..]
            };
            comment_block.push(comment_content);
            check_idx -= 1;
        } else {
            break;
        }
    }

    if !comment_block.is_empty() {
        comment_block.reverse();
        return Some(comment_block.join("\n"));
    }

    None
}
