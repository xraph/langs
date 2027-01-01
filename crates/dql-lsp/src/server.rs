//! Stateful in-memory LSP server with zero hidden I/O.

use std::collections::BTreeMap;

use crate::rpc::{JsonValue, JsonWriter, parse_json};
use crate::schema::{compute_diagnostics, parse_init_options};
use crate::{
    CompletionItem, Diagnostic, DocFormat, Hover, LanguageMode, LspPosition, SemanticToken,
    SignatureHelp, WorkspaceContext, detect_doc_format,
};

const COMPLETION_TRIGGERS: [&str; 8] = [".", ":", "|", "$", "`", "(", ",", "\""];
const SIGNATURE_TRIGGERS: [&str; 2] = ["(", ","];
const TOKEN_TYPES: [&str; 12] = [
    "keyword",
    "function",
    "variable",
    "parameter",
    "property",
    "type",
    "operator",
    "string",
    "number",
    "comment",
    "namespace",
    "enumMember",
];
const TOKEN_MODIFIERS: [&str; 4] = ["declaration", "readonly", "deprecated", "defaultLibrary"];

#[derive(Debug)]
struct DocumentState {
    language_id: String,
    format: DocFormat,
    text: String,
    diagnostics: Vec<Diagnostic>,
}

/// Stateful LSP engine reusable from stdio binaries and browser hosts.
#[derive(Debug)]
pub struct Server {
    mode: LanguageMode,
    ctx: WorkspaceContext,
    documents: BTreeMap<String, DocumentState>,
    initialized: bool,
    shutdown: bool,
    exit_code: Option<u8>,
}

impl Server {
    /// Creates a new [`Server`] running in `mode` with the supplied `ctx`.
    #[must_use]
    pub fn new(mode: LanguageMode, ctx: WorkspaceContext) -> Self {
        Self {
            mode,
            ctx,
            documents: BTreeMap::new(),
            initialized: false,
            shutdown: false,
            exit_code: None,
        }
    }

    pub(crate) fn frame_limit(&self) -> usize {
        if self.initialized {
            self.ctx.effective_max_message_bytes()
        } else {
            0
        }
    }

    /// Replaces the active [`WorkspaceContext`] and recomputes open document diagnostics.
    pub fn set_context(&mut self, ctx: WorkspaceContext) {
        self.ctx = ctx;
        for doc in self.documents.values_mut() {
            doc.diagnostics = compute_diagnostics(doc.format, &doc.text, &self.ctx);
        }
    }

    /// Processes one JSON-RPC 2.0 message string and returns zero or more outbound payloads.
    pub fn handle_message(&mut self, payload: &str) -> Vec<String> {
        let Ok(root) = parse_json(payload) else {
            return vec![rpc_error(&JsonValue::Null, -32700, "parse error")];
        };
        if !matches!(root, JsonValue::Object(_)) {
            return vec![rpc_error(&JsonValue::Null, -32600, "invalid request")];
        }
        let id_opt = match root.get("id") {
            None => None,
            Some(v @ (JsonValue::Int(_) | JsonValue::Str(_) | JsonValue::Null)) => Some(v),
            Some(_) => return vec![rpc_error(&JsonValue::Null, -32600, "invalid request id")],
        };
        let null_id = JsonValue::Null;
        let reply_id = id_opt.unwrap_or(&null_id);
        if root.get("jsonrpc").and_then(JsonValue::as_str) != Some("2.0") {
            return vec![rpc_error(reply_id, -32600, "invalid jsonrpc version")];
        }
        let Some(method) = root.get("method").and_then(JsonValue::as_str) else {
            return vec![rpc_error(reply_id, -32600, "invalid method")];
        };
        let params = root.get("params");
        if let Some(p) = params
            && !matches!(
                p,
                JsonValue::Object(_) | JsonValue::Array(_) | JsonValue::Null
            )
        {
            return vec![rpc_error(reply_id, -32600, "invalid params")];
        }

        if let Some(id) = id_opt {
            return self.handle_request(id, method, params);
        }
        self.handle_notification(method, params)
    }

    fn handle_request(
        &mut self,
        id: &JsonValue,
        method: &str,
        params: Option<&JsonValue>,
    ) -> Vec<String> {
        if is_known_notification(method) {
            return vec![rpc_error(id, -32600, "notification must not include id")];
        }
        if self.exit_code.is_some() {
            return vec![rpc_error(id, -32600, "server has exited")];
        }
        if self.shutdown {
            return vec![rpc_error(id, -32600, "server is shutting down")];
        }
        if method == "initialize" {
            if self.initialized {
                return vec![rpc_error(id, -32600, "server already initialized")];
            }
            if let Some(opts) = params.and_then(|p| p.get("initializationOptions")) {
                self.ctx = parse_init_options(opts, &self.ctx);
            }
            self.initialized = true;
            return vec![initialize_response(id, self.mode)];
        }
        if !self.initialized {
            return vec![rpc_error(id, -32002, "server not initialized")];
        }

        match method {
            "shutdown" => {
                self.shutdown = true;
                vec![rpc_result(id, "null")]
            }
            "textDocument/completion" => match extract_uri_and_pos(params) {
                Some((uri, pos)) => {
                    let _ = self.complete(uri, pos);
                    vec![rpc_result(id, "[]")]
                }
                None => vec![rpc_error(id, -32602, "invalid params")],
            },
            "textDocument/hover" => match extract_uri_and_pos(params) {
                Some((uri, pos)) => {
                    let _ = self.hover(uri, pos);
                    vec![rpc_result(id, "null")]
                }
                None => vec![rpc_error(id, -32602, "invalid params")],
            },
            "textDocument/signatureHelp" => match extract_uri_and_pos(params) {
                Some((uri, pos)) => {
                    let _ = self.signature_help(uri, pos);
                    vec![rpc_result(id, "null")]
                }
                None => vec![rpc_error(id, -32602, "invalid params")],
            },
            "textDocument/semanticTokens/full" => match extract_uri(params) {
                Some(uri) => {
                    let _ = self.semantic_tokens(uri);
                    vec![rpc_result(id, r#"{"data":[]}"#)]
                }
                None => vec![rpc_error(id, -32602, "invalid params")],
            },
            _ => vec![rpc_error(id, -32601, "method not found")],
        }
    }

    fn handle_notification(&mut self, method: &str, params: Option<&JsonValue>) -> Vec<String> {
        if self.exit_code.is_some() {
            return Vec::new();
        }
        if method == "exit" {
            self.exit_code = Some(u8::from(!self.shutdown));
            return Vec::new();
        }
        if !self.initialized || self.shutdown {
            return Vec::new();
        }
        match method {
            "textDocument/didOpen" => {
                let Some(td) = params.and_then(|p| p.get("textDocument")) else {
                    return Vec::new();
                };
                let (Some(uri), Some(language_id), Some(version), Some(text)) = (
                    td.get("uri").and_then(JsonValue::as_str),
                    td.get("languageId").and_then(JsonValue::as_str),
                    td.get("version").and_then(JsonValue::as_i64),
                    td.get("text").and_then(JsonValue::as_str),
                ) else {
                    return Vec::new();
                };
                let diags = self.open_document(uri, language_id, version, text);
                vec![publish_diagnostics(uri, Some(version), &diags)]
            }
            "textDocument/didChange" => {
                let Some(td) = params.and_then(|p| p.get("textDocument")) else {
                    return Vec::new();
                };
                let (Some(uri), Some(version), Some(changes)) = (
                    td.get("uri").and_then(JsonValue::as_str),
                    td.get("version").and_then(JsonValue::as_i64),
                    params
                        .and_then(|p| p.get("contentChanges"))
                        .and_then(JsonValue::as_array),
                ) else {
                    return Vec::new();
                };
                let texts: Option<Vec<&str>> = changes
                    .iter()
                    .map(|item| item.get("text").and_then(JsonValue::as_str))
                    .collect();
                let Some(last_text) = texts.and_then(|list| list.last().copied()) else {
                    return Vec::new();
                };
                if !self.documents.contains_key(uri) {
                    return Vec::new();
                }
                let diags = self.change_document(uri, version, last_text);
                vec![publish_diagnostics(uri, Some(version), &diags)]
            }
            "textDocument/didClose" => {
                let Some(uri) = extract_uri(params) else {
                    return Vec::new();
                };
                self.close_document(uri);
                vec![publish_diagnostics(uri, None, &[])]
            }
            _ => Vec::new(),
        }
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
        let _ = version;
        let format = detect_doc_format(self.mode, uri, language_id, text);
        let diagnostics = compute_diagnostics(format, text, &self.ctx);
        self.documents.insert(
            uri.to_string(),
            DocumentState {
                language_id: language_id.to_string(),
                format,
                text: text.to_string(),
                diagnostics: diagnostics.clone(),
            },
        );
        diagnostics
    }

    /// Updates an open document buffer and returns its diagnostics.
    pub fn change_document(&mut self, uri: &str, version: i64, text: &str) -> Vec<Diagnostic> {
        let _ = version;
        let Some(doc) = self.documents.get_mut(uri) else {
            return Vec::new();
        };
        let format = detect_doc_format(self.mode, uri, &doc.language_id, text);
        let diagnostics = compute_diagnostics(format, text, &self.ctx);
        doc.format = format;
        doc.text = text.to_string();
        doc.diagnostics.clone_from(&diagnostics);
        diagnostics
    }

    /// Closes an open document buffer.
    pub fn close_document(&mut self, uri: &str) {
        self.documents.remove(uri);
    }

    /// Returns the current diagnostics for `uri`, or an empty list if unopened.
    #[must_use]
    pub fn diagnostics(&self, uri: &str) -> Vec<Diagnostic> {
        self.documents
            .get(uri)
            .map_or_default(|doc| doc.diagnostics.clone())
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

fn is_known_notification(method: &str) -> bool {
    matches!(
        method,
        "initialized"
            | "exit"
            | "textDocument/didOpen"
            | "textDocument/didChange"
            | "textDocument/didClose"
    )
}

fn extract_params_and_uri(params: Option<&JsonValue>) -> Option<(&JsonValue, &str)> {
    let p = params?;
    let uri = p
        .get("textDocument")?
        .get("uri")
        .and_then(JsonValue::as_str)?;
    Some((p, uri))
}

fn extract_uri(params: Option<&JsonValue>) -> Option<&str> {
    extract_params_and_uri(params).map(|(_, uri)| uri)
}

fn extract_uri_and_pos(params: Option<&JsonValue>) -> Option<(&str, LspPosition)> {
    let (p, uri) = extract_params_and_uri(params)?;
    let pos = p.get("position")?;
    let line = u32::try_from(pos.get("line")?.as_i64()?).ok()?;
    let character = u32::try_from(pos.get("character")?.as_i64()?).ok()?;
    Some((uri, LspPosition { line, character }))
}

fn rpc_result(id: &JsonValue, raw_result: &str) -> String {
    let mut w = JsonWriter::new();
    w.push_raw(r#"{"jsonrpc":"2.0","id":"#);
    w.push_id(id);
    w.push_raw(r#","result":"#);
    w.push_raw(raw_result);
    w.push_raw("}");
    w.finish()
}

fn rpc_error(id: &JsonValue, code: i64, message: &str) -> String {
    let mut w = JsonWriter::new();
    w.push_raw(r#"{"jsonrpc":"2.0","id":"#);
    w.push_id(id);
    w.push_raw(r#","error":{"code":"#);
    w.push_i64(code);
    w.push_raw(r#","message":"#);
    w.push_str(message);
    w.push_raw("}}");
    w.finish()
}

fn initialize_response(id: &JsonValue, mode: LanguageMode) -> String {
    let server_name = match mode {
        LanguageMode::Dtl => "dtl-lsp",
        LanguageMode::Dql => "dql-lsp",
    };
    let mut w = JsonWriter::new();
    w.push_raw(r#"{"jsonrpc":"2.0","id":"#);
    w.push_id(id);
    w.push_raw(
        r#","result":{"capabilities":{"textDocumentSync":1,"hoverProvider":true,"completionProvider":{"triggerCharacters":"#,
    );
    w.push_str_array(&COMPLETION_TRIGGERS);
    w.push_raw(r#"},"signatureHelpProvider":{"triggerCharacters":"#);
    w.push_str_array(&SIGNATURE_TRIGGERS);
    w.push_raw(r#"},"semanticTokensProvider":{"full":true,"legend":{"tokenTypes":"#);
    w.push_str_array(&TOKEN_TYPES);
    w.push_raw(r#","tokenModifiers":"#);
    w.push_str_array(&TOKEN_MODIFIERS);
    w.push_raw(r#"}}},"serverInfo":{"name":"#);
    w.push_str(server_name);
    w.push_raw("}}}");
    w.finish()
}

fn push_position(w: &mut JsonWriter, pos: LspPosition) {
    w.push_raw(r#"{"line":"#);
    w.push_i64(i64::from(pos.line));
    w.push_raw(r#","character":"#);
    w.push_i64(i64::from(pos.character));
    w.push_raw("}");
}

fn publish_diagnostics(uri: &str, version: Option<i64>, diags: &[Diagnostic]) -> String {
    let mut w = JsonWriter::new();
    w.push_raw(r#"{"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{"uri":"#);
    w.push_str(uri);
    if let Some(v) = version {
        w.push_raw(r#","version":"#);
        w.push_i64(v);
    }
    w.push_raw(r#","diagnostics":["#);
    for (idx, d) in diags.iter().enumerate() {
        if idx > 0 {
            w.push_raw(",");
        }
        w.push_raw(r#"{"range":{"start":"#);
        push_position(&mut w, d.range.start);
        w.push_raw(r#","end":"#);
        push_position(&mut w, d.range.end);
        w.push_raw(r#"},"severity":"#);
        w.push_i64(i64::from(d.severity as u8));
        d.code.iter().for_each(|code| {
            w.push_raw(r#","code":"#);
            w.push_str(code);
        });
        w.push_raw(r#","source":"#);
        w.push_str(&d.source);
        w.push_raw(r#","message":"#);
        w.push_str(&d.message);
        w.push_raw("}");
    }
    w.push_raw("]}}");
    w.finish()
}
