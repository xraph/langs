//! Canonical pipe-form JSON and YAML 1.2 document writers for `Plan`.

use crate::doc_read::parse_param_name;
use crate::error::{DqlError, ErrorKind};
use crate::json_codec::{self, DocResult, DocValue, make_err};
use crate::plan::{
    AggSpec, AsofDir, AssertScope, CallArg, CallMode, ComputeSource, DedupeKeep, Expand,
    FillMethod, FlagOrList, GapfillMethod, Head, JoinSide, JoinType, LookupMode, NearTarget,
    PivotFn, Plan, ProjectSpec, RowsInput, SampleMethod, SampleSize, SelectItem, SetValue,
    SheetErrorMode, Source, Stage, Step, TransformItem, WalkDir, WalkOptions, WriteHead,
};
use crate::types::{
    CastErrorMode, CastType, CompareOp, Condition, InList, Literal, NullsOrder, Operand, OrderKey,
    OrderTarget, ParamOr, ParamType, SortDir, TestOp, TextOp,
};
use crate::yaml_codec;

/// Writes a `Plan` as a canonical pipe-form JSON string.
#[allow(
    clippy::result_large_err,
    reason = "public write_json signature specified by brief 2.8 returns DqlError directly"
)]
pub fn write_json(plan: &Plan) -> Result<String, DqlError> {
    let doc = plan_to_doc(plan).map_err(|e| *e)?;
    json_codec::format_json(&doc).map_err(|e| *e)
}

/// Writes a `Plan` as a canonical pipe-form YAML 1.2 string.
#[allow(
    clippy::result_large_err,
    reason = "public write_yaml signature specified by brief 2.8 returns DqlError directly"
)]
pub fn write_yaml(plan: &Plan) -> Result<String, DqlError> {
    let doc = plan_to_doc(plan).map_err(|e| *e)?;
    yaml_codec::format_yaml(&doc).map_err(|e| *e)
}

fn push(fields: &mut Vec<(String, DocValue)>, key: &str, val: DocValue) {
    fields.push((key.to_string(), val));
}

fn check_finite(f: f64) -> DocResult<DocValue> {
    if !f.is_finite() {
        return Err(make_err(
            ErrorKind::BadNumber,
            None,
            "non-finite floating-point value cannot be serialized",
        ));
    }
    Ok(DocValue::Float(f))
}

fn literal_to_doc(root: &Literal) -> DocResult<DocValue> {
    enum Work<'a> {
        Enter(&'a Literal),
        FinishList(usize),
        FinishObj(Vec<String>),
    }
    let mut work = vec![Work::Enter(root)];
    let mut out: Vec<DocValue> = Vec::new();
    while let Some(item) = work.pop() {
        match item {
            Work::Enter(lit) => match lit {
                Literal::Null => out.push(DocValue::Null),
                Literal::Bool(b) => out.push(DocValue::Bool(*b)),
                Literal::Int(n) => out.push(DocValue::Int(*n)),
                Literal::Float(f) => out.push(check_finite(*f)?),
                Literal::Text(s) => out.push(DocValue::Text(s.clone())),
                Literal::List(items) => {
                    work.push(Work::FinishList(items.len()));
                    for child in items.iter().rev() {
                        work.push(Work::Enter(child));
                    }
                }
                Literal::Object(map) => {
                    let keys: Vec<String> = map.keys().cloned().collect();
                    work.push(Work::FinishObj(keys));
                    for v in map.values().rev() {
                        work.push(Work::Enter(v));
                    }
                }
            },
            Work::FinishList(count) => {
                let start = out.len().saturating_sub(count);
                let items = out.split_off(start);
                out.push(DocValue::List(items));
            }
            Work::FinishObj(keys) => {
                let start = out.len().saturating_sub(keys.len());
                let vals = out.split_off(start);
                out.push(DocValue::Object(keys.into_iter().zip(vals).collect()));
            }
        }
    }
    out.pop().ok_or_else(|| {
        make_err(
            ErrorKind::BadDocument,
            None,
            "failed to convert literal value",
        )
    })
}

fn text_operand_doc(s: &str) -> DocValue {
    if parse_param_name(s).is_some() {
        DocValue::Object(vec![("$text".to_string(), DocValue::Text(s.to_string()))])
    } else {
        DocValue::Text(s.to_string())
    }
}

fn literal_value_doc(lit: &Literal) -> DocResult<DocValue> {
    let doc = literal_to_doc(lit)?;
    if let Literal::Object(map) = lit
        && map.len() == 1
        && matches!(
            map.keys().next().map(String::as_str),
            Some("$text" | "$param" | "$json")
        )
    {
        Ok(DocValue::Object(vec![("$json".to_string(), doc)]))
    } else {
        Ok(doc)
    }
}

fn operand_to_doc(op: &Operand) -> DocResult<DocValue> {
    match op {
        Operand::Literal(Literal::Text(s)) => Ok(text_operand_doc(s)),
        Operand::Literal(lit) => literal_value_doc(lit),
        Operand::Param(name) => Ok(DocValue::Text(format!("${name}"))),
        Operand::BareWord(word) => Ok(text_operand_doc(word)),
    }
}

fn param_str_to_doc(p: &ParamOr<String>) -> DocValue {
    match p {
        ParamOr::Value(s) => text_operand_doc(s),
        ParamOr::Param(name) => DocValue::Text(format!("${name}")),
    }
}

fn param_i64_to_doc(p: &ParamOr<i64>) -> DocValue {
    match p {
        ParamOr::Value(n) => DocValue::Int(*n),
        ParamOr::Param(name) => DocValue::Text(format!("${name}")),
    }
}

fn param_f64_to_doc(p: &ParamOr<f64>) -> DocResult<DocValue> {
    match p {
        ParamOr::Value(f) => check_finite(*f),
        ParamOr::Param(name) => Ok(DocValue::Text(format!("${name}"))),
    }
}

fn str_list_doc(items: &[String]) -> DocValue {
    DocValue::List(items.iter().cloned().map(DocValue::Text).collect())
}

fn test_op_to_fields(fields: &mut Vec<(String, DocValue)>, op: &TestOp) -> DocResult<()> {
    match op {
        TestOp::Compare(cmp, val) => {
            let op_s = match cmp {
                CompareOp::Eq => "==",
                CompareOp::Ne => "!=",
                CompareOp::Gt => ">",
                CompareOp::Ge => ">=",
                CompareOp::Lt => "<",
                CompareOp::Le => "<=",
            };
            push(fields, "op", DocValue::Text(op_s.to_string()));
            push(fields, "value", operand_to_doc(val)?);
        }
        TestOp::Text(top, val) => {
            let op_s = match top {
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
            };
            push(fields, "op", DocValue::Text(op_s.to_string()));
            push(fields, "value", operand_to_doc(val)?);
        }
        TestOp::In { negated, list } => {
            let op_s = if *negated { "not_in" } else { "in" };
            push(fields, "op", DocValue::Text(op_s.to_string()));
            let val_doc = match list {
                InList::Param(name) => DocValue::Text(format!("${name}")),
                InList::Items(items) => {
                    let mut arr = Vec::with_capacity(items.len());
                    for item in items {
                        arr.push(operand_to_doc(item)?);
                    }
                    DocValue::List(arr)
                }
            };
            push(fields, "value", val_doc);
        }
        TestOp::Between(lo, hi) => {
            push(fields, "op", DocValue::Text("between".to_string()));
            push(
                fields,
                "value",
                DocValue::List(vec![operand_to_doc(lo)?, operand_to_doc(hi)?]),
            );
        }
        TestOp::IsNull { negated } => {
            let op_s = if *negated { "is_not_null" } else { "is_null" };
            push(fields, "op", DocValue::Text(op_s.to_string()));
        }
    }
    Ok(())
}

fn condition_to_doc(root: &Condition) -> DocResult<DocValue> {
    enum Work<'a> {
        Enter(&'a Condition),
        FinishGroup { key: &'static str, count: usize },
        FinishNot,
    }
    let mut work = vec![Work::Enter(root)];
    let mut out: Vec<DocValue> = Vec::new();
    while let Some(item) = work.pop() {
        match item {
            Work::FinishGroup { key, count } => {
                let start = out.len().saturating_sub(count);
                let children = out.split_off(start);
                out.push(DocValue::Object(vec![(
                    key.to_string(),
                    DocValue::List(children),
                )]));
            }
            Work::FinishNot => {
                let inner = out.pop().unwrap_or(DocValue::Null);
                out.push(DocValue::Object(vec![("not".to_string(), inner)]));
            }
            Work::Enter(cond) => match cond {
                Condition::Expr(expr) => {
                    out.push(DocValue::Object(vec![(
                        "expr".to_string(),
                        DocValue::Text(expr.source.clone()),
                    )]));
                }
                Condition::And(items) => {
                    work.push(Work::FinishGroup {
                        key: "and",
                        count: items.len(),
                    });
                    for child in items.iter().rev() {
                        work.push(Work::Enter(child));
                    }
                }
                Condition::Or(items) => {
                    work.push(Work::FinishGroup {
                        key: "or",
                        count: items.len(),
                    });
                    for child in items.iter().rev() {
                        work.push(Work::Enter(child));
                    }
                }
                Condition::Not(inner) => {
                    work.push(Work::FinishNot);
                    work.push(Work::Enter(inner));
                }
                Condition::Test { field, op, .. } => {
                    let mut fields = vec![("field".to_string(), DocValue::Text(field.clone()))];
                    test_op_to_fields(&mut fields, op)?;
                    out.push(DocValue::Object(fields));
                }
            },
        }
    }
    out.pop()
        .ok_or_else(|| make_err(ErrorKind::BadDocument, None, "failed to convert condition"))
}

fn order_to_doc(keys: &[OrderKey]) -> DocValue {
    DocValue::List(
        keys.iter()
            .map(|k| {
                let mut f = Vec::new();
                match &k.target {
                    OrderTarget::Field(name) => push(&mut f, "field", DocValue::Text(name.clone())),
                    OrderTarget::Expr(expr) => {
                        push(&mut f, "expr", DocValue::Text(expr.source.clone()));
                    }
                }
                let dir = match k.dir {
                    SortDir::Asc => "asc",
                    SortDir::Desc => "desc",
                };
                push(&mut f, "dir", DocValue::Text(dir.to_string()));
                if let Some(nulls) = k.nulls {
                    let ns = match nulls {
                        NullsOrder::First => "first",
                        NullsOrder::Last => "last",
                    };
                    push(&mut f, "nulls", DocValue::Text(ns.to_string()));
                }
                DocValue::Object(f)
            })
            .collect(),
    )
}

fn push_walk_options(fields: &mut Vec<(String, DocValue)>, opts: &WalkOptions) {
    push(fields, "links", str_list_doc(&opts.links));
    if let Some(dir) = opts.direction {
        let ds = match dir {
            WalkDir::Out => "out",
            WalkDir::In => "in",
            WalkDir::Both => "both",
        };
        push(fields, "direction", DocValue::Text(ds.to_string()));
    }
    if let Some(to) = &opts.to {
        push(fields, "to", DocValue::Text(to.clone()));
    }
    if let Some(df) = &opts.depth_from {
        push(fields, "depthFrom", param_i64_to_doc(df));
    }
    if let Some(d) = &opts.depth {
        push(fields, "depth", param_i64_to_doc(d));
    }
    if let Some(rule) = &opts.rule {
        push(fields, "rule", DocValue::Text(rule.clone()));
    }
    if opts.path {
        push(fields, "path", DocValue::Bool(true));
    }
    if let Some(budget) = &opts.budget {
        let mut bf = Vec::new();
        if let Some(r) = &budget.rows {
            push(&mut bf, "rows", param_i64_to_doc(r));
        }
        if let Some(b) = &budget.bytes {
            push(&mut bf, "bytes", param_i64_to_doc(b));
        }
        if let Some(ms) = &budget.ms {
            push(&mut bf, "ms", param_i64_to_doc(ms));
        }
        if !bf.is_empty() {
            push(fields, "budget", DocValue::Object(bf));
        }
    }
    if let Some(alias) = &opts.alias {
        push(fields, "as", DocValue::Text(alias.clone()));
    }
}

fn push_join_side(fields: &mut Vec<(String, DocValue)>, side: &JoinSide) -> DocResult<()> {
    if let Some(alias) = &side.alias {
        push(fields, "as", DocValue::Text(alias.clone()));
    }
    if !side.select.is_empty() {
        push(fields, "select", str_list_doc(&side.select));
    }
    if let Some(filter) = &side.filter {
        push(fields, "where", condition_to_doc(filter)?);
    }
    if let Some(limit) = &side.limit {
        push(fields, "limit", param_i64_to_doc(limit));
    }
    Ok(())
}

fn agg_to_doc(agg: &AggSpec) -> DocResult<DocValue> {
    let mut f = Vec::new();
    push(&mut f, "fn", DocValue::Text(agg.func.to_ascii_uppercase()));
    if let Some(field) = &agg.field {
        push(&mut f, "field", DocValue::Text(field.clone()));
    } else if agg.expr.is_none() {
        push(&mut f, "field", DocValue::Text("*".to_string()));
    }
    if let Some(expr) = &agg.expr {
        push(&mut f, "expr", DocValue::Text(expr.source.clone()));
    }
    if !agg.args.is_empty() {
        let mut args = Vec::with_capacity(agg.args.len());
        for a in &agg.args {
            args.push(operand_to_doc(a)?);
        }
        push(&mut f, "args", DocValue::List(args));
    }
    push(&mut f, "as", DocValue::Text(agg.target.clone()));
    Ok(DocValue::Object(f))
}

fn push_options(
    root: &mut Vec<(String, DocValue)>,
    opts: &crate::plan::PlanOptions,
) -> DocResult<()> {
    if let Some(pid) = &opts.project_id {
        push(root, "projectId", DocValue::Text(pid.clone()));
    }
    if let Some(viz) = &opts.viz {
        let mut vf = Vec::new();
        if let Some(kind) = &viz.kind {
            push(&mut vf, "type", DocValue::Text(kind.clone()));
        }
        if !viz.config.is_empty() {
            let mut cf = Vec::with_capacity(viz.config.len());
            for (k, v) in &viz.config {
                cf.push((k.clone(), literal_to_doc(v)?));
            }
            push(&mut vf, "config", DocValue::Object(cf));
        }
        if let Some(auto_viz) = viz.auto_viz {
            push(&mut vf, "autoViz", DocValue::Bool(auto_viz));
        }
        if !vf.is_empty() {
            push(root, "viz", DocValue::Object(vf));
        }
    }
    if let Some(expand) = &opts.expand {
        let val = match expand {
            Expand::All => DocValue::Bool(true),
            Expand::Columns(cols) => str_list_doc(cols),
        };
        push(root, "expand", val);
    }
    if let Some(wf) = &opts.with_formulas {
        let val = match wf {
            FlagOrList::All => DocValue::Bool(true),
            FlagOrList::Names(names) => str_list_doc(names),
        };
        push(root, "withFormulas", val);
    }
    if let Some(wf) = &opts.with_functions {
        let val = match wf {
            FlagOrList::All => DocValue::Bool(true),
            FlagOrList::Names(names) => str_list_doc(names),
        };
        push(root, "withFunctions", val);
    }
    if opts.omit_pipe_stats {
        push(root, "omit_pipe_stats", DocValue::Bool(true));
    }
    Ok(())
}

fn plan_to_doc(plan: &Plan) -> DocResult<DocValue> {
    let mut root = Vec::new();
    push(&mut root, "mode", DocValue::Text("pipe".to_string()));
    if !plan.params.is_empty() {
        let mut params_doc = Vec::with_capacity(plan.params.len());
        for p in &plan.params {
            let mut pf = Vec::new();
            push(&mut pf, "name", DocValue::Text(p.name.clone()));
            let ty = match p.ty {
                ParamType::String => "string",
                ParamType::Int32 => "int32",
                ParamType::Int64 => "int64",
                ParamType::Float => "float",
                ParamType::Bool => "bool",
                ParamType::Datetime => "datetime",
            };
            push(&mut pf, "type", DocValue::Text(ty.to_string()));
            if p.required {
                push(&mut pf, "required", DocValue::Bool(true));
            }
            if let Some(def) = &p.default {
                push(&mut pf, "default", literal_to_doc(def)?);
            }
            if let Some(desc) = &p.description {
                push(&mut pf, "description", param_str_to_doc(desc));
            }
            params_doc.push(DocValue::Object(pf));
        }
        push(&mut root, "params", DocValue::List(params_doc));
    }
    if !plan.given.is_empty() {
        let mut given_doc = Vec::with_capacity(plan.given.len());
        for (k, v) in &plan.given {
            given_doc.push((k.clone(), literal_to_doc(v)?));
        }
        push(&mut root, "parameters", DocValue::Object(given_doc));
    }
    match &plan.head {
        Head::Source(src) => push(&mut root, "from", source_to_doc(src)?),
        Head::Write(wh) => {
            let (kind, table, on, all) = match wh {
                WriteHead::Insert { table } => ("insert", table, None, false),
                WriteHead::Upsert { table, on } => ("upsert", table, Some(on), false),
                WriteHead::Update { table, all } => ("update", table, None, *all),
                WriteHead::Delete { table, all } => ("delete", table, None, *all),
            };
            push(&mut root, "write", DocValue::Text(kind.to_string()));
            push(
                &mut root,
                "from",
                DocValue::Object(vec![("dataset".to_string(), DocValue::Text(table.clone()))]),
            );
            if let Some(on_cols) = on {
                push(&mut root, "on", str_list_doc(on_cols));
            }
            if all {
                push(&mut root, "all", DocValue::Bool(true));
            }
        }
    }
    push_options(&mut root, &plan.options)?;
    push(&mut root, "pipe", pipe_to_doc(&plan.pipe)?);
    Ok(DocValue::Object(root))
}

fn source_to_doc(src: &Source) -> DocResult<DocValue> {
    let mut f = Vec::new();
    match src {
        Source::Dataset(name) => {
            push(&mut f, "dataset", DocValue::Text(name.clone()));
        }
        Source::Call { name, args, named } => {
            push(&mut f, "call", DocValue::Text(name.clone()));
            if !args.is_empty() {
                let mut arr = Vec::with_capacity(args.len());
                for a in args {
                    arr.push(operand_to_doc(a)?);
                }
                push(&mut f, "args", DocValue::List(arr));
            }
            if !named.is_empty() {
                let mut nf = Vec::with_capacity(named.len());
                for (k, v) in named {
                    nf.push((k.clone(), operand_to_doc(v)?));
                }
                push(&mut f, "named", DocValue::Object(nf));
            }
        }
        Source::Walk(ws) => {
            push(&mut f, "walk", DocValue::Text(ws.table.clone()));
            let mut start = Vec::with_capacity(ws.start.len());
            for s in &ws.start {
                start.push(operand_to_doc(s)?);
            }
            push(&mut f, "start", DocValue::List(start));
            push_walk_options(&mut f, &ws.options);
        }
    }
    Ok(DocValue::Object(f))
}

fn push_pipe_stage<'a>(st: &'a Stage, work: &mut Vec<PipeWriteWork<'a>>) {
    match &st.step {
        Step::Intersect { sources, by } => {
            work.push(PipeWriteWork::FinishIntersect {
                id: st.id.as_deref(),
                from: st.from.as_deref(),
                by,
                count: sources.len(),
            });
            for src in sources.iter().rev() {
                work.push(PipeWriteWork::EnterPipe(src));
            }
        }
        Step::Except { left, right, by } => {
            work.push(PipeWriteWork::FinishExcept {
                id: st.id.as_deref(),
                from: st.from.as_deref(),
                by,
            });
            work.push(PipeWriteWork::EnterPipe(right));
            work.push(PipeWriteWork::EnterPipe(left));
        }
        Step::Merge { sources } => {
            work.push(PipeWriteWork::FinishMerge {
                id: st.id.as_deref(),
                from: st.from.as_deref(),
                count: sources.len(),
            });
            for src in sources.iter().rev() {
                work.push(PipeWriteWork::EnterPipe(src));
            }
        }
        Step::Branch {
            when,
            then_pipe,
            else_pipe,
        } => {
            let has_else = !else_pipe.is_empty();
            work.push(PipeWriteWork::FinishBranch {
                id: st.id.as_deref(),
                from: st.from.as_deref(),
                when: &when.source,
                has_else,
            });
            if has_else {
                work.push(PipeWriteWork::EnterPipe(else_pipe));
            }
            work.push(PipeWriteWork::EnterPipe(then_pipe));
        }
        _ => work.push(PipeWriteWork::Leaf(st)),
    }
}

enum PipeWriteWork<'a> {
    EnterPipe(&'a [Stage]),
    FinishPipe(usize),
    Leaf(&'a Stage),
    FinishIntersect {
        id: Option<&'a str>,
        from: Option<&'a str>,
        by: &'a [String],
        count: usize,
    },
    FinishExcept {
        id: Option<&'a str>,
        from: Option<&'a str>,
        by: &'a [String],
    },
    FinishMerge {
        id: Option<&'a str>,
        from: Option<&'a str>,
        count: usize,
    },
    FinishBranch {
        id: Option<&'a str>,
        from: Option<&'a str>,
        when: &'a str,
        has_else: bool,
    },
}

fn pipe_to_doc(stages: &[Stage]) -> DocResult<DocValue> {
    let mut work = vec![PipeWriteWork::EnterPipe(stages)];
    let mut stage_out: Vec<DocValue> = Vec::new();
    let mut pipe_out: Vec<DocValue> = Vec::new();

    while let Some(item) = work.pop() {
        match item {
            PipeWriteWork::EnterPipe(pipe) => {
                work.push(PipeWriteWork::FinishPipe(pipe.len()));
                for st in pipe.iter().rev() {
                    push_pipe_stage(st, &mut work);
                }
            }
            PipeWriteWork::FinishPipe(count) => {
                let start = stage_out.len().saturating_sub(count);
                pipe_out.push(DocValue::List(stage_out.split_off(start)));
            }
            PipeWriteWork::Leaf(st) => {
                stage_out.push(leaf_stage_to_doc(st)?);
            }
            PipeWriteWork::FinishIntersect {
                id,
                from,
                by,
                count,
            } => {
                let start = pipe_out.len().saturating_sub(count);
                let pipes = pipe_out.split_off(start);
                let mut f = stage_header("intersect", id, from);
                let sources = pipes
                    .into_iter()
                    .map(|p| DocValue::Object(vec![("pipe".to_string(), p)]))
                    .collect();
                push(&mut f, "sources", DocValue::List(sources));
                if !by.is_empty() {
                    push(&mut f, "by", str_list_doc(by));
                }
                stage_out.push(DocValue::Object(f));
            }
            PipeWriteWork::FinishExcept { id, from, by } => {
                let right = pipe_out.pop().unwrap_or(DocValue::List(Vec::new()));
                let left = pipe_out.pop().unwrap_or(DocValue::List(Vec::new()));
                let mut f = stage_header("except", id, from);
                push(
                    &mut f,
                    "left",
                    DocValue::Object(vec![("pipe".to_string(), left)]),
                );
                push(
                    &mut f,
                    "right",
                    DocValue::Object(vec![("pipe".to_string(), right)]),
                );
                if !by.is_empty() {
                    push(&mut f, "by", str_list_doc(by));
                }
                stage_out.push(DocValue::Object(f));
            }
            PipeWriteWork::FinishMerge { id, from, count } => {
                let start = pipe_out.len().saturating_sub(count);
                let pipes = pipe_out.split_off(start);
                let mut f = stage_header("merge", id, from);
                let sources = pipes
                    .into_iter()
                    .map(|p| DocValue::Object(vec![("pipe".to_string(), p)]))
                    .collect();
                push(&mut f, "sources", DocValue::List(sources));
                stage_out.push(DocValue::Object(f));
            }
            PipeWriteWork::FinishBranch {
                id,
                from,
                when,
                has_else,
            } => {
                let else_pipe = if has_else { pipe_out.pop() } else { None };
                let then_pipe = pipe_out.pop().unwrap_or(DocValue::List(Vec::new()));
                let mut f = stage_header("branch", id, from);
                push(&mut f, "when", DocValue::Text(when.to_string()));
                push(&mut f, "then", then_pipe);
                if let Some(ep) = else_pipe {
                    push(&mut f, "else", ep);
                }
                stage_out.push(DocValue::Object(f));
            }
        }
    }
    Ok(pipe_out.pop().unwrap_or(DocValue::List(Vec::new())))
}

fn stage_header(op: &str, id: Option<&str>, from: Option<&str>) -> Vec<(String, DocValue)> {
    let mut f = Vec::new();
    push(&mut f, "op", DocValue::Text(op.to_string()));
    if let Some(i) = id {
        push(&mut f, "id", DocValue::Text(i.to_string()));
    }
    if let Some(fr) = from {
        push(&mut f, "from", DocValue::Text(fr.to_string()));
    }
    f
}

fn leaf_stage_to_doc(st: &Stage) -> DocResult<DocValue> {
    let mut f = stage_header(step_op(&st.step), st.id.as_deref(), st.from.as_deref());
    let done = write_reshape_step(&mut f, &st.step)?
        || write_shape_more_step(&mut f, &st.step)?
        || write_time_order_step(&mut f, &st.step)?
        || write_agg_window_step(&mut f, &st.step)?
        || write_join_step(&mut f, &st.step)?
        || write_call_step(&mut f, &st.step)?;
    if !done {
        write_search_write_step(&mut f, &st.step)?;
    }
    Ok(DocValue::Object(f))
}

fn write_reshape_step(f: &mut Vec<(String, DocValue)>, step: &Step) -> DocResult<bool> {
    match step {
        Step::Filter { filter } => push(f, "where", condition_to_doc(filter)?),
        Step::Project { spec } => match spec {
            ProjectSpec::Drop(cols) => push(f, "drop", str_list_doc(cols)),
            ProjectSpec::Select(items) => {
                let sel = if items.is_empty() {
                    vec![DocValue::Object(vec![(
                        "field".to_string(),
                        DocValue::Text("*".to_string()),
                    )])]
                } else {
                    items.iter().map(select_item_to_doc).collect()
                };
                push(f, "select", DocValue::List(sel));
            }
        },
        Step::Rename { map } => {
            let entries = map
                .iter()
                .map(|(old, new)| (old.clone(), DocValue::Text(new.clone())))
                .collect();
            push(f, "map", DocValue::Object(entries));
        }
        Step::Drop { columns } | Step::Returning { columns } => {
            push(f, "columns", str_list_doc(columns));
        }
        Step::Compute { target, source } => {
            push(f, "as", DocValue::Text(target.clone()));
            match source {
                ComputeSource::Expr(expr) => push(f, "expr", DocValue::Text(expr.source.clone())),
                ComputeSource::Formula(expr) => {
                    push(f, "kind", DocValue::Text("formula".to_string()));
                    push(f, "formula", DocValue::Text(expr.source.clone()));
                }
            }
        }
        Step::Sheet {
            formulas,
            on_error,
            column_budget_bytes,
        } => {
            let fl = formulas
                .iter()
                .map(|fm| {
                    let mut ff = Vec::new();
                    push(&mut ff, "as", DocValue::Text(fm.target.clone()));
                    let key = if fm.reduce { "reduce" } else { "expr" };
                    push(&mut ff, key, DocValue::Text(fm.expr.source.clone()));
                    DocValue::Object(ff)
                })
                .collect();
            push(f, "formulas", DocValue::List(fl));
            if *on_error == SheetErrorMode::Null {
                push(f, "onError", DocValue::Text("null".to_string()));
            }
            if let Some(b) = column_budget_bytes
                && !matches!(b, ParamOr::Value(0))
            {
                push(f, "columnBudgetBytes", param_i64_to_doc(b));
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

fn select_item_to_doc(it: &SelectItem) -> DocValue {
    let mut sf = Vec::new();
    match it {
        SelectItem::All { .. } => push(&mut sf, "field", DocValue::Text("*".to_string())),
        SelectItem::Field { field, alias } => {
            push(&mut sf, "field", DocValue::Text(field.clone()));
            if let Some(a) = alias {
                push(&mut sf, "as", DocValue::Text(a.clone()));
            }
        }
        SelectItem::Expr { expr, alias } => {
            push(&mut sf, "expr", DocValue::Text(expr.source.clone()));
            push(&mut sf, "as", DocValue::Text(alias.clone()));
        }
    }
    DocValue::Object(sf)
}

fn write_shape_more_step(f: &mut Vec<(String, DocValue)>, step: &Step) -> DocResult<bool> {
    match step {
        Step::Transform {
            items,
            drop,
            replace,
        } => {
            let tl = items.iter().map(transform_item_to_doc).collect();
            push(f, "compute", DocValue::List(tl));
            if !drop.is_empty() {
                push(f, "drop", str_list_doc(drop));
            }
            if *replace {
                push(f, "replace", DocValue::Bool(true));
            }
        }
        Step::Cast { casts } => {
            push(
                f,
                "casts",
                DocValue::List(casts.iter().map(cast_spec_to_doc).collect()),
            );
        }
        Step::DropNulls { columns, any } => {
            if !columns.is_empty() {
                push(f, "columns", str_list_doc(columns));
            }
            if !*any {
                push(f, "any", DocValue::Bool(false));
            }
        }
        Step::FillNulls {
            columns,
            method,
            value,
            partition_by,
            order_by,
        } => write_fill_nulls(f, columns, *method, value.as_ref(), partition_by, order_by)?,
        Step::Flatten {
            field,
            alias,
            index_as,
            preserve_empty,
        } => {
            push(f, "field", DocValue::Text(field.clone()));
            if let Some(a) = alias {
                push(f, "as", DocValue::Text(a.clone()));
            }
            if let Some(ia) = index_as {
                push(f, "indexAs", DocValue::Text(ia.clone()));
            }
            if *preserve_empty {
                push(f, "preserveEmpty", DocValue::Bool(true));
            }
        }
        Step::UnnestObject {
            field,
            prefix,
            drop,
        } => {
            push(f, "field", DocValue::Text(field.clone()));
            if let Some(p) = prefix.as_deref().filter(|s| !s.is_empty()) {
                push(f, "prefix", DocValue::Text(p.to_string()));
            }
            if *drop {
                push(f, "drop", DocValue::Bool(true));
            }
        }
        Step::Nest { by, into, include } => {
            push(f, "by", str_list_doc(by));
            push(f, "into", DocValue::Text(into.clone()));
            if !include.is_empty() {
                push(f, "include", str_list_doc(include));
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

fn transform_item_to_doc(it: &TransformItem) -> DocValue {
    let mut tf = Vec::new();
    match it {
        TransformItem::Expr { target, expr } => {
            push(&mut tf, "as", DocValue::Text(target.clone()));
            push(&mut tf, "expr", DocValue::Text(expr.source.clone()));
        }
        TransformItem::Copy { target, from } => {
            push(&mut tf, "as", DocValue::Text(target.clone()));
            push(&mut tf, "from", DocValue::Text(from.clone()));
        }
    }
    DocValue::Object(tf)
}

fn cast_spec_to_doc(c: &crate::plan::CastSpec) -> DocValue {
    let mut cf = Vec::new();
    push(&mut cf, "field", DocValue::Text(c.field.clone()));
    let to = match c.to {
        CastType::Int => "int",
        CastType::Float => "float",
        CastType::Bool => "bool",
        CastType::String => "string",
        CastType::Timestamp => "timestamp",
    };
    push(&mut cf, "to", DocValue::Text(to.to_string()));
    if let Some(oe) = c.on_error {
        let oes = match oe {
            CastErrorMode::Null => "null",
            CastErrorMode::Skip => "skip",
            CastErrorMode::Fail => "fail",
        };
        push(&mut cf, "onError", DocValue::Text(oes.to_string()));
    }
    DocValue::Object(cf)
}

fn write_fill_nulls(
    f: &mut Vec<(String, DocValue)>,
    columns: &[String],
    method: FillMethod,
    value: Option<&Operand>,
    partition_by: &[String],
    order_by: &[OrderKey],
) -> DocResult<()> {
    if !columns.is_empty() {
        push(f, "columns", str_list_doc(columns));
    }
    if method != FillMethod::Value {
        let ms = match method {
            FillMethod::Value => "value",
            FillMethod::Zero => "zero",
            FillMethod::Mean => "mean",
            FillMethod::LastValue => "lastValue",
            FillMethod::NextValue => "nextValue",
        };
        push(f, "method", DocValue::Text(ms.to_string()));
    }
    if let Some(v) = value {
        push(f, "value", operand_to_doc(v)?);
    } else if method == FillMethod::Value {
        push(f, "value", DocValue::Null);
    }
    if !partition_by.is_empty() {
        push(f, "partitionBy", str_list_doc(partition_by));
    }
    if !order_by.is_empty() {
        push(f, "orderBy", order_to_doc(order_by));
    }
    Ok(())
}

fn write_pivot(
    f: &mut Vec<(String, DocValue)>,
    row_keys: &[String],
    column_key: &str,
    value_field: &str,
    aggregate: PivotFn,
    fill_value: Option<&Operand>,
    prefix: Option<&str>,
) -> DocResult<()> {
    if !row_keys.is_empty() {
        push(f, "rowKeys", str_list_doc(row_keys));
    }
    push(f, "columnKey", DocValue::Text(column_key.to_string()));
    push(f, "valueField", DocValue::Text(value_field.to_string()));
    if aggregate != PivotFn::First {
        let agg_s = match aggregate {
            PivotFn::Sum => "sum",
            PivotFn::Avg => "avg",
            PivotFn::Count => "count",
            PivotFn::Min => "min",
            PivotFn::Max => "max",
            PivotFn::First => "first",
            PivotFn::Last => "last",
        };
        push(f, "aggregate", DocValue::Text(agg_s.to_string()));
    }
    if let Some(fv) = fill_value
        && !matches!(fv, Operand::Literal(Literal::Null))
    {
        push(f, "fillValue", operand_to_doc(fv)?);
    }
    if let Some(p) = prefix.filter(|s| !s.is_empty()) {
        push(f, "prefix", DocValue::Text(p.to_string()));
    }
    Ok(())
}

fn write_time_order_step(f: &mut Vec<(String, DocValue)>, step: &Step) -> DocResult<bool> {
    match step {
        Step::Pivot {
            row_keys,
            column_key,
            value_field,
            aggregate,
            fill_value,
            prefix,
        } => write_pivot(
            f,
            row_keys,
            column_key,
            value_field,
            *aggregate,
            fill_value.as_ref(),
            prefix.as_deref(),
        )?,
        Step::Unpivot {
            id_cols,
            value_cols,
            name_as,
            value_as,
        } => {
            if !id_cols.is_empty() {
                push(f, "idCols", str_list_doc(id_cols));
            }
            if !value_cols.is_empty() {
                push(f, "valueCols", str_list_doc(value_cols));
            }
            push(f, "nameAs", DocValue::Text(name_as.clone()));
            push(f, "valueAs", DocValue::Text(value_as.clone()));
        }
        Step::Distinct { by } => {
            if !by.is_empty() {
                push(f, "by", str_list_doc(by));
            }
        }
        Step::Dedupe { by, keep, order_by } => {
            push(f, "by", str_list_doc(by));
            if *keep == DedupeKeep::Last {
                push(f, "keep", DocValue::Text("last".to_string()));
            }
            if !order_by.is_empty() {
                push(f, "orderBy", order_to_doc(order_by));
            }
        }
        Step::Sample { size, seed, method } => {
            match size {
                SampleSize::Count(n) => push(f, "n", param_i64_to_doc(n)),
                SampleSize::Ratio(r) => push(f, "ratio", param_f64_to_doc(r)?),
            }
            if let Some(s) = seed {
                push(f, "seed", param_i64_to_doc(s));
            }
            if let Some(m) = method {
                let ms = match m {
                    SampleMethod::Random => "random",
                    SampleMethod::Systematic => "systematic",
                };
                push(f, "method", DocValue::Text(ms.to_string()));
            }
        }
        Step::Assert {
            expr,
            scope,
            message,
        } => {
            push(f, "expr", DocValue::Text(expr.source.clone()));
            if *scope == AssertScope::Overall {
                push(f, "scope", DocValue::Text("overall".to_string()));
            }
            if let Some(msg) = message {
                push(f, "message", param_str_to_doc(msg));
            }
        }
        Step::TimeBucket {
            field,
            interval,
            target,
            tz,
            origin,
        } => {
            push(f, "field", DocValue::Text(field.clone()));
            push(f, "interval", param_str_to_doc(interval));
            push(f, "as", DocValue::Text(target.clone()));
            if let Some(tz_v) = tz {
                push(f, "tz", param_str_to_doc(tz_v));
            }
            if let Some(or_v) = origin {
                push(f, "origin", param_str_to_doc(or_v));
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

fn write_gapfill_and_window(f: &mut Vec<(String, DocValue)>, step: &Step) -> DocResult<bool> {
    match step {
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
            push(f, "field", DocValue::Text(field.clone()));
            push(f, "interval", param_str_to_doc(interval));
            if let Some(s) = start {
                push(f, "start", param_str_to_doc(s));
            }
            if let Some(e) = end.as_ref().or(to.as_ref()) {
                push(f, "end", param_str_to_doc(e));
            }
            if let Some(m) = method {
                let ms = match m {
                    GapfillMethod::Null => "null",
                    GapfillMethod::Zero => "zero",
                    GapfillMethod::LastValue => "lastValue",
                    GapfillMethod::Value => "value",
                };
                push(f, "method", DocValue::Text(ms.to_string()));
            }
            if *method == Some(GapfillMethod::Value) {
                let vdoc = match value {
                    Some(v) => operand_to_doc(v)?,
                    None => DocValue::Null,
                };
                push(f, "value", vdoc);
            }
            if !group_by.is_empty() {
                push(f, "groupBy", str_list_doc(group_by));
            }
            if !carry.is_empty() {
                push(f, "carry", str_list_doc(carry));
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
            push(f, "fn", DocValue::Text(func.to_ascii_lowercase()));
            if let Some(fld) = field {
                push(f, "field", DocValue::Text(fld.clone()));
            }
            if let Some(off) = offset {
                push(f, "offset", param_i64_to_doc(off));
            }
            if let Some(def) = default
                && !matches!(def, Operand::Literal(Literal::Null))
            {
                push(f, "default", operand_to_doc(def)?);
            }
            if !partition_by.is_empty() {
                push(f, "partitionBy", str_list_doc(partition_by));
            }
            if !order_by.is_empty() {
                push(f, "orderBy", order_to_doc(order_by));
            }
            push(f, "as", DocValue::Text(target.clone()));
        }
        _ => return Ok(false),
    }
    Ok(true)
}

fn write_agg_window_step(f: &mut Vec<(String, DocValue)>, step: &Step) -> DocResult<bool> {
    if write_gapfill_and_window(f, step)? {
        return Ok(true);
    }
    match step {
        Step::Sort { by } => push(f, "by", order_to_doc(by)),
        Step::Limit { n } | Step::Skip { n } => push(f, "n", param_i64_to_doc(n)),
        Step::TopPerGroup {
            n,
            by,
            partition_by,
        } => {
            push(f, "n", param_i64_to_doc(n));
            push(f, "by", order_to_doc(by));
            if !partition_by.is_empty() {
                push(f, "partitionBy", str_list_doc(partition_by));
            }
        }
        Step::GroupBy { keys } => push(f, "keys", str_list_doc(keys)),
        Step::Aggregate { keys, aggs } => {
            if !keys.is_empty() {
                push(f, "keys", str_list_doc(keys));
            }
            let mut list = Vec::with_capacity(aggs.len());
            for a in aggs {
                list.push(agg_to_doc(a)?);
            }
            push(f, "aggs", DocValue::List(list));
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
            push(f, "field", DocValue::Text(field.clone()));
            push(f, "bins", param_i64_to_doc(bins));
            if let Some(m) = min {
                push(f, "min", param_f64_to_doc(m)?);
            }
            if let Some(m) = max {
                push(f, "max", param_f64_to_doc(m)?);
            }
            if let Some(ac) = as_count {
                push(f, "asCount", DocValue::Text(ac.clone()));
            }
            if let Some(a_s) = as_start {
                push(f, "asStart", DocValue::Text(a_s.clone()));
            }
            if let Some(ae) = as_end {
                push(f, "asEnd", DocValue::Text(ae.clone()));
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

fn write_join_step(f: &mut Vec<(String, DocValue)>, step: &Step) -> DocResult<bool> {
    match step {
        Step::Lookup {
            dataset,
            on,
            mode,
            side,
            cache_ttl_ms,
        } => {
            push(f, "dataset", DocValue::Text(dataset.clone()));
            push(
                f,
                "on",
                DocValue::Object(vec![
                    ("left".to_string(), DocValue::Text(on.left.clone())),
                    ("right".to_string(), DocValue::Text(on.right.clone())),
                ]),
            );
            if *mode == LookupMode::Inner {
                push(f, "mode", DocValue::Text("inner".to_string()));
            }
            push_join_side(f, side)?;
            if let Some(ttl) = cache_ttl_ms {
                push(f, "cacheTtlMs", param_i64_to_doc(ttl));
            }
        }
        Step::Join {
            join_type,
            dataset,
            on,
            side,
        } => {
            let jt = match join_type {
                JoinType::Inner => "inner",
                JoinType::Left => "left",
                JoinType::Right => "right",
                JoinType::Full => "full",
            };
            push(f, "type", DocValue::Text(jt.to_string()));
            push(f, "dataset", DocValue::Text(dataset.clone()));
            push(
                f,
                "on",
                DocValue::Object(vec![
                    ("left".to_string(), DocValue::Text(on.left.clone())),
                    ("right".to_string(), DocValue::Text(on.right.clone())),
                ]),
            );
            push_join_side(f, side)?;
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
            push(f, "dataset", DocValue::Text(dataset.clone()));
            push(f, "leftTime", DocValue::Text(left_time.clone()));
            push(f, "rightTime", DocValue::Text(right_time.clone()));
            if let Some(lk) = left_key {
                push(f, "leftKey", DocValue::Text(lk.clone()));
            }
            if let Some(rk) = right_key {
                push(f, "rightKey", DocValue::Text(rk.clone()));
            }
            if let Some(d) = direction {
                let ds = match d {
                    AsofDir::Backward => "backward",
                    AsofDir::Forward => "forward",
                    AsofDir::Nearest => "nearest",
                };
                push(f, "direction", DocValue::Text(ds.to_string()));
            }
            if let Some(t) = tolerance {
                push(f, "tolerance", param_str_to_doc(t));
            }
            push_join_side(f, side)?;
        }
        Step::CrossJoin { dataset, side } => {
            push(f, "dataset", DocValue::Text(dataset.clone()));
            push_join_side(f, side)?;
        }
        Step::Tap { label } => {
            if let Some(lbl) = label {
                push(f, "label", DocValue::Text(lbl.clone()));
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

fn write_call_step(f: &mut Vec<(String, DocValue)>, step: &Step) -> DocResult<bool> {
    match step {
        Step::CallFunction {
            name,
            args,
            alias,
            mode,
            pure,
            literal_args,
        } => {
            push(f, "name", DocValue::Text(name.clone()));
            if !args.is_empty() {
                let mut af = Vec::with_capacity(args.len());
                for (k, arg) in args {
                    let av = match arg {
                        CallArg::Column(col) => DocValue::Text(format!("${col}")),
                        CallArg::Param(p) => DocValue::Object(vec![(
                            "$param".to_string(),
                            DocValue::Text(p.clone()),
                        )]),
                        CallArg::Literal(Literal::Text(s)) if !*literal_args => text_operand_doc(s),
                        CallArg::Literal(lit) => literal_value_doc(lit)?,
                    };
                    af.push((k.clone(), av));
                }
                push(f, "args", DocValue::Object(af));
            }
            if let Some(a) = alias {
                push(f, "as", DocValue::Text(a.clone()));
            }
            if *mode == CallMode::Batch {
                push(f, "mode", DocValue::Text("batch".to_string()));
            }
            if *pure {
                push(f, "pure", DocValue::Bool(true));
            }
            if *literal_args {
                push(f, "literalArgs", DocValue::Bool(true));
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
            push(f, "appId", DocValue::Text(app_id.clone()));
            if let Some(m) = method {
                push(f, "method", DocValue::Text(m.clone()));
            }
            if let Some(p) = payload
                && !p.is_empty()
            {
                let mut pf = Vec::with_capacity(p.len());
                for (k, v) in p {
                    pf.push((k.clone(), literal_to_doc(v)?));
                }
                push(f, "payload", DocValue::Object(pf));
            }
            if let Some(c) = capability {
                push(f, "capability", DocValue::Text(c.clone()));
            }
            if !*batch {
                push(f, "batch", DocValue::Bool(false));
            }
            if let Some(ds) = dataset {
                push(f, "dataset", DocValue::Text(ds.clone()));
            }
        }
        Step::Algo { name, params } => {
            push(f, "name", DocValue::Text(name.clone()));
            if let Some(p) = params
                && !p.is_empty()
            {
                let mut pf = Vec::with_capacity(p.len());
                for (k, v) in p {
                    pf.push((k.clone(), literal_to_doc(v)?));
                }
                push(f, "params", DocValue::Object(pf));
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

fn write_near_and_walk(f: &mut Vec<(String, DocValue)>, step: &Step) -> DocResult<bool> {
    match step {
        Step::Near {
            field,
            target,
            within,
            alias,
        } => {
            push(f, "field", DocValue::Text(field.clone()));
            let to_doc = match target {
                NearTarget::Text(s) => text_operand_doc(s),
                NearTarget::Param(p) => DocValue::Text(format!("${p}")),
                NearTarget::Vector(vec) => {
                    let mut arr = Vec::with_capacity(vec.len());
                    for v in vec {
                        arr.push(param_f64_to_doc(v)?);
                    }
                    DocValue::List(arr)
                }
                NearTarget::Point(pt) => DocValue::Object(vec![
                    ("lat".to_string(), param_f64_to_doc(&pt.lat)?),
                    ("lon".to_string(), param_f64_to_doc(&pt.lon)?),
                ]),
            };
            push(f, "to", to_doc);
            if let Some(w) = within {
                push(f, "within", param_f64_to_doc(w)?);
            }
            if let Some(a) = alias {
                push(f, "as", DocValue::Text(a.clone()));
            }
        }
        Step::Walk(ws) => {
            if let Some(start) = &ws.start {
                let mut ids = Vec::with_capacity(start.ids.len());
                for id in &start.ids {
                    ids.push(operand_to_doc(id)?);
                }
                push(
                    f,
                    "start",
                    DocValue::Object(vec![
                        ("table".to_string(), DocValue::Text(start.table.clone())),
                        ("ids".to_string(), DocValue::List(ids)),
                    ]),
                );
            }
            push_walk_options(f, &ws.options);
        }
        _ => return Ok(false),
    }
    Ok(true)
}

fn write_search_write_step(f: &mut Vec<(String, DocValue)>, step: &Step) -> DocResult<()> {
    if write_near_and_walk(f, step)? {
        return Ok(());
    }
    match step {
        Step::AsOf { at } => push(f, "at", param_str_to_doc(at)),
        Step::Match {
            columns,
            query,
            alias,
        } => {
            push(f, "columns", str_list_doc(columns));
            push(f, "for", param_str_to_doc(query));
            if let Some(a) = alias {
                push(f, "as", DocValue::Text(a.clone()));
            }
        }
        Step::With {
            link,
            alias,
            select,
            filter,
            order_by,
            limit,
        } => {
            push(f, "link", DocValue::Text(link.clone()));
            if let Some(a) = alias {
                push(f, "as", DocValue::Text(a.clone()));
            }
            if !select.is_empty() {
                push(f, "select", str_list_doc(select));
            }
            if let Some(cond) = filter {
                push(f, "where", condition_to_doc(cond)?);
            }
            if !order_by.is_empty() {
                push(f, "orderBy", order_to_doc(order_by));
            }
            if let Some(lim) = limit {
                push(f, "limit", param_i64_to_doc(lim));
            }
        }
        Step::Set { assignments } => {
            let mut sf = Vec::with_capacity(assignments.len());
            for (col, sv) in assignments {
                let doc = match sv {
                    SetValue::Operand(op) => operand_to_doc(op)?,
                    SetValue::Expr(expr) => DocValue::Object(vec![(
                        "expr".to_string(),
                        DocValue::Text(expr.source.clone()),
                    )]),
                    SetValue::Json(lit) => {
                        DocValue::Object(vec![("$json".to_string(), literal_to_doc(lit)?)])
                    }
                };
                sf.push((col.clone(), doc));
            }
            push(f, "set", DocValue::Object(sf));
        }
        Step::Rows { input } => {
            let doc = match input {
                RowsInput::Param(p) => DocValue::Text(format!("${p}")),
                RowsInput::List(rows) => {
                    let mut list = Vec::with_capacity(rows.len());
                    for row in rows {
                        let mut rf = Vec::with_capacity(row.len());
                        for (k, v) in row {
                            rf.push((k.clone(), literal_to_doc(v)?));
                        }
                        list.push(DocValue::Object(rf));
                    }
                    DocValue::List(list)
                }
            };
            push(f, "rows", doc);
        }
        _ => {}
    }
    Ok(())
}

const fn step_op(step: &Step) -> &'static str {
    match step {
        Step::Filter { .. } => "filter",
        Step::Project { .. } => "project",
        Step::Rename { .. } => "rename",
        Step::Drop { .. } => "drop",
        Step::Compute { .. } => "compute",
        Step::Sheet { .. } => "sheet",
        Step::Transform { .. } => "transform",
        Step::Cast { .. } => "cast",
        Step::DropNulls { .. } => "dropNulls",
        Step::FillNulls { .. } => "fillNulls",
        Step::Flatten { .. } => "flatten",
        Step::UnnestObject { .. } => "unnestObject",
        Step::Nest { .. } => "nest",
        Step::Pivot { .. } => "pivot",
        Step::Unpivot { .. } => "unpivot",
        Step::Distinct { .. } => "distinct",
        Step::Dedupe { .. } => "dedupe",
        Step::Sample { .. } => "sample",
        Step::Assert { .. } => "assert",
        Step::TimeBucket { .. } => "timeBucket",
        Step::Gapfill { .. } => "gapfill",
        Step::Sort { .. } => "sort",
        Step::Limit { .. } => "limit",
        Step::Skip { .. } => "skip",
        Step::TopPerGroup { .. } => "topPerGroup",
        Step::GroupBy { .. } => "groupBy",
        Step::Aggregate { .. } => "aggregate",
        Step::Histogram { .. } => "histogram",
        Step::Window { .. } => "window",
        Step::Lookup { .. } => "lookup",
        Step::Join { .. } => "join",
        Step::AsofJoin { .. } => "asofJoin",
        Step::CrossJoin { .. } => "crossJoin",
        Step::Intersect { .. } => "intersect",
        Step::Except { .. } => "except",
        Step::Merge { .. } => "merge",
        Step::Branch { .. } => "branch",
        Step::Tap { .. } => "tap",
        Step::CallFunction { .. } => "callFunction",
        Step::CallApp { .. } => "callApp",
        Step::Algo { .. } => "algo",
        Step::AsOf { .. } => "asOf",
        Step::Match { .. } => "match",
        Step::Near { .. } => "near",
        Step::Walk(_) => "walk",
        Step::With { .. } => "with",
        Step::Set { .. } => "set",
        Step::Rows { .. } => "rows",
        Step::Returning { .. } => "returning",
    }
}
