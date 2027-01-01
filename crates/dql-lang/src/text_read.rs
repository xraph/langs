//! Iterative DQL text reader producing `Plan`, `Place::Text` spans, and warnings.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::doc_read::{
    Reader, decode_with_doc_reader, doc_to_literal, is_valid_ident, parse_param_name,
    parse_param_type_str,
};
use crate::doc_write::DocBuilder;
use crate::error::{DqlError, ErrorKind, Place, Span, Warning};
use crate::json_codec::{self, DocValue};
use crate::plan::{
    AggSpec, AsofDir, AssertScope, CallMode, CastSpec, ComputeSource, DedupeKeep, FillMethod,
    GapfillMethod, Head, JoinOn, JoinSide, JoinType, LookupMode, NearTarget, PivotFn, Plan,
    PlanOptions, ProjectSpec, SampleMethod, SampleSize, SelectItem, SetValue, SheetErrorMode,
    SheetFormula, Source, Stage, Step, TransformItem, WalkBudget, WalkDir, WalkOptions, WalkSource,
    WalkStart, WalkStep, WriteHead,
};
use crate::text_lex::{Lexer, TokKind, Token};
use crate::types::{
    CastErrorMode, CastType, CompareOp, Condition, Expr, InList, Literal, NullsOrder, Operand,
    OrderKey, OrderTarget, ParamDecl, ParamOr, Point, SortDir, TestOp, TextOp,
};

const MAX_ERRORS: usize = 20;
const MAX_JSON_DEPTH: usize = 128;

const AGG_FUNCS: [&str; 17] = [
    "COUNT",
    "COUNT_DISTINCT",
    "SUM",
    "AVG",
    "MIN",
    "MAX",
    "STDEV",
    "VARIANCE",
    "MEDIAN",
    "PERCENTILE",
    "FIRST",
    "LAST",
    "ARRAY_AGG",
    "STRING_AGG",
    "COUNTIF",
    "SUMIF",
    "EXPR",
];

/// Size and nesting limits for DQL text parsing from `spec/dql.md#8-limits`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextLimits {
    /// Maximum input length in bytes.
    pub max_bytes: usize,
    /// Maximum inner pipe nesting depth before hitting `TooDeep`.
    pub max_pipe_depth: usize,
    /// Maximum condition nesting depth before hitting `TooDeep`.
    pub max_condition_depth: usize,
}

impl TextLimits {
    /// Default standalone crate limits (1 MiB input, pipe depth 8, condition depth 64).
    pub const CRATE: TextLimits = TextLimits {
        max_bytes: 1_048_576,
        max_pipe_depth: 8,
        max_condition_depth: 64,
    };

    /// Default Lotaki limits (256 KiB input, pipe depth 8, condition depth 64).
    pub const LOTAKI: TextLimits = TextLimits {
        max_bytes: 262_144,
        max_pipe_depth: 8,
        max_condition_depth: 64,
    };
}

/// Decoded plan plus any warnings collected while reading DQL text.
#[derive(Clone, Debug, PartialEq)]
pub struct ReadText {
    /// Decoded query plan in pipe form.
    pub plan: Plan,
    /// Warnings collected while reading (such as `WarningKind::CommentHidesSteps`).
    pub warnings: Vec<Warning>,
}

/// Parses complete DQL text into a `Plan` with `Place::Text` spans and warnings.
pub fn read_text(input: &str, limits: &TextLimits) -> Result<ReadText, Vec<DqlError>> {
    if input.len() > limits.max_bytes {
        return Err(vec![make_err(
            ErrorKind::SourceTooLong,
            Span {
                line: 1,
                column: 1,
                length: 0,
                offset: input.len(),
            },
            "query text exceeds maximum byte limit",
        )]);
    }
    let mut parser = Parser {
        lexer: Lexer::new(input),
        buf: VecDeque::with_capacity(3),
        limits: *limits,
        errors: Vec::new(),
    };
    parser.parse_query()
}

fn make_err(kind: ErrorKind, span: Span, message: &str) -> DqlError {
    DqlError {
        kind,
        at: Some(Place::Text(span)),
        step: None,
        step_id: None,
        row: None,
        message: message.to_string(),
        suggestion: None,
        dtl: None,
    }
}

fn is_boundary_kind(kind: &TokKind<'_>) -> bool {
    matches!(kind, TokKind::Eof | TokKind::Op("|" | ")"))
}

fn missing_or_unexpected(
    kind: &TokKind<'_>,
    span: Span,
    msg: &'static str,
) -> Option<Box<DqlError>> {
    let ek = if is_boundary_kind(kind) {
        ErrorKind::Missing
    } else {
        ErrorKind::Unexpected
    };
    err_box(ek, span, msg)
}

type ParseRes<T> = Result<T, Option<Box<DqlError>>>;

#[allow(
    clippy::unnecessary_wraps,
    reason = "matches ParseRes error channel where None means errors were already pushed"
)]
fn err_box(kind: ErrorKind, span: Span, message: &str) -> Option<Box<DqlError>> {
    Some(Box::new(make_err(kind, span, message)))
}

struct Parser<'a> {
    lexer: Lexer<'a>,
    buf: VecDeque<Token<'a>>,
    limits: TextLimits,
    errors: Vec<DqlError>,
}

enum StrictValue {
    Literal(Literal),
    Param(String),
}

enum StageStart {
    Leaf(Box<Stage>),
    Frame(PipeFrame),
}

enum FrameStep {
    Done(Box<Stage>),
    Next(PipeFrame),
}

enum PipeFrame {
    Intersect {
        hdr: PipeHdr,
        sources: Vec<Vec<Stage>>,
    },
    ExceptFirst {
        hdr: PipeHdr,
    },
    ExceptSecond {
        hdr: PipeHdr,
        left: Vec<Stage>,
    },
    Merge {
        hdr: PipeHdr,
        sources: Vec<Vec<Stage>>,
    },
    BranchThen {
        hdr: PipeHdr,
        when: Expr,
    },
    BranchElse {
        hdr: PipeHdr,
        when: Expr,
        then_pipe: Vec<Stage>,
    },
}

struct PipeHdr {
    id: Option<String>,
    from: Option<String>,
    at: Span,
}

enum CondFrame {
    Or(Vec<Condition>),
    And(Vec<Condition>),
    Not,
    Paren,
}

impl<'a> Parser<'a> {
    fn peek(&mut self, n: usize) -> &Token<'a> {
        while self.buf.len() <= n {
            let tok = self.lexer.next_token();
            self.buf.push_back(tok);
        }
        &self.buf[n]
    }

    fn next(&mut self) -> Token<'a> {
        if let Some(tok) = self.buf.pop_front() {
            tok
        } else {
            self.lexer.next_token()
        }
    }

    fn next_checked(&mut self) -> ParseRes<Token<'a>> {
        let tok = self.next();
        if let TokKind::Err(kind, msg) = tok.kind {
            return Err(err_box(kind, tok.span, msg));
        }
        Ok(tok)
    }

    fn check_cur_lex_err(&mut self) -> ParseRes<()> {
        let tok = self.peek(0);
        if let TokKind::Err(kind, msg) = tok.kind {
            let span = tok.span;
            self.next();
            return Err(err_box(kind, span, msg));
        }
        Ok(())
    }

    fn push_err(&mut self, err: DqlError) {
        self.errors.push(err);
    }

    fn push_opt_err(&mut self, err: Option<Box<DqlError>>) {
        if let Some(e) = err {
            self.push_err(*e);
        }
    }

    fn decode_doc<T>(
        &mut self,
        span: Span,
        f: impl FnOnce(&mut Reader) -> Result<T, ()>,
    ) -> ParseRes<T> {
        decode_with_doc_reader(f).map_err(|errs| {
            let room = MAX_ERRORS.saturating_sub(self.errors.len());
            for mut err in errs.into_iter().take(room) {
                err.at = Some(Place::Text(span));
                self.push_err(err);
            }
            None
        })
    }

    fn bad_top_trailing(&mut self, msg: &'static str) -> Option<Box<DqlError>> {
        if self.is_op(")") {
            err_box(ErrorKind::Unexpected, self.peek(0).span, msg)
        } else {
            self.bad_cur(msg)
        }
    }

    fn is_agg_expr_start(&mut self) -> bool {
        self.is_word("expr")
            && matches!(
                self.peek(1).kind,
                TokKind::Raw(_) | TokKind::Err(ErrorKind::OpenText, _)
            )
    }

    fn insert_named_arg(
        named: &mut BTreeMap<String, Operand>,
        key: String,
        val: Operand,
        span: Span,
    ) -> ParseRes<()> {
        if named.contains_key(&key) {
            return Err(err_box(
                ErrorKind::BadShape,
                span,
                "duplicate named argument in source call",
            ));
        }
        named.insert(key, val);
        Ok(())
    }

    fn non_empty_compute_str(source: String, span: Span) -> ParseRes<ComputeSource> {
        if source.trim().is_empty() {
            return Err(err_box(
                ErrorKind::Missing,
                span,
                "expression cannot be empty",
            ));
        }
        Ok(ComputeSource::Expr(Expr {
            source,
            at: Some(Place::Text(span)),
        }))
    }

    fn bad_cur(&mut self, msg: &'static str) -> Option<Box<DqlError>> {
        let tok = self.peek(0);
        if let TokKind::Err(kind, lmsg) = tok.kind {
            return err_box(kind, tok.span, lmsg);
        }
        missing_or_unexpected(&tok.kind, tok.span, msg)
    }

    fn is_op(&mut self, op: &str) -> bool {
        matches!(self.peek(0).kind, TokKind::Op(s) if s == op)
    }

    fn eat_op(&mut self, op: &str) -> bool {
        if self.is_op(op) {
            self.next();
            true
        } else {
            false
        }
    }

    fn need_op(&mut self, op: &str, msg: &'static str) -> ParseRes<Span> {
        if self.is_op(op) {
            Ok(self.next().span)
        } else {
            Err(self.bad_cur(msg))
        }
    }

    fn is_word(&mut self, word: &str) -> bool {
        matches!(self.peek(0).kind, TokKind::Word(w) if w.eq_ignore_ascii_case(word))
    }

    fn eat_word(&mut self, word: &str) -> bool {
        if self.is_word(word) {
            self.next();
            true
        } else {
            false
        }
    }

    fn need_word(&mut self, word: &str, msg: &'static str) -> ParseRes<()> {
        if self.eat_word(word) {
            Ok(())
        } else {
            Err(self.bad_cur(msg))
        }
    }

    fn reset_after_colon(&mut self, word: &str, span: Span, colon_idx: usize) {
        let chars_before = u32::try_from(word[..colon_idx].chars().count()).unwrap_or(u32::MAX);
        self.buf.clear();
        self.lexer.reset_to(
            span.offset + colon_idx + 1,
            span.line,
            span.column + chars_before + 1,
        );
    }

    fn recover_to_pipe(&mut self) {
        let mut paren_depth = 0usize;
        loop {
            let is_top_pipe = paren_depth == 0 && self.is_op("|");
            if is_top_pipe || matches!(self.peek(0).kind, TokKind::Eof) {
                return;
            }
            let tok = self.next();
            match tok.kind {
                TokKind::Op("(") => paren_depth += 1,
                TokKind::Op(")") => paren_depth = paren_depth.saturating_sub(1),
                _ => {}
            }
        }
    }

    fn parse_query(&mut self) -> Result<ReadText, Vec<DqlError>> {
        let mut params = Vec::new();
        let mut given = BTreeMap::new();
        let mut options = PlanOptions::default();

        if let Err(err) = self.parse_headers(&mut params, &mut given, &mut options) {
            self.push_opt_err(err);
            return Err(self.errors.clone());
        }

        let head = match self.parse_head() {
            Ok(h) => h,
            Err(err) => {
                self.push_opt_err(err);
                return Err(self.errors.clone());
            }
        };

        let mut pipe = Vec::new();
        if !matches!(self.peek(0).kind, TokKind::Eof) && !self.is_op("|") {
            let err = self.bad_top_trailing("unexpected text after query head");
            self.push_opt_err(err);
            self.recover_to_pipe();
        }
        while self.eat_op("|") {
            match self.parse_stage_chain() {
                Ok(stage) => {
                    if !matches!(self.peek(0).kind, TokKind::Eof) && !self.is_op("|") {
                        let err = self.bad_top_trailing("unexpected trailing text in step");
                        self.push_opt_err(err);
                        if self.errors.len() >= MAX_ERRORS {
                            return Err(self.errors.clone());
                        }
                        self.recover_to_pipe();
                    } else {
                        pipe.push(stage);
                    }
                }
                Err(err) => {
                    self.push_opt_err(err);
                    if self.errors.len() >= MAX_ERRORS {
                        return Err(self.errors.clone());
                    }
                    self.recover_to_pipe();
                }
            }
        }

        if !self.errors.is_empty() {
            return Err(self.errors.clone());
        }
        Ok(ReadText {
            plan: Plan {
                params,
                given,
                options,
                head,
                pipe,
            },
            warnings: std::mem::take(&mut self.lexer.warnings),
        })
    }

    fn parse_headers(
        &mut self,
        params: &mut Vec<ParamDecl>,
        given: &mut BTreeMap<String, Literal>,
        options: &mut PlanOptions,
    ) -> ParseRes<()> {
        loop {
            if self.eat_word("param") {
                params.push(self.parse_param_header()?);
            } else if self.eat_word("given") {
                let name = self.parse_name("expected parameter name in given")?;
                self.need_op("=", "expected '=' in given header")?;
                let lit = if self.is_op("[") {
                    let span = self.next().span;
                    doc_to_literal(&self.parse_json_at(span, false)?)
                } else {
                    doc_to_literal(&self.parse_value_doc()?)
                };
                given.insert(name, lit);
            } else if self.eat_word("option") {
                self.parse_option_header(options)?;
            } else {
                return Ok(());
            }
        }
    }

    fn parse_param_header(&mut self) -> ParseRes<ParamDecl> {
        let tok = self.next_checked()?;
        let TokKind::Word(raw_word) = tok.kind else {
            return Err(missing_or_unexpected(
                &tok.kind,
                tok.span,
                "expected parameter name",
            ));
        };
        let name = if let Some(colon_idx) = raw_word.find(':') {
            let head = &raw_word[..colon_idx];
            if colon_idx + 1 < raw_word.len() {
                self.reset_after_colon(raw_word, tok.span, colon_idx);
            }
            head.to_string()
        } else {
            self.need_op(":", "expected ':' after parameter name")?;
            raw_word.to_string()
        };
        let (ty_name, ty_span) = self.parse_name_span("expected parameter type")?;
        let ty_lower = ty_name.to_ascii_lowercase();
        let ty = parse_param_type_str(&ty_lower)
            .ok_or_else(|| err_box(ErrorKind::UnknownWord, ty_span, "unknown parameter type"))?;
        let required = self.eat_word("required");
        let default = if self.eat_op("=") {
            Some(doc_to_literal(&self.parse_value_doc()?))
        } else {
            None
        };
        let description = if self.eat_word("description") {
            Some(self.parse_param_or_str()?)
        } else {
            None
        };
        Ok(ParamDecl {
            name,
            ty,
            required,
            default,
            description,
            at: Some(Place::Text(tok.span)),
        })
    }

    fn parse_option_header(&mut self, options: &mut PlanOptions) -> ParseRes<()> {
        let (opt_name, opt_span) = self.parse_name_span("expected option name")?;
        let opt_lower = opt_name.to_ascii_lowercase();
        self.need_op("=", "expected '=' after option name")?;
        let val = if self.is_op("[") || self.is_op("{") {
            let span = self.next().span;
            self.parse_json_at(span, false)?
        } else {
            self.parse_value_doc()?
        };
        match opt_lower.as_str() {
            "projectid" => match &val {
                DocValue::Text(s) => options.project_id = Some(s.clone()),
                _ => {
                    return Err(err_box(
                        ErrorKind::BadShape,
                        opt_span,
                        "projectId option must be text",
                    ));
                }
            },
            "viz" => {
                let viz = self.decode_doc(opt_span, |r| r.parse_viz(&val, "/viz"))?;
                options.viz = Some(viz);
            }
            "expand" => {
                let exp =
                    self.decode_doc(opt_span, |r| r.parse_expand_opt(Some(&val), "/expand"))?;
                options.expand = exp;
            }
            "withformulas" => {
                let wf = self.decode_doc(opt_span, |r| {
                    r.opt_flag_or_list(Some(&val), "/withFormulas")
                })?;
                options.with_formulas = wf;
            }
            "withfunctions" => {
                let wf = self.decode_doc(opt_span, |r| {
                    r.opt_flag_or_list(Some(&val), "/withFunctions")
                })?;
                options.with_functions = wf;
            }
            "omitpipestats" => match val {
                DocValue::Bool(b) => options.omit_pipe_stats = b,
                _ => {
                    return Err(err_box(
                        ErrorKind::BadShape,
                        opt_span,
                        "omitPipeStats option must be boolean",
                    ));
                }
            },
            _ => {
                return Err(err_box(
                    ErrorKind::UnknownWord,
                    opt_span,
                    "unknown query option",
                ));
            }
        }
        Ok(())
    }

    fn parse_head(&mut self) -> ParseRes<Head> {
        let kind_word = if self.eat_word("source") {
            "source"
        } else if self.eat_word("insert") {
            "insert"
        } else if self.eat_word("upsert") {
            "upsert"
        } else if self.eat_word("update") {
            "update"
        } else if self.eat_word("delete") {
            "delete"
        } else {
            let tok = self.peek(0);
            if let TokKind::Err(kind, msg) = tok.kind {
                return Err(err_box(kind, tok.span, msg));
            }
            return Err(err_box(
                ErrorKind::MissingSource,
                tok.span,
                "query must start with source or a write head",
            ));
        };
        if matches!(self.peek(0).kind, TokKind::Raw(_)) {
            return Err(err_box(
                ErrorKind::Unexpected,
                self.peek(0).span,
                "table name in query head cannot be in backticks",
            ));
        }
        if kind_word == "source" {
            return Ok(Head::Source(self.parse_source_head()?));
        }
        let table = self.parse_non_raw_name("expected table name")?;
        let wh = match kind_word {
            "insert" => WriteHead::Insert { table },
            "upsert" => {
                self.need_word("on", "upsert requires 'on' columns")?;
                let on = self.parse_names("expected column name in upsert 'on'")?;
                WriteHead::Upsert { table, on }
            }
            "update" => WriteHead::Update {
                table,
                all: self.eat_word("all"),
            },
            _ => WriteHead::Delete {
                table,
                all: self.eat_word("all"),
            },
        };
        Ok(Head::Write(wh))
    }

    fn eat_non_raw_name(&mut self) -> Option<String> {
        let name = match &self.peek(0).kind {
            TokKind::Word(s) | TokKind::Str(s) => (*s).to_string(),
            TokKind::Lit(s) => s.clone(),
            _ => return None,
        };
        self.next();
        Some(name)
    }

    fn parse_source_head(&mut self) -> ParseRes<Source> {
        let is_walk_head = self.is_word("walk")
            && matches!(
                self.peek(1).kind,
                TokKind::Word(_) | TokKind::Str(_) | TokKind::Lit(_)
            )
            && matches!(self.peek(2).kind, TokKind::Op("("));
        if is_walk_head {
            self.next();
            let table = self.eat_non_raw_name().unwrap_or_default();
            self.next();
            let mut start = vec![self.parse_value_operand(false)?];
            while self.eat_op(",") {
                start.push(self.parse_value_operand(false)?);
            }
            self.need_op(")", "expected ')' in source walk")?;
            self.need_word("via", "expected 'via' in source walk")?;
            let links = self.parse_names("expected link name after 'via'")?;
            let (_, options) = self.parse_walk_rest(links, false)?;
            return Ok(Source::Walk(WalkSource {
                table,
                start,
                options,
            }));
        }
        let name = self.parse_non_raw_name("expected source name")?;
        if self.eat_op("(") {
            let mut args = Vec::new();
            let mut named = BTreeMap::new();
            while !self.is_op(")") {
                self.check_cur_lex_err()?;
                if let TokKind::Word(w) = self.peek(0).kind {
                    let named_entry = if let Some(colon_idx) = w.find(':') {
                        let tok = self.next();
                        let key = w[..colon_idx].to_string();
                        if colon_idx + 1 < w.len() {
                            self.reset_after_colon(w, tok.span, colon_idx);
                        }
                        Some((key, tok.span))
                    } else if matches!(self.peek(1).kind, TokKind::Op(":")) {
                        let key = w.to_string();
                        let key_span = self.next().span;
                        self.next();
                        Some((key, key_span))
                    } else {
                        None
                    };
                    if let Some((key, key_span)) = named_entry {
                        let val = self.parse_value_operand(false)?;
                        Self::insert_named_arg(&mut named, key, val, key_span)?;
                    } else {
                        if !named.is_empty() {
                            return Err(err_box(
                                ErrorKind::Unexpected,
                                self.peek(0).span,
                                "positional argument cannot follow named argument",
                            ));
                        }
                        args.push(self.parse_value_operand(false)?);
                    }
                } else {
                    if !named.is_empty() {
                        return Err(err_box(
                            ErrorKind::Unexpected,
                            self.peek(0).span,
                            "positional argument cannot follow named argument",
                        ));
                    }
                    args.push(self.parse_value_operand(false)?);
                }
                if !self.eat_op(",") {
                    break;
                }
            }
            self.need_op(")", "expected ')' to close source arguments")?;
            return Ok(Source::Call { name, args, named });
        }
        Ok(Source::Dataset(name))
    }

    fn parse_non_raw_name(&mut self, msg: &'static str) -> ParseRes<String> {
        let tok = self.next_checked()?;
        match tok.kind {
            TokKind::Word(s) | TokKind::Str(s) => Ok(s.to_string()),
            TokKind::Lit(s) => Ok(s),
            _ => Err(missing_or_unexpected(&tok.kind, tok.span, msg)),
        }
    }

    fn parse_name_span(&mut self, msg: &'static str) -> ParseRes<(String, Span)> {
        let tok = self.next_checked()?;
        match tok.kind {
            TokKind::Word(s) | TokKind::Str(s) | TokKind::Raw(s) => Ok((s.to_string(), tok.span)),
            TokKind::Lit(s) => Ok((s, tok.span)),
            _ => Err(missing_or_unexpected(&tok.kind, tok.span, msg)),
        }
    }

    fn parse_name(&mut self, msg: &'static str) -> ParseRes<String> {
        self.parse_name_span(msg).map(|(s, _)| s)
    }

    fn parse_names(&mut self, msg: &'static str) -> ParseRes<Vec<String>> {
        let mut out = vec![self.parse_name(msg)?];
        while self.eat_op(",") {
            out.push(self.parse_name(msg)?);
        }
        Ok(out)
    }

    fn parse_stage_id(&mut self) -> ParseRes<String> {
        let tok = self.next_checked()?;
        if let TokKind::Word(s) = tok.kind {
            if is_valid_ident(s) {
                return Ok(s.to_string());
            }
            return Err(err_box(
                ErrorKind::Unexpected,
                tok.span,
                "invalid stage identifier",
            ));
        }
        Err(missing_or_unexpected(
            &tok.kind,
            tok.span,
            "expected stage identifier",
        ))
    }

    fn parse_raw(&mut self) -> ParseRes<Expr> {
        let tok = self.next_checked()?;
        let TokKind::Raw(src) = tok.kind else {
            return Err(missing_or_unexpected(
                &tok.kind,
                tok.span,
                "expected backtick expression",
            ));
        };
        if src.trim().is_empty() {
            return Err(err_box(
                ErrorKind::Missing,
                tok.span,
                "expression cannot be empty",
            ));
        }
        Ok(Expr {
            source: src.to_string(),
            at: Some(Place::Text(tok.span)),
        })
    }

    fn parse_param_or_i64(&mut self) -> ParseRes<ParamOr<i64>> {
        let tok = self.next_checked()?;
        match tok.kind {
            TokKind::Param(p) => Ok(ParamOr::Param(p.to_string())),
            TokKind::Int(n) => Ok(ParamOr::Value(n)),
            _ => Err(missing_or_unexpected(
                &tok.kind,
                tok.span,
                "expected integer or parameter",
            )),
        }
    }

    fn parse_param_or_f64(&mut self) -> ParseRes<ParamOr<f64>> {
        let tok = self.next_checked()?;
        match tok.kind {
            TokKind::Param(p) => Ok(ParamOr::Param(p.to_string())),
            TokKind::Float(f) => Ok(ParamOr::Value(f)),
            TokKind::Int(n) => {
                #[allow(
                    clippy::cast_precision_loss,
                    reason = "matches doc_read numeric promotion from JSON integers to f64"
                )]
                let val = n as f64;
                Ok(ParamOr::Value(val))
            }
            _ => Err(missing_or_unexpected(
                &tok.kind,
                tok.span,
                "expected number or parameter",
            )),
        }
    }

    fn parse_param_or_str(&mut self) -> ParseRes<ParamOr<String>> {
        let tok = self.next_checked()?;
        match tok.kind {
            TokKind::Param(p) => Ok(ParamOr::Param(p.to_string())),
            TokKind::Str(s) => {
                if let Some(p) = parse_param_name(s) {
                    Ok(ParamOr::Param(p.to_string()))
                } else {
                    Ok(ParamOr::Value(s.to_string()))
                }
            }
            TokKind::Lit(s) => Ok(ParamOr::Value(s)),
            _ => Err(missing_or_unexpected(
                &tok.kind,
                tok.span,
                "expected text or parameter",
            )),
        }
    }

    fn parse_json_at(&mut self, start_span: Span, bare: bool) -> ParseRes<DocValue> {
        let src = self.lexer.source();
        match json_codec::parse_json_prefix(src, start_span.offset, MAX_JSON_DEPTH) {
            Ok((val, end_pos)) => {
                self.buf.clear();
                self.lexer
                    .reset_to(start_span.offset, start_span.line, start_span.column);
                self.lexer.advance_over(end_pos);
                if bare {
                    Ok(DocValue::Text(src[start_span.offset..end_pos].to_string()))
                } else {
                    Ok(val)
                }
            }
            Err(err) => {
                self.buf.clear();
                self.lexer
                    .skip_json_like(start_span.offset, start_span.line, start_span.column);
                Err(err_box(err.kind, start_span, &err.message))
            }
        }
    }

    fn parse_json_obj_doc(&mut self) -> ParseRes<(DocValue, Span)> {
        if !self.is_op("{") {
            return Err(self.bad_cur("expected JSON object"));
        }
        let span = self.next().span;
        let doc = self.parse_json_at(span, false)?;
        Ok((doc, span))
    }

    fn parse_json_obj_map(&mut self) -> ParseRes<BTreeMap<String, Literal>> {
        let (doc, _) = self.parse_json_obj_doc()?;
        Ok(doc
            .as_object()
            .into_iter()
            .flatten()
            .map(|(k, v)| (k.clone(), doc_to_literal(v)))
            .collect())
    }

    fn try_parse_bare_operand(&mut self) -> Option<Operand> {
        let kind = self.peek(0).kind.clone();
        match kind {
            TokKind::Raw(s) => {
                self.next();
                Some(Operand::Literal(Literal::Text(format!("`{s}`"))))
            }
            TokKind::Word(w) => {
                let is_kw = (w.eq_ignore_ascii_case("json")
                    && matches!(self.peek(1).kind, TokKind::Op("{" | "[")))
                    || w.eq_ignore_ascii_case("true")
                    || w.eq_ignore_ascii_case("false")
                    || w.eq_ignore_ascii_case("null");
                if is_kw {
                    return None;
                }
                self.next();
                Some(Operand::BareWord(w.to_string()))
            }
            _ => None,
        }
    }

    fn parse_strict_value(&mut self, allow_bare_json: bool) -> ParseRes<StrictValue> {
        self.check_cur_lex_err()?;
        match self.peek(0).kind.clone() {
            TokKind::Int(n) => {
                self.next();
                Ok(StrictValue::Literal(Literal::Int(n)))
            }
            TokKind::Float(f) => {
                self.next();
                Ok(StrictValue::Literal(Literal::Float(f)))
            }
            TokKind::Str(s) => {
                self.next();
                if let Some(p) = parse_param_name(s) {
                    Ok(StrictValue::Param(p.to_string()))
                } else {
                    Ok(StrictValue::Literal(Literal::Text(s.to_string())))
                }
            }
            TokKind::Lit(s) => {
                self.next();
                Ok(StrictValue::Literal(Literal::Text(s)))
            }
            TokKind::Param(p) => {
                self.next();
                Ok(StrictValue::Param(p.to_string()))
            }
            TokKind::Op("{") => {
                let span = self.next().span;
                let doc = self.parse_json_at(span, allow_bare_json)?;
                Ok(StrictValue::Literal(doc_to_literal(&doc)))
            }
            TokKind::Word(w) => {
                if w.eq_ignore_ascii_case("json")
                    && matches!(self.peek(1).kind, TokKind::Op("{" | "["))
                {
                    self.next();
                    let span = self.next().span;
                    let doc = self.parse_json_at(span, false)?;
                    return Ok(StrictValue::Literal(doc_to_literal(&doc)));
                }
                if w.eq_ignore_ascii_case("true") {
                    self.next();
                    return Ok(StrictValue::Literal(Literal::Bool(true)));
                }
                if w.eq_ignore_ascii_case("false") {
                    self.next();
                    return Ok(StrictValue::Literal(Literal::Bool(false)));
                }
                if w.eq_ignore_ascii_case("null") {
                    self.next();
                    return Ok(StrictValue::Literal(Literal::Null));
                }
                let tok = self.next();
                Err(err_box(
                    ErrorKind::BareWord,
                    tok.span,
                    "bare word is not allowed here",
                ))
            }
            _ => Err(self.bad_cur("expected value")),
        }
    }

    fn parse_value_operand(&mut self, allow_bare: bool) -> ParseRes<Operand> {
        if allow_bare && let Some(op) = self.try_parse_bare_operand() {
            return Ok(op);
        }
        match self.parse_strict_value(allow_bare)? {
            StrictValue::Literal(lit) => Ok(Operand::Literal(lit)),
            StrictValue::Param(p) => Ok(Operand::Param(p)),
        }
    }

    fn parse_value_doc(&mut self) -> ParseRes<DocValue> {
        match self.parse_strict_value(false)? {
            StrictValue::Param(p) => Ok(DocValue::Text(format!("${p}"))),
            StrictValue::Literal(lit) => Ok(DocBuilder::new().literal_to_doc(&lit)),
        }
    }

    fn parse_order(&mut self) -> ParseRes<Vec<OrderKey>> {
        let mut keys = Vec::new();
        loop {
            let target = if self.is_word("expr") && matches!(self.peek(1).kind, TokKind::Raw(_)) {
                self.next();
                OrderTarget::Expr(self.parse_raw()?)
            } else {
                OrderTarget::Field(self.parse_name("expected sort key")?)
            };
            let dir = if self.eat_word("asc") {
                SortDir::Asc
            } else if self.eat_word("desc") {
                SortDir::Desc
            } else {
                SortDir::Asc
            };
            let nulls = if self.eat_word("nulls") {
                if self.eat_word("first") {
                    Some(NullsOrder::First)
                } else if self.eat_word("last") {
                    Some(NullsOrder::Last)
                } else {
                    return Err(self.bad_cur("expected 'first' or 'last' after 'nulls'"));
                }
            } else {
                None
            };
            keys.push(OrderKey { target, dir, nulls });
            if !self.eat_op(",") {
                return Ok(keys);
            }
        }
    }

    fn parse_condition(&mut self) -> ParseRes<Condition> {
        let mut frames: Vec<CondFrame> = Vec::new();
        let mut depth = 0usize;
        let mut need_atom = true;
        let mut cur: Option<Condition> = None;

        loop {
            if need_atom {
                if depth > self.limits.max_condition_depth {
                    return Err(err_box(
                        ErrorKind::TooDeep,
                        self.peek(0).span,
                        "condition nesting depth limit exceeded",
                    ));
                }
                if self.eat_word("not") {
                    frames.push(CondFrame::Not);
                    depth += 1;
                    continue;
                }
                if self.eat_op("(") {
                    frames.push(CondFrame::Paren);
                    depth += 1;
                    continue;
                }
                let leaf = if matches!(self.peek(0).kind, TokKind::Raw(_)) {
                    Condition::Expr(self.parse_raw()?)
                } else {
                    self.parse_test()?
                };
                cur = Some(leaf);
                need_atom = false;
                continue;
            }

            let mut node = cur.take().unwrap_or(Condition::And(Vec::new()));
            while matches!(frames.last(), Some(CondFrame::Not)) {
                frames.pop();
                depth -= 1;
                node = Condition::Not(Box::new(node));
            }
            if self.eat_word("and") {
                if let Some(CondFrame::And(items)) = frames.last_mut() {
                    items.push(node);
                } else {
                    frames.push(CondFrame::And(vec![node]));
                }
                need_atom = true;
                continue;
            }
            if let Some(CondFrame::And(mut items)) = frames
                .last()
                .and_then(|f| matches!(f, CondFrame::And(_)).then_some(()))
                .and_then(|()| frames.pop())
            {
                items.push(node);
                node = Condition::And(items);
            }
            if self.eat_word("or") {
                if let Some(CondFrame::Or(items)) = frames.last_mut() {
                    items.push(node);
                } else {
                    frames.push(CondFrame::Or(vec![node]));
                }
                need_atom = true;
                continue;
            }
            if let Some(CondFrame::Or(mut items)) = frames
                .last()
                .and_then(|f| matches!(f, CondFrame::Or(_)).then_some(()))
                .and_then(|()| frames.pop())
            {
                items.push(node);
                node = Condition::Or(items);
            }
            if matches!(frames.last(), Some(CondFrame::Paren)) {
                self.need_op(")", "expected ')' to close condition")?;
                frames.pop();
                depth -= 1;
                cur = Some(node);
                continue;
            }
            return Ok(node);
        }
    }

    fn parse_test(&mut self) -> ParseRes<Condition> {
        let (field, field_span) = self.parse_name_span("expected field name in condition")?;
        let (kind, span) = {
            let tok = self.peek(0);
            (tok.kind.clone(), tok.span)
        };
        if let TokKind::Err(ek, msg) = kind {
            return Err(err_box(ek, span, msg));
        }
        let op = match kind {
            TokKind::Op(s) => self.parse_cmp_op(s, span)?,
            TokKind::Word(w) => self.parse_word_test_op(&w.to_ascii_lowercase(), span)?,
            TokKind::Eof => {
                return Err(err_box(
                    ErrorKind::Missing,
                    span,
                    "expected condition operator",
                ));
            }
            _ => {
                return Err(err_box(
                    ErrorKind::UnknownOperator,
                    span,
                    "unknown condition operator",
                ));
            }
        };
        Ok(Condition::Test {
            field,
            op,
            at: Some(Place::Text(field_span)),
        })
    }

    fn parse_cmp_op(&mut self, s: &str, span: Span) -> ParseRes<TestOp> {
        let cmp = match s {
            "==" => CompareOp::Eq,
            "!=" => CompareOp::Ne,
            ">" => CompareOp::Gt,
            ">=" => CompareOp::Ge,
            "<" => CompareOp::Lt,
            "<=" => CompareOp::Le,
            "|" | ")" => {
                return Err(err_box(
                    ErrorKind::Missing,
                    span,
                    "expected condition operator",
                ));
            }
            _ => {
                return Err(err_box(
                    ErrorKind::UnknownOperator,
                    span,
                    "unknown condition operator",
                ));
            }
        };
        self.next();
        Ok(TestOp::Compare(cmp, self.parse_value_operand(true)?))
    }

    fn parse_word_test_op(&mut self, lower: &str, span: Span) -> ParseRes<TestOp> {
        match lower {
            "is" => {
                self.next();
                let negated = self.eat_word("not");
                self.need_word("null", "expected 'null' after 'is'")?;
                Ok(TestOp::IsNull { negated })
            }
            "is_null" => {
                self.next();
                Ok(TestOp::IsNull { negated: false })
            }
            "is_not_null" => {
                self.next();
                Ok(TestOp::IsNull { negated: true })
            }
            "between" => {
                self.next();
                let lo = self.parse_value_operand(true)?;
                self.need_word("and", "expected 'and' in between test")?;
                let hi = self.parse_value_operand(true)?;
                Ok(TestOp::Between(lo, hi))
            }
            "in" | "not_in" => self.parse_in_op(lower == "not_in"),
            _ => {
                let Some(top) = parse_text_op(lower) else {
                    return Err(err_box(
                        ErrorKind::UnknownOperator,
                        span,
                        "unknown condition operator",
                    ));
                };
                self.next();
                Ok(TestOp::Text(top, self.parse_value_operand(true)?))
            }
        }
    }

    fn parse_in_op(&mut self, negated: bool) -> ParseRes<TestOp> {
        self.next();
        let list = if self.eat_op("(") {
            let mut items = Vec::new();
            while !self.is_op(")") {
                if matches!(self.peek(0).kind, TokKind::Eof) {
                    return Err(err_box(
                        ErrorKind::Missing,
                        self.peek(0).span,
                        "expected ')' to close list",
                    ));
                }
                items.push(self.parse_value_operand(true)?);
                self.eat_op(",");
            }
            self.next();
            InList::Items(items)
        } else if let TokKind::Param(p) = self.peek(0).kind {
            let name = p.to_string();
            self.next();
            InList::Param(name)
        } else {
            return Err(self.bad_cur("expected '(' or parameter after 'in'"));
        };
        Ok(TestOp::In { negated, list })
    }

    fn start_stage_or_frame(&mut self) -> ParseRes<StageStart> {
        let id = if self.eat_op("@") {
            Some(self.parse_stage_id()?)
        } else {
            None
        };
        let from = if self.eat_word("from") {
            self.need_op("@", "expected '@' after stage 'from'")?;
            Some(self.parse_stage_id()?)
        } else {
            None
        };
        let tok = self.next_checked()?;
        let TokKind::Word(step_word) = tok.kind else {
            return Err(missing_or_unexpected(
                &tok.kind,
                tok.span,
                "expected step name",
            ));
        };
        let lower = step_word.to_ascii_lowercase();
        let hdr = PipeHdr {
            id,
            from,
            at: tok.span,
        };
        let frame = match lower.as_str() {
            "intersect" => PipeFrame::Intersect {
                hdr,
                sources: Vec::new(),
            },
            "except" => PipeFrame::ExceptFirst { hdr },
            "merge" => PipeFrame::Merge {
                hdr,
                sources: Vec::new(),
            },
            "branch" => {
                let when = self.parse_raw()?;
                self.need_word("then", "branch requires 'then'")?;
                PipeFrame::BranchThen { hdr, when }
            }
            _ => {
                let step = self.parse_leaf_step(&lower, hdr.at)?;
                return Ok(StageStart::Leaf(Box::new(Stage {
                    id: hdr.id,
                    from: hdr.from,
                    step,
                    at: Some(Place::Text(hdr.at)),
                })));
            }
        };
        Ok(StageStart::Frame(frame))
    }

    fn parse_stage_chain(&mut self) -> ParseRes<Stage> {
        let mut active = match self.start_stage_or_frame()? {
            StageStart::Leaf(stage) => return Ok(*stage),
            StageStart::Frame(frame) => frame,
        };
        let mut parents: Vec<(PipeFrame, Vec<Stage>)> = Vec::new();
        let mut cur_pipe: Vec<Stage> = Vec::new();
        let mut pending: Option<Stage> = None;
        let mut enter_pipe = true;

        loop {
            if let Some(stage) = pending.take() {
                cur_pipe.push(stage);
                if self.eat_op("|") {
                    continue;
                }
                if !self.eat_op(")") {
                    return Err(self.bad_cur("expected '|' or ')' in inner pipe"));
                }
            } else if enter_pipe {
                enter_pipe = false;
                if parents.len() >= self.limits.max_pipe_depth {
                    return Err(err_box(
                        ErrorKind::TooDeep,
                        self.peek(0).span,
                        "inner pipe nesting depth limit exceeded",
                    ));
                }
                self.need_op("(", "expected '(' to start inner pipe")?;
                cur_pipe = Vec::new();
                if !self.eat_op(")") {
                    self.eat_op("|");
                    continue;
                }
            } else {
                match self.start_stage_or_frame()? {
                    StageStart::Leaf(stage) => pending = Some(*stage),
                    StageStart::Frame(frame) => {
                        parents.push((active, std::mem::take(&mut cur_pipe)));
                        active = frame;
                        enter_pipe = true;
                    }
                }
                continue;
            }
            let finished = std::mem::take(&mut cur_pipe);
            let stage = match self.finish_pipe_frame(active, finished)? {
                FrameStep::Next(next_frame) => {
                    active = next_frame;
                    enter_pipe = true;
                    continue;
                }
                FrameStep::Done(stage) => *stage,
            };
            let Some((parent_frame, parent_pipe)) = parents.pop() else {
                return Ok(stage);
            };
            active = parent_frame;
            cur_pipe = parent_pipe;
            pending = Some(stage);
        }
    }

    fn parse_opt_by(&mut self) -> ParseRes<Vec<String>> {
        if self.eat_word("by") {
            self.parse_names("expected column name after 'by'")
        } else {
            Ok(Vec::new())
        }
    }

    fn finish_pipe_frame(&mut self, frame: PipeFrame, finished: Vec<Stage>) -> ParseRes<FrameStep> {
        let (hdr, step) = match frame {
            PipeFrame::Intersect { hdr, mut sources } => {
                sources.push(finished);
                if self.eat_op(",") {
                    return Ok(FrameStep::Next(PipeFrame::Intersect { hdr, sources }));
                }
                let by = self.parse_opt_by()?;
                (hdr, Step::Intersect { sources, by })
            }
            PipeFrame::Merge { hdr, mut sources } => {
                sources.push(finished);
                if self.eat_op(",") {
                    return Ok(FrameStep::Next(PipeFrame::Merge { hdr, sources }));
                }
                (hdr, Step::Merge { sources })
            }
            PipeFrame::ExceptFirst { hdr } => {
                self.need_op(",", "except requires ',' between pipes")?;
                return Ok(FrameStep::Next(PipeFrame::ExceptSecond {
                    hdr,
                    left: finished,
                }));
            }
            PipeFrame::ExceptSecond { hdr, left } => {
                let by = self.parse_opt_by()?;
                (
                    hdr,
                    Step::Except {
                        left,
                        right: finished,
                        by,
                    },
                )
            }
            PipeFrame::BranchThen { hdr, when } => {
                if self.eat_word("else") {
                    return Ok(FrameStep::Next(PipeFrame::BranchElse {
                        hdr,
                        when,
                        then_pipe: finished,
                    }));
                }
                (
                    hdr,
                    Step::Branch {
                        when,
                        then_pipe: finished,
                        else_pipe: Vec::new(),
                    },
                )
            }
            PipeFrame::BranchElse {
                hdr,
                when,
                then_pipe,
            } => (
                hdr,
                Step::Branch {
                    when,
                    then_pipe,
                    else_pipe: finished,
                },
            ),
        };
        Ok(FrameStep::Done(Box::new(Stage {
            id: hdr.id,
            from: hdr.from,
            step,
            at: Some(Place::Text(hdr.at)),
        })))
    }

    fn parse_leaf_step(&mut self, word: &str, span: Span) -> ParseRes<Step> {
        if let Some(step) = self.parse_shape_steps(word)? {
            return Ok(step);
        }
        if let Some(step) = self.parse_clean_steps(word)? {
            return Ok(step);
        }
        if let Some(step) = self.parse_agg_join_steps(word)? {
            return Ok(step);
        }
        if let Some(step) = self.parse_call_write_steps(word)? {
            return Ok(step);
        }
        Err(err_box(ErrorKind::UnknownStep, span, "unknown step name"))
    }

    fn parse_shape_steps(&mut self, word: &str) -> ParseRes<Option<Step>> {
        let step = match word {
            "where" | "filter" => Step::Filter {
                filter: self.parse_condition()?,
            },
            "select" => self.parse_select_step()?,
            "rename" => self.parse_rename_step()?,
            "drop" => Step::Drop {
                columns: self.parse_names("expected column name in drop")?,
            },
            "compute" => self.parse_compute_step()?,
            "sheet" => self.parse_sheet_step()?,
            "transform" => self.parse_transform_step()?,
            "cast" => self.parse_cast_step()?,
            _ => return Ok(None),
        };
        Ok(Some(step))
    }

    fn parse_clean_steps(&mut self, word: &str) -> ParseRes<Option<Step>> {
        let step = match word {
            "dropnulls" | "drop_nulls" => self.parse_drop_nulls_step()?,
            "fillnulls" | "fill_nulls" => self.parse_fill_nulls_step()?,
            "flatten" => self.parse_flatten_step()?,
            "unnestobject" | "unnest_object" => self.parse_unnest_object_step()?,
            "nest" => self.parse_nest_step()?,
            "pivot" => self.parse_pivot_step()?,
            "unpivot" => self.parse_unpivot_step()?,
            "distinct" => Step::Distinct {
                by: if self.eat_word("by") {
                    self.parse_names("expected column name after 'by'")?
                } else {
                    Vec::new()
                },
            },
            "dedupe" => self.parse_dedupe_step()?,
            "sample" => self.parse_sample_step()?,
            "assert" => self.parse_assert_step()?,
            "timebucket" | "time_bucket" => self.parse_time_bucket_step()?,
            "gapfill" => self.parse_gapfill_step()?,
            _ => return Ok(None),
        };
        Ok(Some(step))
    }

    fn parse_agg_join_steps(&mut self, word: &str) -> ParseRes<Option<Step>> {
        let step = match word {
            "sort" => Step::Sort {
                by: self.parse_order()?,
            },
            "limit" => Step::Limit {
                n: self.parse_param_or_i64()?,
            },
            "skip" => Step::Skip {
                n: self.parse_param_or_i64()?,
            },
            "toppergroup" | "top_per_group" => {
                let n = self.parse_param_or_i64()?;
                let partition_by = if self.eat_word("by") {
                    self.parse_names("expected partition column name")?
                } else {
                    Vec::new()
                };
                self.need_word("orderby", "topPerGroup requires 'orderBy'")?;
                let by = self.parse_order()?;
                Step::TopPerGroup {
                    n,
                    by,
                    partition_by,
                }
            }
            "groupby" | "group_by" => Step::GroupBy {
                keys: self.parse_names("expected group key column")?,
            },
            "aggregate" => self.parse_aggregate_step()?,
            "histogram" => self.parse_histogram_step()?,
            "window" => self.parse_window_step()?,
            "lookup" => self.parse_lookup_step()?,
            "join" => self.parse_join_step()?,
            "asofjoin" | "asof_join" => self.parse_asof_join_step()?,
            "crossjoin" | "cross_join" => self.parse_cross_join_step()?,
            _ => return Ok(None),
        };
        Ok(Some(step))
    }

    fn parse_call_write_steps(&mut self, word: &str) -> ParseRes<Option<Step>> {
        let step = match word {
            "tap" => Step::Tap {
                label: self.eat_non_raw_name(),
            },
            "callfunction" | "call_function" => self.parse_call_function_step()?,
            "callapp" | "call_app" => self.parse_call_app_step()?,
            "algo" => {
                let name = self.parse_name("expected algorithm name")?;
                let params = if self.is_op("{") {
                    Some(self.parse_json_obj_map()?)
                } else {
                    None
                };
                Step::Algo { name, params }
            }
            "asof" | "as_of" => Step::AsOf {
                at: self.parse_param_or_str()?,
            },
            "match" => self.parse_match_step()?,
            "near" => self.parse_near_step()?,
            "walk" => {
                let links = self.parse_names("expected link name in walk")?;
                let (start, options) = self.parse_walk_rest(links, true)?;
                Step::Walk(WalkStep { start, options })
            }
            "with" => self.parse_with_step()?,
            "set" => self.parse_set_step()?,
            "rows" => self.parse_rows_step()?,
            "returning" => {
                let columns = if self.eat_op("*") {
                    vec!["*".to_string()]
                } else {
                    self.parse_names("expected column name in returning")?
                };
                Step::Returning { columns }
            }
            _ => return Ok(None),
        };
        Ok(Some(step))
    }

    fn mark_clause(seen: &mut u32, bit: u32, span: Span) -> ParseRes<()> {
        if *seen & bit != 0 {
            return Err(err_box(
                ErrorKind::BadShape,
                span,
                "repeated clause in step",
            ));
        }
        *seen |= bit;
        Ok(())
    }

    fn parse_select_step(&mut self) -> ParseRes<Step> {
        let is_except = self.is_word("except")
            && match &self.peek(1).kind {
                TokKind::Word(w) => !w.eq_ignore_ascii_case("as"),
                TokKind::Str(_) | TokKind::Raw(_) | TokKind::Lit(_) => true,
                _ => false,
            };
        if is_except {
            self.next();
            return Ok(Step::Project {
                spec: ProjectSpec::Drop(self.parse_names("expected column name in select except")?),
            });
        }
        let mut items = Vec::new();
        loop {
            if self.eat_op("*") {
                items.push(SelectItem::All { alias: None });
            } else {
                let name = self.parse_name("expected column name in select")?;
                if self.eat_op("=") {
                    items.push(SelectItem::Expr {
                        expr: self.parse_raw()?,
                        alias: name,
                    });
                } else if self.eat_word("as") {
                    items.push(SelectItem::Field {
                        field: name,
                        alias: Some(self.parse_name("expected alias after 'as'")?),
                    });
                } else {
                    items.push(SelectItem::Field {
                        field: name,
                        alias: None,
                    });
                }
            }
            if !self.eat_op(",") {
                return Ok(Step::Project {
                    spec: ProjectSpec::Select(items),
                });
            }
        }
    }

    fn parse_rename_step(&mut self) -> ParseRes<Step> {
        let mut map = Vec::new();
        let mut old_seen = BTreeSet::new();
        let mut new_seen = BTreeSet::new();
        loop {
            let (old, old_span) = self.parse_name_span("expected column name in rename")?;
            self.need_op("->", "expected '->' in rename")?;
            let (new, new_span) = self.parse_name_span("expected target name in rename")?;
            if !old_seen.insert(old.clone()) {
                return Err(err_box(
                    ErrorKind::NameTaken,
                    old_span,
                    "duplicate source column name in rename",
                ));
            }
            if !new_seen.insert(new.clone()) {
                return Err(err_box(
                    ErrorKind::NameTaken,
                    new_span,
                    "duplicate target column name in rename",
                ));
            }
            map.push((old, new));
            if !self.eat_op(",") {
                return Ok(Step::Rename { map });
            }
        }
    }

    fn parse_compute_step(&mut self) -> ParseRes<Step> {
        let target = self.parse_name("expected target name in compute")?;
        self.need_op("=", "expected '=' in compute")?;
        let source = if self.eat_word("formula") {
            ComputeSource::Formula(self.parse_raw()?)
        } else {
            self.check_cur_lex_err()?;
            match self.peek(0).kind.clone() {
                TokKind::Int(n) => {
                    let tok = self.next();
                    ComputeSource::Expr(Expr {
                        source: n.to_string(),
                        at: Some(Place::Text(tok.span)),
                    })
                }
                TokKind::Float(f) => {
                    let tok = self.next();
                    let mut buf = String::new();
                    json_codec::format_float(&mut buf, f);
                    ComputeSource::Expr(Expr {
                        source: buf,
                        at: Some(Place::Text(tok.span)),
                    })
                }
                TokKind::Str(s) => {
                    let tok = self.next();
                    Self::non_empty_compute_str(s.to_string(), tok.span)?
                }
                TokKind::Lit(s) => {
                    let tok = self.next();
                    Self::non_empty_compute_str(s, tok.span)?
                }
                _ => ComputeSource::Expr(self.parse_raw()?),
            }
        };
        Ok(Step::Compute { target, source })
    }

    fn parse_sheet_step(&mut self) -> ParseRes<Step> {
        let mut formulas = Vec::new();
        loop {
            let target = self.parse_name("expected formula name in sheet")?;
            self.need_op("=", "expected '=' in sheet formula")?;
            let reduce = self.eat_word("reduce");
            let expr = self.parse_raw()?;
            formulas.push(SheetFormula {
                target,
                reduce,
                expr,
            });
            if !self.eat_op(",") {
                break;
            }
        }
        let mut on_error = SheetErrorMode::Fail;
        let mut column_budget_bytes = None;
        let mut seen = 0u32;
        loop {
            let span = self.peek(0).span;
            if self.eat_word("onerror") {
                Self::mark_clause(&mut seen, 1, span)?;
                on_error = if self.eat_word("fail") {
                    SheetErrorMode::Fail
                } else if self.eat_word("null") {
                    SheetErrorMode::Null
                } else {
                    return Err(self.bad_cur("expected 'fail' or 'null' after 'onError'"));
                };
            } else if self.eat_word("budget") {
                Self::mark_clause(&mut seen, 2, span)?;
                column_budget_bytes = Some(self.parse_param_or_i64()?);
            } else {
                break;
            }
        }
        Ok(Step::Sheet {
            formulas,
            on_error,
            column_budget_bytes,
        })
    }

    fn parse_transform_step(&mut self) -> ParseRes<Step> {
        let mut items = Vec::new();
        loop {
            let target = self.parse_name("expected target name in transform")?;
            if self.eat_word("from") {
                items.push(TransformItem::Copy {
                    target,
                    from: self.parse_name("expected source column after 'from'")?,
                });
            } else {
                self.need_op("=", "expected '=' or 'from' in transform")?;
                items.push(TransformItem::Expr {
                    target,
                    expr: self.parse_raw()?,
                });
            }
            if !self.eat_op(",") {
                break;
            }
        }
        let mut drop = Vec::new();
        let mut replace = false;
        let mut seen = 0u32;
        loop {
            let span = self.peek(0).span;
            if self.eat_word("drop") {
                Self::mark_clause(&mut seen, 1, span)?;
                drop = self.parse_names("expected column name after 'drop'")?;
            } else if self.eat_word("replace") {
                Self::mark_clause(&mut seen, 2, span)?;
                replace = true;
            } else {
                break;
            }
        }
        Ok(Step::Transform {
            items,
            drop,
            replace,
        })
    }

    fn parse_cast_step(&mut self) -> ParseRes<Step> {
        let mut casts = Vec::new();
        loop {
            let field = self.parse_name("expected column name in cast")?;
            self.need_word("to", "expected 'to' in cast")?;
            let to = if self.eat_word("int") {
                CastType::Int
            } else if self.eat_word("float") {
                CastType::Float
            } else if self.eat_word("bool") {
                CastType::Bool
            } else if self.eat_word("string") {
                CastType::String
            } else if self.eat_word("timestamp") {
                CastType::Timestamp
            } else {
                return Err(self.bad_cur("expected cast target type"));
            };
            let on_error = if self.eat_word("or") {
                if self.eat_word("null") {
                    Some(CastErrorMode::Null)
                } else if self.eat_word("skip") {
                    Some(CastErrorMode::Skip)
                } else if self.eat_word("fail") {
                    Some(CastErrorMode::Fail)
                } else {
                    return Err(self.bad_cur("expected 'null', 'skip', or 'fail' after 'or'"));
                }
            } else {
                None
            };
            casts.push(CastSpec {
                field,
                to,
                on_error,
            });
            if !self.eat_op(",") {
                return Ok(Step::Cast { casts });
            }
        }
    }

    fn parse_drop_nulls_step(&mut self) -> ParseRes<Step> {
        if is_boundary_kind(&self.peek(0).kind) {
            return Ok(Step::DropNulls {
                columns: Vec::new(),
                any: true,
            });
        }
        let columns = if self.eat_op("*") {
            Vec::new()
        } else {
            self.parse_names("expected column name in dropNulls")?
        };
        let any = if self.eat_word("any") {
            true
        } else {
            !self.eat_word("all")
        };
        Ok(Step::DropNulls { columns, any })
    }

    fn parse_fill_nulls_step(&mut self) -> ParseRes<Step> {
        let columns = if self.is_word("with") || self.is_word("method") {
            Vec::new()
        } else {
            self.parse_names("expected column name in fillNulls")?
        };
        let mut method = FillMethod::Value;
        let mut value = None;
        if self.eat_word("with") {
            value = Some(self.parse_value_operand(true)?);
        } else {
            self.need_word("method", "expected 'with' or 'method' in fillNulls")?;
            let tok = self.next_checked()?;
            let TokKind::Word(m) = tok.kind else {
                return Err(missing_or_unexpected(
                    &tok.kind,
                    tok.span,
                    "expected fillNulls method name",
                ));
            };
            method = match m.to_ascii_lowercase().as_str() {
                "value" => FillMethod::Value,
                "zero" => FillMethod::Zero,
                "mean" => FillMethod::Mean,
                "lastvalue" => FillMethod::LastValue,
                "nextvalue" => FillMethod::NextValue,
                _ => {
                    return Err(err_box(
                        ErrorKind::UnknownWord,
                        tok.span,
                        "unknown fillNulls method",
                    ));
                }
            };
            if self.eat_word("value") {
                value = Some(self.parse_value_operand(true)?);
            }
        }
        let mut partition_by = Vec::new();
        let mut order_by = Vec::new();
        let mut seen = 0u32;
        loop {
            let span = self.peek(0).span;
            if self.eat_word("partitionby") {
                Self::mark_clause(&mut seen, 1, span)?;
                partition_by = self.parse_names("expected column name after 'partitionBy'")?;
            } else if self.eat_word("orderby") {
                Self::mark_clause(&mut seen, 2, span)?;
                order_by = self.parse_order()?;
            } else {
                break;
            }
        }
        Ok(Step::FillNulls {
            columns,
            method,
            value,
            partition_by,
            order_by,
        })
    }

    fn parse_flatten_step(&mut self) -> ParseRes<Step> {
        let field = self.parse_name("expected field name in flatten")?;
        let mut alias = None;
        let mut index_as = None;
        let mut preserve_empty = false;
        let mut seen = 0u32;
        loop {
            let span = self.peek(0).span;
            if self.eat_word("as") {
                Self::mark_clause(&mut seen, 1, span)?;
                alias = Some(self.parse_name("expected alias after 'as'")?);
            } else if self.eat_word("index") {
                Self::mark_clause(&mut seen, 2, span)?;
                index_as = Some(self.parse_name("expected column name after 'index'")?);
            } else if self.eat_word("keepempty") {
                Self::mark_clause(&mut seen, 4, span)?;
                preserve_empty = true;
            } else {
                break;
            }
        }
        Ok(Step::Flatten {
            field,
            alias,
            index_as,
            preserve_empty,
        })
    }

    fn parse_unnest_object_step(&mut self) -> ParseRes<Step> {
        let field = self.parse_name("expected field name in unnestObject")?;
        let mut prefix = None;
        let mut drop = false;
        let mut seen = 0u32;
        loop {
            let span = self.peek(0).span;
            if self.eat_word("prefix") {
                Self::mark_clause(&mut seen, 1, span)?;
                prefix = Some(self.parse_name("expected prefix after 'prefix'")?);
            } else if self.eat_word("drop") {
                Self::mark_clause(&mut seen, 2, span)?;
                drop = true;
            } else {
                break;
            }
        }
        Ok(Step::UnnestObject {
            field,
            prefix,
            drop,
        })
    }

    fn parse_nest_step(&mut self) -> ParseRes<Step> {
        self.need_word("by", "nest requires 'by'")?;
        let by = self.parse_names("expected column name after 'by'")?;
        self.need_word("into", "nest requires 'into'")?;
        let into = self.parse_name("expected target name after 'into'")?;
        let include = if self.eat_word("include") {
            self.parse_names("expected column name after 'include'")?
        } else {
            Vec::new()
        };
        Ok(Step::Nest { by, into, include })
    }

    fn parse_pivot_step(&mut self) -> ParseRes<Step> {
        let column_key = self.parse_name("expected column key in pivot")?;
        self.need_op(",", "expected ',' in pivot")?;
        let (val_name, val_span) = self.parse_name_span("expected value field in pivot")?;
        let (aggregate, value_field) = if self.eat_op("(") {
            let agg = match val_name.to_ascii_lowercase().as_str() {
                "sum" => PivotFn::Sum,
                "avg" => PivotFn::Avg,
                "count" => PivotFn::Count,
                "min" => PivotFn::Min,
                "max" => PivotFn::Max,
                "first" => PivotFn::First,
                "last" => PivotFn::Last,
                _ => {
                    return Err(err_box(
                        ErrorKind::UnknownFunction,
                        val_span,
                        "unknown pivot aggregate function",
                    ));
                }
            };
            let inner = self.parse_name("expected value field in pivot aggregate")?;
            self.need_op(")", "expected ')' in pivot aggregate")?;
            (agg, inner)
        } else {
            (PivotFn::First, val_name)
        };
        let row_keys = if self.eat_word("for") {
            self.parse_names("expected row key column after 'for'")?
        } else if self.eat_word("single") {
            Vec::new()
        } else {
            return Err(self.bad_cur("pivot requires 'for' or 'single'"));
        };
        let mut fill_value = None;
        let mut prefix = None;
        let mut seen = 0u32;
        loop {
            let span = self.peek(0).span;
            if self.eat_word("fill") {
                Self::mark_clause(&mut seen, 1, span)?;
                fill_value = Some(self.parse_value_operand(true)?);
            } else if self.eat_word("prefix") {
                Self::mark_clause(&mut seen, 2, span)?;
                prefix = Some(self.parse_name("expected prefix after 'prefix'")?);
            } else {
                break;
            }
        }
        Ok(Step::Pivot {
            row_keys,
            column_key,
            value_field,
            aggregate,
            fill_value,
            prefix,
        })
    }

    fn parse_unpivot_step(&mut self) -> ParseRes<Step> {
        let value_cols = if self.is_word("to") && matches!(self.peek(1).kind, TokKind::Op("(")) {
            Vec::new()
        } else {
            self.parse_names("expected value column in unpivot")?
        };
        self.need_word("to", "unpivot requires 'to'")?;
        self.need_op("(", "expected '(' after 'to' in unpivot")?;
        let name_as = self.parse_name("expected name output column")?;
        self.need_op(",", "expected ',' in unpivot 'to'")?;
        let value_as = self.parse_name("expected value output column")?;
        self.need_op(")", "expected ')' in unpivot 'to'")?;
        let id_cols = if self.eat_word("keep") {
            self.parse_names("expected column name after 'keep'")?
        } else {
            Vec::new()
        };
        Ok(Step::Unpivot {
            id_cols,
            value_cols,
            name_as,
            value_as,
        })
    }

    fn parse_dedupe_step(&mut self) -> ParseRes<Step> {
        self.eat_word("by");
        let by = self.parse_names("expected key column in dedupe")?;
        let mut keep = DedupeKeep::First;
        let mut order_by = Vec::new();
        let mut seen = 0u32;
        loop {
            let span = self.peek(0).span;
            if self.eat_word("keep") {
                Self::mark_clause(&mut seen, 1, span)?;
                keep = if self.eat_word("first") {
                    DedupeKeep::First
                } else if self.eat_word("last") {
                    DedupeKeep::Last
                } else {
                    return Err(self.bad_cur("expected 'first' or 'last' after 'keep'"));
                };
            } else if self.eat_word("orderby") {
                Self::mark_clause(&mut seen, 2, span)?;
                order_by = self.parse_order()?;
            } else {
                break;
            }
        }
        Ok(Step::Dedupe { by, keep, order_by })
    }

    fn parse_sample_step(&mut self) -> ParseRes<Step> {
        let size = if self.eat_word("ratio") {
            SampleSize::Ratio(self.parse_param_or_f64()?)
        } else {
            SampleSize::Count(self.parse_param_or_i64()?)
        };
        let mut seed = None;
        let mut method = None;
        let mut seen = 0u32;
        loop {
            let span = self.peek(0).span;
            if self.eat_word("seed") {
                Self::mark_clause(&mut seen, 1, span)?;
                seed = Some(self.parse_param_or_i64()?);
            } else if self.eat_word("method") {
                Self::mark_clause(&mut seen, 2, span)?;
                method = Some(if self.eat_word("random") {
                    SampleMethod::Random
                } else if self.eat_word("systematic") {
                    SampleMethod::Systematic
                } else {
                    return Err(self.bad_cur("expected 'random' or 'systematic' after 'method'"));
                });
            } else {
                break;
            }
        }
        Ok(Step::Sample { size, seed, method })
    }

    fn parse_assert_step(&mut self) -> ParseRes<Step> {
        let expr = self.parse_raw()?;
        let mut scope = AssertScope::Row;
        let mut message = None;
        let mut seen = 0u32;
        loop {
            let span = self.peek(0).span;
            if self.eat_word("overall") {
                Self::mark_clause(&mut seen, 1, span)?;
                scope = AssertScope::Overall;
            } else if self.eat_word("message") {
                Self::mark_clause(&mut seen, 2, span)?;
                message = Some(self.parse_param_or_str()?);
            } else {
                break;
            }
        }
        Ok(Step::Assert {
            expr,
            scope,
            message,
        })
    }

    fn parse_time_bucket_step(&mut self) -> ParseRes<Step> {
        let field = self.parse_name("expected field name in timeBucket")?;
        self.need_word("by", "timeBucket requires 'by'")?;
        let interval = self.parse_param_or_str()?;
        self.need_word("as", "timeBucket requires 'as'")?;
        let target = self.parse_name("expected target column name in timeBucket")?;
        let mut tz = None;
        let mut origin = None;
        let mut seen = 0u32;
        loop {
            let span = self.peek(0).span;
            if self.eat_word("tz") {
                Self::mark_clause(&mut seen, 1, span)?;
                tz = Some(self.parse_param_or_str()?);
            } else if self.eat_word("origin") {
                Self::mark_clause(&mut seen, 2, span)?;
                origin = Some(self.parse_param_or_str()?);
            } else {
                break;
            }
        }
        Ok(Step::TimeBucket {
            field,
            interval,
            target,
            tz,
            origin,
        })
    }

    fn parse_gapfill_step(&mut self) -> ParseRes<Step> {
        let field = self.parse_name("expected field name in gapfill")?;
        self.need_word("by", "gapfill requires 'by'")?;
        let interval = self.parse_param_or_str()?;
        let mut start = None;
        let mut end = None;
        let mut method = None;
        let mut value = None;
        let mut group_by = Vec::new();
        let mut carry = Vec::new();
        let mut seen = 0u32;
        loop {
            let span = self.peek(0).span;
            if self.eat_word("start") {
                Self::mark_clause(&mut seen, 1, span)?;
                start = Some(self.parse_param_or_str()?);
            } else if self.eat_word("end") {
                Self::mark_clause(&mut seen, 2, span)?;
                end = Some(self.parse_param_or_str()?);
            } else if self.eat_word("method") {
                Self::mark_clause(&mut seen, 4, span)?;
                method = Some(if self.eat_word("null") {
                    GapfillMethod::Null
                } else if self.eat_word("zero") {
                    GapfillMethod::Zero
                } else if self.eat_word("lastvalue") {
                    GapfillMethod::LastValue
                } else {
                    return Err(self.bad_cur("expected 'null', 'zero', or 'lastValue'"));
                });
            } else if self.eat_word("with") {
                Self::mark_clause(&mut seen, 4, span)?;
                method = Some(GapfillMethod::Value);
                value = Some(self.parse_value_operand(true)?);
            } else if self.eat_word("groupby") {
                Self::mark_clause(&mut seen, 16, span)?;
                group_by = self.parse_names("expected column name after 'groupBy'")?;
            } else if self.eat_word("carry") {
                Self::mark_clause(&mut seen, 32, span)?;
                carry = self.parse_names("expected column name after 'carry'")?;
            } else {
                break;
            }
        }
        Ok(Step::Gapfill {
            field,
            interval,
            start,
            end,
            to: None,
            method,
            value,
            group_by,
            carry,
        })
    }

    fn parse_aggregate_step(&mut self) -> ParseRes<Step> {
        let mut aggs = Vec::new();
        loop {
            let mut field = None;
            let mut expr = None;
            let mut args = Vec::new();
            let func = if self.is_agg_expr_start() {
                self.next();
                expr = Some(self.parse_raw()?);
                "EXPR".to_string()
            } else {
                let (fn_name, fn_span) =
                    self.parse_name_span("expected aggregate function name")?;
                let upper = fn_name.to_ascii_uppercase();
                if !AGG_FUNCS.contains(&upper.as_str()) {
                    return Err(err_box(
                        ErrorKind::UnknownFunction,
                        fn_span,
                        "unknown aggregate function",
                    ));
                }
                self.need_op("(", "expected '(' after aggregate function")?;
                if self.is_agg_expr_start() {
                    self.next();
                    expr = Some(self.parse_raw()?);
                } else if self.eat_op("*") {
                    field = Some("*".to_string());
                } else {
                    field = Some(self.parse_name("expected field name or '*' in aggregate")?);
                }
                while self.eat_op(",") {
                    if self.is_agg_expr_start() {
                        let span = self.peek(0).span;
                        if expr.is_some() {
                            return Err(err_box(
                                ErrorKind::BadShape,
                                span,
                                "duplicate expr in aggregate",
                            ));
                        }
                        self.next();
                        expr = Some(self.parse_raw()?);
                    } else {
                        args.push(self.parse_value_operand(false)?);
                    }
                }
                self.need_op(")", "expected ')' to close aggregate arguments")?;
                upper
            };
            self.need_word("as", "aggregate requires 'as'")?;
            let target = self.parse_name("expected output column name after 'as'")?;
            aggs.push(AggSpec {
                func,
                field,
                expr,
                args,
                target,
            });
            if !self.eat_op(",") {
                break;
            }
        }
        let keys = if self.eat_word("by") {
            self.parse_names("expected group key after 'by'")?
        } else {
            Vec::new()
        };
        Ok(Step::Aggregate { keys, aggs })
    }

    fn parse_histogram_step(&mut self) -> ParseRes<Step> {
        let field = self.parse_name("expected field name in histogram")?;
        if !self.eat_op(",") {
            self.need_word("bins", "histogram requires 'bins' or ','")?;
        }
        let bins = self.parse_param_or_i64()?;
        let mut min = None;
        let mut max = None;
        let mut as_count = None;
        let mut as_start = None;
        let mut as_end = None;
        let mut seen = 0u32;
        loop {
            let span = self.peek(0).span;
            if self.eat_word("min") {
                Self::mark_clause(&mut seen, 1, span)?;
                min = Some(self.parse_param_or_f64()?);
            } else if self.eat_word("max") {
                Self::mark_clause(&mut seen, 2, span)?;
                max = Some(self.parse_param_or_f64()?);
            } else if self.eat_word("count") {
                Self::mark_clause(&mut seen, 4, span)?;
                as_count = Some(self.parse_name("expected count column name")?);
            } else if self.eat_word("start") {
                Self::mark_clause(&mut seen, 8, span)?;
                as_start = Some(self.parse_name("expected start column name")?);
            } else if self.eat_word("end") {
                Self::mark_clause(&mut seen, 16, span)?;
                as_end = Some(self.parse_name("expected end column name")?);
            } else {
                break;
            }
        }
        Ok(Step::Histogram {
            field,
            bins,
            min,
            max,
            as_count,
            as_start,
            as_end,
        })
    }

    fn parse_window_step(&mut self) -> ParseRes<Step> {
        let (fn_name, fn_span) = self.parse_name_span("expected window function name")?;
        let func = fn_name.to_ascii_lowercase();
        if !matches!(
            func.as_str(),
            "row_number" | "rank" | "dense_rank" | "lag" | "lead" | "first_value" | "last_value"
        ) {
            return Err(err_box(
                ErrorKind::UnknownFunction,
                fn_span,
                "unknown window function",
            ));
        }
        self.need_op("(", "expected '(' after window function")?;
        let mut field = None;
        let mut offset = None;
        let mut default = None;
        if !self.is_op(")") {
            field = Some(self.parse_name("expected field name in window")?);
            let mut arg_seen = 0u32;
            while self.eat_op(",") {
                let span = self.peek(0).span;
                if self.eat_word("offset") {
                    Self::mark_clause(&mut arg_seen, 1, span)?;
                    offset = Some(self.parse_param_or_i64()?);
                } else if self.eat_word("default") {
                    Self::mark_clause(&mut arg_seen, 2, span)?;
                    default = Some(self.parse_value_operand(true)?);
                } else {
                    return Err(self.bad_cur("expected 'offset' or 'default' in window"));
                }
            }
        }
        self.need_op(")", "expected ')' in window")?;
        let mut partition_by = Vec::new();
        let mut order_by = Vec::new();
        if self.eat_word("over") {
            self.need_op("(", "expected '(' after 'over'")?;
            let mut seen = 0u32;
            loop {
                let span = self.peek(0).span;
                if self.eat_word("partitionby") {
                    Self::mark_clause(&mut seen, 1, span)?;
                    partition_by = self.parse_names("expected column name after 'partitionBy'")?;
                } else if self.eat_word("orderby") {
                    Self::mark_clause(&mut seen, 2, span)?;
                    order_by = self.parse_order()?;
                } else {
                    break;
                }
            }
            self.need_op(")", "expected ')' to close over clause")?;
        }
        self.need_word("as", "window requires 'as'")?;
        let target = self.parse_name("expected output column name after 'as'")?;
        Ok(Step::Window {
            func,
            field,
            offset,
            default,
            partition_by,
            order_by,
            target,
        })
    }

    fn parse_join_on(&mut self) -> ParseRes<JoinOn> {
        self.need_word("on", "expected 'on' in join")?;
        let left = self.parse_name("expected left key in join 'on'")?;
        self.need_op("==", "expected '==' in join 'on'")?;
        let right = self.parse_name("expected right key in join 'on'")?;
        Ok(JoinOn { left, right })
    }

    fn try_parse_side_clause(
        &mut self,
        side: &mut JoinSide,
        seen: &mut u32,
        span: Span,
    ) -> ParseRes<bool> {
        if self.eat_word("as") {
            Self::mark_clause(seen, 1, span)?;
            side.alias = Some(self.parse_name("expected alias after 'as'")?);
            Ok(true)
        } else if self.eat_word("select") {
            Self::mark_clause(seen, 2, span)?;
            side.select = self.parse_names("expected column name after 'select'")?;
            Ok(true)
        } else if self.eat_word("where") {
            Self::mark_clause(seen, 4, span)?;
            self.need_op("(", "expected '(' after 'where'")?;
            side.filter = Some(self.parse_condition()?);
            self.need_op(")", "expected ')' after join where condition")?;
            Ok(true)
        } else if self.eat_word("limit") {
            Self::mark_clause(seen, 8, span)?;
            side.limit = Some(self.parse_param_or_i64()?);
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn parse_lookup_step(&mut self) -> ParseRes<Step> {
        let dataset = self.parse_name("expected dataset name in lookup")?;
        let on = self.parse_join_on()?;
        let mut side = empty_join_side();
        let mut mode = LookupMode::Left;
        let mut cache_ttl_ms = None;
        let mut seen = 0u32;
        loop {
            let span = self.peek(0).span;
            if self.try_parse_side_clause(&mut side, &mut seen, span)? {
                continue;
            }
            if self.eat_word("left") {
                Self::mark_clause(&mut seen, 16, span)?;
                mode = LookupMode::Left;
            } else if self.eat_word("inner") {
                Self::mark_clause(&mut seen, 16, span)?;
                mode = LookupMode::Inner;
            } else if self.eat_word("cache") {
                Self::mark_clause(&mut seen, 32, span)?;
                cache_ttl_ms = Some(self.parse_param_or_i64()?);
            } else {
                break;
            }
        }
        Ok(Step::Lookup {
            dataset,
            on,
            mode,
            side,
            cache_ttl_ms,
        })
    }

    fn parse_join_step(&mut self) -> ParseRes<Step> {
        let join_type = if self.eat_word("inner") {
            JoinType::Inner
        } else if self.eat_word("left") {
            JoinType::Left
        } else if self.eat_word("right") {
            JoinType::Right
        } else if self.eat_word("full") {
            JoinType::Full
        } else {
            return Err(self.bad_cur("expected join type (inner, left, right, or full)"));
        };
        let dataset = self.parse_name("expected dataset name in join")?;
        let on = self.parse_join_on()?;
        let mut side = empty_join_side();
        let mut seen = 0u32;
        loop {
            let span = self.peek(0).span;
            if !self.try_parse_side_clause(&mut side, &mut seen, span)? {
                break;
            }
        }
        Ok(Step::Join {
            join_type,
            dataset,
            on,
            side,
        })
    }

    fn parse_asof_join_step(&mut self) -> ParseRes<Step> {
        let dataset = self.parse_name("expected dataset name in asofJoin")?;
        let on = self.parse_join_on()?;
        let (left_key, right_key) = if self.eat_word("by") {
            let lk = self.parse_name("expected left key in asofJoin 'by'")?;
            self.need_op("==", "expected '==' in asofJoin 'by'")?;
            let rk = self.parse_name("expected right key in asofJoin 'by'")?;
            (Some(lk), Some(rk))
        } else {
            (None, None)
        };
        let mut side = empty_join_side();
        let mut direction = None;
        let mut tolerance = None;
        let mut seen = 0u32;
        loop {
            let span = self.peek(0).span;
            if self.try_parse_side_clause(&mut side, &mut seen, span)? {
                continue;
            }
            if self.eat_word("backward") {
                Self::mark_clause(&mut seen, 16, span)?;
                direction = Some(AsofDir::Backward);
            } else if self.eat_word("forward") {
                Self::mark_clause(&mut seen, 16, span)?;
                direction = Some(AsofDir::Forward);
            } else if self.eat_word("nearest") {
                Self::mark_clause(&mut seen, 16, span)?;
                direction = Some(AsofDir::Nearest);
            } else if self.eat_word("tolerance") {
                Self::mark_clause(&mut seen, 32, span)?;
                tolerance = Some(self.parse_param_or_str()?);
            } else {
                break;
            }
        }
        Ok(Step::AsofJoin {
            dataset,
            left_time: on.left,
            right_time: on.right,
            left_key,
            right_key,
            direction,
            tolerance,
            side,
        })
    }

    fn parse_cross_join_step(&mut self) -> ParseRes<Step> {
        let dataset = self.parse_name("expected dataset name in crossJoin")?;
        let mut side = empty_join_side();
        let mut seen = 0u32;
        loop {
            let span = self.peek(0).span;
            if !self.try_parse_side_clause(&mut side, &mut seen, span)? {
                break;
            }
        }
        Ok(Step::CrossJoin { dataset, side })
    }

    fn parse_call_function_step(&mut self) -> ParseRes<Step> {
        let name = self.parse_name("expected function name in callFunction")?;
        let mut mode = CallMode::PerRow;
        let mut pure = false;
        let mut raw_args: Option<(DocValue, Span)> = None;
        let mut literal_args = false;
        let mut alias = None;
        let mut seen = 0u32;
        loop {
            let span = self.peek(0).span;
            if self.eat_word("mode") {
                Self::mark_clause(&mut seen, 1, span)?;
                mode = if self.eat_word("perrow") {
                    CallMode::PerRow
                } else if self.eat_word("batch") {
                    CallMode::Batch
                } else {
                    return Err(self.bad_cur("expected 'perRow' or 'batch' after 'mode'"));
                };
            } else if self.eat_word("pure") {
                Self::mark_clause(&mut seen, 2, span)?;
                pure = true;
            } else if self.eat_word("args") {
                Self::mark_clause(&mut seen, 4, span)?;
                raw_args = Some(self.parse_json_obj_doc()?);
            } else if self.eat_word("literal") {
                Self::mark_clause(&mut seen, 8, span)?;
                literal_args = true;
            } else if self.eat_word("as") {
                Self::mark_clause(&mut seen, 16, span)?;
                alias = Some(self.parse_name("expected alias after 'as'")?);
            } else {
                break;
            }
        }
        let args = if let Some((doc, args_span)) = raw_args {
            self.decode_doc(args_span, |r| {
                r.parse_call_args(&doc, literal_args, "/args")
            })?
        } else {
            Vec::new()
        };
        Ok(Step::CallFunction {
            name,
            args,
            alias,
            mode,
            pure,
            literal_args,
        })
    }

    fn parse_call_app_step(&mut self) -> ParseRes<Step> {
        let app_id = self.parse_name("expected app id in callApp")?;
        let method = if self.eat_op(".") {
            Some(self.parse_name("expected method name after '.' in callApp")?)
        } else {
            None
        };
        let payload = if self.is_op("{") {
            Some(self.parse_json_obj_map()?)
        } else {
            None
        };
        let mut capability = None;
        let mut batch = true;
        let mut dataset = None;
        let mut seen = 0u32;
        loop {
            let span = self.peek(0).span;
            if self.eat_word("capability") {
                Self::mark_clause(&mut seen, 1, span)?;
                capability = Some(self.parse_name("expected capability name")?);
            } else if self.eat_word("each") {
                Self::mark_clause(&mut seen, 2, span)?;
                batch = false;
            } else if self.eat_word("dataset") {
                Self::mark_clause(&mut seen, 4, span)?;
                dataset = Some(self.parse_name("expected dataset name")?);
            } else {
                break;
            }
        }
        Ok(Step::CallApp {
            app_id,
            method,
            payload,
            capability,
            batch,
            dataset,
        })
    }

    fn parse_match_step(&mut self) -> ParseRes<Step> {
        let columns = self.parse_names("expected column name in match")?;
        self.need_word("for", "match requires 'for'")?;
        let query = self.parse_param_or_str()?;
        let mut alias = None;
        let mut seen = 0u32;
        while self.eat_word("as") {
            Self::mark_clause(&mut seen, 1, self.peek(0).span)?;
            alias = Some(self.parse_name("expected alias after 'as'")?);
        }
        Ok(Step::Match {
            columns,
            query,
            alias,
        })
    }

    fn parse_near_step(&mut self) -> ParseRes<Step> {
        let field = self.parse_name("expected field name in near")?;
        self.need_word("to", "near requires 'to'")?;
        let target = if self.eat_op("[") {
            let mut vec = Vec::new();
            if !self.is_op("]") {
                loop {
                    vec.push(self.parse_param_or_f64()?);
                    if !self.eat_op(",") {
                        break;
                    }
                }
            }
            self.need_op("]", "expected ']' to close vector in near")?;
            NearTarget::Vector(vec)
        } else if self.eat_word("point") {
            self.need_op("(", "expected '(' after 'point'")?;
            let lat = self.parse_param_or_f64()?;
            self.need_op(",", "expected ',' in point")?;
            let lon = self.parse_param_or_f64()?;
            self.need_op(")", "expected ')' in point")?;
            NearTarget::Point(Point { lat, lon })
        } else {
            match self.parse_param_or_str()? {
                ParamOr::Param(p) => NearTarget::Param(p),
                ParamOr::Value(s) => NearTarget::Text(s),
            }
        };
        let mut within = None;
        let mut alias = None;
        let mut seen = 0u32;
        loop {
            let span = self.peek(0).span;
            if self.eat_word("within") {
                Self::mark_clause(&mut seen, 1, span)?;
                within = Some(self.parse_param_or_f64()?);
            } else if self.eat_word("as") {
                Self::mark_clause(&mut seen, 2, span)?;
                alias = Some(self.parse_name("expected alias after 'as'")?);
            } else {
                break;
            }
        }
        Ok(Step::Near {
            field,
            target,
            within,
            alias,
        })
    }

    fn parse_walk_rest(
        &mut self,
        links: Vec<String>,
        allow_from: bool,
    ) -> ParseRes<(Option<WalkStart>, WalkOptions)> {
        let mut start = None;
        let mut direction = None;
        let mut to = None;
        let mut depth_from = None;
        let mut depth = None;
        let mut rule = None;
        let mut path = false;
        let mut budget = None;
        let mut alias = None;
        let mut seen = 0u32;
        loop {
            let span = self.peek(0).span;
            if self.eat_word("out") {
                Self::mark_clause(&mut seen, 1, span)?;
                direction = Some(WalkDir::Out);
            } else if self.eat_word("in") {
                Self::mark_clause(&mut seen, 1, span)?;
                direction = Some(WalkDir::In);
            } else if self.eat_word("both") {
                Self::mark_clause(&mut seen, 1, span)?;
                direction = Some(WalkDir::Both);
            } else if allow_from && self.eat_word("from") {
                Self::mark_clause(&mut seen, 2, span)?;
                let table = self.parse_name("expected table name in walk 'from'")?;
                self.need_op("(", "expected '(' in walk 'from'")?;
                let mut ids = vec![self.parse_value_operand(false)?];
                while self.eat_op(",") {
                    ids.push(self.parse_value_operand(false)?);
                }
                self.need_op(")", "expected ')' in walk 'from'")?;
                start = Some(WalkStart { table, ids });
            } else if self.eat_word("to") {
                Self::mark_clause(&mut seen, 4, span)?;
                to = Some(self.parse_name("expected table name after 'to'")?);
            } else if self.eat_word("depth") {
                Self::mark_clause(&mut seen, 8, span)?;
                let first = self.parse_param_or_i64()?;
                if self.eat_word("to") {
                    depth_from = Some(first);
                    depth = Some(self.parse_param_or_i64()?);
                } else {
                    depth = Some(first);
                }
            } else if self.eat_word("rule") {
                Self::mark_clause(&mut seen, 16, span)?;
                rule = Some(self.parse_name("expected rule name after 'rule'")?);
            } else if self.eat_word("path") {
                Self::mark_clause(&mut seen, 32, span)?;
                path = true;
            } else if self.eat_word("budget") {
                Self::mark_clause(&mut seen, 64, span)?;
                let mut rows = None;
                let mut bytes = None;
                let mut ms = None;
                let mut budget_seen = 0u32;
                loop {
                    let bspan = self.peek(0).span;
                    if self.eat_word("rows") {
                        Self::mark_clause(&mut budget_seen, 1, bspan)?;
                        rows = Some(self.parse_param_or_i64()?);
                    } else if self.eat_word("bytes") {
                        Self::mark_clause(&mut budget_seen, 2, bspan)?;
                        bytes = Some(self.parse_param_or_i64()?);
                    } else if self.eat_word("ms") {
                        Self::mark_clause(&mut budget_seen, 4, bspan)?;
                        ms = Some(self.parse_param_or_i64()?);
                    } else {
                        break;
                    }
                }
                if budget_seen == 0 {
                    return Err(self.bad_cur("expected 'rows', 'bytes', or 'ms' in budget"));
                }
                budget = Some(WalkBudget { rows, bytes, ms });
            } else if self.eat_word("as") {
                Self::mark_clause(&mut seen, 128, span)?;
                alias = Some(self.parse_name("expected alias after 'as'")?);
            } else {
                break;
            }
        }
        Ok((
            start,
            WalkOptions {
                links,
                direction,
                to,
                depth_from,
                depth,
                rule,
                path,
                budget,
                alias,
            },
        ))
    }

    fn parse_with_step(&mut self) -> ParseRes<Step> {
        let link = self.parse_name("expected link name in with")?;
        let mut side = empty_join_side();
        let mut order_by = Vec::new();
        let mut seen = 0u32;
        loop {
            let span = self.peek(0).span;
            if self.try_parse_side_clause(&mut side, &mut seen, span)? {
                continue;
            }
            if self.eat_word("orderby") {
                Self::mark_clause(&mut seen, 16, span)?;
                order_by = self.parse_order()?;
            } else {
                break;
            }
        }
        Ok(Step::With {
            link,
            alias: side.alias,
            select: side.select,
            filter: side.filter,
            order_by,
            limit: side.limit,
        })
    }

    fn parse_set_step(&mut self) -> ParseRes<Step> {
        let mut assignments = Vec::new();
        let mut seen_cols = BTreeSet::new();
        loop {
            let (col, col_span) = self.parse_name_span("expected column name in set")?;
            self.need_op("=", "expected '=' in set")?;
            if !seen_cols.insert(col.clone()) {
                return Err(err_box(
                    ErrorKind::NameTaken,
                    col_span,
                    "duplicate column name in set",
                ));
            }
            let val = if matches!(self.peek(0).kind, TokKind::Raw(_)) {
                SetValue::Expr(self.parse_raw()?)
            } else if self.is_word("json") && matches!(self.peek(1).kind, TokKind::Op("{" | "[")) {
                self.next();
                let span = self.next().span;
                let doc = self.parse_json_at(span, false)?;
                SetValue::Json(doc_to_literal(&doc))
            } else if matches!(self.peek(0).kind, TokKind::Op("{" | "[")) {
                return Err(err_box(
                    ErrorKind::Unexpected,
                    self.peek(0).span,
                    "set requires 'json' before objects or lists",
                ));
            } else {
                SetValue::Operand(self.parse_value_operand(false)?)
            };
            assignments.push((col, val));
            if !self.eat_op(",") {
                return Ok(Step::Set { assignments });
            }
        }
    }

    fn parse_rows_step(&mut self) -> ParseRes<Step> {
        if let TokKind::Param(p) = self.peek(0).kind {
            let name = p.to_string();
            self.next();
            return Ok(Step::Rows {
                input: crate::plan::RowsInput::Param(name),
            });
        }
        if self.is_op("[") {
            let span = self.next().span;
            let doc = self.parse_json_at(span, false)?;
            let input = self.decode_doc(span, |r| r.parse_rows_input(&doc, "/rows"))?;
            return Ok(Step::Rows { input });
        }
        Err(self.bad_cur("expected row list or parameter in rows"))
    }
}

fn empty_join_side() -> JoinSide {
    JoinSide {
        alias: None,
        select: Vec::new(),
        filter: None,
        limit: None,
    }
}

fn parse_text_op(word: &str) -> Option<TextOp> {
    match word {
        "like" => Some(TextOp::Like),
        "not_like" => Some(TextOp::NotLike),
        "ilike" => Some(TextOp::ILike),
        "not_ilike" => Some(TextOp::NotILike),
        "contains" => Some(TextOp::Contains),
        "icontains" => Some(TextOp::IContains),
        "starts_with" => Some(TextOp::StartsWith),
        "ends_with" => Some(TextOp::EndsWith),
        "istarts_with" => Some(TextOp::IStartsWith),
        "iends_with" => Some(TextOp::IEndsWith),
        _ => None,
    }
}
