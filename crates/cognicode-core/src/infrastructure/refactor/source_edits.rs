//! Byte-accurate source ranges and edit plans for the refactor strategies.
//!
//! A refactor plan names a range by zero-based line and byte column (the
//! positions tree-sitter reports). This module turns such a range into a
//! byte range over the **original** source bytes, validates identity
//! (both ends name the same file), UTF-8 boundaries and bounds, and applies
//! a non-overlapping set of edits from right to left. Preview and apply use
//! the same plan, so what the preview approves is byte-for-byte what the
//! transformation produces.

use std::ops::Range;

use crate::domain::traits::refactor_strategy::RefactorError;
use crate::domain::value_objects::SourceRange;

/// A replacement of the original source bytes in `range`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceEdit {
    /// Byte range in the original source: start inclusive, end exclusive.
    pub range: Range<usize>,
    /// Text that replaces the range.
    pub replacement: String,
}

impl SourceEdit {
    /// Creates an edit that replaces `range` with `replacement`.
    pub fn new(range: Range<usize>, replacement: impl Into<String>) -> Self {
        Self {
            range,
            replacement: replacement.into(),
        }
    }
}

/// The `(start, content_end)` byte offsets of every line of `bytes`.
///
/// Line breaks are kept in the source; `content_end` excludes the `\n`
/// and the `\r` of a CRLF pair so a column points into the line content,
/// while slicing a range across lines still preserves the original line
/// endings byte for byte. The final empty line after a trailing newline is
/// included so an end position at EOF (row = line count, column 0) is valid.
fn line_layout(bytes: &[u8]) -> Vec<(usize, usize)> {
    let mut lines = Vec::new();
    let mut start = 0usize;
    for (i, byte) in bytes.iter().enumerate() {
        if *byte == b'\n' {
            let end = if i > start && bytes[i - 1] == b'\r' {
                i - 1
            } else {
                i
            };
            lines.push((start, end));
            start = i + 1;
        }
    }
    lines.push((start, bytes.len()));
    lines
}

/// Converts a source range (zero-based line, byte column) into a byte range
/// over `source`, rejecting file identity mismatches, out-of-bounds lines
/// or columns, inverted ranges and slices that fall inside a UTF-8 character.
pub fn byte_range(source: &str, range: &SourceRange) -> Result<Range<usize>, RefactorError> {
    if range.start().file() != range.end().file() {
        return Err(RefactorError::PreparationFailed(format!(
            "Invalid range: start file '{}' and end file '{}' differ",
            range.start().file(),
            range.end().file()
        )));
    }

    let lines = line_layout(source.as_bytes());
    let start_line = range.start().line() as usize;
    let end_line = range.end().line() as usize;

    if start_line >= lines.len() || end_line >= lines.len() {
        return Err(RefactorError::PreparationFailed(format!(
            "Range out of bounds: lines {start_line}..={end_line} but source has {} lines",
            lines.len()
        )));
    }
    if start_line > end_line {
        return Err(RefactorError::PreparationFailed(format!(
            "Invalid range: start line {start_line} is after end line {end_line}"
        )));
    }

    let offset = |line_idx: usize, column: u32, which: &str| -> Result<usize, RefactorError> {
        let (line_start, content_end) = lines[line_idx];
        let column = column as usize;
        let content_len = content_end - line_start;
        if column > content_len {
            return Err(RefactorError::PreparationFailed(format!(
                "Invalid {which} column {column} past end of line {line_idx} (length {content_len})"
            )));
        }
        let byte = line_start + column;
        if !source.is_char_boundary(byte) {
            return Err(RefactorError::PreparationFailed(format!(
                "Range is not on a UTF-8 boundary (byte {byte}, line {line_idx}, {which} column {column})"
            )));
        }
        Ok(byte)
    };

    let start = offset(start_line, range.start().column(), "start")?;
    let end = offset(end_line, range.end().column(), "end")?;
    if start > end {
        return Err(RefactorError::PreparationFailed(format!(
            "Invalid range: start byte {start} is after end byte {end}"
        )));
    }
    Ok(start..end)
}

/// Returns the exact text of `source` at `range`.
pub fn extract_text_at_range(source: &str, range: &SourceRange) -> Result<String, RefactorError> {
    let bytes = byte_range(source, range)?;
    Ok(source[bytes].to_string())
}

/// Applies `edits` to `source` from right to left.
///
/// Every range is validated against the original bytes: bounds, UTF-8
/// boundaries and non-overlap. Because the ranges are applied in descending
/// order, no edit shifts the offsets of another.
pub fn apply_edits(source: &str, edits: &[SourceEdit]) -> Result<String, RefactorError> {
    let mut sorted: Vec<&SourceEdit> = edits.iter().collect();
    sorted.sort_by_key(|edit| (edit.range.start, edit.range.end));

    let len = source.len();
    let mut previous: Option<Range<usize>> = None;
    for edit in &sorted {
        if edit.range.start > edit.range.end || edit.range.end > len {
            return Err(RefactorError::PreparationFailed(format!(
                "Edit range {:?} out of bounds for source of {len} bytes",
                edit.range
            )));
        }
        if !source.is_char_boundary(edit.range.start) || !source.is_char_boundary(edit.range.end) {
            return Err(RefactorError::PreparationFailed(format!(
                "Edit range {:?} is not on a UTF-8 boundary",
                edit.range
            )));
        }
        if let Some(prev) = &previous
            && (edit.range.start < prev.end || edit.range.start == prev.start)
        {
            return Err(RefactorError::PreparationFailed(format!(
                "Overlapping edits: {:?} conflicts with {:?}",
                edit.range, prev
            )));
        }
        previous = Some(edit.range.clone());
    }

    let mut result = source.to_string();
    for edit in sorted.into_iter().rev() {
        result.replace_range(edit.range.clone(), &edit.replacement);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::value_objects::Location;

    fn range(line: u32, start: u32, end: u32) -> SourceRange {
        SourceRange::new(
            Location::new("x.rs", line, start),
            Location::new("x.rs", line, end),
        )
    }

    #[test]
    fn applies_edits_in_reverse_order_without_shifting_offsets() {
        let source = "abcdef";
        let edits = vec![
            SourceEdit::new(1..3, "X"),
            SourceEdit::new(4..5, "Y"),
            SourceEdit::new(0..0, "["),
        ];
        let got = apply_edits(source, &edits).unwrap();
        assert_eq!(got, "[aXdYf");
    }

    #[test]
    fn rejects_overlapping_edits() {
        let source = "abcdef";
        let edits = vec![SourceEdit::new(1..4, "X"), SourceEdit::new(3..5, "Y")];
        let err = apply_edits(source, &edits).unwrap_err();
        assert!(err.to_string().contains("Overlapping"), "{err}");
    }

    #[test]
    fn rejects_ranges_outside_source_and_mid_codepoint() {
        let source = "aábc";
        assert!(apply_edits(source, &[SourceEdit::new(0..99, "x")]).is_err());
        assert!(apply_edits(source, &[SourceEdit::new(2..3, "x")]).is_err());
    }

    #[test]
    fn preserves_crlf_and_reads_unicode_columns_by_byte() {
        let source = "let s = \"á\";\r\nfn x() {}\r\n";
        let line = source.lines().next().unwrap().trim_end_matches('\r');
        let start = line.find('"').unwrap() as u32;
        let got = extract_text_at_range(source, &range(0, start, start + 1)).unwrap();
        assert_eq!(got, "\"");
        let second_line = extract_text_at_range(source, &range(1, 0, 4)).unwrap();
        assert_eq!(second_line, "fn x");
    }

    #[test]
    fn rejects_mismatched_file_identity() {
        let source = "abc";
        let r = SourceRange::new(Location::new("a.rs", 0, 0), Location::new("b.rs", 0, 1));
        let err = byte_range(source, &r).unwrap_err();
        assert!(err.to_string().contains("differ"), "{err}");
    }
}
