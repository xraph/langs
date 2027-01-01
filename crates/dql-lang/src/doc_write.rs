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
    let fields = plan_to_doc(plan).map_err(|e| *e)?;
    Ok(json_codec::format_json_string(&DocValue::Object(fields)))
}

/// Writes a `Plan` as a canonical pipe-form YAML 1.2 string.
#[allow(
    clippy::result_large_err,
    reason = "public write_yaml signature specified by brief 2.8 returns DqlError directly"
)]
pub fn write_yaml(plan: &Plan) -> Result<String, DqlError> {
    let fields = plan_to_doc(plan).map_err(|e| *e)?;
    Ok(yaml_codec::format_yaml_object(&fields))
}

fn push(fields: &mut Vec<(String, DocValue)>, key: &str, val: DocValue) {
    fields.push((key.to_string(), val));
}

struct DocBuilder {
    non_finite: bool,
}

enum LitFrame<'a> {
    List {
        items: Vec<DocValue>,
        iter: std::slice::Iter<'a, Literal>,
    },
    Obj {
        fields: Vec<(String, DocValue)>,
        pending_key: String,
        iter: std::collections::btree_map::Iter<'a, String, Literal>,
    },
}

impl DocBuilder {
    fn check_finite(&mut self, f: f64) -> DocValue {
        if !f.is_finite() {
            self.non_finite = true;
            return DocValue::Null;
        }
        DocValue::Float(f)
    }

    fn literal_to_doc(&mut self, root: &Literal) -> DocValue {
        let mut frames: Vec<LitFrame<'_>> = Vec::new();
        let mut node = root;
        loop {
            let mut done = match node {
                Literal::Null => DocValue::Null,
                Literal::Bool(b) => DocValue::Bool(*b),
                Literal::Int(n) => DocValue::Int(*n),
                Literal::Float(f) => self.check_finite(*f),
                Literal::Text(s) => DocValue::Text(s.clone()),
                Literal::List(items) => {
                    let mut iter = items.iter();
                    match iter.next() {
                        None => DocValue::List(Vec::new()),
                        Some(first) => {
                            frames.push(LitFrame::List {
                                items: Vec::with_capacity(items.len()),
                                iter,
                            });
                            node = first;
                            continue;
                        }
                    }
                }
                Literal::Object(map) => {
                    let mut iter = map.iter();
                    match iter.next() {
                        None => DocValue::Object(Vec::new()),
                        Some((k, v)) => {
                            frames.push(LitFrame::Obj {
                                fields: Vec::with_capacity(map.len()),
                                pending_key: k.clone(),
                                iter,
                            });
                            node = v;
                            continue;
                        }
                    }
                }
            };
            loop {
                let Some(top) = frames.pop() else {
                    return done;
                };
                match top {
                    LitFrame::List {
                        mut items,
                        mut iter,
                    } => {
                        items.push(done);
                        if let Some(next) = iter.next() {
                            frames.push(LitFrame::List { items, iter });
                            node = next;
                            break;
                        }
                        done = DocValue::List(items);
                    }
                    LitFrame::Obj {
                        mut fields,
                        pending_key,
                        mut iter,
                    } => {
                        fields.push((pending_key, done));
                        if let Some((nk, nv)) = iter.next() {
                            frames.push(LitFrame::Obj {
                                fields,
                                pending_key: nk.clone(),
                                iter,
                            });
                            node = nv;
                            break;
                        }
                        done = DocValue::Object(fields);
                    }
                }
            }
        }
    }

    fn literal_value_doc(&mut self, lit: &Literal) -> DocValue {
        let doc = self.literal_to_doc(lit);
        if let Literal::Object(map) = lit
            && map.len() == 1
            && matches!(
                map.keys().next().map(String::as_str),
                Some("$text" | "$param" | "$json")
            )
        {
            DocValue::Object(vec![("$json".to_string(), doc)])
        } else {
            doc
        }
    }

    fn operand_to_doc(&mut self, op: &Operand) -> DocValue {
        match op {
            Operand::Literal(Literal::Text(s)) => text_operand_doc(s),
            Operand::Literal(lit) => self.literal_value_doc(lit),
            Operand::Param(name) => DocValue::Text(format!("${name}")),
            Operand::BareWord(word) => text_operand_doc(word),
        }
    }

    fn param_f64_to_doc(&mut self, p: &ParamOr<f64>) -> DocValue {
        match p {
            ParamOr::Value(f) => self.check_finite(*f),
            ParamOr::Param(name) => DocValue::Text(format!("${name}")),
        }
    }

    fn test_op_to_fields(&mut self, fields: &mut Vec<(String, DocValue)>, op: &TestOp) {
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
                push(fields, "value", self.operand_to_doc(val));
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
                push(fields, "value", self.operand_to_doc(val));
            }
            TestOp::In { negated, list } => {
                let op_s = if *negated { "not_in" } else { "in" };
                push(fields, "op", DocValue::Text(op_s.to_string()));
                let val_doc = match list {
                    InList::Param(name) => DocValue::Text(format!("${name}")),
                    InList::Items(items) => {
                        DocValue::List(items.iter().map(|it| self.operand_to_doc(it)).collect())
                    }
                };
                push(fields, "value", val_doc);
            }
            TestOp::Between(lo, hi) => {
                push(fields, "op", DocValue::Text("between".to_string()));
                push(
                    fields,
                    "value",
                    DocValue::List(vec![self.operand_to_doc(lo), self.operand_to_doc(hi)]),
                );
            }
            TestOp::IsNull { negated } => {
                let op_s = if *negated { "is_not_null" } else { "is_null" };
                push(fields, "op", DocValue::Text(op_s.to_string()));
            }
        }
    }

    fn condition_to_doc(&mut self, root: &Condition) -> DocValue {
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
                        self.test_op_to_fields(&mut fields, op);
                        out.push(DocValue::Object(fields));
                    }
                },
            }
        }
        out.pop().unwrap_or(DocValue::Null)
    }

    fn push_join_side(&mut self, fields: &mut Vec<(String, DocValue)>, side: &JoinSide) {
        if let Some(alias) = &side.alias {
            push(fields, "as", DocValue::Text(alias.clone()));
        }
        if !side.select.is_empty() {
            push(fields, "select", str_list_doc(&side.select));
        }
        if let Some(filter) = &side.filter {
            push(fields, "where", self.condition_to_doc(filter));
        }
        if let Some(limit) = &side.limit {
            push(fields, "limit", param_i64_to_doc(limit));
        }
    }

    fn agg_to_doc(&mut self, agg: &AggSpec) -> DocValue {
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
            let args = agg.args.iter().map(|a| self.operand_to_doc(a)).collect();
            push(&mut f, "args", DocValue::List(args));
        }
        push(&mut f, "as", DocValue::Text(agg.target.clone()));
        DocValue::Object(f)
    }

    fn push_options(
        &mut self,
        root: &mut Vec<(String, DocValue)>,
        opts: &crate::plan::PlanOptions,
    ) {
        if let Some(pid) = &opts.project_id {
            push(root, "projectId", DocValue::Text(pid.clone()));
        }
        if let Some(viz) = &opts.viz {
            let mut vf = Vec::new();
            if let Some(kind) = &viz.kind {
                push(&mut vf, "type", DocValue::Text(kind.clone()));
            }
            if !viz.config.is_empty() {
                let cf = viz
                    .config
                    .iter()
                    .map(|(k, v)| (k.clone(), self.literal_to_doc(v)))
                    .collect();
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
    }

    fn source_to_doc(&mut self, src: &Source) -> DocValue {
        let mut f = Vec::new();
        match src {
            Source::Dataset(name) => {
                push(&mut f, "dataset", DocValue::Text(name.clone()));
            }
            Source::Call { name, args, named } => {
                push(&mut f, "call", DocValue::Text(name.clone()));
                if !args.is_empty() {
                    let arr = args.iter().map(|a| self.operand_to_doc(a)).collect();
                    push(&mut f, "args", DocValue::List(arr));
                }
                if !named.is_empty() {
                    let nf = named
                        .iter()
                        .map(|(k, v)| (k.clone(), self.operand_to_doc(v)))
                        .collect();
                    push(&mut f, "named", DocValue::Object(nf));
                }
            }
            Source::Walk(ws) => {
                push(&mut f, "walk", DocValue::Text(ws.table.clone()));
                let start = ws.start.iter().map(|s| self.operand_to_doc(s)).collect();
                push(&mut f, "start", DocValue::List(start));
                push_walk_options(&mut f, &ws.options);
            }
        }
        DocValue::Object(f)
    }

    fn pipe_to_doc(&mut self, stages: &[Stage]) -> DocValue {
        let mut work = vec![PipeWriteWork::EnterPipe(stages)];
        let mut stage_out: Vec<DocValue> = Vec::new();
        let mut pipe_out: Vec<Vec<DocValue>> = Vec::new();

        while let Some(item) = work.pop() {
            match item {
                PipeWriteWork::EnterPipe(pipe) => {
                    work.push(PipeWriteWork::FinishPipe(pipe.len()));
                    for st in pipe.iter().rev() {
                        self.push_pipe_stage(st, &mut work);
                    }
                }
                PipeWriteWork::FinishPipe(count) => {
                    let start = stage_out.len().saturating_sub(count);
                    pipe_out.push(stage_out.split_off(start));
                }
                PipeWriteWork::Leaf(doc) => {
                    stage_out.push(doc);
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
                        .map(|p| DocValue::Object(vec![("pipe".to_string(), DocValue::List(p))]))
                        .collect();
                    push(&mut f, "sources", DocValue::List(sources));
                    if !by.is_empty() {
                        push(&mut f, "by", str_list_doc(by));
                    }
                    stage_out.push(DocValue::Object(f));
                }
                PipeWriteWork::FinishExcept { id, from, by } => {
                    let right = pipe_out.pop().unwrap_or_default();
                    let left = pipe_out.pop().unwrap_or_default();
                    let mut f = stage_header("except", id, from);
                    push(
                        &mut f,
                        "left",
                        DocValue::Object(vec![("pipe".to_string(), DocValue::List(left))]),
                    );
                    push(
                        &mut f,
                        "right",
                        DocValue::Object(vec![("pipe".to_string(), DocValue::List(right))]),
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
                        .map(|p| DocValue::Object(vec![("pipe".to_string(), DocValue::List(p))]))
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
                    let then_pipe = pipe_out.pop().unwrap_or_default();
                    let mut f = stage_header("branch", id, from);
                    push(&mut f, "when", DocValue::Text(when.to_string()));
                    push(&mut f, "then", DocValue::List(then_pipe));
                    if let Some(ep) = else_pipe {
                        push(&mut f, "else", DocValue::List(ep));
                    }
                    stage_out.push(DocValue::Object(f));
                }
            }
        }
        DocValue::List(pipe_out.pop().unwrap_or_default())
    }

    #[allow(
        clippy::too_many_lines,
        reason = "single exhaustive dispatch over all 49 Step variants avoids dead fallback arms"
    )]
    fn push_pipe_stage<'a>(&mut self, st: &'a Stage, work: &mut Vec<PipeWriteWork<'a>>) {
        let id = st.id.as_deref();
        let from = st.from.as_deref();
        let mut f = Vec::new();
        let op = match &st.step {
            Step::Intersect { sources, by } => {
                work.push(PipeWriteWork::FinishIntersect {
                    id,
                    from,
                    by,
                    count: sources.len(),
                });
                for src in sources.iter().rev() {
                    work.push(PipeWriteWork::EnterPipe(src));
                }
                return;
            }
            Step::Except { left, right, by } => {
                work.push(PipeWriteWork::FinishExcept { id, from, by });
                work.push(PipeWriteWork::EnterPipe(right));
                work.push(PipeWriteWork::EnterPipe(left));
                return;
            }
            Step::Merge { sources } => {
                work.push(PipeWriteWork::FinishMerge {
                    id,
                    from,
                    count: sources.len(),
                });
                for src in sources.iter().rev() {
                    work.push(PipeWriteWork::EnterPipe(src));
                }
                return;
            }
            Step::Branch {
                when,
                then_pipe,
                else_pipe,
            } => {
                let has_else = !else_pipe.is_empty();
                work.push(PipeWriteWork::FinishBranch {
                    id,
                    from,
                    when: &when.source,
                    has_else,
                });
                if has_else {
                    work.push(PipeWriteWork::EnterPipe(else_pipe));
                }
                work.push(PipeWriteWork::EnterPipe(then_pipe));
                return;
            }
            Step::Filter { filter } => {
                push(&mut f, "where", self.condition_to_doc(filter));
                "filter"
            }
            Step::Project { spec } => {
                write_project(&mut f, spec);
                "project"
            }
            Step::Rename { map } => {
                let entries = map
                    .iter()
                    .map(|(old, new)| (old.clone(), DocValue::Text(new.clone())))
                    .collect();
                push(&mut f, "map", DocValue::Object(entries));
                "rename"
            }
            Step::Drop { columns } => {
                push(&mut f, "columns", str_list_doc(columns));
                "drop"
            }
            Step::Returning { columns } => {
                push(&mut f, "columns", str_list_doc(columns));
                "returning"
            }
            Step::Compute { target, source } => {
                write_compute(&mut f, target, source);
                "compute"
            }
            Step::Sheet {
                formulas,
                on_error,
                column_budget_bytes,
            } => {
                write_sheet(&mut f, formulas, *on_error, column_budget_bytes.as_ref());
                "sheet"
            }
            Step::Transform {
                items,
                drop,
                replace,
            } => {
                write_transform(&mut f, items, drop, *replace);
                "transform"
            }
            Step::Cast { casts } => {
                push(
                    &mut f,
                    "casts",
                    DocValue::List(casts.iter().map(cast_spec_to_doc).collect()),
                );
                "cast"
            }
            Step::DropNulls { columns, any } => {
                if !columns.is_empty() {
                    push(&mut f, "columns", str_list_doc(columns));
                }
                if !*any {
                    push(&mut f, "any", DocValue::Bool(false));
                }
                "dropNulls"
            }
            Step::FillNulls {
                columns,
                method,
                value,
                partition_by,
                order_by,
            } => {
                self.write_fill_nulls(
                    &mut f,
                    columns,
                    *method,
                    value.as_ref(),
                    partition_by,
                    order_by,
                );
                "fillNulls"
            }
            Step::Flatten {
                field,
                alias,
                index_as,
                preserve_empty,
            } => {
                push(&mut f, "field", DocValue::Text(field.clone()));
                if let Some(a) = alias {
                    push(&mut f, "as", DocValue::Text(a.clone()));
                }
                if let Some(ia) = index_as {
                    push(&mut f, "indexAs", DocValue::Text(ia.clone()));
                }
                if *preserve_empty {
                    push(&mut f, "preserveEmpty", DocValue::Bool(true));
                }
                "flatten"
            }
            Step::UnnestObject {
                field,
                prefix,
                drop,
            } => {
                push(&mut f, "field", DocValue::Text(field.clone()));
                if let Some(p) = prefix.as_deref().filter(|s| !s.is_empty()) {
                    push(&mut f, "prefix", DocValue::Text(p.to_string()));
                }
                if *drop {
                    push(&mut f, "drop", DocValue::Bool(true));
                }
                "unnestObject"
            }
            Step::Nest { by, into, include } => {
                push(&mut f, "by", str_list_doc(by));
                push(&mut f, "into", DocValue::Text(into.clone()));
                if !include.is_empty() {
                    push(&mut f, "include", str_list_doc(include));
                }
                "nest"
            }
            Step::Pivot {
                row_keys,
                column_key,
                value_field,
                aggregate,
                fill_value,
                prefix,
            } => {
                self.write_pivot(
                    &mut f,
                    PivotArgs {
                        row_keys,
                        column_key,
                        value_field,
                        aggregate: *aggregate,
                        fill_value: fill_value.as_ref(),
                        prefix: prefix.as_deref(),
                    },
                );
                "pivot"
            }
            Step::Unpivot {
                id_cols,
                value_cols,
                name_as,
                value_as,
            } => {
                if !id_cols.is_empty() {
                    push(&mut f, "idCols", str_list_doc(id_cols));
                }
                if !value_cols.is_empty() {
                    push(&mut f, "valueCols", str_list_doc(value_cols));
                }
                push(&mut f, "nameAs", DocValue::Text(name_as.clone()));
                push(&mut f, "valueAs", DocValue::Text(value_as.clone()));
                "unpivot"
            }
            Step::Distinct { by } => {
                if !by.is_empty() {
                    push(&mut f, "by", str_list_doc(by));
                }
                "distinct"
            }
            Step::Dedupe { by, keep, order_by } => {
                push(&mut f, "by", str_list_doc(by));
                if *keep == DedupeKeep::Last {
                    push(&mut f, "keep", DocValue::Text("last".to_string()));
                }
                if !order_by.is_empty() {
                    push(&mut f, "orderBy", order_to_doc(order_by));
                }
                "dedupe"
            }
            Step::Sample { size, seed, method } => {
                match size {
                    SampleSize::Count(n) => push(&mut f, "n", param_i64_to_doc(n)),
                    SampleSize::Ratio(r) => push(&mut f, "ratio", self.param_f64_to_doc(r)),
                }
                if let Some(s) = seed {
                    push(&mut f, "seed", param_i64_to_doc(s));
                }
                if let Some(m) = method {
                    let ms = match m {
                        SampleMethod::Random => "random",
                        SampleMethod::Systematic => "systematic",
                    };
                    push(&mut f, "method", DocValue::Text(ms.to_string()));
                }
                "sample"
            }
            Step::Assert {
                expr,
                scope,
                message,
            } => {
                push(&mut f, "expr", DocValue::Text(expr.source.clone()));
                if *scope == AssertScope::Overall {
                    push(&mut f, "scope", DocValue::Text("overall".to_string()));
                }
                if let Some(msg) = message {
                    push(&mut f, "message", param_str_to_doc(msg));
                }
                "assert"
            }
            Step::TimeBucket {
                field,
                interval,
                target,
                tz,
                origin,
            } => {
                push(&mut f, "field", DocValue::Text(field.clone()));
                push(&mut f, "interval", param_str_to_doc(interval));
                push(&mut f, "as", DocValue::Text(target.clone()));
                if let Some(tz_v) = tz {
                    push(&mut f, "tz", param_str_to_doc(tz_v));
                }
                if let Some(or_v) = origin {
                    push(&mut f, "origin", param_str_to_doc(or_v));
                }
                "timeBucket"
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
                push(&mut f, "field", DocValue::Text(field.clone()));
                push(&mut f, "interval", param_str_to_doc(interval));
                if let Some(s) = start {
                    push(&mut f, "start", param_str_to_doc(s));
                }
                if let Some(e) = end.as_ref().or(to.as_ref()) {
                    push(&mut f, "end", param_str_to_doc(e));
                }
                if let Some(m) = method {
                    let ms = match m {
                        GapfillMethod::Null => "null",
                        GapfillMethod::Zero => "zero",
                        GapfillMethod::LastValue => "lastValue",
                        GapfillMethod::Value => "value",
                    };
                    push(&mut f, "method", DocValue::Text(ms.to_string()));
                }
                if *method == Some(GapfillMethod::Value) {
                    let vdoc = match value {
                        Some(v) => self.operand_to_doc(v),
                        None => DocValue::Null,
                    };
                    push(&mut f, "value", vdoc);
                }
                if !group_by.is_empty() {
                    push(&mut f, "groupBy", str_list_doc(group_by));
                }
                if !carry.is_empty() {
                    push(&mut f, "carry", str_list_doc(carry));
                }
                "gapfill"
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
                push(&mut f, "fn", DocValue::Text(func.to_ascii_lowercase()));
                if let Some(fld) = field {
                    push(&mut f, "field", DocValue::Text(fld.clone()));
                }
                if let Some(off) = offset {
                    push(&mut f, "offset", param_i64_to_doc(off));
                }
                if let Some(def) = default
                    && !matches!(def, Operand::Literal(Literal::Null))
                {
                    push(&mut f, "default", self.operand_to_doc(def));
                }
                if !partition_by.is_empty() {
                    push(&mut f, "partitionBy", str_list_doc(partition_by));
                }
                if !order_by.is_empty() {
                    push(&mut f, "orderBy", order_to_doc(order_by));
                }
                push(&mut f, "as", DocValue::Text(target.clone()));
                "window"
            }
            Step::Sort { by } => {
                push(&mut f, "by", order_to_doc(by));
                "sort"
            }
            Step::Limit { n } => {
                push(&mut f, "n", param_i64_to_doc(n));
                "limit"
            }
            Step::Skip { n } => {
                push(&mut f, "n", param_i64_to_doc(n));
                "skip"
            }
            Step::TopPerGroup {
                n,
                by,
                partition_by,
            } => {
                push(&mut f, "n", param_i64_to_doc(n));
                push(&mut f, "by", order_to_doc(by));
                if !partition_by.is_empty() {
                    push(&mut f, "partitionBy", str_list_doc(partition_by));
                }
                "topPerGroup"
            }
            Step::GroupBy { keys } => {
                push(&mut f, "keys", str_list_doc(keys));
                "groupBy"
            }
            Step::Aggregate { keys, aggs } => {
                if !keys.is_empty() {
                    push(&mut f, "keys", str_list_doc(keys));
                }
                let list = aggs.iter().map(|a| self.agg_to_doc(a)).collect();
                push(&mut f, "aggs", DocValue::List(list));
                "aggregate"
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
                push(&mut f, "field", DocValue::Text(field.clone()));
                push(&mut f, "bins", param_i64_to_doc(bins));
                if let Some(m) = min {
                    push(&mut f, "min", self.param_f64_to_doc(m));
                }
                if let Some(m) = max {
                    push(&mut f, "max", self.param_f64_to_doc(m));
                }
                if let Some(ac) = as_count {
                    push(&mut f, "asCount", DocValue::Text(ac.clone()));
                }
                if let Some(a_s) = as_start {
                    push(&mut f, "asStart", DocValue::Text(a_s.clone()));
                }
                if let Some(ae) = as_end {
                    push(&mut f, "asEnd", DocValue::Text(ae.clone()));
                }
                "histogram"
            }
            Step::Lookup {
                dataset,
                on,
                mode,
                side,
                cache_ttl_ms,
            } => {
                push(&mut f, "dataset", DocValue::Text(dataset.clone()));
                push(
                    &mut f,
                    "on",
                    DocValue::Object(vec![
                        ("left".to_string(), DocValue::Text(on.left.clone())),
                        ("right".to_string(), DocValue::Text(on.right.clone())),
                    ]),
                );
                if *mode == LookupMode::Inner {
                    push(&mut f, "mode", DocValue::Text("inner".to_string()));
                }
                self.push_join_side(&mut f, side);
                if let Some(ttl) = cache_ttl_ms {
                    push(&mut f, "cacheTtlMs", param_i64_to_doc(ttl));
                }
                "lookup"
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
                push(&mut f, "type", DocValue::Text(jt.to_string()));
                push(&mut f, "dataset", DocValue::Text(dataset.clone()));
                push(
                    &mut f,
                    "on",
                    DocValue::Object(vec![
                        ("left".to_string(), DocValue::Text(on.left.clone())),
                        ("right".to_string(), DocValue::Text(on.right.clone())),
                    ]),
                );
                self.push_join_side(&mut f, side);
                "join"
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
                push(&mut f, "dataset", DocValue::Text(dataset.clone()));
                push(&mut f, "leftTime", DocValue::Text(left_time.clone()));
                push(&mut f, "rightTime", DocValue::Text(right_time.clone()));
                if let Some(lk) = left_key {
                    push(&mut f, "leftKey", DocValue::Text(lk.clone()));
                }
                if let Some(rk) = right_key {
                    push(&mut f, "rightKey", DocValue::Text(rk.clone()));
                }
                if let Some(d) = direction {
                    let ds = match d {
                        AsofDir::Backward => "backward",
                        AsofDir::Forward => "forward",
                        AsofDir::Nearest => "nearest",
                    };
                    push(&mut f, "direction", DocValue::Text(ds.to_string()));
                }
                if let Some(t) = tolerance {
                    push(&mut f, "tolerance", param_str_to_doc(t));
                }
                self.push_join_side(&mut f, side);
                "asofJoin"
            }
            Step::CrossJoin { dataset, side } => {
                push(&mut f, "dataset", DocValue::Text(dataset.clone()));
                self.push_join_side(&mut f, side);
                "crossJoin"
            }
            Step::Tap { label } => {
                if let Some(lbl) = label {
                    push(&mut f, "label", DocValue::Text(lbl.clone()));
                }
                "tap"
            }
            Step::CallFunction {
                name,
                args,
                alias,
                mode,
                pure,
                literal_args,
            } => {
                push(&mut f, "name", DocValue::Text(name.clone()));
                if !args.is_empty() {
                    let af = args
                        .iter()
                        .map(|(k, arg)| {
                            let av = match arg {
                                CallArg::Column(col) => DocValue::Text(format!("${col}")),
                                CallArg::Param(p) => DocValue::Object(vec![(
                                    "$param".to_string(),
                                    DocValue::Text(p.clone()),
                                )]),
                                CallArg::Literal(Literal::Text(s)) if !*literal_args => {
                                    text_operand_doc(s)
                                }
                                CallArg::Literal(lit) => self.literal_value_doc(lit),
                            };
                            (k.clone(), av)
                        })
                        .collect();
                    push(&mut f, "args", DocValue::Object(af));
                }
                if let Some(a) = alias {
                    push(&mut f, "as", DocValue::Text(a.clone()));
                }
                if *mode == CallMode::Batch {
                    push(&mut f, "mode", DocValue::Text("batch".to_string()));
                }
                if *pure {
                    push(&mut f, "pure", DocValue::Bool(true));
                }
                if *literal_args {
                    push(&mut f, "literalArgs", DocValue::Bool(true));
                }
                "callFunction"
            }
            Step::CallApp {
                app_id,
                method,
                payload,
                capability,
                batch,
                dataset,
            } => {
                push(&mut f, "appId", DocValue::Text(app_id.clone()));
                if let Some(m) = method {
                    push(&mut f, "method", DocValue::Text(m.clone()));
                }
                if let Some(p) = payload
                    && !p.is_empty()
                {
                    let pf = p
                        .iter()
                        .map(|(k, v)| (k.clone(), self.literal_to_doc(v)))
                        .collect();
                    push(&mut f, "payload", DocValue::Object(pf));
                }
                if let Some(c) = capability {
                    push(&mut f, "capability", DocValue::Text(c.clone()));
                }
                if !*batch {
                    push(&mut f, "batch", DocValue::Bool(false));
                }
                if let Some(ds) = dataset {
                    push(&mut f, "dataset", DocValue::Text(ds.clone()));
                }
                "callApp"
            }
            Step::Algo { name, params } => {
                push(&mut f, "name", DocValue::Text(name.clone()));
                if let Some(p) = params
                    && !p.is_empty()
                {
                    let pf = p
                        .iter()
                        .map(|(k, v)| (k.clone(), self.literal_to_doc(v)))
                        .collect();
                    push(&mut f, "params", DocValue::Object(pf));
                }
                "algo"
            }
            Step::Near {
                field,
                target,
                within,
                alias,
            } => {
                push(&mut f, "field", DocValue::Text(field.clone()));
                let to_doc = match target {
                    NearTarget::Text(s) => text_operand_doc(s),
                    NearTarget::Param(p) => DocValue::Text(format!("${p}")),
                    NearTarget::Vector(vec) => {
                        DocValue::List(vec.iter().map(|v| self.param_f64_to_doc(v)).collect())
                    }
                    NearTarget::Point(pt) => DocValue::Object(vec![
                        ("lat".to_string(), self.param_f64_to_doc(&pt.lat)),
                        ("lon".to_string(), self.param_f64_to_doc(&pt.lon)),
                    ]),
                };
                push(&mut f, "to", to_doc);
                if let Some(w) = within {
                    push(&mut f, "within", self.param_f64_to_doc(w));
                }
                if let Some(a) = alias {
                    push(&mut f, "as", DocValue::Text(a.clone()));
                }
                "near"
            }
            Step::Walk(ws) => {
                if let Some(start) = &ws.start {
                    let ids = start.ids.iter().map(|id| self.operand_to_doc(id)).collect();
                    push(
                        &mut f,
                        "start",
                        DocValue::Object(vec![
                            ("table".to_string(), DocValue::Text(start.table.clone())),
                            ("ids".to_string(), DocValue::List(ids)),
                        ]),
                    );
                }
                push_walk_options(&mut f, &ws.options);
                "walk"
            }
            Step::AsOf { at } => {
                push(&mut f, "at", param_str_to_doc(at));
                "asOf"
            }
            Step::Match {
                columns,
                query,
                alias,
            } => {
                push(&mut f, "columns", str_list_doc(columns));
                push(&mut f, "for", param_str_to_doc(query));
                if let Some(a) = alias {
                    push(&mut f, "as", DocValue::Text(a.clone()));
                }
                "match"
            }
            Step::With {
                link,
                alias,
                select,
                filter,
                order_by,
                limit,
            } => {
                push(&mut f, "link", DocValue::Text(link.clone()));
                if let Some(a) = alias {
                    push(&mut f, "as", DocValue::Text(a.clone()));
                }
                if !select.is_empty() {
                    push(&mut f, "select", str_list_doc(select));
                }
                if let Some(cond) = filter {
                    push(&mut f, "where", self.condition_to_doc(cond));
                }
                if !order_by.is_empty() {
                    push(&mut f, "orderBy", order_to_doc(order_by));
                }
                if let Some(lim) = limit {
                    push(&mut f, "limit", param_i64_to_doc(lim));
                }
                "with"
            }
            Step::Set { assignments } => {
                let sf = assignments
                    .iter()
                    .map(|(col, sv)| {
                        let doc = match sv {
                            SetValue::Operand(op) => self.operand_to_doc(op),
                            SetValue::Expr(expr) => DocValue::Object(vec![(
                                "expr".to_string(),
                                DocValue::Text(expr.source.clone()),
                            )]),
                            SetValue::Json(lit) => DocValue::Object(vec![(
                                "$json".to_string(),
                                self.literal_to_doc(lit),
                            )]),
                        };
                        (col.clone(), doc)
                    })
                    .collect();
                push(&mut f, "set", DocValue::Object(sf));
                "set"
            }
            Step::Rows { input } => {
                let doc = match input {
                    RowsInput::Param(p) => DocValue::Text(format!("${p}")),
                    RowsInput::List(rows) => DocValue::List(
                        rows.iter()
                            .map(|row| {
                                DocValue::Object(
                                    row.iter()
                                        .map(|(k, v)| (k.clone(), self.literal_to_doc(v)))
                                        .collect(),
                                )
                            })
                            .collect(),
                    ),
                };
                push(&mut f, "rows", doc);
                "rows"
            }
        };
        let mut header = stage_header(op, id, from);
        header.append(&mut f);
        work.push(PipeWriteWork::Leaf(DocValue::Object(header)));
    }

    fn write_fill_nulls(
        &mut self,
        f: &mut Vec<(String, DocValue)>,
        columns: &[String],
        method: FillMethod,
        value: Option<&Operand>,
        partition_by: &[String],
        order_by: &[OrderKey],
    ) {
        if !columns.is_empty() {
            push(f, "columns", str_list_doc(columns));
        }
        let method_s = match method {
            FillMethod::Value => None,
            FillMethod::Zero => Some("zero"),
            FillMethod::Mean => Some("mean"),
            FillMethod::LastValue => Some("lastValue"),
            FillMethod::NextValue => Some("nextValue"),
        };
        if let Some(ms) = method_s {
            push(f, "method", DocValue::Text(ms.to_string()));
        }
        if let Some(v) = value {
            push(f, "value", self.operand_to_doc(v));
        } else if method == FillMethod::Value {
            push(f, "value", DocValue::Null);
        }
        if !partition_by.is_empty() {
            push(f, "partitionBy", str_list_doc(partition_by));
        }
        if !order_by.is_empty() {
            push(f, "orderBy", order_to_doc(order_by));
        }
    }

    fn write_pivot(&mut self, f: &mut Vec<(String, DocValue)>, args: PivotArgs<'_>) {
        if !args.row_keys.is_empty() {
            push(f, "rowKeys", str_list_doc(args.row_keys));
        }
        push(f, "columnKey", DocValue::Text(args.column_key.to_string()));
        push(
            f,
            "valueField",
            DocValue::Text(args.value_field.to_string()),
        );
        let agg_s = match args.aggregate {
            PivotFn::First => None,
            PivotFn::Sum => Some("sum"),
            PivotFn::Avg => Some("avg"),
            PivotFn::Count => Some("count"),
            PivotFn::Min => Some("min"),
            PivotFn::Max => Some("max"),
            PivotFn::Last => Some("last"),
        };
        if let Some(s) = agg_s {
            push(f, "aggregate", DocValue::Text(s.to_string()));
        }
        if let Some(fv) = args.fill_value
            && !matches!(fv, Operand::Literal(Literal::Null))
        {
            push(f, "fillValue", self.operand_to_doc(fv));
        }
        if let Some(p) = args.prefix.filter(|s| !s.is_empty()) {
            push(f, "prefix", DocValue::Text(p.to_string()));
        }
    }
}

#[derive(Clone, Copy)]
struct PivotArgs<'a> {
    row_keys: &'a [String],
    column_key: &'a str,
    value_field: &'a str,
    aggregate: PivotFn,
    fill_value: Option<&'a Operand>,
    prefix: Option<&'a str>,
}

fn text_operand_doc(s: &str) -> DocValue {
    if parse_param_name(s).is_some() {
        DocValue::Object(vec![("$text".to_string(), DocValue::Text(s.to_string()))])
    } else {
        DocValue::Text(s.to_string())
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

fn str_list_doc(items: &[String]) -> DocValue {
    DocValue::List(items.iter().cloned().map(DocValue::Text).collect())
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

fn plan_to_doc(plan: &Plan) -> DocResult<Vec<(String, DocValue)>> {
    let mut b = DocBuilder { non_finite: false };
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
                push(&mut pf, "default", b.literal_to_doc(def));
            }
            if let Some(desc) = &p.description {
                push(&mut pf, "description", param_str_to_doc(desc));
            }
            params_doc.push(DocValue::Object(pf));
        }
        push(&mut root, "params", DocValue::List(params_doc));
    }
    if !plan.given.is_empty() {
        let given_doc = plan
            .given
            .iter()
            .map(|(k, v)| (k.clone(), b.literal_to_doc(v)))
            .collect();
        push(&mut root, "parameters", DocValue::Object(given_doc));
    }
    match &plan.head {
        Head::Source(src) => push(&mut root, "from", b.source_to_doc(src)),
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
    b.push_options(&mut root, &plan.options);
    push(&mut root, "pipe", b.pipe_to_doc(&plan.pipe));
    if b.non_finite {
        return Err(make_err(
            ErrorKind::BadNumber,
            None,
            "non-finite floating-point value cannot be serialized",
        ));
    }
    Ok(root)
}

enum PipeWriteWork<'a> {
    EnterPipe(&'a [Stage]),
    FinishPipe(usize),
    Leaf(DocValue),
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

fn write_project(f: &mut Vec<(String, DocValue)>, spec: &ProjectSpec) {
    match spec {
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
    }
}

fn write_compute(f: &mut Vec<(String, DocValue)>, target: &str, source: &ComputeSource) {
    push(f, "as", DocValue::Text(target.to_string()));
    match source {
        ComputeSource::Expr(expr) => push(f, "expr", DocValue::Text(expr.source.clone())),
        ComputeSource::Formula(expr) => {
            push(f, "kind", DocValue::Text("formula".to_string()));
            push(f, "formula", DocValue::Text(expr.source.clone()));
        }
    }
}

fn write_sheet(
    f: &mut Vec<(String, DocValue)>,
    formulas: &[crate::plan::SheetFormula],
    on_error: SheetErrorMode,
    column_budget_bytes: Option<&ParamOr<i64>>,
) {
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
    if on_error == SheetErrorMode::Null {
        push(f, "onError", DocValue::Text("null".to_string()));
    }
    if let Some(b) = column_budget_bytes
        && !matches!(b, ParamOr::Value(0))
    {
        push(f, "columnBudgetBytes", param_i64_to_doc(b));
    }
}

fn write_transform(
    f: &mut Vec<(String, DocValue)>,
    items: &[TransformItem],
    drop: &[String],
    replace: bool,
) {
    let tl = items.iter().map(transform_item_to_doc).collect();
    push(f, "compute", DocValue::List(tl));
    if !drop.is_empty() {
        push(f, "drop", str_list_doc(drop));
    }
    if replace {
        push(f, "replace", DocValue::Bool(true));
    }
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
