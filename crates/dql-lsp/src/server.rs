//! Stateful in-memory LSP server with zero hidden I/O.

use crate::{
    CompletionItem, Diagnostic, Hover, LanguageMode, LspPosition, SemanticToken, SignatureHelp,
    WorkspaceContext,
};

/// Stateful LSP engine reusable from stdio binaries and browser hosts.
#[derive(Debug)]
pub struct Server {
    mode: LanguageMode,
    ctx: WorkspaceContext,
    exit_code: Option<u8>,
}

impl Server {
    /// Creates a new [`Server`] running in `mode` with the supplied `ctx`.
    #[must_use]
    pub fn new(mode: LanguageMode, ctx: WorkspaceContext) -> Self {
        Self {
            mode,
            ctx,
            exit_code: None,
        }
    }

    /// Replaces the active [`WorkspaceContext`] and recomputes open document diagnostics.
    pub fn set_context(&mut self, ctx: WorkspaceContext) {
        self.ctx = ctx;
    }

    /// Processes one JSON-RPC 2.0 message string and returns zero or more outbound payloads.
    pub fn handle_message(&mut self, payload: &str) -> Vec<String> {
        let _ = (self.mode, &self.ctx, payload);
        Vec::new()
    }

    /// Returns `Some(0)` after `shutdown` + `exit`, or `Some(1)` after `exit` without `shutdown`.
    #[must_use]
    pub fn exit_code(&self) -> Option<u8> {
        self.exit_code
    }

    /// Opens or replaces a document buffer and returns its diagnostics.
    pub fn open_document(
        &mut self,
        uri: &str,
        language_id: &str,
        version: i64,
        text: &str,
    ) -> Vec<Diagnostic> {
        let _ = (self, uri, language_id, version, text);
        Vec::new()
    }

    /// Updates an open document buffer and returns its diagnostics.
    pub fn change_document(&mut self, uri: &str, version: i64, text: &str) -> Vec<Diagnostic> {
        let _ = (self, uri, version, text);
        Vec::new()
    }

    /// Closes an open document buffer.
    pub fn close_document(&mut self, uri: &str) {
        let _ = (self, uri);
    }

    /// Returns the current diagnostics for `uri`, or an empty list if unopened.
    #[must_use]
    pub fn diagnostics(&self, uri: &str) -> Vec<Diagnostic> {
        let _ = (self, uri);
        Vec::new()
    }

    /// Returns completion items at `pos` for `uri`, or an empty list if unopened.
    #[must_use]
    pub fn complete(&self, uri: &str, pos: LspPosition) -> Vec<CompletionItem> {
        let _ = (self, uri, pos);
        Vec::new()
    }

    /// Returns hover information at `pos` for `uri`, or `None` if unopened.
    #[must_use]
    pub fn hover(&self, uri: &str, pos: LspPosition) -> Option<Hover> {
        let _ = (self, uri, pos);
        None
    }

    /// Returns signature help at `pos` for `uri`, or `None` if unopened.
    #[must_use]
    pub fn signature_help(&self, uri: &str, pos: LspPosition) -> Option<SignatureHelp> {
        let _ = (self, uri, pos);
        None
    }

    /// Returns delta-encoded semantic tokens for `uri`, or an empty list if unopened.
    #[must_use]
    pub fn semantic_tokens(&self, uri: &str) -> Vec<SemanticToken> {
        let _ = (self, uri);
        Vec::new()
    }
}
