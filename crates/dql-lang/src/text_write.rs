//! Iterative canonical DQL text writer matching `spec/dql.md#the-standard-layout`.

use std::fmt::Write as _;

use crate::doc_read::parse_param_name;
use crate::doc_write::{DocBuilder, expand_to_doc, flag_or_list_to_doc};
use crate::error::{DqlError, ErrorKind};
use crate::json_codec::{self, DocValue};
use crate::plan::{
    AggSpec, AsofDir, AssertScope, CallMode, ComputeSource, DedupeKeep, FillMethod, GapfillMethod,
    Head, JoinSide, JoinType, LookupMode, NearTarget, PivotFn, Plan, ProjectSpec, RowsInput,
    SampleMethod, SampleSize, SelectItem, SetValue, SheetErrorMode, Source, Stage, Step,
    TransformItem, WalkDir, WalkOptions, WalkStart, WriteHead,
};
use crate::types::{
    CastErrorMode, CastType, CompareOp, Condition, InList, Literal, NullsOrder, Operand, OrderKey,
    OrderTarget, ParamOr, ParamType, SortDir, TestOp, TextOp,
};

/// All 106 reserved words from `spec/dql.md#the-standard-layout`, kept sorted for binary search.
const RESERVED_WORDS: [&str; 106] = [
    "all",
    "and",
    "any",
    "args",
    "as",
    "asc",
    "backward",
    "bins",
    "both",
    "budget",
    "by",
    "bytes",
    "cache",
    "capability",
    "carry",
    "count",
    "cross",
    "dataset",
    "delete",
    "depth",
    "desc",
    "drop",
    "each",
    "else",
    "end",
    "except",
    "expr",
    "false",
    "fill",
    "first",
    "for",
    "formula",
    "forward",
    "from",
    "full",
    "given",
    "groupby",
    "in",
    "include",
    "index",
    "inner",
    "insert",
    "interval",
    "into",
    "is",
    "json",
    "keep",
    "keepempty",
    "last",
    "left",
    "limit",
    "literal",
    "max",
    "message",
    "method",
    "min",
    "mode",
    "ms",
    "nearest",
    "not",
    "null",
    "nulls",
    "on",
    "onerror",
    "option",
    "or",
    "orderby",
    "origin",
    "out",
    "over",
    "overall",
    "param",
    "partitionby",
    "path",
    "per",
    "prefix",
    "pure",
    "ratio",
    "reads",
    "reduce",
    "replace",
    "returning",
    "right",
    "rows",
    "rule",
    "seed",
    "select",
    "set",
    "skip",
    "source",
    "start",
    "step",
    "then",
    "to",
    "tolerance",
    "true",
    "tz",
    "update",
    "upsert",
    "value",
    "via",
    "when",
    "where",
    "with",
    "within",
    "writes",
];

/// Writes a `Plan` in the canonical DQL text layout from `spec/dql.md#the-standard-layout`.
#[allow(
    clippy::result_large_err,
    reason = "public write_text signature specified by brief 2.9 returns DqlError directly"
)]
pub fn write_text(plan: &Plan) -> Result<String, DqlError> {
    let mut w = TextWriter {
        out: String::new(),
        doc: DocBuilder::new(),
    };
    w.write_headers(plan);
    w.write_head(&plan.head);
    w.out.push('\n');
    for stage in &plan.pipe {
        w.out.push_str("| ");
        w.write_stage_chain(stage);
        w.out.push('\n');
    }
    if w.doc.has_non_finite() {
        return Err(DqlError {
            kind: ErrorKind::BadNumber,
            at: None,
            step: None,
            step_id: None,
            row: None,
            message: "non-finite floating-point value cannot be serialized".to_string(),
            suggestion: None,
            dtl: None,
        });
    }
    Ok(w.out)
}

fn is_bare_name(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_alphabetic() || first == '_') {
        return false;
    }
    if s.ends_with(':') {
        return false;
    }
    if !chars.all(|ch| ch.is_alphabetic() || ch.is_numeric() || matches!(ch, '_' | '.' | ':')) {
        return false;
    }
    let lower = s.to_ascii_lowercase();
    RESERVED_WORDS.binary_search(&lower.as_str()).is_err()
}

fn is_plain_dq(s: &str) -> bool {
    !s.contains('"') && !s.contains('\\') && !s.bytes().any(|b| b < 0x20 || b == 0x7F)
}

struct TextWriter {
    out: String,
    doc: DocBuilder,
}

enum PipeWork<'a> {
    EnterPipe(&'a [Stage]),
    Raw(&'static str),
    NamesClause(&'static str, &'a [String]),
    StagePrefix(&'a Stage),
    Stage(&'a Stage),
}

enum CondWork<'a> {
    Enter(&'a Condition, u8),
    Raw(&'static str),
}

impl TextWriter {
    fn write_headers(&mut self, plan: &Plan) {
        let opts = &plan.options;
        if let Some(pid) = &opts.project_id {
            self.out.push_str("option projectId = ");
            self.write_quoted_text(pid, true);
            self.out.push('\n');
        }
        if let Some(exp) = &opts.expand {
            self.out.push_str("option expand = ");
            self.write_doc_json(&expand_to_doc(exp));
            self.out.push('\n');
        }
        if let Some(wf) = &opts.with_formulas {
            self.out.push_str("option withFormulas = ");
            self.write_doc_json(&flag_or_list_to_doc(wf));
            self.out.push('\n');
        }
        if let Some(wf) = &opts.with_functions {
            self.out.push_str("option withFunctions = ");
            self.write_doc_json(&flag_or_list_to_doc(wf));
            self.out.push('\n');
        }
        if opts.omit_pipe_stats {
            self.out.push_str("option omitPipeStats = true\n");
        }
        if let Some(viz) = &opts.viz {
            let vf = self.doc.viz_to_doc(viz);
            if !vf.is_empty() {
                self.out.push_str("option viz = ");
                self.write_doc_json(&DocValue::Object(vf));
                self.out.push('\n');
            }
        }
        for p in &plan.params {
            self.out.push_str("param ");
            self.out.push_str(&p.name);
            self.out.push_str(": ");
            self.out.push_str(match p.ty {
                ParamType::String => "string",
                ParamType::Int32 => "int32",
                ParamType::Int64 => "int64",
                ParamType::Float => "float",
                ParamType::Bool => "bool",
                ParamType::Datetime => "datetime",
            });
            if p.required {
                self.out.push_str(" required");
            }
            if let Some(def) = &p.default {
                self.out.push_str(" = ");
                if let Literal::Text(s) = def
                    && parse_param_name(s).is_some()
                {
                    self.out.push_str(s);
                } else {
                    self.write_literal(def, true);
                }
            }
            if let Some(desc) = &p.description {
                self.out.push_str(" description ");
                self.write_param_str(desc);
            }
            self.out.push('\n');
        }
        for (k, v) in &plan.given {
            self.out.push_str("given ");
            self.write_name(k);
            self.out.push_str(" = ");
            self.write_literal(v, !matches!(v, Literal::List(_)));
            self.out.push('\n');
        }
    }

    fn write_head(&mut self, head: &Head) {
        match head {
            Head::Source(Source::Dataset(name)) => {
                self.out.push_str("source ");
                self.write_name(name);
            }
            Head::Source(Source::Call { name, args, named }) => {
                self.out.push_str("source ");
                self.write_name(name);
                self.out.push('(');
                let mut first = true;
                for arg in args {
                    if !first {
                        self.out.push_str(", ");
                    }
                    first = false;
                    self.write_operand(arg);
                }
                for (k, v) in named {
                    if !first {
                        self.out.push_str(", ");
                    }
                    first = false;
                    self.out.push_str(k);
                    self.out.push_str(": ");
                    self.write_operand(v);
                }
                self.out.push(')');
            }
            Head::Source(Source::Walk(ws)) => {
                self.out.push_str("source walk ");
                self.write_name(&ws.table);
                self.out.push('(');
                for (i, id) in ws.start.iter().enumerate() {
                    if i > 0 {
                        self.out.push_str(", ");
                    }
                    self.write_operand(id);
                }
                self.out.push_str(") via ");
                self.write_names(&ws.options.links);
                self.write_walk_opts(&ws.options, None);
            }
            Head::Write(wh) => match wh {
                WriteHead::Insert { table } => {
                    self.out.push_str("insert ");
                    self.write_name(table);
                }
                WriteHead::Upsert { table, on } => {
                    self.out.push_str("upsert ");
                    self.write_name(table);
                    self.out.push_str(" on ");
                    self.write_names(on);
                }
                WriteHead::Update { table, all } => {
                    self.out.push_str("update ");
                    self.write_name(table);
                    if *all {
                        self.out.push_str(" all");
                    }
                }
                WriteHead::Delete { table, all } => {
                    self.out.push_str("delete ");
                    self.write_name(table);
                    if *all {
                        self.out.push_str(" all");
                    }
                }
            },
        }
    }

    fn write_quoted_text(&mut self, s: &str, is_value: bool) {
        if is_value && parse_param_name(s).is_some() {
            self.out.push('\'');
            self.out.push_str(s);
            self.out.push('\'');
            return;
        }
        if is_plain_dq(s) {
            self.out.push('"');
            self.out.push_str(s);
            self.out.push('"');
            return;
        }
        self.out.push('\'');
        for ch in s.chars() {
            match ch {
                '\'' => self.out.push_str("\\'"),
                '\\' => self.out.push_str("\\\\"),
                '\n' => self.out.push_str("\\n"),
                '\r' => self.out.push_str("\\r"),
                '\t' => self.out.push_str("\\t"),
                c if (c as u32) < 0x20 || (c as u32) == 0x7F => {
                    let _ = write!(self.out, "\\u{{{:x}}}", c as u32);
                }
                other => self.out.push(other),
            }
        }
        self.out.push('\'');
    }

    fn write_name(&mut self, s: &str) {
        if is_bare_name(s) {
            self.out.push_str(s);
        } else {
            self.write_quoted_text(s, false);
        }
    }

    fn write_names(&mut self, items: &[String]) {
        for (i, item) in items.iter().enumerate() {
            if i > 0 {
                self.out.push_str(", ");
            }
            self.write_name(item);
        }
    }

    fn write_raw(&mut self, expr: &str) {
        if !expr.is_empty() && !expr.contains('`') {
            self.out.push('`');
            self.out.push_str(expr);
            self.out.push('`');
            return;
        }
        let mut max_run = 0usize;
        let mut cur = 0usize;
        for b in expr.bytes() {
            if b == b'`' {
                cur += 1;
                if cur > max_run {
                    max_run = cur;
                }
            } else {
                cur = 0;
            }
        }
        let fence = max_run.max(1) + 1;
        for _ in 0..fence {
            self.out.push('`');
        }
        self.out.push(' ');
        self.out.push_str(expr);
        self.out.push(' ');
        for _ in 0..fence {
            self.out.push('`');
        }
    }

    fn write_doc_json(&mut self, doc: &DocValue) {
        self.out.push_str(&json_codec::format_json_spaced(doc));
    }

    fn write_f64(&mut self, val: f64) {
        if !val.is_finite() {
            let _ = self.doc.literal_to_doc(&Literal::Float(val));
            return;
        }
        json_codec::format_float(&mut self.out, val);
    }

    fn write_param_i64(&mut self, val: &ParamOr<i64>) {
        match val {
            ParamOr::Value(n) => {
                let _ = write!(self.out, "{n}");
            }
            ParamOr::Param(p) => {
                self.out.push('$');
                self.out.push_str(p);
            }
        }
    }

    fn write_param_f64(&mut self, val: &ParamOr<f64>) {
        match val {
            ParamOr::Value(f) => self.write_f64(*f),
            ParamOr::Param(p) => {
                self.out.push('$');
                self.out.push_str(p);
            }
        }
    }

    fn write_param_str(&mut self, val: &ParamOr<String>) {
        match val {
            ParamOr::Value(s) => self.write_quoted_text(s, true),
            ParamOr::Param(p) => {
                self.out.push('$');
                self.out.push_str(p);
            }
        }
    }

    fn write_literal(&mut self, lit: &Literal, json_prefix: bool) {
        match lit {
            Literal::Null => self.out.push_str("null"),
            Literal::Bool(true) => self.out.push_str("true"),
            Literal::Bool(false) => self.out.push_str("false"),
            Literal::Int(n) => {
                let _ = write!(self.out, "{n}");
            }
            Literal::Float(f) => self.write_f64(*f),
            Literal::Text(s) => self.write_quoted_text(s, true),
            Literal::List(_) | Literal::Object(_) => {
                if json_prefix {
                    self.out.push_str("json ");
                }
                let doc = self.doc.literal_to_doc(lit);
                self.write_doc_json(&doc);
            }
        }
    }

    fn write_operand(&mut self, op: &Operand) {
        match op {
            Operand::Literal(lit) => self.write_literal(lit, true),
            Operand::Param(p) => {
                self.out.push('$');
                self.out.push_str(p);
            }
            Operand::BareWord(w) => self.write_quoted_text(w, true),
        }
    }

    fn write_condition(&mut self, root: &Condition) {
        let mut work = vec![CondWork::Enter(root, 0)];
        while let Some(item) = work.pop() {
            match item {
                CondWork::Raw(s) => self.out.push_str(s),
                CondWork::Enter(cond, lvl) => match cond {
                    Condition::Expr(expr) => self.write_raw(&expr.source),
                    Condition::Test { field, op, .. } => {
                        self.write_name(field);
                        self.write_test_op(op);
                    }
                    Condition::And(items) => {
                        if lvl >= 2 {
                            self.out.push('(');
                            work.push(CondWork::Raw(")"));
                        }
                        for (i, child) in items.iter().enumerate().rev() {
                            work.push(CondWork::Enter(child, 2));
                            if i > 0 {
                                work.push(CondWork::Raw(" and "));
                            }
                        }
                    }
                    Condition::Or(items) => {
                        if lvl >= 1 {
                            self.out.push('(');
                            work.push(CondWork::Raw(")"));
                        }
                        for (i, child) in items.iter().enumerate().rev() {
                            work.push(CondWork::Enter(child, 1));
                            if i > 0 {
                                work.push(CondWork::Raw(" or "));
                            }
                        }
                    }
                    Condition::Not(inner) => {
                        self.out.push_str("not ");
                        work.push(CondWork::Enter(inner, 3));
                    }
                },
            }
        }
    }

    fn write_test_op(&mut self, op: &TestOp) {
        match op {
            TestOp::IsNull { negated } => {
                self.out
                    .push_str(if *negated { " is not null" } else { " is null" });
            }
            TestOp::Compare(cmp, val) => {
                self.out.push(' ');
                self.out.push_str(match cmp {
                    CompareOp::Eq => "==",
                    CompareOp::Ne => "!=",
                    CompareOp::Gt => ">",
                    CompareOp::Ge => ">=",
                    CompareOp::Lt => "<",
                    CompareOp::Le => "<=",
                });
                self.out.push(' ');
                self.write_operand(val);
            }
            TestOp::Text(top, val) => {
                self.out.push(' ');
                self.out.push_str(match top {
                    TextOp::StartsWith => "starts_with",
                    TextOp::EndsWith => "ends_with",
                    TextOp::Contains => "contains",
                    TextOp::IStartsWith => "istarts_with",
                    TextOp::IEndsWith => "iends_with",
                    TextOp::IContains => "icontains",
                    TextOp::Like => "like",
                    TextOp::NotLike => "not_like",
                    TextOp::ILike => "ilike",
                    TextOp::NotILike => "not_ilike",
                });
                self.out.push(' ');
                self.write_operand(val);
            }
            TestOp::Between(lo, hi) => {
                self.out.push_str(" between ");
                self.write_operand(lo);
                self.out.push_str(" and ");
                self.write_operand(hi);
            }
            TestOp::In { negated, list } => {
                self.out
                    .push_str(if *negated { " not_in " } else { " in " });
                match list {
                    InList::Param(p) => {
                        self.out.push('$');
                        self.out.push_str(p);
                    }
                    InList::Items(items) => {
                        self.out.push('(');
                        for (i, it) in items.iter().enumerate() {
                            if i > 0 {
                                self.out.push_str(", ");
                            }
                            self.write_operand(it);
                        }
                        self.out.push(')');
                    }
                }
            }
        }
    }

    fn write_order(&mut self, keys: &[OrderKey]) {
        for (i, k) in keys.iter().enumerate() {
            if i > 0 {
                self.out.push_str(", ");
            }
            match &k.target {
                OrderTarget::Field(name) => self.write_name(name),
                OrderTarget::Expr(expr) => {
                    self.out.push_str("expr ");
                    self.write_raw(&expr.source);
                }
            }
            if k.dir == SortDir::Desc {
                self.out.push_str(" desc");
            }
            if let Some(nulls) = k.nulls {
                self.out.push_str(match nulls {
                    NullsOrder::First => " nulls first",
                    NullsOrder::Last => " nulls last",
                });
            }
        }
    }

    fn write_stage_prefix(&mut self, stage: &Stage) {
        if let Some(id) = &stage.id {
            self.out.push('@');
            self.out.push_str(id);
            self.out.push(' ');
        }
        if let Some(from) = &stage.from {
            self.out.push_str("from @");
            self.out.push_str(from);
            self.out.push(' ');
        }
    }

    fn write_stage_chain(&mut self, root: &Stage) {
        let mut work = vec![PipeWork::Stage(root)];
        while let Some(item) = work.pop() {
            match item {
                PipeWork::Raw(s) => self.out.push_str(s),
                PipeWork::NamesClause(kw, cols) => {
                    self.out.push_str(kw);
                    self.write_names(cols);
                }
                PipeWork::StagePrefix(st) => self.write_stage_prefix(st),
                PipeWork::EnterPipe(stages) => {
                    self.out.push('(');
                    work.push(PipeWork::Raw(")"));
                    for (i, st) in stages.iter().enumerate().rev() {
                        work.push(PipeWork::Stage(st));
                        if i > 0 {
                            work.push(PipeWork::Raw(" | "));
                        }
                    }
                }
                PipeWork::Stage(st) => match &st.step {
                    Step::Intersect { sources, by } => {
                        if !by.is_empty() {
                            work.push(PipeWork::NamesClause(" by ", by));
                        }
                        for (i, src) in sources.iter().enumerate().rev() {
                            work.push(PipeWork::EnterPipe(src));
                            if i > 0 {
                                work.push(PipeWork::Raw(", "));
                            }
                        }
                        work.push(PipeWork::Raw("intersect "));
                        work.push(PipeWork::StagePrefix(st));
                    }
                    Step::Except { left, right, by } => {
                        if !by.is_empty() {
                            work.push(PipeWork::NamesClause(" by ", by));
                        }
                        work.push(PipeWork::EnterPipe(right));
                        work.push(PipeWork::Raw(", "));
                        work.push(PipeWork::EnterPipe(left));
                        work.push(PipeWork::Raw("except "));
                        work.push(PipeWork::StagePrefix(st));
                    }
                    Step::Merge { sources } => {
                        for (i, src) in sources.iter().enumerate().rev() {
                            work.push(PipeWork::EnterPipe(src));
                            if i > 0 {
                                work.push(PipeWork::Raw(", "));
                            }
                        }
                        work.push(PipeWork::Raw("merge "));
                        work.push(PipeWork::StagePrefix(st));
                    }
                    Step::Branch {
                        when,
                        then_pipe,
                        else_pipe,
                    } => {
                        if !else_pipe.is_empty() {
                            work.push(PipeWork::EnterPipe(else_pipe));
                            work.push(PipeWork::Raw(" else "));
                        }
                        work.push(PipeWork::EnterPipe(then_pipe));
                        self.write_stage_prefix(st);
                        self.out.push_str("branch ");
                        self.write_raw(&when.source);
                        self.out.push_str(" then ");
                    }
                    _ => {
                        self.write_stage_prefix(st);
                        self.write_leaf_step(&st.step);
                    }
                },
            }
        }
    }

    #[allow(
        clippy::too_many_lines,
        reason = "single exhaustive dispatch over all 45 leaf Step variants avoids dead fallback arms"
    )]
    fn write_leaf_step(&mut self, step: &Step) {
        match step {
            Step::Filter { filter } => {
                self.out.push_str("where ");
                self.write_condition(filter);
            }
            Step::Project { spec } => self.write_project(spec),
            Step::Rename { map } => {
                self.out.push_str("rename ");
                let mut sorted: Vec<&(String, String)> = map.iter().collect();
                sorted.sort_by(|a, b| a.0.cmp(&b.0));
                for (i, (old, new)) in sorted.iter().enumerate() {
                    if i > 0 {
                        self.out.push_str(", ");
                    }
                    self.write_name(old);
                    self.out.push_str(" -> ");
                    self.write_name(new);
                }
            }
            Step::Drop { columns } => {
                self.out.push_str("drop ");
                self.write_names(columns);
            }
            Step::Compute { target, source } => {
                self.out.push_str("compute ");
                self.write_name(target);
                self.out.push_str(" = ");
                match source {
                    ComputeSource::Expr(e) => self.write_raw(&e.source),
                    ComputeSource::Formula(e) => {
                        self.out.push_str("formula ");
                        self.write_raw(&e.source);
                    }
                }
            }
            Step::Sheet {
                formulas,
                on_error,
                column_budget_bytes,
            } => {
                self.out.push_str("sheet ");
                for (i, f) in formulas.iter().enumerate() {
                    if i > 0 {
                        self.out.push_str(", ");
                    }
                    self.write_name(&f.target);
                    self.out.push_str(" = ");
                    if f.reduce {
                        self.out.push_str("reduce ");
                    }
                    self.write_raw(&f.expr.source);
                }
                if *on_error == SheetErrorMode::Null {
                    self.out.push_str(" onError null");
                }
                if let Some(b) = column_budget_bytes
                    && !matches!(b, ParamOr::Value(0))
                {
                    self.out.push_str(" budget ");
                    self.write_param_i64(b);
                }
            }
            Step::Transform {
                items,
                drop,
                replace,
            } => {
                self.out.push_str("transform ");
                for (i, it) in items.iter().enumerate() {
                    if i > 0 {
                        self.out.push_str(", ");
                    }
                    match it {
                        TransformItem::Expr { target, expr } => {
                            self.write_name(target);
                            self.out.push_str(" = ");
                            self.write_raw(&expr.source);
                        }
                        TransformItem::Copy { target, from } => {
                            self.write_name(target);
                            self.out.push_str(" from ");
                            self.write_name(from);
                        }
                    }
                }
                if !drop.is_empty() {
                    self.out.push_str(" drop ");
                    self.write_names(drop);
                }
                if *replace {
                    self.out.push_str(" replace");
                }
            }
            Step::Cast { casts } => {
                self.out.push_str("cast ");
                for (i, c) in casts.iter().enumerate() {
                    if i > 0 {
                        self.out.push_str(", ");
                    }
                    self.write_name(&c.field);
                    self.out.push_str(" to ");
                    self.out.push_str(match c.to {
                        CastType::Int => "int",
                        CastType::Float => "float",
                        CastType::Bool => "bool",
                        CastType::String => "string",
                        CastType::Timestamp => "timestamp",
                    });
                    if let Some(oe) = c.on_error {
                        self.out.push_str(match oe {
                            CastErrorMode::Null => " or null",
                            CastErrorMode::Skip => " or skip",
                            CastErrorMode::Fail => " or fail",
                        });
                    }
                }
            }
            Step::DropNulls { columns, any } => {
                self.out.push_str("dropNulls");
                if !columns.is_empty() {
                    self.out.push(' ');
                    self.write_names(columns);
                } else if !*any {
                    self.out.push_str(" *");
                }
                if !*any {
                    self.out.push_str(" all");
                }
            }
            Step::FillNulls {
                columns,
                method,
                value,
                partition_by,
                order_by,
            } => {
                self.out.push_str("fillNulls");
                if !columns.is_empty() {
                    self.out.push(' ');
                    self.write_names(columns);
                }
                let method_name = match method {
                    FillMethod::Value => None,
                    FillMethod::Zero => Some("zero"),
                    FillMethod::Mean => Some("mean"),
                    FillMethod::LastValue => Some("lastValue"),
                    FillMethod::NextValue => Some("nextValue"),
                };
                if let Some(name) = method_name {
                    self.out.push_str(" method ");
                    self.out.push_str(name);
                    if let Some(v) = value {
                        self.out.push_str(" value ");
                        self.write_operand(v);
                    }
                } else {
                    self.out.push_str(" with ");
                    match value {
                        Some(v) => self.write_operand(v),
                        None => self.out.push_str("null"),
                    }
                }
                if !partition_by.is_empty() {
                    self.out.push_str(" partitionBy ");
                    self.write_names(partition_by);
                }
                if !order_by.is_empty() {
                    self.out.push_str(" orderBy ");
                    self.write_order(order_by);
                }
            }
            Step::Flatten {
                field,
                alias,
                index_as,
                preserve_empty,
            } => {
                self.out.push_str("flatten ");
                self.write_name(field);
                if let Some(a) = alias {
                    self.out.push_str(" as ");
                    self.write_name(a);
                }
                if let Some(ia) = index_as {
                    self.out.push_str(" index ");
                    self.write_name(ia);
                }
                if *preserve_empty {
                    self.out.push_str(" keepEmpty");
                }
            }
            Step::UnnestObject {
                field,
                prefix,
                drop,
            } => {
                self.out.push_str("unnestObject ");
                self.write_name(field);
                if let Some(p) = prefix.as_deref().filter(|s| !s.is_empty()) {
                    self.out.push_str(" prefix ");
                    self.write_name(p);
                }
                if *drop {
                    self.out.push_str(" drop");
                }
            }
            Step::Nest { by, into, include } => {
                self.out.push_str("nest by ");
                self.write_names(by);
                self.out.push_str(" into ");
                self.write_name(into);
                if !include.is_empty() {
                    self.out.push_str(" include ");
                    self.write_names(include);
                }
            }
            Step::Pivot {
                row_keys,
                column_key,
                value_field,
                aggregate,
                fill_value,
                prefix,
            } => {
                self.out.push_str("pivot ");
                self.write_name(column_key);
                self.out.push_str(", ");
                let agg_name = match aggregate {
                    PivotFn::First => None,
                    PivotFn::Sum => Some("sum"),
                    PivotFn::Avg => Some("avg"),
                    PivotFn::Count => Some("count"),
                    PivotFn::Min => Some("min"),
                    PivotFn::Max => Some("max"),
                    PivotFn::Last => Some("last"),
                };
                if let Some(name) = agg_name {
                    self.out.push_str(name);
                    self.out.push('(');
                    self.write_name(value_field);
                    self.out.push(')');
                } else {
                    self.write_name(value_field);
                }
                if row_keys.is_empty() {
                    self.out.push_str(" single");
                } else {
                    self.out.push_str(" for ");
                    self.write_names(row_keys);
                }
                if let Some(fv) = fill_value
                    && !matches!(fv, Operand::Literal(Literal::Null))
                {
                    self.out.push_str(" fill ");
                    self.write_operand(fv);
                }
                if let Some(p) = prefix.as_deref().filter(|s| !s.is_empty()) {
                    self.out.push_str(" prefix ");
                    self.write_name(p);
                }
            }
            Step::Unpivot {
                id_cols,
                value_cols,
                name_as,
                value_as,
            } => {
                self.out.push_str("unpivot ");
                if !value_cols.is_empty() {
                    self.write_names(value_cols);
                    self.out.push(' ');
                }
                self.out.push_str("to (");
                self.write_name(name_as);
                self.out.push_str(", ");
                self.write_name(value_as);
                self.out.push(')');
                if !id_cols.is_empty() {
                    self.out.push_str(" keep ");
                    self.write_names(id_cols);
                }
            }
            Step::Distinct { by } => {
                self.out.push_str("distinct");
                if !by.is_empty() {
                    self.out.push_str(" by ");
                    self.write_names(by);
                }
            }
            Step::Dedupe { by, keep, order_by } => {
                self.out.push_str("dedupe by ");
                self.write_names(by);
                if *keep == DedupeKeep::Last {
                    self.out.push_str(" keep last");
                }
                if !order_by.is_empty() {
                    self.out.push_str(" orderBy ");
                    self.write_order(order_by);
                }
            }
            Step::Sample { size, seed, method } => {
                self.out.push_str("sample ");
                match size {
                    SampleSize::Count(n) => self.write_param_i64(n),
                    SampleSize::Ratio(r) => {
                        self.out.push_str("ratio ");
                        self.write_param_f64(r);
                    }
                }
                if let Some(s) = seed {
                    self.out.push_str(" seed ");
                    self.write_param_i64(s);
                }
                if let Some(m) = method {
                    self.out.push_str(match m {
                        SampleMethod::Random => " method random",
                        SampleMethod::Systematic => " method systematic",
                    });
                }
            }
            Step::Assert {
                expr,
                scope,
                message,
            } => {
                self.out.push_str("assert ");
                self.write_raw(&expr.source);
                if *scope == AssertScope::Overall {
                    self.out.push_str(" overall");
                }
                if let Some(msg) = message {
                    self.out.push_str(" message ");
                    self.write_param_str(msg);
                }
            }
            Step::TimeBucket {
                field,
                interval,
                target,
                tz,
                origin,
            } => {
                self.out.push_str("timeBucket ");
                self.write_name(field);
                self.out.push_str(" by ");
                self.write_param_str(interval);
                self.out.push_str(" as ");
                self.write_name(target);
                if let Some(t) = tz {
                    self.out.push_str(" tz ");
                    self.write_param_str(t);
                }
                if let Some(o) = origin {
                    self.out.push_str(" origin ");
                    self.write_param_str(o);
                }
            }
            Step::Gapfill {
                field,
                interval,
                start,
                end,
                to,
                method,
                value,
                group_by,
                carry,
            } => {
                self.out.push_str("gapfill ");
                self.write_name(field);
                self.out.push_str(" by ");
                self.write_param_str(interval);
                if let Some(s) = start {
                    self.out.push_str(" start ");
                    self.write_param_str(s);
                }
                if let Some(e) = end.as_ref().or(to.as_ref()) {
                    self.out.push_str(" end ");
                    self.write_param_str(e);
                }
                match method {
                    Some(GapfillMethod::Value) => {
                        self.out.push_str(" with ");
                        match value {
                            Some(v) => self.write_operand(v),
                            None => self.out.push_str("null"),
                        }
                    }
                    Some(GapfillMethod::Null) => self.out.push_str(" method null"),
                    Some(GapfillMethod::Zero) => self.out.push_str(" method zero"),
                    Some(GapfillMethod::LastValue) => self.out.push_str(" method lastValue"),
                    None => {}
                }
                if !group_by.is_empty() {
                    self.out.push_str(" groupBy ");
                    self.write_names(group_by);
                }
                if !carry.is_empty() {
                    self.out.push_str(" carry ");
                    self.write_names(carry);
                }
            }
            Step::Sort { by } => {
                self.out.push_str("sort ");
                self.write_order(by);
            }
            Step::Limit { n } => {
                self.out.push_str("limit ");
                self.write_param_i64(n);
            }
            Step::Skip { n } => {
                self.out.push_str("skip ");
                self.write_param_i64(n);
            }
            Step::TopPerGroup {
                n,
                by,
                partition_by,
            } => {
                self.out.push_str("topPerGroup ");
                self.write_param_i64(n);
                if !partition_by.is_empty() {
                    self.out.push_str(" by ");
                    self.write_names(partition_by);
                }
                self.out.push_str(" orderBy ");
                self.write_order(by);
            }
            Step::GroupBy { keys } => {
                self.out.push_str("groupBy ");
                self.write_names(keys);
            }
            Step::Aggregate { keys, aggs } => {
                self.out.push_str("aggregate ");
                for (i, agg) in aggs.iter().enumerate() {
                    if i > 0 {
                        self.out.push_str(", ");
                    }
                    self.write_agg(agg);
                }
                if !keys.is_empty() {
                    self.out.push_str(" by ");
                    self.write_names(keys);
                }
            }
            Step::Histogram {
                field,
                bins,
                min,
                max,
                as_count,
                as_start,
                as_end,
            } => {
                self.out.push_str("histogram ");
                self.write_name(field);
                self.out.push_str(" bins ");
                self.write_param_i64(bins);
                if let Some(m) = min {
                    self.out.push_str(" min ");
                    self.write_param_f64(m);
                }
                if let Some(m) = max {
                    self.out.push_str(" max ");
                    self.write_param_f64(m);
                }
                if let Some(c) = as_count {
                    self.out.push_str(" count ");
                    self.write_name(c);
                }
                if let Some(s) = as_start {
                    self.out.push_str(" start ");
                    self.write_name(s);
                }
                if let Some(e) = as_end {
                    self.out.push_str(" end ");
                    self.write_name(e);
                }
            }
            Step::Window {
                func,
                field,
                offset,
                default,
                partition_by,
                order_by,
                target,
            } => {
                self.out.push_str("window ");
                self.out.push_str(&func.to_ascii_lowercase());
                self.out.push('(');
                let mut first = true;
                if let Some(f) = field {
                    self.write_name(f);
                    first = false;
                }
                if let Some(o) = offset {
                    if !first {
                        self.out.push_str(", ");
                    }
                    self.out.push_str("offset ");
                    self.write_param_i64(o);
                    first = false;
                }
                if let Some(d) = default
                    && !matches!(d, Operand::Literal(Literal::Null))
                {
                    if !first {
                        self.out.push_str(", ");
                    }
                    self.out.push_str("default ");
                    self.write_operand(d);
                }
                self.out.push(')');
                if !partition_by.is_empty() || !order_by.is_empty() {
                    self.out.push_str(" over (");
                    if !partition_by.is_empty() {
                        self.out.push_str("partitionBy ");
                        self.write_names(partition_by);
                        if !order_by.is_empty() {
                            self.out.push(' ');
                        }
                    }
                    if !order_by.is_empty() {
                        self.out.push_str("orderBy ");
                        self.write_order(order_by);
                    }
                    self.out.push(')');
                }
                self.out.push_str(" as ");
                self.write_name(target);
            }
            Step::Lookup {
                dataset,
                on,
                mode,
                side,
                cache_ttl_ms,
            } => {
                self.out.push_str("lookup ");
                self.write_name(dataset);
                self.out.push_str(" on ");
                self.write_name(&on.left);
                self.out.push_str(" == ");
                self.write_name(&on.right);
                self.write_side_head(side);
                if *mode == LookupMode::Inner {
                    self.out.push_str(" inner");
                }
                self.write_side_tail(side);
                if let Some(ttl) = cache_ttl_ms {
                    self.out.push_str(" cache ");
                    self.write_param_i64(ttl);
                }
            }
            Step::Join {
                join_type,
                dataset,
                on,
                side,
            } => {
                self.out.push_str("join ");
                self.out.push_str(match join_type {
                    JoinType::Inner => "inner",
                    JoinType::Left => "left",
                    JoinType::Right => "right",
                    JoinType::Full => "full",
                });
                self.out.push(' ');
                self.write_name(dataset);
                self.out.push_str(" on ");
                self.write_name(&on.left);
                self.out.push_str(" == ");
                self.write_name(&on.right);
                self.write_side_head(side);
                self.write_side_tail(side);
            }
            Step::AsofJoin {
                dataset,
                left_time,
                right_time,
                left_key,
                right_key,
                direction,
                tolerance,
                side,
            } => {
                self.out.push_str("asofJoin ");
                self.write_name(dataset);
                self.out.push_str(" on ");
                self.write_name(left_time);
                self.out.push_str(" == ");
                self.write_name(right_time);
                if let (Some(lk), Some(rk)) = (left_key, right_key) {
                    self.out.push_str(" by ");
                    self.write_name(lk);
                    self.out.push_str(" == ");
                    self.write_name(rk);
                }
                self.write_side_head(side);
                if let Some(d) = direction {
                    self.out.push_str(match d {
                        AsofDir::Backward => " backward",
                        AsofDir::Forward => " forward",
                        AsofDir::Nearest => " nearest",
                    });
                }
                if let Some(t) = tolerance {
                    self.out.push_str(" tolerance ");
                    self.write_param_str(t);
                }
                self.write_side_tail(side);
            }
            Step::CrossJoin { dataset, side } => {
                self.out.push_str("crossJoin ");
                self.write_name(dataset);
                self.write_side_head(side);
                self.write_side_tail(side);
            }
            Step::Tap { label } => {
                self.out.push_str("tap");
                if let Some(lbl) = label {
                    self.out.push(' ');
                    self.write_name(lbl);
                }
            }
            Step::CallFunction {
                name,
                args,
                alias,
                mode,
                pure,
                literal_args,
            } => {
                self.out.push_str("callFunction ");
                self.write_name(name);
                if *mode == CallMode::Batch {
                    self.out.push_str(" mode batch");
                }
                if *pure {
                    self.out.push_str(" pure");
                }
                if !args.is_empty() {
                    self.out.push_str(" args ");
                    let doc = self.doc.call_args_to_doc(args, *literal_args);
                    self.write_doc_json(&doc);
                }
                if *literal_args {
                    self.out.push_str(" literal");
                }
                if let Some(a) = alias {
                    self.out.push_str(" as ");
                    self.write_name(a);
                }
            }
            Step::CallApp {
                app_id,
                method,
                payload,
                capability,
                batch,
                dataset,
            } => {
                self.out.push_str("callApp ");
                if let Some(m) = method {
                    self.write_quoted_text(app_id, false);
                    self.out.push('.');
                    self.write_name(m);
                } else {
                    self.write_name(app_id);
                }
                if let Some(p) = payload
                    && !p.is_empty()
                {
                    self.out.push(' ');
                    let doc = self.doc.lit_map_to_doc(p);
                    self.write_doc_json(&doc);
                }
                if let Some(c) = capability {
                    self.out.push_str(" capability ");
                    self.write_name(c);
                }
                if !*batch {
                    self.out.push_str(" each");
                }
                if let Some(ds) = dataset {
                    self.out.push_str(" dataset ");
                    self.write_name(ds);
                }
            }
            Step::Algo { name, params } => {
                self.out.push_str("algo ");
                self.write_name(name);
                if let Some(p) = params
                    && !p.is_empty()
                {
                    self.out.push(' ');
                    let doc = self.doc.lit_map_to_doc(p);
                    self.write_doc_json(&doc);
                }
            }
            Step::AsOf { at } => {
                self.out.push_str("asOf ");
                self.write_param_str(at);
            }
            Step::Match {
                columns,
                query,
                alias,
            } => {
                self.out.push_str("match ");
                self.write_names(columns);
                self.out.push_str(" for ");
                self.write_param_str(query);
                if let Some(a) = alias {
                    self.out.push_str(" as ");
                    self.write_name(a);
                }
            }
            Step::Near {
                field,
                target,
                within,
                alias,
            } => {
                self.out.push_str("near ");
                self.write_name(field);
                self.out.push_str(" to ");
                match target {
                    NearTarget::Text(s) => self.write_quoted_text(s, true),
                    NearTarget::Param(p) => {
                        self.out.push('$');
                        self.out.push_str(p);
                    }
                    NearTarget::Vector(vec) => {
                        self.out.push('[');
                        for (i, v) in vec.iter().enumerate() {
                            if i > 0 {
                                self.out.push_str(", ");
                            }
                            self.write_param_f64(v);
                        }
                        self.out.push(']');
                    }
                    NearTarget::Point(pt) => {
                        self.out.push_str("point(");
                        self.write_param_f64(&pt.lat);
                        self.out.push_str(", ");
                        self.write_param_f64(&pt.lon);
                        self.out.push(')');
                    }
                }
                if let Some(w) = within {
                    self.out.push_str(" within ");
                    self.write_param_f64(w);
                }
                if let Some(a) = alias {
                    self.out.push_str(" as ");
                    self.write_name(a);
                }
            }
            Step::Walk(ws) => {
                self.out.push_str("walk ");
                self.write_names(&ws.options.links);
                self.write_walk_opts(&ws.options, ws.start.as_ref());
            }
            Step::With {
                link,
                alias,
                select,
                filter,
                order_by,
                limit,
            } => {
                self.out.push_str("with ");
                self.write_name(link);
                if let Some(a) = alias {
                    self.out.push_str(" as ");
                    self.write_name(a);
                }
                if !select.is_empty() {
                    self.out.push_str(" select ");
                    self.write_names(select);
                }
                if let Some(cond) = filter {
                    self.out.push_str(" where (");
                    self.write_condition(cond);
                    self.out.push(')');
                }
                if !order_by.is_empty() {
                    self.out.push_str(" orderBy ");
                    self.write_order(order_by);
                }
                if let Some(lim) = limit {
                    self.out.push_str(" limit ");
                    self.write_param_i64(lim);
                }
            }
            Step::Set { assignments } => {
                self.out.push_str("set ");
                for (i, (col, val)) in assignments.iter().enumerate() {
                    if i > 0 {
                        self.out.push_str(", ");
                    }
                    self.write_name(col);
                    self.out.push_str(" = ");
                    match val {
                        SetValue::Operand(op) => self.write_operand(op),
                        SetValue::Expr(e) => self.write_raw(&e.source),
                        SetValue::Json(lit) => self.write_literal(lit, true),
                    }
                }
            }
            Step::Rows { input } => {
                self.out.push_str("rows ");
                match input {
                    RowsInput::Param(p) => {
                        self.out.push('$');
                        self.out.push_str(p);
                    }
                    RowsInput::List(rows) => {
                        let doc = self.doc.rows_list_to_doc(rows);
                        self.write_doc_json(&doc);
                    }
                }
            }
            Step::Returning { columns } => {
                self.out.push_str("returning ");
                if columns.len() == 1 && columns[0] == "*" {
                    self.out.push('*');
                } else {
                    self.write_names(columns);
                }
            }
            Step::Intersect { .. }
            | Step::Except { .. }
            | Step::Merge { .. }
            | Step::Branch { .. } => {}
        }
    }

    fn write_project(&mut self, spec: &ProjectSpec) {
        self.out.push_str("select ");
        match spec {
            ProjectSpec::Drop(cols) => {
                self.out.push_str("except ");
                self.write_names(cols);
            }
            ProjectSpec::Select(items) => {
                if items.is_empty() {
                    self.out.push('*');
                    return;
                }
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        self.out.push_str(", ");
                    }
                    match item {
                        SelectItem::All { .. } => self.out.push('*'),
                        SelectItem::Field { field, alias } => {
                            if field == "*" {
                                self.out.push('*');
                            } else {
                                self.write_name(field);
                            }
                            if let Some(a) = alias {
                                self.out.push_str(" as ");
                                self.write_name(a);
                            }
                        }
                        SelectItem::Expr { expr, alias } => {
                            self.write_name(alias);
                            self.out.push_str(" = ");
                            self.write_raw(&expr.source);
                        }
                    }
                }
            }
        }
    }

    fn write_agg(&mut self, agg: &AggSpec) {
        if agg.func.eq_ignore_ascii_case("EXPR")
            && let Some(expr) = &agg.expr
            && agg.field.is_none()
        {
            self.out.push_str("expr ");
            self.write_raw(&expr.source);
            self.out.push_str(" as ");
            self.write_name(&agg.target);
            return;
        }
        self.out.push_str(&agg.func.to_ascii_lowercase());
        self.out.push('(');
        let mut first = true;
        if let Some(f) = &agg.field {
            if f == "*" {
                self.out.push('*');
            } else {
                self.write_name(f);
            }
            first = false;
        } else if agg.expr.is_none() {
            self.out.push('*');
            first = false;
        }
        if let Some(expr) = &agg.expr {
            if !first {
                self.out.push_str(", ");
            }
            self.out.push_str("expr ");
            self.write_raw(&expr.source);
            first = false;
        }
        for arg in &agg.args {
            if !first {
                self.out.push_str(", ");
            }
            self.write_operand(arg);
            first = false;
        }
        self.out.push_str(") as ");
        self.write_name(&agg.target);
    }

    fn write_side_head(&mut self, side: &JoinSide) {
        if let Some(a) = &side.alias {
            self.out.push_str(" as ");
            self.write_name(a);
        }
        if !side.select.is_empty() {
            self.out.push_str(" select ");
            self.write_names(&side.select);
        }
    }

    fn write_side_tail(&mut self, side: &JoinSide) {
        if let Some(cond) = &side.filter {
            self.out.push_str(" where (");
            self.write_condition(cond);
            self.out.push(')');
        }
        if let Some(lim) = &side.limit {
            self.out.push_str(" limit ");
            self.write_param_i64(lim);
        }
    }

    fn write_walk_opts(&mut self, opts: &WalkOptions, start: Option<&WalkStart>) {
        if let Some(dir) = opts.direction {
            self.out.push_str(match dir {
                WalkDir::Out => " out",
                WalkDir::In => " in",
                WalkDir::Both => " both",
            });
        }
        if let Some(st) = start {
            self.out.push_str(" from ");
            self.write_name(&st.table);
            self.out.push('(');
            for (i, id) in st.ids.iter().enumerate() {
                if i > 0 {
                    self.out.push_str(", ");
                }
                self.write_operand(id);
            }
            self.out.push(')');
        }
        if let Some(to) = &opts.to {
            self.out.push_str(" to ");
            self.write_name(to);
        }
        if let Some(depth) = &opts.depth {
            self.out.push_str(" depth ");
            if let Some(df) = &opts.depth_from {
                self.write_param_i64(df);
                self.out.push_str(" to ");
            }
            self.write_param_i64(depth);
        }
        if let Some(rule) = &opts.rule {
            self.out.push_str(" rule ");
            self.write_name(rule);
        }
        if opts.path {
            self.out.push_str(" path");
        }
        if let Some(b) = &opts.budget {
            self.out.push_str(" budget");
            if let Some(r) = &b.rows {
                self.out.push_str(" rows ");
                self.write_param_i64(r);
            }
            if let Some(by) = &b.bytes {
                self.out.push_str(" bytes ");
                self.write_param_i64(by);
            }
            if let Some(ms) = &b.ms {
                self.out.push_str(" ms ");
                self.write_param_i64(ms);
            }
        }
        if let Some(a) = &opts.alias {
            self.out.push_str(" as ");
            self.write_name(a);
        }
    }
}
