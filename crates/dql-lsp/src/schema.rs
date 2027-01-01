//! Optional workspace schema context, format detection, and baseline diagnostics.

use std::collections::BTreeMap;

use dtl_lang::{
    CheckError, CheckOptions, CheckStage, ColumnSpec, DtlType, Hint, HostFunctionSpec, ParseError,
    ParseErrorKind, Stability, UseSite,
};

use crate::rpc::JsonValue;
use crate::{
    Diagnostic, DiagnosticSeverity, DocFormat, LanguageMode, LineIndex, LspPosition, LspRange,
};

const MAX_TYPE_DEPTH: usize = 256;

/// Optional table metadata for schema-aware DQL completion and warnings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TableSpec {
    /// Table name.
    pub name: String,
    /// Table columns (nullability uses `DtlType::Nullable`).
    pub columns: Vec<ColumnSpec>,
    /// Outgoing link names defined on this table.
    pub links: Vec<String>,
}

/// Optional caller-supplied context with zero Lotaki dependency.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkspaceContext {
    /// Table metadata for schema-aware DQL diagnostics and intelligence.
    pub tables: Vec<TableSpec>,
    /// Column specifications for schema-mode DTL checking.
    pub dtl_columns: Vec<ColumnSpec>,
    /// Optional use site enabling `dtl_lang::check_with_schema`.
    pub dtl_use_site: Option<UseSite>,
    /// Host-registered functions available to DTL checking.
    pub host_functions: Vec<HostFunctionSpec>,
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
    match mode {
        LanguageMode::Dtl => detect_dtl_format(language_id, text),
        LanguageMode::Dql => detect_dql_format(uri, language_id),
    }
}

fn detect_dtl_format(language_id: &str, text: &str) -> DocFormat {
    if language_id == "dtl-file" {
        return DocFormat::DtlFile;
    }
    let Some(first_word) = first_dtl_ident(text) else {
        return DocFormat::DtlExpr;
    };
    if first_word == "type" || first_word == "fn" {
        DocFormat::DtlFile
    } else {
        DocFormat::DtlExpr
    }
}

fn first_dtl_ident(text: &str) -> Option<&str> {
    let mut i = 0usize;
    let bytes = text.as_bytes();
    while i < bytes.len() {
        let rest = &text[i..];
        let ch = rest.chars().next()?;
        if ch.is_whitespace() {
            i += ch.len_utf8();
        } else if bytes.get(i..i + 2) == Some(b"--") {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if bytes.get(i..i + 2) == Some(b"{-") {
            i += 2;
            let mut depth = 1usize;
            while depth > 0 {
                let pair = bytes.get(i..i + 2)?;
                if pair == b"{-" {
                    depth += 1;
                    i += 2;
                } else if pair == b"-}" {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
        } else if ch.is_ascii_alphabetic() || ch == '_' {
            let start = i;
            i += 1;
            while let Some(&b) = bytes.get(i) {
                if b.is_ascii_alphanumeric() || b == b'_' {
                    i += 1;
                } else {
                    break;
                }
            }
            return Some(&text[start..i]);
        } else {
            return None;
        }
    }
    None
}

fn detect_dql_format(uri: &str, language_id: &str) -> DocFormat {
    match language_id.to_ascii_lowercase().as_str() {
        "json" | "dql-json" => return DocFormat::DqlJson,
        "yaml" | "yml" | "dql-yaml" => return DocFormat::DqlYaml,
        "dql" | "dql-text" => return DocFormat::DqlText,
        _ => {}
    }
    let path = uri.find(['?', '#']).map_or(uri, |idx| &uri[..idx]);
    let segment = path.rsplit('/').next().unwrap_or(path);
    let Some((_, ext)) = segment.rsplit_once('.') else {
        return DocFormat::DqlText;
    };
    if ext.eq_ignore_ascii_case("json") {
        DocFormat::DqlJson
    } else if ext.eq_ignore_ascii_case("yaml") || ext.eq_ignore_ascii_case("yml") {
        DocFormat::DqlYaml
    } else {
        DocFormat::DqlText
    }
}

pub(crate) fn parse_init_options(val: &JsonValue, base: &WorkspaceContext) -> WorkspaceContext {
    let mut ctx = base.clone();
    if let Some(items) = val.get("tables").and_then(JsonValue::as_array) {
        ctx.tables = items.iter().filter_map(parse_table_spec).collect();
    }
    if let Some(items) = val.get("dtlColumns").and_then(JsonValue::as_array) {
        ctx.dtl_columns = items.iter().filter_map(parse_column_spec).collect();
    }
    if let Some(site) = val.get("dtlUseSite").and_then(parse_use_site) {
        ctx.dtl_use_site = Some(site);
    }
    if let Some(items) = val.get("hostFunctions").and_then(JsonValue::as_array) {
        ctx.host_functions = items.iter().filter_map(parse_host_function).collect();
    }
    if let Some(b) = val.get("emptyTotalsNull").and_then(JsonValue::as_bool) {
        ctx.empty_totals_null = b;
    }
    if let Some(b) = val.get("redactValues").and_then(JsonValue::as_bool) {
        ctx.redact_values = b;
    }
    if let Some(n) = val.get("maxMessageBytes").and_then(as_usize) {
        ctx.max_message_bytes = n;
    }
    if let Some(limits) = val.get("parseLimits").and_then(parse_dtl_limits) {
        ctx.parse_limits = Some(limits);
    }
    if let Some(limits) = val.get("textLimits").and_then(parse_text_limits) {
        ctx.text_limits = Some(limits);
    }
    if let Some(limits) = val.get("docLimits").and_then(parse_doc_limits) {
        ctx.doc_limits = Some(limits);
    }
    if let Some(limits) = val.get("planLimits").and_then(parse_plan_limits) {
        ctx.plan_limits = Some(limits);
    }
    ctx
}

fn as_usize(val: &JsonValue) -> Option<usize> {
    let n = val.as_i64()?;
    usize::try_from(n).ok()
}

fn parse_table_spec(val: &JsonValue) -> Option<TableSpec> {
    let name = val.get("name")?.as_str()?.to_string();
    let columns = val
        .get("columns")
        .and_then(JsonValue::as_array)
        .map_or_default(|items| items.iter().filter_map(parse_column_spec).collect());
    let links = val
        .get("links")
        .and_then(JsonValue::as_array)
        .map_or_default(|items| {
            items
                .iter()
                .filter_map(JsonValue::as_str)
                .map(str::to_string)
                .collect()
        });
    Some(TableSpec {
        name,
        columns,
        links,
    })
}

fn parse_column_spec(val: &JsonValue) -> Option<ColumnSpec> {
    let name = val.get("name")?.as_str()?.to_string();
    let ty = parse_dtl_type(val.get("type")?)?;
    Some(ColumnSpec { name, ty })
}

enum TypeFrame<'a> {
    Array,
    Nullable,
    Record {
        raw: &'a [JsonValue],
        next_idx: usize,
        built: Vec<(String, bool, DtlType)>,
        field_name: String,
        field_opt: bool,
    },
}

fn parse_record_field_head(val: &JsonValue) -> Option<(String, bool, &JsonValue)> {
    let name = val.get("name")?.as_str()?.to_string();
    let opt = val
        .get("optional")
        .and_then(JsonValue::as_bool)
        .unwrap_or(false);
    let ty = val.get("type")?;
    Some((name, opt, ty))
}

fn parse_dtl_type(root: &JsonValue) -> Option<DtlType> {
    let mut stack = Vec::new();
    let mut cur = root;
    'parse: loop {
        if stack.len() >= MAX_TYPE_DEPTH {
            return None;
        }
        let mut built_ty = if let Some(name) = cur.as_str() {
            match name {
                "any" => DtlType::Any,
                "null" => DtlType::Null,
                "bool" => DtlType::Bool,
                "int" => DtlType::Int,
                "float" => DtlType::Float,
                "decimal" => DtlType::Decimal,
                "string" => DtlType::String,
                "date" => DtlType::Date,
                "timestamp" => DtlType::Timestamp,
                "uuid" => DtlType::Uuid,
                "bytes" => DtlType::Bytes,
                "object" => DtlType::Object,
                "json" => DtlType::Json,
                "function" => DtlType::Function,
                _ => return None,
            }
        } else if let Some(inner) = cur.get("array") {
            stack.push(TypeFrame::Array);
            cur = inner;
            continue;
        } else if let Some(inner) = cur.get("nullable") {
            stack.push(TypeFrame::Nullable);
            cur = inner;
            continue;
        } else {
            let raw = cur.get("record").and_then(JsonValue::as_array)?;
            if let Some(first) = raw.first() {
                let (field_name, field_opt, ty) = parse_record_field_head(first)?;
                stack.push(TypeFrame::Record {
                    raw,
                    next_idx: 1,
                    built: Vec::with_capacity(raw.len()),
                    field_name,
                    field_opt,
                });
                cur = ty;
                continue;
            }
            DtlType::Record(Vec::new())
        };

        while let Some(frame) = stack.pop() {
            match frame {
                TypeFrame::Array => built_ty = DtlType::Array(Box::new(built_ty)),
                TypeFrame::Nullable => built_ty = DtlType::Nullable(Box::new(built_ty)),
                TypeFrame::Record {
                    raw,
                    next_idx,
                    mut built,
                    field_name,
                    field_opt,
                } => {
                    built.push((field_name, field_opt, built_ty));
                    if let Some(next_raw) = raw.get(next_idx) {
                        let (next_name, next_opt, next_ty) = parse_record_field_head(next_raw)?;
                        stack.push(TypeFrame::Record {
                            raw,
                            next_idx: next_idx + 1,
                            built,
                            field_name: next_name,
                            field_opt: next_opt,
                        });
                        cur = next_ty;
                        continue 'parse;
                    }
                    built_ty = DtlType::Record(built);
                }
            }
        }
        return Some(built_ty);
    }
}

fn parse_use_site(val: &JsonValue) -> Option<UseSite> {
    if let Some(name) = val.as_str() {
        return match name {
            "filter" => Some(UseSite::Filter),
            "computedColumn" => Some(UseSite::ComputedColumn),
            "storedColumn" => Some(UseSite::StoredColumn),
            "check" => Some(UseSite::Check),
            "bound" => Some(UseSite::Bound),
            "index" => Some(UseSite::Index),
            "accessRule" => Some(UseSite::AccessRule),
            "backgroundJob" => Some(UseSite::BackgroundJob),
            _ => None,
        };
    }
    let saved = val.get("savedFunction")?;
    let outside_service = saved
        .get("outsideService")
        .and_then(JsonValue::as_bool)
        .unwrap_or(false);
    Some(UseSite::SavedFunction { outside_service })
}

fn parse_host_function(val: &JsonValue) -> Option<HostFunctionSpec> {
    let name = val.get("name")?.as_str()?.to_string();
    let stability = match val.get("stability")?.as_str()? {
        "stable" => Stability::Stable,
        "clock" => Stability::Clock,
        "random" => Stability::Random,
        _ => return None,
    };
    let min_args = as_usize(val.get("minArgs")?)?;
    let max_args = match val.get("maxArgs") {
        None | Some(JsonValue::Null) => None,
        Some(other) => Some(as_usize(other)?),
    };
    let takes = val
        .get("takes")?
        .as_array()?
        .iter()
        .map(parse_dtl_type)
        .collect::<Option<Vec<_>>>()?;
    let returns = parse_dtl_type(val.get("returns")?)?;
    let outside_service = val
        .get("outsideService")
        .and_then(JsonValue::as_bool)
        .unwrap_or(false);
    Some(HostFunctionSpec {
        name,
        min_args,
        max_args,
        takes,
        returns,
        stability,
        outside_service,
    })
}

fn parse_dtl_limits(val: &JsonValue) -> Option<dtl_lang::ParseLimits> {
    Some(dtl_lang::ParseLimits {
        max_bytes: as_usize(val.get("maxBytes")?)?,
        max_depth: as_usize(val.get("maxDepth")?)?,
        max_text_depth: as_usize(val.get("maxTextDepth")?)?,
    })
}

fn parse_text_limits(val: &JsonValue) -> Option<dql_lang::TextLimits> {
    Some(dql_lang::TextLimits {
        max_bytes: as_usize(val.get("maxBytes")?)?,
        max_pipe_depth: as_usize(val.get("maxPipeDepth")?)?,
        max_condition_depth: as_usize(val.get("maxConditionDepth")?)?,
    })
}

fn parse_doc_limits(val: &JsonValue) -> Option<dql_lang::DocLimits> {
    Some(dql_lang::DocLimits {
        max_bytes: as_usize(val.get("maxBytes")?)?,
        max_yaml_expanded_bytes: as_usize(val.get("maxYamlExpandedBytes")?)?,
        max_doc_depth: as_usize(val.get("maxDocDepth")?)?,
    })
}

fn parse_plan_limits(val: &JsonValue) -> Option<dql_lang::PlanLimits> {
    Some(dql_lang::PlanLimits {
        max_steps: as_usize(val.get("maxSteps")?)?,
        max_pipe_depth: as_usize(val.get("maxPipeDepth")?)?,
        max_condition_depth: as_usize(val.get("maxConditionDepth")?)?,
    })
}

pub(crate) fn compute_diagnostics(
    format: DocFormat,
    text: &str,
    ctx: &WorkspaceContext,
) -> Vec<Diagnostic> {
    let idx = LineIndex::new(text);
    match format {
        DocFormat::DtlExpr => compute_dtl_expr_diagnostics(&idx, text, ctx),
        DocFormat::DtlFile => compute_dtl_file_diagnostics(&idx, text, ctx),
        DocFormat::DqlText => compute_dql_diagnostics(DqlFormat::Text, &idx, text, ctx),
        DocFormat::DqlJson => compute_dql_diagnostics(DqlFormat::Json, &idx, text, ctx),
        DocFormat::DqlYaml => compute_dql_diagnostics(DqlFormat::Yaml, &idx, text, ctx),
    }
}

#[derive(Clone, Copy)]
enum DqlFormat {
    Text,
    Json,
    Yaml,
}

fn dtl_check_options(ctx: &WorkspaceContext) -> CheckOptions {
    CheckOptions {
        max_depth: ctx.effective_parse_limits().max_depth,
        empty_totals_null: ctx.empty_totals_null,
        host_functions: ctx.host_functions.clone(),
        helper_files: BTreeMap::new(),
    }
}

fn compute_dtl_expr_diagnostics(
    idx: &LineIndex,
    text: &str,
    ctx: &WorkspaceContext,
) -> Vec<Diagnostic> {
    let limits = ctx.effective_parse_limits();
    let expr = match dtl_lang::parse_expr(text, &limits) {
        Ok(expr) => expr,
        Err(err) => return vec![dtl_parse_diagnostic(idx, text, &err, ctx.redact_values)],
    };
    let opts = dtl_check_options(ctx);
    let checked = match ctx.dtl_use_site {
        Some(site) => dtl_lang::check_with_schema(&expr, &ctx.dtl_columns, site, &opts),
        None => dtl_lang::check_standalone(&expr, &opts),
    };
    match checked {
        Ok(_) => Vec::new(),
        Err(err) => vec![dtl_check_diagnostic(idx, text, &err, ctx.redact_values)],
    }
}

fn compute_dtl_file_diagnostics(
    idx: &LineIndex,
    text: &str,
    ctx: &WorkspaceContext,
) -> Vec<Diagnostic> {
    let limits = ctx.effective_parse_limits();
    let file = match dtl_lang::parse_file(text, &limits) {
        Ok(file) => file,
        Err(err) => return vec![dtl_parse_diagnostic(idx, text, &err, ctx.redact_values)],
    };
    let opts = dtl_check_options(ctx);
    match dtl_lang::check_file(&file, &opts) {
        Ok(_) => Vec::new(),
        Err(err) => vec![dtl_check_diagnostic(idx, text, &err, ctx.redact_values)],
    }
}

fn dtl_parse_diagnostic(idx: &LineIndex, text: &str, err: &ParseError, redact: bool) -> Diagnostic {
    let pos = idx.dtl_pos_to_lsp(text, err.pos);
    let hint_text = match err.hint {
        Some(Hint::NoNotIn) => Some("DTL has no 'not in' operator; write 'not (a in b)'"),
        Some(Hint::LowercaseOperators) => Some("DTL operators are written in lower case"),
        None => None,
    };
    let mut message = if redact {
        match err.kind {
            ParseErrorKind::Syntax => "syntax error",
            ParseErrorKind::TooDeep => "expression nesting exceeds limit",
            ParseErrorKind::SourceTooLong => "source exceeds maximum byte length",
        }
        .to_string()
    } else {
        let mut msg = err.message.clone();
        if let Some(corr) = &err.correction {
            msg.push_str(" (did you mean '");
            msg.push_str(corr);
            msg.push_str("'?)");
        }
        msg
    };
    if let Some(hint) = hint_text {
        message.push_str(" (");
        message.push_str(hint);
        message.push(')');
    }
    Diagnostic {
        range: LspRange {
            start: pos,
            end: pos,
        },
        severity: DiagnosticSeverity::Error,
        code: Some(err.kind.name().to_string()),
        source: "dtl".to_string(),
        message,
    }
}

fn dtl_check_diagnostic(idx: &LineIndex, text: &str, err: &CheckError, redact: bool) -> Diagnostic {
    let pos = idx.dtl_pos_to_lsp(text, err.pos);
    let stage = match err.stage {
        CheckStage::Check => "check",
        CheckStage::Save => "save",
    };
    let message = if redact {
        format!("{stage} error: {}", err.kind.name())
    } else {
        let mut msg = format!("{stage} error: {}", err.message);
        if let Some(sugg) = &err.suggestion {
            msg.push_str(" (");
            msg.push_str(sugg);
            msg.push(')');
        }
        msg
    };
    Diagnostic {
        range: LspRange {
            start: pos,
            end: pos,
        },
        severity: DiagnosticSeverity::Error,
        code: Some(err.kind.name().to_string()),
        source: "dtl".to_string(),
        message,
    }
}

fn compute_dql_diagnostics(
    format: DqlFormat,
    idx: &LineIndex,
    text: &str,
    ctx: &WorkspaceContext,
) -> Vec<Diagnostic> {
    let parsed = match format {
        DqlFormat::Text => dql_lang::read_text(text, &ctx.effective_text_limits())
            .map(|res| (res.plan, res.warnings)),
        DqlFormat::Json => dql_lang::read_json(
            text,
            &ctx.effective_doc_limits(),
            dql_lang::UnknownKeyPolicy::Warn,
        )
        .map(|res| (res.plan, res.warnings)),
        DqlFormat::Yaml => dql_lang::read_yaml(
            text,
            &ctx.effective_doc_limits(),
            dql_lang::UnknownKeyPolicy::Warn,
        )
        .map(|res| (res.plan, res.warnings)),
    };
    let (plan, warnings) = match parsed {
        Ok(ok) => ok,
        Err(errs) => {
            return errs
                .iter()
                .map(|err| dql_error_diagnostic(idx, text, err, ctx.redact_values))
                .collect();
        }
    };
    let mut diags: Vec<Diagnostic> = warnings
        .iter()
        .map(|w| dql_warning_diagnostic(idx, text, w, ctx.redact_values))
        .collect();
    match plan.check(&ctx.effective_plan_limits()) {
        Ok(checked) => {
            diags.extend(
                checked
                    .warnings()
                    .iter()
                    .map(|w| dql_warning_diagnostic(idx, text, w, ctx.redact_values)),
            );
        }
        Err(errs) => {
            diags.extend(
                errs.iter()
                    .map(|err| dql_error_diagnostic(idx, text, err, ctx.redact_values)),
            );
        }
    }
    diags
}

fn dql_place_range(idx: &LineIndex, text: &str, at: Option<&dql_lang::Place>) -> LspRange {
    match at {
        Some(dql_lang::Place::Text(sp)) => idx.dql_span_to_lsp(text, *sp),
        Some(dql_lang::Place::Pointer(_)) | None => LspRange {
            start: LspPosition {
                line: 0,
                character: 0,
            },
            end: LspPosition {
                line: 0,
                character: 0,
            },
        },
    }
}

fn dql_error_diagnostic(
    idx: &LineIndex,
    text: &str,
    err: &dql_lang::DqlError,
    redact: bool,
) -> Diagnostic {
    let mut message = if redact {
        err.kind.name().to_string()
    } else {
        let mut msg = err.message.clone();
        if let Some(sugg) = &err.suggestion {
            msg.push_str(" (");
            msg.push_str(sugg);
            msg.push(')');
        }
        msg
    };
    if let Some(dtl) = &err.dtl {
        message.push_str(" [dtl: ");
        message.push_str(dtl);
        message.push(']');
    }
    Diagnostic {
        range: dql_place_range(idx, text, err.at.as_ref()),
        severity: DiagnosticSeverity::Error,
        code: Some(err.kind.code().to_string()),
        source: "dql".to_string(),
        message,
    }
}

fn dql_warning_diagnostic(
    idx: &LineIndex,
    text: &str,
    warning: &dql_lang::Warning,
    redact: bool,
) -> Diagnostic {
    let message = if redact {
        warning.kind.name().to_string()
    } else {
        warning.message.clone()
    };
    Diagnostic {
        range: dql_place_range(idx, text, warning.at.as_ref()),
        severity: DiagnosticSeverity::Warning,
        code: Some(warning.kind.name().to_string()),
        source: "dql".to_string(),
        message,
    }
}
