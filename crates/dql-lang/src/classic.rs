//! Classic DQL document lowering into canonical pipe plans.

use std::collections::BTreeSet;

use crate::doc_read::{CLASSIC_TOP_KEYS, ReadDocument, Reader};
use crate::error::{DqlError, ErrorKind, Place};
use crate::json_codec::{DocValue, join_index_pointer, join_pointer};
use crate::plan::{
    AggSpec, ComputeSource, JoinOn, JoinSide, JoinType, Plan, ProjectSpec, SelectItem, Stage, Step,
};
use crate::types::{Condition, Expr, OrderKey, OrderTarget, ParamOr};

enum ClassicJoinKind {
    Join(JoinType),
    Cross,
}

struct ClassicJoin {
    dataset: String,
    alias: Option<String>,
    on: Option<JoinOn>,
    kind: ClassicJoinKind,
}

struct ClassicParts {
    joins: Vec<ClassicJoin>,
    where_cond: Option<Condition>,
    computed: Vec<(String, Expr)>,
    group_by: Vec<String>,
    aggs: Vec<AggSpec>,
    has_agg: bool,
    having_cond: Option<Condition>,
    order_by: Vec<OrderKey>,
    offset: Option<ParamOr<i64>>,
    limit: Option<ParamOr<i64>>,
    select_items: Option<Vec<SelectItem>>,
}

fn stage(step: Step) -> Stage {
    Stage {
        id: None,
        from: None,
        step,
        at: None,
    }
}

pub(crate) fn lower_classic(
    reader: &mut Reader,
    doc: &DocValue,
    fields: &[(String, DocValue)],
) -> Result<ReadDocument, Vec<DqlError>> {
    reader.check_unknown_keys(fields, CLASSIC_TOP_KEYS, "");
    let (params, given, options, head) = reader.parse_common_header(doc, false);
    let mut parts = parse_classic_parts(reader, doc);
    if !reader.errors.is_empty() {
        return Err(std::mem::take(&mut reader.errors));
    }
    let Ok(head) = head else {
        return Err(std::mem::take(&mut reader.errors));
    };
    let renames = rewrite_all_aliases(&mut parts);
    let pipe = build_classic_pipe(parts, renames);
    Ok(ReadDocument {
        plan: Plan {
            params,
            given,
            options,
            head,
            pipe,
        },
        warnings: std::mem::take(&mut reader.warnings),
    })
}

fn parse_classic_parts(reader: &mut Reader, doc: &DocValue) -> ClassicParts {
    let has_agg = doc.get("aggregate").is_some();
    if doc.get("having").is_some() && !has_agg {
        reader.push_err(ErrorKind::BadShape, "/having", "having requires aggregate");
    }
    if doc.get("groupBy").is_some() && !has_agg {
        reader.push_err(
            ErrorKind::BadShape,
            "/groupBy",
            "groupBy requires aggregate",
        );
    }
    let joins = parse_classic_joins(reader, doc.get("join")).unwrap_or_default();
    let where_cond = doc
        .get("where")
        .filter(|v| !matches!(v, DocValue::Null))
        .and_then(|w| reader.parse_condition(w, "/where").ok());
    let computed = parse_classic_computed(reader, doc.get("computed")).unwrap_or_default();
    let group_by = reader
        .opt_str_list(doc.get("groupBy"), "/groupBy")
        .unwrap_or_default();
    let aggs = doc
        .get("aggregate")
        .filter(|v| !matches!(v, DocValue::Null))
        .and_then(|a| reader.parse_agg_list(a, "/aggregate").ok())
        .unwrap_or_default();
    let having_cond = doc
        .get("having")
        .filter(|v| !matches!(v, DocValue::Null))
        .and_then(|h| reader.parse_condition(h, "/having").ok());
    let order_by = doc
        .get("orderBy")
        .filter(|v| !matches!(v, DocValue::Null))
        .and_then(|o| reader.parse_order_list(o, "/orderBy").ok())
        .unwrap_or_default();
    let offset = reader
        .opt_param_or_i64(doc.get("offset"), "/offset")
        .unwrap_or(None);
    if let Some(ParamOr::Value(n)) = offset
        && n < 0
    {
        reader.push_err(ErrorKind::BadValue, "/offset", "offset cannot be negative");
    }
    let limit = reader
        .opt_param_or_i64(doc.get("limit"), "/limit")
        .unwrap_or(None);
    let select_items = doc
        .get("select")
        .and_then(|sel| reader.parse_select_items(sel, "/select", false).ok());
    ClassicParts {
        joins,
        where_cond,
        computed,
        group_by,
        aggs,
        has_agg,
        having_cond,
        order_by,
        offset,
        limit,
        select_items,
    }
}

fn rewrite_all_aliases(parts: &mut ClassicParts) -> Vec<(String, String)> {
    let aliases: BTreeSet<String> = parts.joins.iter().filter_map(|j| j.alias.clone()).collect();
    if aliases.is_empty() {
        return Vec::new();
    }
    let mut used = BTreeSet::new();
    let mut renames = Vec::new();
    if let Some(cond) = &mut parts.where_cond {
        rewrite_condition_aliases(cond, &aliases, &mut used);
    }
    for (_, expr) in &mut parts.computed {
        rewrite_expr_aliases(expr, &aliases, &mut used);
    }
    for key in &mut parts.group_by {
        if let Some(rewritten) = rewrite_field_alias(key, &aliases, &mut used) {
            *key = rewritten;
        }
    }
    rewrite_aggs_aliases(&mut parts.aggs, &aliases, &mut used);
    if let Some(cond) = &mut parts.having_cond {
        rewrite_condition_aliases(cond, &aliases, &mut used);
    }
    rewrite_order_aliases(&mut parts.order_by, &aliases, &mut used);
    if let Some(items) = &mut parts.select_items {
        rewrite_select_aliases(items, &aliases, &mut used, &mut renames);
    }
    for j in &mut parts.joins {
        if let Some(ref a) = j.alias
            && !used.contains(a)
        {
            j.alias = None;
        }
    }
    renames
}

fn build_classic_pipe(mut parts: ClassicParts, renames: Vec<(String, String)>) -> Vec<Stage> {
    let computed_names: BTreeSet<String> = parts.computed.iter().map(|(n, _)| n.clone()).collect();
    let where_after_compute = parts
        .where_cond
        .as_ref()
        .is_some_and(|c| condition_needs_compute(c, &computed_names));
    let mut pipe = Vec::new();
    for j in parts.joins {
        let side = JoinSide {
            alias: j.alias,
            select: Vec::new(),
            filter: None,
            limit: None,
        };
        match j.kind {
            ClassicJoinKind::Cross => pipe.push(stage(Step::CrossJoin {
                dataset: j.dataset,
                side,
            })),
            ClassicJoinKind::Join(join_type) => {
                if let Some(on) = j.on {
                    pipe.push(stage(Step::Join {
                        join_type,
                        dataset: j.dataset,
                        on,
                        side,
                    }));
                }
            }
        }
    }
    if !where_after_compute && let Some(cond) = parts.where_cond.take() {
        pipe.push(stage(Step::Filter { filter: cond }));
    }
    for (name, expr) in &parts.computed {
        pipe.push(stage(Step::Compute {
            target: name.clone(),
            source: ComputeSource::Expr(expr.clone()),
        }));
    }
    if let Some(cond) = parts.where_cond {
        pipe.push(stage(Step::Filter { filter: cond }));
    }
    if parts.has_agg {
        pipe.push(stage(Step::Aggregate {
            keys: parts.group_by,
            aggs: parts.aggs,
        }));
    }
    if let Some(cond) = parts.having_cond {
        pipe.push(stage(Step::Filter { filter: cond }));
    }
    if !parts.order_by.is_empty() {
        pipe.push(stage(Step::Sort { by: parts.order_by }));
    }
    if let Some(off) = parts.offset
        && !matches!(off, ParamOr::Value(0))
    {
        pipe.push(stage(Step::Skip { n: off }));
    }
    pipe.push(stage(Step::Limit {
        n: parts.limit.unwrap_or(ParamOr::Value(100)),
    }));
    if !parts.has_agg
        && let Some(mut items) = parts.select_items
    {
        if !renames.is_empty() {
            pipe.push(stage(Step::Rename { map: renames }));
        }
        append_missing_computed(&mut items, parts.computed);
        pipe.push(stage(Step::Project {
            spec: ProjectSpec::Select(items),
        }));
    }
    pipe
}

fn append_missing_computed(items: &mut Vec<SelectItem>, computed: Vec<(String, Expr)>) {
    if items.iter().any(|it| matches!(it, SelectItem::All { .. })) {
        return;
    }
    let present: BTreeSet<String> = items
        .iter()
        .filter_map(|it| match it {
            SelectItem::Field { field, alias } => {
                Some(alias.clone().unwrap_or_else(|| field.clone()))
            }
            SelectItem::Expr { alias, .. } => Some(alias.clone()),
            SelectItem::All { .. } => None,
        })
        .collect();
    for (name, _) in computed {
        if !present.contains(&name) {
            items.push(SelectItem::Field {
                field: name,
                alias: None,
            });
        }
    }
}

fn parse_classic_joins(
    reader: &mut Reader,
    val: Option<&DocValue>,
) -> Result<Vec<ClassicJoin>, ()> {
    let Some(val) = val else {
        return Ok(Vec::new());
    };
    let Some(items) = val.as_list() else {
        reader.push_err(ErrorKind::BadShape, "/join", "join must be a list");
        return Err(());
    };
    let mut out = Vec::with_capacity(items.len());
    for (i, item) in items.iter().enumerate() {
        let ip = join_index_pointer("/join", i);
        let Some(fields) = item.as_object() else {
            reader.push_err(ErrorKind::BadShape, &ip, "join entry must be an object");
            return Err(());
        };
        reader.check_unknown_keys(fields, &["dataset", "alias", "on", "type"], &ip);
        let dataset = reader.req_str(item.get("dataset"), &join_pointer(&ip, "dataset"))?;
        let alias = reader.opt_str(item.get("alias"), &join_pointer(&ip, "alias"))?;
        let tp = join_pointer(&ip, "type");
        let kind = match reader.req_str(item.get("type"), &tp)?.as_str() {
            "inner" => ClassicJoinKind::Join(JoinType::Inner),
            "left" => ClassicJoinKind::Join(JoinType::Left),
            "right" => ClassicJoinKind::Join(JoinType::Right),
            "full" => ClassicJoinKind::Join(JoinType::Full),
            "cross" => ClassicJoinKind::Cross,
            _ => {
                reader.push_err(ErrorKind::UnknownWord, &tp, "unknown classic join type");
                return Err(());
            }
        };
        let on = match kind {
            ClassicJoinKind::Cross => None,
            ClassicJoinKind::Join(_) => {
                Some(reader.parse_join_on(item.get("on"), &join_pointer(&ip, "on"))?)
            }
        };
        out.push(ClassicJoin {
            dataset,
            alias,
            on,
            kind,
        });
    }
    Ok(out)
}

fn parse_classic_computed(
    reader: &mut Reader,
    val: Option<&DocValue>,
) -> Result<Vec<(String, Expr)>, ()> {
    let Some(val) = val else {
        return Ok(Vec::new());
    };
    let Some(items) = val.as_list() else {
        reader.push_err(ErrorKind::BadShape, "/computed", "computed must be a list");
        return Err(());
    };
    let mut out = Vec::with_capacity(items.len());
    for (i, item) in items.iter().enumerate() {
        let ip = join_index_pointer("/computed", i);
        let Some(fields) = item.as_object() else {
            reader.push_err(ErrorKind::BadShape, &ip, "computed entry must be an object");
            return Err(());
        };
        reader.check_unknown_keys(fields, &["name", "expr"], &ip);
        let name = reader.req_str(item.get("name"), &join_pointer(&ip, "name"))?;
        let ep = join_pointer(&ip, "expr");
        let source = reader.req_str(item.get("expr"), &ep)?;
        out.push((
            name,
            Expr {
                source,
                at: Some(Place::Pointer(ep)),
            },
        ));
    }
    Ok(out)
}

fn rewrite_field_alias(
    name: &str,
    aliases: &BTreeSet<String>,
    used: &mut BTreeSet<String>,
) -> Option<String> {
    let (prefix, col) = name.split_once('.')?;
    if !col.is_empty() && aliases.contains(prefix) {
        used.insert(prefix.to_string());
        Some(format!("{prefix}_{col}"))
    } else {
        None
    }
}

fn is_ident_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn rewrite_expr_aliases(expr: &mut Expr, aliases: &BTreeSet<String>, used: &mut BTreeSet<String>) {
    let src = expr.source.as_bytes();
    let mut out = String::with_capacity(expr.source.len());
    let mut i = 0usize;
    let mut quote: Option<u8> = None;
    while i < src.len() {
        let b = src[i];
        if let Some(q) = quote {
            if b == b'\\' && i + 1 < src.len() {
                out.push(b as char);
                out.push(src[i + 1] as char);
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
            out.push(b as char);
            i += 1;
            continue;
        }
        if matches!(b, b'\'' | b'"') {
            quote = Some(b);
            out.push(b as char);
            i += 1;
            continue;
        }
        if is_ident_char(b) && (i == 0 || !(is_ident_char(src[i - 1]) || src[i - 1] == b'.')) {
            let start = i;
            while i < src.len() && is_ident_char(src[i]) {
                i += 1;
            }
            let ident = &expr.source[start..i];
            if src.get(i) == Some(&b'.') && aliases.contains(ident) {
                let col_start = i + 1;
                let mut j = col_start;
                while j < src.len() && is_ident_char(src[j]) {
                    j += 1;
                }
                if j > col_start {
                    used.insert(ident.to_string());
                    out.push_str(ident);
                    out.push('_');
                    out.push_str(&expr.source[col_start..j]);
                    i = j;
                    continue;
                }
            }
            out.push_str(ident);
            continue;
        }
        let ch = expr.source[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    expr.source = out;
}

fn rewrite_condition_aliases(
    root: &mut Condition,
    aliases: &BTreeSet<String>,
    used: &mut BTreeSet<String>,
) {
    let mut stack = vec![root];
    while let Some(cond) = stack.pop() {
        match cond {
            Condition::Test { field, .. } => {
                if let Some(rewritten) = rewrite_field_alias(field, aliases, used) {
                    *field = rewritten;
                }
            }
            Condition::Expr(expr) => rewrite_expr_aliases(expr, aliases, used),
            Condition::And(items) | Condition::Or(items) => {
                for child in items {
                    stack.push(child);
                }
            }
            Condition::Not(inner) => stack.push(inner.as_mut()),
        }
    }
}

fn rewrite_aggs_aliases(
    aggs: &mut [AggSpec],
    aliases: &BTreeSet<String>,
    used: &mut BTreeSet<String>,
) {
    for agg in aggs {
        if let Some(field) = &mut agg.field
            && let Some(rewritten) = rewrite_field_alias(field, aliases, used)
        {
            *field = rewritten;
        }
        if let Some(expr) = &mut agg.expr {
            rewrite_expr_aliases(expr, aliases, used);
        }
    }
}

fn rewrite_order_aliases(
    keys: &mut [OrderKey],
    aliases: &BTreeSet<String>,
    used: &mut BTreeSet<String>,
) {
    for key in keys {
        match &mut key.target {
            OrderTarget::Field(field) => {
                if let Some(rewritten) = rewrite_field_alias(field, aliases, used) {
                    *field = rewritten;
                }
            }
            OrderTarget::Expr(expr) => rewrite_expr_aliases(expr, aliases, used),
        }
    }
}

fn rewrite_select_aliases(
    items: &mut [SelectItem],
    aliases: &BTreeSet<String>,
    used: &mut BTreeSet<String>,
    renames: &mut Vec<(String, String)>,
) {
    for item in items {
        match item {
            SelectItem::Field { field, alias } => {
                if let Some((prefix, col)) = field.split_once('.')
                    && !col.is_empty()
                    && aliases.contains(prefix)
                {
                    used.insert(prefix.to_string());
                    let flattened = format!("{prefix}_{col}");
                    let out_name = alias.clone().unwrap_or_else(|| col.to_string());
                    if !renames.iter().any(|(old, _)| old == &flattened) {
                        renames.push((flattened, out_name.clone()));
                    }
                    *field = out_name;
                    *alias = None;
                }
            }
            SelectItem::Expr { expr, .. } => rewrite_expr_aliases(expr, aliases, used),
            SelectItem::All { .. } => {}
        }
    }
}

fn condition_needs_compute(root: &Condition, computed: &BTreeSet<String>) -> bool {
    let mut stack = vec![root];
    while let Some(cond) = stack.pop() {
        match cond {
            Condition::Expr(_) => return true,
            Condition::Test { field, .. } => {
                if computed.contains(field) {
                    return true;
                }
            }
            Condition::And(items) | Condition::Or(items) => {
                for child in items {
                    stack.push(child);
                }
            }
            Condition::Not(inner) => stack.push(inner.as_ref()),
        }
    }
    false
}
