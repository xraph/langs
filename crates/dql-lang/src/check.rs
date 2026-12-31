//! Schema-free checking for DQL plans.

use std::collections::{BTreeMap, BTreeSet};

use crate::error::{DqlError, ErrorKind, Place, Warning, WarningKind};
use crate::plan::{
    Head, NearTarget, Plan, ProjectSpec, SelectItem, SetValue, Stage, Step, WalkStep, WriteHead,
};
use crate::types::{Condition, Interval, Literal, Operand, ParamOr, Point, TestOp};

const MAX_ERRORS: usize = 20;

const AGG_FUNCS: [&str; 17] = [
    "COUNT",
    "COUNT_DISTINCT",
    "SUM",
    "AVG",
    "MIN",
    "MAX",
    "MEDIAN",
    "PERCENTILE",
    "VARIANCE",
    "STDEV",
    "FIRST",
    "LAST",
    "ARRAY_AGG",
    "STRING_AGG",
    "COUNTIF",
    "SUMIF",
    "EXPR",
];

/// Structural limits enforced by `Plan::check`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlanLimits {
    /// Maximum total steps across outer and inner pipes.
    pub max_steps: usize,
    /// Maximum inner pipe nesting depth.
    pub max_pipe_depth: usize,
    /// Maximum condition nesting depth.
    pub max_condition_depth: usize,
}

impl PlanLimits {
    /// Default limits for standalone crate usage.
    pub const CRATE: PlanLimits = PlanLimits {
        max_steps: 32,
        max_pipe_depth: 8,
        max_condition_depth: 64,
    };

    /// Default limits for Lotaki server usage.
    pub const LOTAKI: PlanLimits = PlanLimits {
        max_steps: 100,
        max_pipe_depth: 8,
        max_condition_depth: 64,
    };
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WriteMode {
    Read,
    InsertOrUpsert,
    Update,
    Delete,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WritePhase {
    BeforePayload,
    AfterPayload,
    Done,
}

struct PipeFrame<'a> {
    stages: &'a [Stage],
    depth: usize,
}

type Lineage = (bool, BTreeSet<String>);

struct Checker {
    limits: PlanLimits,
    mode: WriteMode,
    total_steps: usize,
    limit_size_reported: bool,
    errors: Vec<DqlError>,
    warnings: Vec<Warning>,
}

impl Checker {
    fn new(head: &Head, limits: PlanLimits) -> Self {
        let mode = match head {
            Head::Source(_) => WriteMode::Read,
            Head::Write(WriteHead::Insert { .. } | WriteHead::Upsert { .. }) => {
                WriteMode::InsertOrUpsert
            }
            Head::Write(WriteHead::Update { .. }) => WriteMode::Update,
            Head::Write(WriteHead::Delete { .. }) => WriteMode::Delete,
        };
        Self {
            limits,
            mode,
            total_steps: 0,
            limit_size_reported: false,
            errors: Vec::new(),
            warnings: Vec::new(),
        }
    }

    fn full(&self) -> bool {
        self.errors.len() >= MAX_ERRORS
    }

    fn push_err(&mut self, kind: ErrorKind, stage: Option<(usize, &Stage)>, message: &str) {
        let (step, step_id, at) = match stage {
            Some((idx, st)) => (Some(idx), st.id.clone(), st.at.clone()),
            None => (None, None, None),
        };
        self.errors.push(DqlError {
            kind,
            at,
            step,
            step_id,
            row: None,
            message: message.to_string(),
            suggestion: None,
            dtl: None,
        });
    }

    fn push_warn(&mut self, kind: WarningKind, step: usize, at: Option<Place>, message: &str) {
        self.warnings.push(Warning {
            kind,
            at,
            step: Some(step),
            message: message.to_string(),
        });
    }

    fn check_head(&mut self, head: &Head) {
        match head {
            Head::Write(WriteHead::Upsert { on, .. }) if on.is_empty() => {
                self.push_err(
                    ErrorKind::BadShape,
                    None,
                    "upsert requires at least one column in on",
                );
            }
            Head::Source(crate::plan::Source::Walk(ws)) => {
                if ws.start.is_empty() {
                    self.push_err(
                        ErrorKind::BadShape,
                        None,
                        "walk source requires at least one start id",
                    );
                } else if let Some((kind, msg)) = check_walk_options(&ws.options, self.mode) {
                    self.push_err(kind, None, msg);
                }
            }
            _ => {}
        }
    }

    fn check_pipes(&mut self, root: &[Stage], head: &Head) {
        let mut stack = vec![PipeFrame {
            stages: root,
            depth: 0,
        }];

        while let Some(frame) = stack.pop() {
            if self.full() {
                break;
            }
            if frame.depth > self.limits.max_pipe_depth {
                self.push_err(
                    ErrorKind::TooDeep,
                    None,
                    "inner pipe nesting exceeds maximum depth",
                );
                continue;
            }
            self.total_steps = self.total_steps.saturating_add(frame.stages.len());
            if self.total_steps > self.limits.max_steps {
                if !self.limit_size_reported {
                    self.limit_size_reported = true;
                    self.push_err(
                        ErrorKind::LimitSize,
                        None,
                        "total step count exceeds maximum limit",
                    );
                }
                continue;
            }
            self.check_single_pipe(frame.stages, frame.depth, head, &mut stack);
        }
    }

    fn check_single_pipe<'a>(
        &mut self,
        stages: &'a [Stage],
        depth: usize,
        head: &Head,
        stack: &mut Vec<PipeFrame<'a>>,
    ) {
        let mut seen_ids: BTreeMap<&str, Lineage> = BTreeMap::new();
        let mut prev_state: Lineage = (false, BTreeSet::new());
        let mut pending_groupby: Option<(usize, Option<Place>)> = None;
        let mut phase = WritePhase::BeforePayload;
        let mut has_filter = false;
        let mut had_order_error = false;
        let write_all = matches!(
            head,
            Head::Write(WriteHead::Update { all: true, .. } | WriteHead::Delete { all: true, .. })
        );

        for (idx, st) in stages.iter().enumerate() {
            if self.full() {
                return;
            }
            if let Some(err) = check_stage_meta(st, &seen_ids) {
                self.push_err(err.0, Some((idx, st)), err.1);
                continue;
            }

            let (incoming_reshaped, mut score_names) = if let Some(from) = st.from.as_deref() {
                seen_ids.get(from).cloned().unwrap_or_default()
            } else {
                prev_state.clone()
            };

            if let Some((kind, msg)) = self.check_order_and_mode(
                st,
                idx,
                depth,
                incoming_reshaped,
                write_all,
                &mut phase,
                &mut has_filter,
            ) {
                if kind == ErrorKind::WrongPlace {
                    had_order_error = true;
                }
                self.push_err(kind, Some((idx, st)), msg);
                record_stage_id(
                    st,
                    incoming_reshaped,
                    score_names,
                    &mut seen_ids,
                    &mut prev_state,
                );
                continue;
            }

            if let Some((kind, msg)) =
                self.check_step(&st.step, idx, depth, &mut score_names, stack)
            {
                self.push_err(kind, Some((idx, st)), msg);
            }

            self.update_groupby_warning(&st.step, idx, st.at.as_ref(), &mut pending_groupby);
            record_stage_id(
                st,
                incoming_reshaped,
                score_names,
                &mut seen_ids,
                &mut prev_state,
            );
        }

        if let Some((gb_idx, gb_at)) = pending_groupby {
            self.push_warn(
                WarningKind::GroupbyUnused,
                gb_idx,
                gb_at,
                "groupBy is not followed by an aggregate step",
            );
        }

        if depth == 0 {
            self.check_write_end(write_all, phase, has_filter, had_order_error);
        }
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "tracks per-pipe order state across stages without heap allocation"
    )]
    fn check_order_and_mode(
        &self,
        st: &Stage,
        idx: usize,
        depth: usize,
        incoming_reshaped: bool,
        write_all: bool,
        phase: &mut WritePhase,
        has_filter: &mut bool,
    ) -> Option<(ErrorKind, &'static str)> {
        match self.mode {
            WriteMode::Read => check_read_order(&st.step, idx, depth, incoming_reshaped),
            WriteMode::InsertOrUpsert => check_insert_order(&st.step, phase),
            WriteMode::Update => check_update_order(&st.step, write_all, phase, has_filter),
            WriteMode::Delete => check_delete_order(&st.step, write_all, phase, has_filter),
        }
    }

    fn check_write_end(
        &mut self,
        write_all: bool,
        phase: WritePhase,
        has_filter: bool,
        had_order_error: bool,
    ) {
        match self.mode {
            WriteMode::Read => {}
            WriteMode::InsertOrUpsert => {
                if phase == WritePhase::BeforePayload && !had_order_error {
                    self.push_err(
                        ErrorKind::WrongPlace,
                        None,
                        "insert or upsert requires one set or rows step",
                    );
                }
            }
            WriteMode::Update => {
                if phase == WritePhase::BeforePayload && !had_order_error {
                    self.push_err(ErrorKind::WrongPlace, None, "update requires one set step");
                } else if !write_all && !has_filter && !had_order_error {
                    self.push_err(
                        ErrorKind::NeedsFilter,
                        None,
                        "update requires a filter step or all",
                    );
                }
            }
            WriteMode::Delete => {
                if !write_all && !has_filter && !had_order_error {
                    self.push_err(
                        ErrorKind::NeedsFilter,
                        None,
                        "delete requires a filter step or all",
                    );
                }
            }
        }
    }

    fn update_groupby_warning(
        &mut self,
        step: &Step,
        idx: usize,
        at: Option<&Place>,
        pending: &mut Option<(usize, Option<Place>)>,
    ) {
        match step {
            Step::GroupBy { .. } => {
                if let Some((prev_idx, prev_at)) = pending.replace((idx, at.cloned())) {
                    self.push_warn(
                        WarningKind::GroupbyUnused,
                        prev_idx,
                        prev_at,
                        "groupBy is not followed by an aggregate step",
                    );
                }
            }
            Step::Tap { .. } => {}
            Step::Aggregate { keys, .. } => {
                if let Some((prev_idx, prev_at)) = pending.take()
                    && !keys.is_empty()
                {
                    self.push_warn(
                        WarningKind::GroupbyUnused,
                        prev_idx,
                        prev_at,
                        "groupBy is overridden by aggregate keys",
                    );
                }
            }
            _ => {
                if let Some((prev_idx, prev_at)) = pending.take() {
                    self.push_warn(
                        WarningKind::GroupbyUnused,
                        prev_idx,
                        prev_at,
                        "groupBy is not followed by an aggregate step",
                    );
                }
            }
        }
    }

    fn check_side(
        &mut self,
        side: &crate::plan::JoinSide,
        idx: usize,
    ) -> Option<(ErrorKind, &'static str)> {
        side.limit
            .as_ref()
            .and_then(check_non_negative)
            .or_else(|| {
                side.filter
                    .as_ref()
                    .and_then(|c| self.check_condition(c, idx))
            })
    }

    fn check_step<'a>(
        &mut self,
        step: &'a Step,
        idx: usize,
        depth: usize,
        score_names: &mut BTreeSet<String>,
        stack: &mut Vec<PipeFrame<'a>>,
    ) -> Option<(ErrorKind, &'static str)> {
        if let Some(err) = check_step_shape(step) {
            return Some(err);
        }
        match step {
            Step::Filter { filter } => self.check_condition(filter, idx),
            Step::AsofJoin {
                left_key,
                right_key,
                tolerance,
                side,
                ..
            } => {
                if left_key.is_some() != right_key.is_some() {
                    return Some((
                        ErrorKind::BadShape,
                        "asofJoin requires both leftKey and rightKey or neither",
                    ));
                }
                tolerance
                    .as_ref()
                    .and_then(check_interval_param)
                    .or_else(|| self.check_side(side, idx))
            }
            Step::Lookup {
                side, cache_ttl_ms, ..
            } => cache_ttl_ms
                .as_ref()
                .and_then(check_non_negative)
                .or_else(|| self.check_side(side, idx)),
            Step::Join { side, .. } | Step::CrossJoin { side, .. } => self.check_side(side, idx),
            Step::With { filter, limit, .. } => limit
                .as_ref()
                .and_then(check_non_negative)
                .or_else(|| filter.as_ref().and_then(|c| self.check_condition(c, idx))),
            Step::Intersect { sources, .. } => check_intersect(sources, depth, stack),
            Step::Except { left, right, .. }
            | Step::Branch {
                then_pipe: left,
                else_pipe: right,
                ..
            } => {
                let next = depth.saturating_add(1);
                stack.push(PipeFrame {
                    stages: right,
                    depth: next,
                });
                stack.push(PipeFrame {
                    stages: left,
                    depth: next,
                });
                None
            }
            Step::Merge { sources } => check_merge(sources, depth, stack),
            Step::Match { columns, alias, .. } => {
                if columns.is_empty() {
                    return Some((ErrorKind::BadShape, "match requires at least one column"));
                }
                check_score_name(alias.as_deref(), score_names)
            }
            Step::Near {
                target,
                within,
                alias,
                ..
            } => {
                let is_update_or_delete =
                    matches!(self.mode, WriteMode::Update | WriteMode::Delete);
                if let Some(err) = check_near(target, within.as_ref(), is_update_or_delete) {
                    return Some(err);
                }
                check_score_name(alias.as_deref(), score_names)
            }
            Step::Walk(ws) => self.check_walk(ws),
            _ => None,
        }
    }

    fn check_walk(&self, ws: &WalkStep) -> Option<(ErrorKind, &'static str)> {
        if ws.start.as_ref().is_some_and(|s| s.ids.is_empty()) {
            return Some((ErrorKind::BadShape, "walk start requires at least one id"));
        }
        check_walk_options(&ws.options, self.mode)
    }

    fn check_condition(
        &mut self,
        root: &Condition,
        step_idx: usize,
    ) -> Option<(ErrorKind, &'static str)> {
        let mut stack = vec![(root, 1usize)];
        while let Some((cond, depth)) = stack.pop() {
            if depth > self.limits.max_condition_depth {
                return Some((
                    ErrorKind::TooDeep,
                    "condition nesting exceeds maximum depth",
                ));
            }
            match cond {
                Condition::Test { op, at, .. } => {
                    if matches!(op, TestOp::Compare(_, Operand::Literal(Literal::Null))) {
                        self.push_warn(
                            WarningKind::ComparedWithNull,
                            step_idx,
                            at.clone(),
                            "comparison with null never matches",
                        );
                    }
                }
                Condition::And(items) | Condition::Or(items) => {
                    if items.is_empty() {
                        return Some((ErrorKind::BadShape, "and/or condition must not be empty"));
                    }
                    for item in items.iter().rev() {
                        stack.push((item, depth.saturating_add(1)));
                    }
                }
                Condition::Not(inner) => {
                    stack.push((inner, depth.saturating_add(1)));
                }
                Condition::Expr(_) => {}
            }
        }
        None
    }
}

fn record_stage_id<'a>(
    st: &'a Stage,
    incoming_reshaped: bool,
    score_names: BTreeSet<String>,
    seen_ids: &mut BTreeMap<&'a str, Lineage>,
    prev_state: &mut Lineage,
) {
    let out_reshaped = incoming_reshaped || !preserves_pre_reshape(&st.step);
    if let Some(id) = st.id.as_deref() {
        seen_ids.insert(id, (out_reshaped, score_names.clone()));
    }
    *prev_state = (out_reshaped, score_names);
}

fn check_stage_meta(
    st: &Stage,
    seen_ids: &BTreeMap<&str, Lineage>,
) -> Option<(ErrorKind, &'static str)> {
    if let Some(id) = st.id.as_deref() {
        if !is_valid_stage_id(id) {
            return Some((ErrorKind::BadShape, "stage id has invalid characters"));
        }
        if seen_ids.contains_key(id) {
            return Some((
                ErrorKind::NameTaken,
                "stage id is already used in this pipe",
            ));
        }
    }
    if let Some(from) = st.from.as_deref()
        && !seen_ids.contains_key(from)
    {
        return Some((
            ErrorKind::UnknownStage,
            "from references no earlier stage in this pipe",
        ));
    }
    None
}

fn check_read_order(
    step: &Step,
    idx: usize,
    depth: usize,
    incoming_reshaped: bool,
) -> Option<(ErrorKind, &'static str)> {
    match step {
        Step::Set { .. } | Step::Rows { .. } | Step::Returning { .. } => Some((
            ErrorKind::WrongPlace,
            "write step is not allowed in a read query",
        )),
        Step::AsOf { .. } if depth != 0 || idx != 0 => Some((
            ErrorKind::WrongPlace,
            "asOf must be the first step of the outer pipe",
        )),
        Step::Match { .. } | Step::Near { .. } | Step::Walk(_)
            if depth != 0 || incoming_reshaped =>
        {
            Some((
                ErrorKind::WrongPlace,
                "step is only allowed in the outer pipe before reshaping",
            ))
        }
        _ => None,
    }
}

fn check_insert_order(step: &Step, phase: &mut WritePhase) -> Option<(ErrorKind, &'static str)> {
    match (*phase, step) {
        (WritePhase::BeforePayload, Step::Set { .. } | Step::Rows { .. }) => {
            *phase = WritePhase::AfterPayload;
            None
        }
        (WritePhase::AfterPayload, Step::Returning { .. }) => {
            *phase = WritePhase::Done;
            None
        }
        _ => Some((
            ErrorKind::WrongPlace,
            "step is out of order for insert or upsert",
        )),
    }
}

fn check_update_order(
    step: &Step,
    write_all: bool,
    phase: &mut WritePhase,
    has_filter: &mut bool,
) -> Option<(ErrorKind, &'static str)> {
    match (*phase, step) {
        (WritePhase::BeforePayload, s) if is_write_filter_candidate(s) => {
            check_write_filter(s, write_all, has_filter)
        }
        (WritePhase::BeforePayload, Step::Set { .. }) => {
            *phase = WritePhase::AfterPayload;
            None
        }
        (WritePhase::AfterPayload, Step::Returning { .. }) => {
            *phase = WritePhase::Done;
            None
        }
        _ => Some((ErrorKind::WrongPlace, "step is out of order for update")),
    }
}

fn check_delete_order(
    step: &Step,
    write_all: bool,
    phase: &mut WritePhase,
    has_filter: &mut bool,
) -> Option<(ErrorKind, &'static str)> {
    match (*phase, step) {
        (WritePhase::BeforePayload, s) if is_write_filter_candidate(s) => {
            check_write_filter(s, write_all, has_filter)
        }
        (WritePhase::BeforePayload, Step::Returning { .. }) => {
            *phase = WritePhase::Done;
            None
        }
        _ => Some((ErrorKind::WrongPlace, "step is out of order for delete")),
    }
}

fn check_write_filter(
    step: &Step,
    write_all: bool,
    has_filter: &mut bool,
) -> Option<(ErrorKind, &'static str)> {
    let effective = match step {
        Step::Near { within, .. } => within.is_some(),
        Step::Walk(ws) => ws.start.is_some(),
        _ => true,
    };
    if effective {
        if write_all {
            return Some((
                ErrorKind::BadShape,
                "all cannot be combined with a filter step",
            ));
        }
        *has_filter = true;
    }
    None
}

fn check_step_shape(step: &Step) -> Option<(ErrorKind, &'static str)> {
    match step {
        Step::Project { spec } => check_project(spec),
        Step::Rename { map } => check_rename(map),
        Step::Drop { columns } if columns.is_empty() => {
            Some((ErrorKind::BadShape, "drop requires at least one column"))
        }
        Step::Sheet {
            formulas,
            column_budget_bytes,
            ..
        } => check_sheet(formulas)
            .or_else(|| column_budget_bytes.as_ref().and_then(check_non_negative)),
        Step::Transform { items, .. } => check_transform(items),
        Step::Cast { casts } if casts.is_empty() => {
            Some((ErrorKind::BadShape, "cast requires at least one entry"))
        }
        Step::Flatten {
            field,
            alias,
            index_as,
            ..
        } if index_as
            .as_deref()
            .is_some_and(|idx| idx == alias.as_deref().unwrap_or(field.as_str())) =>
        {
            Some((
                ErrorKind::NameTaken,
                "flatten indexAs must not collide with output column",
            ))
        }
        Step::Nest { by, into, .. } => check_nest(by, into),
        Step::Dedupe { by, .. } if by.is_empty() => {
            Some((ErrorKind::BadShape, "dedupe requires at least one key"))
        }
        Step::TimeBucket { interval, .. } | Step::Gapfill { interval, .. } => {
            check_interval_param(interval)
        }
        Step::Sort { by } if by.is_empty() => {
            Some((ErrorKind::BadShape, "sort requires at least one key"))
        }
        Step::Limit { n } | Step::Skip { n } => check_non_negative(n),
        Step::TopPerGroup { n, by, .. } => check_top_per_group(n, by),
        Step::GroupBy { keys } if keys.is_empty() => {
            Some((ErrorKind::BadShape, "groupBy requires at least one key"))
        }
        Step::Aggregate { keys, aggs } => check_aggregate(keys, aggs),
        Step::Sample { size, .. } => check_sample(size),
        Step::Histogram {
            bins,
            min,
            max,
            as_count,
            as_start,
            as_end,
            ..
        } => check_histogram(
            bins,
            min.as_ref(),
            max.as_ref(),
            as_count.as_deref(),
            as_start.as_deref(),
            as_end.as_deref(),
        ),
        Step::Window {
            func,
            field,
            offset,
            order_by,
            ..
        } => check_window(func, field.as_deref(), offset.as_ref(), order_by),
        Step::Unpivot {
            id_cols,
            name_as,
            value_as,
            ..
        } if name_as == value_as || id_cols.iter().any(|c| c == name_as || c == value_as) => {
            Some((
                ErrorKind::NameTaken,
                "unpivot output column names must be distinct",
            ))
        }
        Step::Set { assignments } => check_set(assignments),
        Step::Returning { columns } if columns.is_empty() => Some((
            ErrorKind::BadShape,
            "returning requires at least one column",
        )),
        _ => None,
    }
}

fn check_nest(by: &[String], into: &str) -> Option<(ErrorKind, &'static str)> {
    if by.is_empty() {
        return Some((ErrorKind::BadShape, "nest requires at least one key"));
    }
    if by.iter().any(|k| k == into) {
        return Some((ErrorKind::NameTaken, "nest into collides with a key column"));
    }
    None
}

fn check_near(
    target: &NearTarget,
    within: Option<&ParamOr<f64>>,
    is_update_or_delete: bool,
) -> Option<(ErrorKind, &'static str)> {
    match target {
        NearTarget::Text(_) if is_update_or_delete => {
            return Some((
                ErrorKind::NotAllowedHere,
                "near with text target is not allowed in update or delete",
            ));
        }
        NearTarget::Vector(items) => {
            if items.is_empty() {
                return Some((ErrorKind::BadShape, "near vector must not be empty"));
            }
            if is_update_or_delete && items.iter().any(|v| matches!(v, ParamOr::Param(_))) {
                return Some((
                    ErrorKind::ParameterNotHere,
                    "near vector cannot contain parameters in update or delete",
                ));
            }
            if items
                .iter()
                .any(|v| matches!(v, ParamOr::Value(x) if !x.is_finite()))
            {
                return Some((ErrorKind::BadValue, "near vector values must be finite"));
            }
        }
        NearTarget::Point(point) => {
            if is_update_or_delete
                && (matches!(point.lat, ParamOr::Param(_))
                    || matches!(point.lon, ParamOr::Param(_)))
            {
                return Some((
                    ErrorKind::ParameterNotHere,
                    "near point coordinates cannot be parameters in update or delete",
                ));
            }
            if let Some(err) = check_point(point) {
                return Some(err);
            }
        }
        NearTarget::Text(_) | NearTarget::Param(_) => {}
    }
    if matches!(within, Some(ParamOr::Value(w)) if !w.is_finite()) {
        return Some((ErrorKind::BadValue, "near within must be finite"));
    }
    None
}

fn check_walk_options(
    options: &crate::plan::WalkOptions,
    mode: WriteMode,
) -> Option<(ErrorKind, &'static str)> {
    if options.links.is_empty() {
        return Some((ErrorKind::BadShape, "walk requires at least one link"));
    }
    let is_update_or_delete = matches!(mode, WriteMode::Update | WriteMode::Delete);
    if is_update_or_delete {
        if matches!(options.depth_from, Some(ParamOr::Param(_)))
            || matches!(options.depth, Some(ParamOr::Param(_)))
        {
            return Some((
                ErrorKind::ParameterNotHere,
                "walk depth cannot be a parameter in update or delete",
            ));
        }
        if let Some(budget) = &options.budget
            && (matches!(budget.rows, Some(ParamOr::Param(_)))
                || matches!(budget.bytes, Some(ParamOr::Param(_)))
                || matches!(budget.ms, Some(ParamOr::Param(_))))
        {
            return Some((
                ErrorKind::ParameterNotHere,
                "walk budget cannot be a parameter in update or delete",
            ));
        }
    }
    if let Some(budget) = &options.budget {
        for val in [
            budget.rows.as_ref(),
            budget.bytes.as_ref(),
            budget.ms.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            if let Some(err) = check_non_negative(val) {
                return Some(err);
            }
        }
    }
    if let Some(ParamOr::Value(depth)) = options.depth
        && !(1..=100).contains(&depth)
    {
        return Some((ErrorKind::BadValue, "walk depth must be between 1 and 100"));
    }
    if let Some(ParamOr::Value(from)) = options.depth_from {
        if from < 0 {
            return Some((ErrorKind::BadValue, "walk depthFrom must be at least 0"));
        }
        let effective_depth = match options.depth {
            Some(ParamOr::Value(d)) => Some(d),
            Some(ParamOr::Param(_)) => None,
            None => Some(1),
        };
        if let Some(depth) = effective_depth
            && from > depth
        {
            return Some((ErrorKind::BadValue, "walk depthFrom must not exceed depth"));
        }
    }
    None
}

fn check_plan_pipes(
    root: &[Stage],
    head: &Head,
    limits: &PlanLimits,
) -> (Vec<DqlError>, Vec<Warning>) {
    let mut checker = Checker::new(head, *limits);
    checker.check_head(head);
    checker.check_pipes(root, head);
    (checker.errors, checker.warnings)
}

fn preserves_pre_reshape(step: &Step) -> bool {
    matches!(
        step,
        Step::AsOf { .. }
            | Step::Filter { .. }
            | Step::Match { .. }
            | Step::Near { .. }
            | Step::Walk(_)
            | Step::Tap { .. }
    )
}

fn is_write_filter_candidate(step: &Step) -> bool {
    matches!(
        step,
        Step::Filter { .. } | Step::Match { .. } | Step::Near { .. } | Step::Walk(_)
    )
}

fn is_valid_stage_id(id: &str) -> bool {
    let mut chars = id.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

fn check_project(spec: &ProjectSpec) -> Option<(ErrorKind, &'static str)> {
    match spec {
        ProjectSpec::Drop(cols) => {
            if cols.is_empty() {
                Some((
                    ErrorKind::BadShape,
                    "project drop requires at least one column",
                ))
            } else {
                None
            }
        }
        ProjectSpec::Select(items) => {
            let mut seen = BTreeSet::new();
            for item in items {
                let name = match item {
                    SelectItem::All { .. } => continue,
                    SelectItem::Field { field, alias } => alias.as_deref().unwrap_or(field),
                    SelectItem::Expr { alias, .. } => alias.as_str(),
                };
                if !seen.insert(name) {
                    return Some((ErrorKind::NameTaken, "duplicate column name in project"));
                }
            }
            None
        }
    }
}

fn check_rename(map: &[(String, String)]) -> Option<(ErrorKind, &'static str)> {
    if map.is_empty() {
        return Some((ErrorKind::BadShape, "rename requires at least one mapping"));
    }
    let mut sources = BTreeSet::new();
    let mut targets = BTreeSet::new();
    for (src, dst) in map {
        if !sources.insert(src.as_str()) {
            return Some((ErrorKind::NameTaken, "duplicate source column in rename"));
        }
        if !targets.insert(dst.as_str()) {
            return Some((ErrorKind::NameTaken, "duplicate target column in rename"));
        }
    }
    None
}

fn check_sheet(formulas: &[crate::plan::SheetFormula]) -> Option<(ErrorKind, &'static str)> {
    if formulas.is_empty() {
        return Some((ErrorKind::BadShape, "sheet requires at least one formula"));
    }
    let mut seen = BTreeSet::new();
    for f in formulas {
        if !seen.insert(f.target.as_str()) {
            return Some((ErrorKind::NameTaken, "duplicate target column in sheet"));
        }
    }
    None
}

fn check_transform(items: &[crate::plan::TransformItem]) -> Option<(ErrorKind, &'static str)> {
    if items.is_empty() {
        return Some((ErrorKind::BadShape, "transform requires at least one entry"));
    }
    let mut seen = BTreeSet::new();
    for item in items {
        let target = match item {
            crate::plan::TransformItem::Expr { target, .. }
            | crate::plan::TransformItem::Copy { target, .. } => target.as_str(),
        };
        if !seen.insert(target) {
            return Some((ErrorKind::NameTaken, "duplicate target column in transform"));
        }
    }
    None
}

fn check_interval_param(param: &ParamOr<String>) -> Option<(ErrorKind, &'static str)> {
    if let ParamOr::Value(text) = param
        && Interval::parse(text).is_err()
    {
        return Some((ErrorKind::BadValue, "invalid interval value"));
    }
    None
}

fn check_non_negative(n: &ParamOr<i64>) -> Option<(ErrorKind, &'static str)> {
    if let ParamOr::Value(val) = n
        && *val < 0
    {
        return Some((ErrorKind::BadValue, "value must be at least 0"));
    }
    None
}

fn check_top_per_group(
    n: &ParamOr<i64>,
    by: &[crate::types::OrderKey],
) -> Option<(ErrorKind, &'static str)> {
    if by.is_empty() {
        return Some((
            ErrorKind::BadShape,
            "topPerGroup requires at least one order key",
        ));
    }
    if let ParamOr::Value(val) = n
        && *val <= 0
    {
        return Some((ErrorKind::BadValue, "topPerGroup n must be at least 1"));
    }
    None
}

fn check_sample(size: &crate::plan::SampleSize) -> Option<(ErrorKind, &'static str)> {
    match size {
        crate::plan::SampleSize::Count(ParamOr::Value(n)) if *n <= 0 => {
            Some((ErrorKind::BadValue, "sample count must be greater than 0"))
        }
        crate::plan::SampleSize::Ratio(ParamOr::Value(r))
            if !r.is_finite() || *r <= 0.0 || *r > 1.0 =>
        {
            Some((
                ErrorKind::BadValue,
                "sample ratio must be greater than 0 and at most 1",
            ))
        }
        _ => None,
    }
}

fn check_histogram(
    bins: &ParamOr<i64>,
    min: Option<&ParamOr<f64>>,
    max: Option<&ParamOr<f64>>,
    as_count: Option<&str>,
    as_start: Option<&str>,
    as_end: Option<&str>,
) -> Option<(ErrorKind, &'static str)> {
    if let ParamOr::Value(b) = bins
        && !(1..=10_000).contains(b)
    {
        return Some((
            ErrorKind::BadValue,
            "histogram bins must be between 1 and 10000",
        ));
    }
    if let (Some(ParamOr::Value(lo)), Some(ParamOr::Value(hi))) = (min, max)
        && lo.is_finite()
        && hi.is_finite()
        && lo > hi
    {
        return Some((ErrorKind::BadValue, "histogram min must not exceed max"));
    }
    let count = as_count.unwrap_or("count");
    let start = as_start.unwrap_or("binStart");
    let end = as_end.unwrap_or("binEnd");
    if count == start || count == end || start == end {
        return Some((
            ErrorKind::NameTaken,
            "histogram output column names must be distinct",
        ));
    }
    None
}

fn check_aggregate(
    keys: &[String],
    aggs: &[crate::plan::AggSpec],
) -> Option<(ErrorKind, &'static str)> {
    if aggs.is_empty() {
        return Some((ErrorKind::BadShape, "aggregate requires at least one entry"));
    }
    let mut seen: BTreeSet<&str> = keys.iter().map(String::as_str).collect();
    for agg in aggs {
        let upper = agg.func.to_ascii_uppercase();
        if !AGG_FUNCS.contains(&upper.as_str()) {
            return Some((ErrorKind::UnknownFunction, "unknown aggregate function"));
        }
        if upper == "SUMIF" && agg.expr.is_none() {
            return Some((ErrorKind::BadShape, "SUMIF requires an expression"));
        }
        if !seen.insert(agg.target.as_str()) {
            return Some((ErrorKind::NameTaken, "duplicate target column in aggregate"));
        }
    }
    None
}

fn check_window(
    func: &str,
    field: Option<&str>,
    offset: Option<&ParamOr<i64>>,
    order_by: &[crate::types::OrderKey],
) -> Option<(ErrorKind, &'static str)> {
    match func.to_ascii_lowercase().as_str() {
        "row_number" | "rank" | "dense_rank" => {
            if order_by.is_empty() {
                return Some((
                    ErrorKind::BadShape,
                    "window ranking function requires orderBy",
                ));
            }
            None
        }
        "lag" | "lead" | "first_value" | "last_value" => {
            if field.is_none() {
                return Some((
                    ErrorKind::BadShape,
                    "window value function requires a field",
                ));
            }
            if let Some(ParamOr::Value(n)) = offset
                && *n < 1
            {
                return Some((ErrorKind::BadValue, "window offset must be at least 1"));
            }
            None
        }
        _ => Some((ErrorKind::UnknownFunction, "unknown window function")),
    }
}

fn check_intersect<'a>(
    sources: &'a [Vec<Stage>],
    depth: usize,
    stack: &mut Vec<PipeFrame<'a>>,
) -> Option<(ErrorKind, &'static str)> {
    if sources.len() < 2 {
        return Some((
            ErrorKind::BadShape,
            "intersect requires at least two source pipes",
        ));
    }
    let next = depth.saturating_add(1);
    for src in sources.iter().rev() {
        stack.push(PipeFrame {
            stages: src,
            depth: next,
        });
    }
    None
}

fn check_merge<'a>(
    sources: &'a [Vec<Stage>],
    depth: usize,
    stack: &mut Vec<PipeFrame<'a>>,
) -> Option<(ErrorKind, &'static str)> {
    if sources.is_empty() || sources.iter().any(Vec::is_empty) {
        return Some((
            ErrorKind::BadShape,
            "merge requires non-empty sources with non-empty pipes",
        ));
    }
    let next = depth.saturating_add(1);
    for src in sources.iter().rev() {
        stack.push(PipeFrame {
            stages: src,
            depth: next,
        });
    }
    None
}

fn check_score_name(
    alias: Option<&str>,
    score_names: &mut BTreeSet<String>,
) -> Option<(ErrorKind, &'static str)> {
    let name = alias.unwrap_or("score");
    if !score_names.insert(name.to_string()) {
        return Some((
            ErrorKind::NameTaken,
            "duplicate score column name; specify as",
        ));
    }
    None
}

fn check_point(point: &Point) -> Option<(ErrorKind, &'static str)> {
    if let ParamOr::Value(lat) = point.lat
        && !(lat.is_finite() && (-90.0..=90.0).contains(&lat))
    {
        return Some((
            ErrorKind::BadValue,
            "point latitude must be finite and within -90..=90",
        ));
    }
    if let ParamOr::Value(lon) = point.lon
        && !(lon.is_finite() && (-180.0..=180.0).contains(&lon))
    {
        return Some((
            ErrorKind::BadValue,
            "point longitude must be finite and within -180..=180",
        ));
    }
    None
}

fn check_set(assignments: &[(String, SetValue)]) -> Option<(ErrorKind, &'static str)> {
    if assignments.is_empty() {
        return Some((ErrorKind::BadShape, "set requires at least one assignment"));
    }
    let mut seen = BTreeSet::new();
    for (col, val) in assignments {
        if !seen.insert(col.as_str()) {
            return Some((ErrorKind::NameTaken, "duplicate column in set"));
        }
        if matches!(val, SetValue::Operand(Operand::BareWord(_))) {
            return Some((
                ErrorKind::BareWord,
                "bare word is not allowed in set; quote text or use backticks",
            ));
        }
    }
    None
}

impl Plan {
    /// Checks schema-free plan rules and returns a validated plan or errors.
    pub fn check(&self, limits: &PlanLimits) -> Result<crate::plan::CheckedPlan, Vec<DqlError>> {
        let (errors, warnings) = check_plan_pipes(&self.pipe, &self.head, limits);
        if errors.is_empty() {
            Ok(crate::plan::CheckedPlan::new(self.clone(), warnings))
        } else {
            Err(errors)
        }
    }
}
