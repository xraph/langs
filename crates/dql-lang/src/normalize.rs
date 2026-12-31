//! Plan normalization into canonical normal form.

use crate::plan::{
    AggSpec, ComputeSource, FillMethod, GapfillMethod, Head, JoinSide, Plan, ProjectSpec,
    SelectItem, SetValue, SheetFormula, Source, Stage, Step, TransformItem, WalkSource, WalkStart,
    WalkStep,
};
use crate::types::{
    Condition, Expr, InList, Literal, Operand, OrderKey, OrderTarget, ParamDecl, TestOp,
};

impl Plan {
    /// Returns the plan in canonical normal form.
    #[must_use]
    pub fn normalize(&self) -> Plan {
        Plan {
            params: self.params.iter().map(normalize_param).collect(),
            given: self.given.clone(),
            options: self.options.clone(),
            head: normalize_head(&self.head),
            pipe: normalize_pipe(&self.pipe),
        }
    }
}

fn normalize_param(param: &ParamDecl) -> ParamDecl {
    ParamDecl {
        name: param.name.clone(),
        ty: param.ty,
        required: param.required,
        default: param.default.clone(),
        description: param.description.clone(),
        at: None,
    }
}

fn normalize_expr(expr: &Expr) -> Expr {
    Expr {
        source: expr.source.clone(),
        at: None,
    }
}

fn normalize_operand(operand: &Operand) -> Operand {
    match operand {
        Operand::BareWord(word) => Operand::Literal(Literal::Text(word.clone())),
        other => other.clone(),
    }
}

fn is_null_operand(operand: &Operand) -> bool {
    matches!(operand, Operand::Literal(Literal::Null))
}

fn normalize_head(head: &Head) -> Head {
    match head {
        Head::Source(Source::Call { name, args, named }) => Head::Source(Source::Call {
            name: name.clone(),
            args: args.iter().map(normalize_operand).collect(),
            named: named
                .iter()
                .map(|(k, v)| (k.clone(), normalize_operand(v)))
                .collect(),
        }),
        Head::Source(Source::Walk(ws)) => Head::Source(Source::Walk(WalkSource {
            table: ws.table.clone(),
            start: ws.start.iter().map(normalize_operand).collect(),
            options: ws.options.clone(),
        })),
        other => other.clone(),
    }
}

fn normalize_pipe(stages: &[Stage]) -> Vec<Stage> {
    stages.iter().map(normalize_stage).collect()
}

fn normalize_stage(stage: &Stage) -> Stage {
    Stage {
        id: stage.id.clone(),
        from: stage.from.clone(),
        step: normalize_step(&stage.step),
        at: None,
    }
}

fn normalize_condition(cond: &Condition) -> Condition {
    match cond {
        Condition::Test { field, op, .. } => Condition::Test {
            field: field.clone(),
            op: normalize_test_op(op),
            at: None,
        },
        Condition::And(items) => {
            let mut normalized: Vec<Condition> = items.iter().map(normalize_condition).collect();
            if normalized.len() == 1 {
                normalized.remove(0)
            } else {
                Condition::And(normalized)
            }
        }
        Condition::Or(items) => {
            let mut normalized: Vec<Condition> = items.iter().map(normalize_condition).collect();
            if normalized.len() == 1 {
                normalized.remove(0)
            } else {
                Condition::Or(normalized)
            }
        }
        Condition::Not(inner) => Condition::Not(Box::new(normalize_condition(inner))),
        Condition::Expr(expr) => Condition::Expr(normalize_expr(expr)),
    }
}

fn normalize_test_op(op: &TestOp) -> TestOp {
    match op {
        TestOp::Compare(cmp, val) => TestOp::Compare(*cmp, normalize_operand(val)),
        TestOp::Text(text_op, val) => TestOp::Text(*text_op, normalize_operand(val)),
        TestOp::In { negated, list } => TestOp::In {
            negated: *negated,
            list: match list {
                InList::Items(items) => {
                    InList::Items(items.iter().map(normalize_operand).collect())
                }
                InList::Param(name) => InList::Param(name.clone()),
            },
        },
        TestOp::Between(lo, hi) => TestOp::Between(normalize_operand(lo), normalize_operand(hi)),
        TestOp::IsNull { negated } => TestOp::IsNull { negated: *negated },
    }
}

fn normalize_order_key(key: &OrderKey) -> OrderKey {
    OrderKey {
        target: match &key.target {
            OrderTarget::Field(name) => OrderTarget::Field(name.clone()),
            OrderTarget::Expr(expr) => OrderTarget::Expr(normalize_expr(expr)),
        },
        dir: key.dir,
        nulls: key.nulls,
    }
}

fn normalize_join_side(side: &JoinSide) -> JoinSide {
    JoinSide {
        alias: side.alias.clone(),
        select: side.select.clone(),
        filter: side.filter.as_ref().map(normalize_condition),
        limit: side.limit.clone(),
    }
}

fn normalize_empty_prefix(prefix: Option<&String>) -> Option<String> {
    prefix.filter(|s| !s.is_empty()).cloned()
}

fn normalize_step(step: &Step) -> Step {
    normalize_reshape_step(step)
        .or_else(|| normalize_null_and_pivot_step(step))
        .or_else(|| normalize_agg_and_window_step(step))
        .or_else(|| normalize_join_step(step))
        .or_else(|| normalize_pipe_and_write_step(step))
        .unwrap_or_else(|| step.clone())
}

fn normalize_reshape_step(step: &Step) -> Option<Step> {
    Some(match step {
        Step::Filter { filter } => Step::Filter {
            filter: normalize_condition(filter),
        },
        Step::Project { spec } => Step::Project {
            spec: normalize_project(spec),
        },
        Step::Rename { map } => {
            let mut sorted = map.clone();
            sorted.sort_by(|a, b| a.0.cmp(&b.0));
            Step::Rename { map: sorted }
        }
        Step::Compute { target, source } => Step::Compute {
            target: target.clone(),
            source: match source {
                ComputeSource::Expr(expr) => ComputeSource::Expr(normalize_expr(expr)),
                ComputeSource::Formula(expr) => ComputeSource::Formula(normalize_expr(expr)),
            },
        },
        Step::Sheet {
            formulas,
            on_error,
            column_budget_bytes,
        } => Step::Sheet {
            formulas: formulas
                .iter()
                .map(|f| SheetFormula {
                    target: f.target.clone(),
                    reduce: f.reduce,
                    expr: normalize_expr(&f.expr),
                })
                .collect(),
            on_error: *on_error,
            column_budget_bytes: column_budget_bytes
                .as_ref()
                .filter(|b| !matches!(b, crate::types::ParamOr::Value(0)))
                .cloned(),
        },
        Step::Transform {
            items,
            drop,
            replace,
        } => Step::Transform {
            items: items
                .iter()
                .map(|item| match item {
                    TransformItem::Expr { target, expr } => TransformItem::Expr {
                        target: target.clone(),
                        expr: normalize_expr(expr),
                    },
                    TransformItem::Copy { target, from } => TransformItem::Copy {
                        target: target.clone(),
                        from: from.clone(),
                    },
                })
                .collect(),
            drop: drop.clone(),
            replace: *replace,
        },
        _ => return None,
    })
}

fn normalize_null_and_pivot_step(step: &Step) -> Option<Step> {
    Some(match step {
        Step::FillNulls {
            columns,
            method,
            value,
            partition_by,
            order_by,
        } => Step::FillNulls {
            columns: columns.clone(),
            method: *method,
            value: value.as_ref().map(normalize_operand).or_else(|| {
                if *method == FillMethod::Value {
                    Some(Operand::Literal(Literal::Null))
                } else {
                    None
                }
            }),
            partition_by: partition_by.clone(),
            order_by: order_by.iter().map(normalize_order_key).collect(),
        },
        Step::UnnestObject {
            field,
            prefix,
            drop,
        } => Step::UnnestObject {
            field: field.clone(),
            prefix: normalize_empty_prefix(prefix.as_ref()),
            drop: *drop,
        },
        Step::Pivot {
            row_keys,
            column_key,
            value_field,
            aggregate,
            fill_value,
            prefix,
        } => Step::Pivot {
            row_keys: row_keys.clone(),
            column_key: column_key.clone(),
            value_field: value_field.clone(),
            aggregate: *aggregate,
            fill_value: fill_value
                .as_ref()
                .map(normalize_operand)
                .filter(|v| !is_null_operand(v)),
            prefix: normalize_empty_prefix(prefix.as_ref()),
        },
        _ => return None,
    })
}

fn normalize_agg_and_window_step(step: &Step) -> Option<Step> {
    Some(match step {
        Step::Dedupe { by, keep, order_by } => Step::Dedupe {
            by: by.clone(),
            keep: *keep,
            order_by: order_by.iter().map(normalize_order_key).collect(),
        },
        Step::Assert {
            expr,
            scope,
            message,
        } => Step::Assert {
            expr: normalize_expr(expr),
            scope: *scope,
            message: message.clone(),
        },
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
        } => Step::Gapfill {
            field: field.clone(),
            interval: interval.clone(),
            start: start.clone(),
            end: end.clone().or_else(|| to.clone()),
            to: None,
            method: *method,
            value: if *method == Some(GapfillMethod::Value) {
                value
                    .as_ref()
                    .map(normalize_operand)
                    .or(Some(Operand::Literal(Literal::Null)))
            } else {
                None
            },
            group_by: group_by.clone(),
            carry: carry.clone(),
        },
        Step::Sort { by } => Step::Sort {
            by: by.iter().map(normalize_order_key).collect(),
        },
        Step::TopPerGroup {
            n,
            by,
            partition_by,
        } => Step::TopPerGroup {
            n: n.clone(),
            by: by.iter().map(normalize_order_key).collect(),
            partition_by: partition_by.clone(),
        },
        Step::Aggregate { keys, aggs } => Step::Aggregate {
            keys: keys.clone(),
            aggs: aggs.iter().map(normalize_agg).collect(),
        },
        Step::Window {
            func,
            field,
            offset,
            default,
            partition_by,
            order_by,
            target,
        } => Step::Window {
            func: func.to_ascii_lowercase(),
            field: field.clone(),
            offset: offset.clone(),
            default: default
                .as_ref()
                .map(normalize_operand)
                .filter(|v| !is_null_operand(v)),
            partition_by: partition_by.clone(),
            order_by: order_by.iter().map(normalize_order_key).collect(),
            target: target.clone(),
        },
        _ => return None,
    })
}

fn normalize_join_step(step: &Step) -> Option<Step> {
    Some(match step {
        Step::Lookup {
            dataset,
            on,
            mode,
            side,
            cache_ttl_ms,
        } => Step::Lookup {
            dataset: dataset.clone(),
            on: on.clone(),
            mode: *mode,
            side: normalize_join_side(side),
            cache_ttl_ms: cache_ttl_ms.clone(),
        },
        Step::Join {
            join_type,
            dataset,
            on,
            side,
        } => Step::Join {
            join_type: *join_type,
            dataset: dataset.clone(),
            on: on.clone(),
            side: normalize_join_side(side),
        },
        Step::AsofJoin {
            dataset,
            left_time,
            right_time,
            left_key,
            right_key,
            direction,
            tolerance,
            side,
        } => Step::AsofJoin {
            dataset: dataset.clone(),
            left_time: left_time.clone(),
            right_time: right_time.clone(),
            left_key: left_key.clone(),
            right_key: right_key.clone(),
            direction: *direction,
            tolerance: tolerance.clone(),
            side: normalize_join_side(side),
        },
        Step::CrossJoin { dataset, side } => Step::CrossJoin {
            dataset: dataset.clone(),
            side: normalize_join_side(side),
        },
        Step::With {
            link,
            alias,
            select,
            filter,
            order_by,
            limit,
        } => Step::With {
            link: link.clone(),
            alias: alias.clone(),
            select: select.clone(),
            filter: filter.as_ref().map(normalize_condition),
            order_by: order_by.iter().map(normalize_order_key).collect(),
            limit: limit.clone(),
        },
        _ => return None,
    })
}

fn normalize_pipe_and_write_step(step: &Step) -> Option<Step> {
    Some(match step {
        Step::Intersect { sources, by } => Step::Intersect {
            sources: sources.iter().map(|s| normalize_pipe(s)).collect(),
            by: by.clone(),
        },
        Step::Except { left, right, by } => Step::Except {
            left: normalize_pipe(left),
            right: normalize_pipe(right),
            by: by.clone(),
        },
        Step::Merge { sources } => Step::Merge {
            sources: sources.iter().map(|s| normalize_pipe(s)).collect(),
        },
        Step::Branch {
            when,
            then_pipe,
            else_pipe,
        } => Step::Branch {
            when: normalize_expr(when),
            then_pipe: normalize_pipe(then_pipe),
            else_pipe: normalize_pipe(else_pipe),
        },
        Step::Walk(ws) => Step::Walk(WalkStep {
            start: ws.start.as_ref().map(|s| WalkStart {
                table: s.table.clone(),
                ids: s.ids.iter().map(normalize_operand).collect(),
            }),
            options: ws.options.clone(),
        }),
        Step::Set { assignments } => Step::Set {
            assignments: assignments
                .iter()
                .map(|(col, val)| {
                    let norm_val = match val {
                        SetValue::Operand(op) => SetValue::Operand(normalize_operand(op)),
                        SetValue::Expr(expr) => SetValue::Expr(normalize_expr(expr)),
                        SetValue::Json(lit) => SetValue::Json(lit.clone()),
                    };
                    (col.clone(), norm_val)
                })
                .collect(),
        },
        _ => return None,
    })
}

fn normalize_project(spec: &ProjectSpec) -> ProjectSpec {
    match spec {
        ProjectSpec::Drop(cols) => ProjectSpec::Drop(cols.clone()),
        ProjectSpec::Select(items) if items.is_empty() => {
            ProjectSpec::Select(vec![SelectItem::All { alias: None }])
        }
        ProjectSpec::Select(items) => ProjectSpec::Select(
            items
                .iter()
                .map(|item| match item {
                    SelectItem::All { .. } => SelectItem::All { alias: None },
                    SelectItem::Field { field, alias } => SelectItem::Field {
                        field: field.clone(),
                        alias: alias.clone(),
                    },
                    SelectItem::Expr { expr, alias } => SelectItem::Expr {
                        expr: normalize_expr(expr),
                        alias: alias.clone(),
                    },
                })
                .collect(),
        ),
    }
}

fn normalize_agg(agg: &AggSpec) -> AggSpec {
    let field = if agg.field.is_none() && agg.expr.is_none() {
        Some("*".to_string())
    } else {
        agg.field.clone()
    };
    AggSpec {
        func: agg.func.to_ascii_uppercase(),
        field,
        expr: agg.expr.as_ref().map(normalize_expr),
        args: agg.args.iter().map(normalize_operand).collect(),
        target: agg.target.clone(),
    }
}
