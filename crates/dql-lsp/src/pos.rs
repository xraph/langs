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
        let _ = text;
        Self {
            line_starts: vec![0],
            line_ends: vec![0],
        }
    }

    /// Returns the total number of lines in the indexed text.
    #[must_use]
    pub fn line_count(&self) -> usize {
        self.line_starts.len()
    }

    /// Converts a byte offset into a zero-based UTF-16 [`LspPosition`].
    #[must_use]
    pub fn offset_to_position(&self, text: &str, byte_offset: usize) -> LspPosition {
        let _ = (self.line_ends.len(), text, byte_offset);
        LspPosition {
            line: 0,
            character: 0,
        }
    }

    /// Converts a zero-based UTF-16 [`LspPosition`] into a byte offset.
    ///
    /// Out-of-range lines clamp to the last line, out-of-range columns clamp before the line
    /// terminator, and positions inside a surrogate pair snap back to the scalar start.
    #[must_use]
    pub fn position_to_offset(&self, text: &str, pos: LspPosition) -> usize {
        let _ = (self, text, pos);
        0
    }

    /// Maps a [`dtl_lang::Pos`] (byte offset or 1-based UTF-8 byte column) to UTF-16.
    #[must_use]
    pub fn dtl_pos_to_lsp(&self, text: &str, pos: dtl_lang::Pos) -> LspPosition {
        let _ = (self, text, pos);
        LspPosition {
            line: 0,
            character: 0,
        }
    }

    /// Maps a [`dtl_lang::Span`] to a half-open UTF-16 [`LspRange`].
    #[must_use]
    pub fn dtl_span_to_lsp(&self, text: &str, span: dtl_lang::Span) -> LspRange {
        let _ = (self, text, span);
        LspRange {
            start: LspPosition {
                line: 0,
                character: 0,
            },
            end: LspPosition {
                line: 0,
                character: 0,
            },
        }
    }

    /// Maps a [`dql_lang::Span`] (byte offset plus Unicode scalar length) to UTF-16.
    #[must_use]
    pub fn dql_span_to_lsp(&self, text: &str, span: dql_lang::Span) -> LspRange {
        let _ = (self, text, span);
        LspRange {
            start: LspPosition {
                line: 0,
                character: 0,
            },
            end: LspPosition {
                line: 0,
                character: 0,
            },
        }
    }
}
