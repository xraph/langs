//! Editor support for DTL and DQL.

mod pos;
mod rpc;
mod schema;
mod server;

pub use pos::{LineIndex, LspPosition, LspRange};
pub use rpc::{
    DEFAULT_MAX_MESSAGE_BYTES, MAX_HEADER_LINE_BYTES, MAX_HEADERS, RpcError, RpcErrorKind,
    read_frame, run_stdio, write_frame,
};
pub use schema::{TableSpec, WorkspaceContext, detect_doc_format};
pub use server::Server;

/// Which language server mode a [`Server`] runs in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LanguageMode {
    /// Standalone DTL expression and file mode (`dtl-lsp`).
    Dtl,
    /// DQL text, JSON, and YAML mode (`dql-lsp`).
    Dql,
}

/// Detected document format for one open URI.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DocFormat {
    /// Standalone DTL expression.
    DtlExpr,
    /// Multi-function DTL file.
    DtlFile,
    /// DQL text document.
    DqlText,
    /// DQL JSON document.
    DqlJson,
    /// DQL YAML document.
    DqlYaml,
}

/// LSP 3.17 diagnostic severity (`Error = 1` .. `Hint = 4`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DiagnosticSeverity {
    /// Error severity (1).
    Error = 1,
    /// Warning severity (2).
    Warning = 2,
    /// Information severity (3).
    Information = 3,
    /// Hint severity (4).
    Hint = 4,
}

/// LSP diagnostic published for one open URI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    /// Half-open UTF-16 range of the diagnostic.
    pub range: LspRange,
    /// Diagnostic severity level.
    pub severity: DiagnosticSeverity,
    /// Optional machine-readable error or warning code.
    pub code: Option<String>,
    /// Source identifier (`"dtl"` or `"dql"`).
    pub source: String,
    /// Human-readable diagnostic message.
    pub message: String,
}

/// LSP 3.17 completion item kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CompletionItemKind {
    /// Language keyword.
    Keyword,
    /// Callable function.
    Function,
    /// Variable in scope.
    Variable,
    /// Record or table field.
    Field,
    /// Constant value.
    Constant,
    /// Module or namespace.
    Module,
    /// Object property.
    Property,
    /// Enum member value.
    EnumMember,
    /// Snippet template.
    Snippet,
    /// Operator token.
    Operator,
}

/// One completion candidate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletionItem {
    /// Display label inserted by default.
    pub label: String,
    /// Completion item category.
    pub kind: CompletionItemKind,
    /// Optional short type or alias detail.
    pub detail: Option<String>,
    /// Optional documentation string.
    pub documentation: Option<String>,
    /// Whether the item is deprecated.
    pub deprecated: bool,
    /// Optional alternate text inserted when accepted.
    pub insert_text: Option<String>,
}

/// Plain-text or Markdown hover result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hover {
    /// Hover contents rendered as Markdown.
    pub contents: String,
    /// Optional highlighted UTF-16 range.
    pub range: Option<LspRange>,
}

/// One parameter entry inside [`SignatureInformation`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParameterInformation {
    /// Parameter label shown in the signature.
    pub label: String,
    /// Optional parameter documentation.
    pub documentation: Option<String>,
}

/// One callable signature shown in [`SignatureHelp`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignatureInformation {
    /// Full signature label.
    pub label: String,
    /// Optional signature documentation.
    pub documentation: Option<String>,
    /// Ordered parameter descriptions.
    pub parameters: Vec<ParameterInformation>,
}

/// Active signature and parameter index for a call at the cursor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignatureHelp {
    /// Candidate signatures.
    pub signatures: Vec<SignatureInformation>,
    /// Zero-based active signature index.
    pub active_signature: u32,
    /// Zero-based active parameter index.
    pub active_parameter: u32,
}

/// Delta-encoded LSP 3.17 semantic token (always single-line).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SemanticToken {
    /// Line delta from the previous token.
    pub delta_line: u32,
    /// Start character delta in UTF-16 units.
    pub delta_start: u32,
    /// Token length in UTF-16 units.
    pub length: u32,
    /// Index into the semantic token types legend.
    pub token_type: u32,
    /// Bitmask into the semantic token modifiers legend.
    pub token_modifiers: u32,
}
