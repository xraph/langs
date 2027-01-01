//! Line-offset indexing and UTF-16 position conversion helpers.

/// Zero-based UTF-16 LSP position.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct LspPosition {
    /// Zero-based line number.
    pub line: u32,
    /// Zero-based UTF-16 code unit column on `line`.
    pub character: u32,
}

/// Half-open UTF-16 LSP range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LspRange {
    /// Inclusive start position.
    pub start: LspPosition,
    /// Exclusive end position.
    pub end: LspPosition,
}

/// Precomputed line boundaries for converting between byte offsets, scalar spans, and UTF-16.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineIndex {
    line_starts: Vec<usize>,
    line_ends: Vec<usize>,
}

impl LineIndex {
    /// Builds a line index treating `\n`, `\r\n`, and lone `\r` each as one line break.
    #[must_use]
    pub fn new(text: &str) -> Self {
        let bytes = text.as_bytes();
        let mut line_starts = vec![0];
        let mut line_ends = Vec::new();
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'\r' => {
                    line_ends.push(i);
                    if bytes.get(i + 1) == Some(&b'\n') {
                        i += 2;
                    } else {
                        i += 1;
                    }
                    line_starts.push(i);
                }
                b'\n' => {
                    line_ends.push(i);
                    i += 1;
                    line_starts.push(i);
                }
                _ => {
                    i += 1;
                }
            }
        }
        line_ends.push(bytes.len());
        Self {
            line_starts,
            line_ends,
        }
    }

    /// Returns the total number of lines in the indexed text.
    #[must_use]
    pub fn line_count(&self) -> usize {
        self.line_starts.len()
    }

    /// Converts a byte offset into a zero-based UTF-16 [`LspPosition`].
    #[must_use]
    #[allow(
        clippy::cast_possible_truncation,
        reason = "document sizes are bounded far below u32::MAX"
    )]
    pub fn offset_to_position(&self, text: &str, byte_offset: usize) -> LspPosition {
        let off = text.floor_char_boundary(byte_offset);
        let line = match self.line_starts.binary_search(&off) {
            Ok(idx) => idx,
            Err(idx) => idx.saturating_sub(1),
        };
        let start = self.line_starts[line];
        let end = self.line_ends[line];
        let clamped = off.min(end);
        let utf16: usize = text[start..clamped].chars().map(char::len_utf16).sum();
        LspPosition {
            line: line as u32,
            character: utf16 as u32,
        }
    }

    /// Converts a zero-based UTF-16 [`LspPosition`] into a byte offset.
    ///
    /// Out-of-range lines clamp to the last line, out-of-range columns clamp before the line
    /// terminator, and positions inside a surrogate pair snap back to the scalar start.
    #[must_use]
    pub fn position_to_offset(&self, text: &str, pos: LspPosition) -> usize {
        let last = self.line_starts.len() - 1;
        let line = (pos.line as usize).min(last);
        let start = self.line_starts[line];
        let end = self.line_ends[line];
        let target = pos.character as usize;
        let mut col = 0usize;
        for (rel, ch) in text[start..end].char_indices() {
            let next = col + ch.len_utf16();
            if target < next {
                return start + rel;
            }
            col = next;
        }
        end
    }

    /// Maps a [`dtl_lang::Pos`] (byte offset or 1-based UTF-8 byte column) to UTF-16.
    #[must_use]
    pub fn dtl_pos_to_lsp(&self, text: &str, pos: dtl_lang::Pos) -> LspPosition {
        if pos.offset <= text.len() {
            return self.offset_to_position(text, pos.offset);
        }
        let last = self.line_starts.len() - 1;
        let line = (pos.line as usize).saturating_sub(1).min(last);
        let start = self.line_starts[line];
        let end = self.line_ends[line];
        let raw_off = start
            .saturating_add((pos.column as usize).saturating_sub(1))
            .min(end);
        let off = text.floor_char_boundary(raw_off);
        self.offset_to_position(text, off)
    }

    /// Maps a [`dtl_lang::Span`] to a half-open UTF-16 [`LspRange`].
    #[must_use]
    pub fn dtl_span_to_lsp(&self, text: &str, span: dtl_lang::Span) -> LspRange {
        let start = self.dtl_pos_to_lsp(text, span.start);
        let end = self.dtl_pos_to_lsp(text, span.end).max(start);
        LspRange { start, end }
    }

    /// Maps a [`dql_lang::Span`] (byte offset plus Unicode scalar length) to UTF-16.
    #[must_use]
    pub fn dql_span_to_lsp(&self, text: &str, span: dql_lang::Span) -> LspRange {
        let start_off = text.floor_char_boundary(span.offset);
        let end_off = text[start_off..]
            .chars()
            .take(span.length as usize)
            .fold(start_off, |acc, ch| acc + ch.len_utf8());
        LspRange {
            start: self.offset_to_position(text, start_off),
            end: self.offset_to_position(text, end_off),
        }
    }
}
