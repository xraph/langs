//! Optional workspace schema context, format detection, and baseline diagnostics.

use crate::{DocFormat, LanguageMode};

/// Optional table metadata for schema-aware DQL completion and warnings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TableSpec {
    /// Table name.
    pub name: String,
    /// Table columns (nullability uses `DtlType::Nullable`).
    pub columns: Vec<dtl_lang::ColumnSpec>,
    /// Outgoing link names defined on this table.
    pub links: Vec<String>,
}

/// Optional caller-supplied context with zero Lotaki dependency.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkspaceContext {
    /// Table metadata for schema-aware DQL diagnostics and intelligence.
    pub tables: Vec<TableSpec>,
    /// Column specifications for schema-mode DTL checking.
    pub dtl_columns: Vec<dtl_lang::ColumnSpec>,
    /// Optional use site enabling `dtl_lang::check_with_schema`.
    pub dtl_use_site: Option<dtl_lang::UseSite>,
    /// Host-registered functions available to DTL checking.
    pub host_functions: Vec<dtl_lang::HostFunctionSpec>,
    /// Enables Lotaki's empty-list total rule during DTL checking.
    pub empty_totals_null: bool,
    /// Scrubs raw lexemes, characters, and names from diagnostics when `true`.
    pub redact_values: bool,
    /// Maximum LSP message payload size in bytes; defaults to 4 MiB when `0`.
    pub max_message_bytes: usize,
    /// Optional DTL parse limits override; defaults to `ParseLimits::LOTAKI`.
    pub parse_limits: Option<dtl_lang::ParseLimits>,
    /// Optional DQL text limits override; defaults to `TextLimits::LOTAKI`.
    pub text_limits: Option<dql_lang::TextLimits>,
    /// Optional DQL document limits override; defaults to `DocLimits::LOTAKI`.
    pub doc_limits: Option<dql_lang::DocLimits>,
    /// Optional DQL plan limits override; defaults to `PlanLimits::LOTAKI`.
    pub plan_limits: Option<dql_lang::PlanLimits>,
}

impl WorkspaceContext {
    /// Returns `max_message_bytes`, or [`crate::DEFAULT_MAX_MESSAGE_BYTES`] when `0`.
    #[must_use]
    pub const fn effective_max_message_bytes(&self) -> usize {
        if self.max_message_bytes == 0 {
            crate::DEFAULT_MAX_MESSAGE_BYTES
        } else {
            self.max_message_bytes
        }
    }

    /// Returns `parse_limits`, or [`dtl_lang::ParseLimits::LOTAKI`] when `None`.
    #[must_use]
    pub const fn effective_parse_limits(&self) -> dtl_lang::ParseLimits {
        match self.parse_limits {
            Some(limits) => limits,
            None => dtl_lang::ParseLimits::LOTAKI,
        }
    }

    /// Returns `text_limits`, or [`dql_lang::TextLimits::LOTAKI`] when `None`.
    #[must_use]
    pub const fn effective_text_limits(&self) -> dql_lang::TextLimits {
        match self.text_limits {
            Some(limits) => limits,
            None => dql_lang::TextLimits::LOTAKI,
        }
    }

    /// Returns `doc_limits`, or [`dql_lang::DocLimits::LOTAKI`] when `None`.
    #[must_use]
    pub const fn effective_doc_limits(&self) -> dql_lang::DocLimits {
        match self.doc_limits {
            Some(limits) => limits,
            None => dql_lang::DocLimits::LOTAKI,
        }
    }

    /// Returns `plan_limits`, or [`dql_lang::PlanLimits::LOTAKI`] when `None`.
    #[must_use]
    pub const fn effective_plan_limits(&self) -> dql_lang::PlanLimits {
        match self.plan_limits {
            Some(limits) => limits,
            None => dql_lang::PlanLimits::LOTAKI,
        }
    }
}

/// Detects the document format from `mode`, `uri`, `language_id`, and `text`.
#[must_use]
pub fn detect_doc_format(
    mode: LanguageMode,
    uri: &str,
    language_id: &str,
    text: &str,
) -> DocFormat {
    let _ = (uri, language_id, text);
    match mode {
        LanguageMode::Dtl => DocFormat::DtlExpr,
        LanguageMode::Dql => DocFormat::DqlText,
    }
}
