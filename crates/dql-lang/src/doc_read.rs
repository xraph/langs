//! Document reader API and pipe/classic parser for JSON and YAML DQL documents.

use std::collections::BTreeMap;

use crate::catalogue::StepKind;
use crate::classic;
use crate::error::{DqlError, ErrorKind, Place, Warning, WarningKind};
use crate::json_codec::{self, DocValue, join_index_pointer, join_pointer, make_err};
use crate::plan::{
    AggSpec, AsofDir, AssertScope, CallArg, CallMode, CastSpec, ComputeSource, DedupeKeep, Expand,
    FillMethod, FlagOrList, GapfillMethod, Head, JoinOn, JoinSide, JoinType, LookupMode,
    NearTarget, PivotFn, Plan, PlanOptions, ProjectSpec, RowsInput, SampleMethod, SampleSize,
    SelectItem, SetValue, SheetErrorMode, SheetFormula, Source, Stage, Step, TransformItem, Viz,
    WalkBudget, WalkDir, WalkOptions, WalkSource, WalkStart, WalkStep, WriteHead,
};
use crate::types::{
    CastErrorMode, CastType, CompareOp, Condition, Expr, InList, Literal, NullsOrder, Operand,
    OrderKey, OrderTarget, ParamDecl, ParamOr, ParamType, Point, SortDir, TestOp, TextOp,
};
use crate::yaml_codec;

const MAX_ERRORS: usize = 20;
const MAX_CONDITION_DEPTH: usize = 64;
const MAX_PIPE_DEPTH: usize = 8;

type StageHeader<'a> = (
    StepKind,
    Option<String>,
    Option<String>,
    &'a [(String, DocValue)],
);

enum CondWork<'a> {
    Enter(&'a DocValue, String, usize),
    BuildGroup { is_and: bool, count: usize },
    BuildNot,
}

#[derive(Clone, Copy)]
enum CompoundKind {
    Intersect,
    Merge,
    Except,
    Branch,
}

#[derive(Clone, Copy)]
enum ShapeKind {
    Filter,
    Project,
    Rename,
    Drop,
    Compute,
    Sheet,
    Transform,
    Cast,
    DropNulls,
    FillNulls,
}

#[derive(Clone, Copy)]
enum ShapeBKind {
    Flatten,
    UnnestObject,
    Nest,
    Pivot,
    Unpivot,
    Distinct,
    Dedupe,
    Sample,
}

#[derive(Clone, Copy)]
enum AggKind {
    Assert,
    TimeBucket,
    Gapfill,
    Sort,
    Limit,
    Skip,
}

#[derive(Clone, Copy)]
enum AggBKind {
    TopPerGroup,
    GroupBy,
    Aggregate,
    Histogram,
    Window,
    Lookup,
    Join,
    AsofJoin,
    CrossJoin,
}

#[derive(Clone, Copy)]
enum CallWriteKind {
    Tap,
    CallFunction,
    CallApp,
    Algo,
    AsOf,
    Match,
    Near,
    Walk,
    With,
    Set,
    Rows,
    Returning,
}

enum StepGroup {
    Compound(CompoundKind),
    Shape(ShapeKind),
    ShapeB(ShapeBKind),
    Agg(AggKind),
    AggB(AggBKind),
    CallWrite(CallWriteKind),
}

const fn classify_step(kind: StepKind) -> StepGroup {
    match kind {
        StepKind::Intersect => StepGroup::Compound(CompoundKind::Intersect),
        StepKind::Merge => StepGroup::Compound(CompoundKind::Merge),
        StepKind::Except => StepGroup::Compound(CompoundKind::Except),
        StepKind::Branch => StepGroup::Compound(CompoundKind::Branch),
        StepKind::Filter => StepGroup::Shape(ShapeKind::Filter),
        StepKind::Project => StepGroup::Shape(ShapeKind::Project),
        StepKind::Rename => StepGroup::Shape(ShapeKind::Rename),
        StepKind::Drop => StepGroup::Shape(ShapeKind::Drop),
        StepKind::Compute => StepGroup::Shape(ShapeKind::Compute),
        StepKind::Sheet => StepGroup::Shape(ShapeKind::Sheet),
        StepKind::Transform => StepGroup::Shape(ShapeKind::Transform),
        StepKind::Cast => StepGroup::Shape(ShapeKind::Cast),
        StepKind::DropNulls => StepGroup::Shape(ShapeKind::DropNulls),
        StepKind::FillNulls => StepGroup::Shape(ShapeKind::FillNulls),
        StepKind::Flatten => StepGroup::ShapeB(ShapeBKind::Flatten),
        StepKind::UnnestObject => StepGroup::ShapeB(ShapeBKind::UnnestObject),
        StepKind::Nest => StepGroup::ShapeB(ShapeBKind::Nest),
        StepKind::Pivot => StepGroup::ShapeB(ShapeBKind::Pivot),
        StepKind::Unpivot => StepGroup::ShapeB(ShapeBKind::Unpivot),
        StepKind::Distinct => StepGroup::ShapeB(ShapeBKind::Distinct),
        StepKind::Dedupe => StepGroup::ShapeB(ShapeBKind::Dedupe),
        StepKind::Sample => StepGroup::ShapeB(ShapeBKind::Sample),
        StepKind::Assert => StepGroup::Agg(AggKind::Assert),
        StepKind::TimeBucket => StepGroup::Agg(AggKind::TimeBucket),
        StepKind::Gapfill => StepGroup::Agg(AggKind::Gapfill),
        StepKind::Sort => StepGroup::Agg(AggKind::Sort),
        StepKind::Limit => StepGroup::Agg(AggKind::Limit),
        StepKind::Skip => StepGroup::Agg(AggKind::Skip),
        StepKind::TopPerGroup => StepGroup::AggB(AggBKind::TopPerGroup),
        StepKind::GroupBy => StepGroup::AggB(AggBKind::GroupBy),
        StepKind::Aggregate => StepGroup::AggB(AggBKind::Aggregate),
        StepKind::Histogram => StepGroup::AggB(AggBKind::Histogram),
        StepKind::Window => StepGroup::AggB(AggBKind::Window),
        StepKind::Lookup => StepGroup::AggB(AggBKind::Lookup),
        StepKind::Join => StepGroup::AggB(AggBKind::Join),
        StepKind::AsofJoin => StepGroup::AggB(AggBKind::AsofJoin),
        StepKind::CrossJoin => StepGroup::AggB(AggBKind::CrossJoin),
        StepKind::Tap => StepGroup::CallWrite(CallWriteKind::Tap),
        StepKind::CallFunction => StepGroup::CallWrite(CallWriteKind::CallFunction),
        StepKind::CallApp => StepGroup::CallWrite(CallWriteKind::CallApp),
        StepKind::Algo => StepGroup::CallWrite(CallWriteKind::Algo),
        StepKind::AsOf => StepGroup::CallWrite(CallWriteKind::AsOf),
        StepKind::Match => StepGroup::CallWrite(CallWriteKind::Match),
        StepKind::Near => StepGroup::CallWrite(CallWriteKind::Near),
        StepKind::Walk => StepGroup::CallWrite(CallWriteKind::Walk),
        StepKind::With => StepGroup::CallWrite(CallWriteKind::With),
        StepKind::Set => StepGroup::CallWrite(CallWriteKind::Set),
        StepKind::Rows => StepGroup::CallWrite(CallWriteKind::Rows),
        StepKind::Returning => StepGroup::CallWrite(CallWriteKind::Returning),
    }
}

enum CompoundFinish {
    Intersect {
        id: Option<String>,
        from: Option<String>,
        by: Vec<String>,
        count: usize,
        ptr: String,
        prev_ctx: (Option<usize>, Option<String>),
    },
    Except {
        id: Option<String>,
        from: Option<String>,
        by: Vec<String>,
        ptr: String,
        prev_ctx: (Option<usize>, Option<String>),
    },
    Merge {
        id: Option<String>,
        from: Option<String>,
        count: usize,
        ptr: String,
        prev_ctx: (Option<usize>, Option<String>),
    },
    Branch {
        id: Option<String>,
        from: Option<String>,
        when: Expr,
        has_else: bool,
        ptr: String,
        prev_ctx: (Option<usize>, Option<String>),
    },
}

enum PipeWork<'a> {
    EnterPipe {
        val: &'a DocValue,
        ptr: String,
        depth: usize,
        top_level: bool,
    },
    FinishPipe {
        count: usize,
        top_level: bool,
    },
    EnterStage {
        val: &'a DocValue,
        ptr: String,
        idx: usize,
        depth: usize,
        top_level: bool,
    },
    Finish(CompoundFinish),
    PopCtx((Option<usize>, Option<String>)),
}

/// Document size and expansion limits from `spec/dql.md#8-limits`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DocLimits {
    /// Maximum input length in bytes.
    pub max_bytes: usize,
    /// Maximum expanded YAML byte size after alias resolution (1 MiB).
    pub max_yaml_expanded_bytes: usize,
    /// Maximum container nesting depth before hitting `TooDeep`.
    pub max_doc_depth: usize,
}

impl DocLimits {
    /// Default standalone crate limits (1 MiB input, 1 MiB YAML expansion, depth 128).
    pub const CRATE: DocLimits = DocLimits {
        max_bytes: 1_048_576,
        max_yaml_expanded_bytes: 1_048_576,
        max_doc_depth: 128,
    };

    /// Default Lotaki limits (256 KiB input, 1 MiB YAML expansion, depth 128).
    pub const LOTAKI: DocLimits = DocLimits {
        max_bytes: 262_144,
        max_yaml_expanded_bytes: 1_048_576,
        max_doc_depth: 128,
    };
}

/// Controls whether unknown object keys emit a warning (`Q9`) or an error (saved queries).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnknownKeyPolicy {
    /// Drop unknown keys and emit `WarningKind::UnknownKey`.
    Warn,
    /// Reject unknown keys with `ErrorKind::Unexpected`.
    Error,
}

/// Decoded plan plus any `WarningKind::UnknownKey` warnings collected while reading.
#[derive(Clone, Debug, PartialEq)]
pub struct ReadDocument {
    /// Decoded query plan in pipe form.
    pub plan: Plan,
    /// Warnings collected while reading the document.
    pub warnings: Vec<Warning>,
}

/// Parses a strict JSON DQL document (pipe or classic, lowering classic into `Plan`).
pub fn read_json(
    input: &str,
    limits: &DocLimits,
    unknown_keys: UnknownKeyPolicy,
) -> Result<ReadDocument, Vec<DqlError>> {
    let doc = json_codec::parse_json(input, limits).map_err(|e| vec![*e])?;
    read_document(&doc, limits, unknown_keys)
}

/// Parses a YAML 1.2 (core schema) DQL document (pipe or classic, lowering classic into `Plan`).
pub fn read_yaml(
    input: &str,
    limits: &DocLimits,
    unknown_keys: UnknownKeyPolicy,
) -> Result<ReadDocument, Vec<DqlError>> {
    let doc = yaml_codec::parse_yaml(input, limits).map_err(|e| vec![*e])?;
    read_document(&doc, limits, unknown_keys)
}

pub(crate) const CLASSIC_KEYS: &[&str] = &[
    "where",
    "having",
    "computed",
    "groupBy",
    "aggregate",
    "select",
    "orderBy",
    "limit",
    "offset",
    "join",
];

const PIPE_TOP_KEYS: &[&str] = &[
    "mode",
    "from",
    "pipe",
    "params",
    "parameters",
    "write",
    "on",
    "all",
    "viz",
    "expand",
    "projectId",
    "withFormulas",
    "withFunctions",
    "omit_pipe_stats",
];

pub(crate) const CLASSIC_TOP_KEYS: &[&str] = &[
    "mode",
    "from",
    "params",
    "parameters",
    "viz",
    "expand",
    "projectId",
    "withFormulas",
    "withFunctions",
    "omit_pipe_stats",
    "where",
    "having",
    "computed",
    "groupBy",
    "aggregate",
    "select",
    "orderBy",
    "limit",
    "offset",
    "join",
];

pub(crate) struct Reader {
    pub(crate) unknown_keys: UnknownKeyPolicy,
    pub(crate) warnings: Vec<Warning>,
    pub(crate) errors: Vec<DqlError>,
    pub(crate) max_doc_depth: usize,
    pub(crate) cur_step: Option<usize>,
    pub(crate) cur_step_id: Option<String>,
}

impl Reader {
    fn new(limits: &DocLimits, unknown_keys: UnknownKeyPolicy) -> Self {
        Self {
            unknown_keys,
            warnings: Vec::new(),
            errors: Vec::new(),
            max_doc_depth: limits.max_doc_depth,
            cur_step: None,
            cur_step_id: None,
        }
    }

    pub(crate) fn push_err(&mut self, kind: ErrorKind, ptr: &str, message: &str) {
        if self.errors.len() >= MAX_ERRORS {
            return;
        }
        self.errors.push(DqlError {
            kind,
            at: Some(Place::Pointer(ptr.to_string())),
            step: self.cur_step,
            step_id: self.cur_step_id.clone(),
            row: None,
            message: message.to_string(),
            suggestion: None,
            dtl: None,
        });
    }

    pub(crate) fn check_unknown_keys(
        &mut self,
        fields: &[(String, DocValue)],
        allowed: &[&str],
        base_ptr: &str,
    ) {
        for (k, _) in fields {
            if !allowed.contains(&k.as_str()) {
                let ptr = join_pointer(base_ptr, k);
                match self.unknown_keys {
                    UnknownKeyPolicy::Warn => self.warnings.push(Warning {
                        kind: WarningKind::UnknownKey,
                        at: Some(Place::Pointer(ptr)),
                        step: self.cur_step,
                        message: "unknown key in document".to_string(),
                    }),
                    UnknownKeyPolicy::Error => {
                        self.push_err(ErrorKind::Unexpected, &ptr, "unknown key in document");
                    }
                }
            }
        }
    }

    pub(crate) fn req_str(&mut self, val: Option<&DocValue>, ptr: &str) -> Result<String, ()> {
        if let Some(DocValue::Text(s)) = val {
            Ok(s.clone())
        } else {
            self.push_err(ErrorKind::BadShape, ptr, "expected text value");
            Err(())
        }
    }

    pub(crate) fn opt_str(
        &mut self,
        val: Option<&DocValue>,
        ptr: &str,
    ) -> Result<Option<String>, ()> {
        match val {
            None | Some(DocValue::Null) => Ok(None),
            Some(DocValue::Text(s)) => Ok(Some(s.clone())),
            Some(_) => {
                self.push_err(ErrorKind::BadShape, ptr, "expected text value");
                Err(())
            }
        }
    }

    pub(crate) fn opt_bool(
        &mut self,
        val: Option<&DocValue>,
        ptr: &str,
    ) -> Result<Option<bool>, ()> {
        match val {
            None | Some(DocValue::Null) => Ok(None),
            Some(DocValue::Bool(b)) => Ok(Some(*b)),
            Some(_) => {
                self.push_err(ErrorKind::BadShape, ptr, "expected boolean value");
                Err(())
            }
        }
    }

    pub(crate) fn parse_str_list(&mut self, val: &DocValue, ptr: &str) -> Result<Vec<String>, ()> {
        let Some(items) = val.as_list() else {
            self.push_err(ErrorKind::BadShape, ptr, "expected list of names");
            return Err(());
        };
        let mut out = Vec::with_capacity(items.len());
        for (i, item) in items.iter().enumerate() {
            let item_ptr = join_index_pointer(ptr, i);
            let DocValue::Text(s) = item else {
                self.push_err(ErrorKind::BadShape, &item_ptr, "expected text entry");
                return Err(());
            };
            out.push(s.clone());
        }
        Ok(out)
    }

    pub(crate) fn opt_str_list(
        &mut self,
        val: Option<&DocValue>,
        ptr: &str,
    ) -> Result<Vec<String>, ()> {
        match val {
            None | Some(DocValue::Null) => Ok(Vec::new()),
            Some(v) => self.parse_str_list(v, ptr),
        }
    }

    pub(crate) fn req_non_empty_str_list(
        &mut self,
        val: Option<&DocValue>,
        ptr: &str,
    ) -> Result<Vec<String>, ()> {
        let Some(v) = val else {
            self.push_err(ErrorKind::BadShape, ptr, "required list is missing");
            return Err(());
        };
        let list = self.parse_str_list(v, ptr)?;
        if list.is_empty() {
            self.push_err(ErrorKind::BadShape, ptr, "list cannot be empty");
            return Err(());
        }
        Ok(list)
    }

    pub(crate) fn parse_param_or_str(
        &mut self,
        val: &DocValue,
        ptr: &str,
    ) -> Result<ParamOr<String>, ()> {
        if let Some(fields) = val.as_object() {
            if fields.len() == 1 && fields[0].0 == "$text" {
                let s = self.req_str(Some(&fields[0].1), &join_pointer(ptr, "$text"))?;
                return Ok(ParamOr::Value(s));
            }
            self.push_err(ErrorKind::BadShape, ptr, "expected text or $text wrapper");
            return Err(());
        }
        let s = self.req_str(Some(val), ptr)?;
        if let Some(name) = parse_param_name(&s) {
            Ok(ParamOr::Param(name.to_string()))
        } else {
            Ok(ParamOr::Value(s))
        }
    }

    pub(crate) fn opt_param_or_str(
        &mut self,
        val: Option<&DocValue>,
        ptr: &str,
    ) -> Result<Option<ParamOr<String>>, ()> {
        match val {
            None | Some(DocValue::Null) => Ok(None),
            Some(v) => Ok(Some(self.parse_param_or_str(v, ptr)?)),
        }
    }

    pub(crate) fn parse_param_or_i64(
        &mut self,
        val: &DocValue,
        ptr: &str,
    ) -> Result<ParamOr<i64>, ()> {
        match val {
            DocValue::Int(n) => Ok(ParamOr::Value(*n)),
            DocValue::Text(s) => {
                if let Some(name) = parse_param_name(s) {
                    Ok(ParamOr::Param(name.to_string()))
                } else {
                    self.push_err(ErrorKind::BadShape, ptr, "expected integer or parameter");
                    Err(())
                }
            }
            _ => {
                self.push_err(ErrorKind::BadShape, ptr, "expected integer or parameter");
                Err(())
            }
        }
    }

    pub(crate) fn opt_param_or_i64(
        &mut self,
        val: Option<&DocValue>,
        ptr: &str,
    ) -> Result<Option<ParamOr<i64>>, ()> {
        match val {
            None | Some(DocValue::Null) => Ok(None),
            Some(v) => Ok(Some(self.parse_param_or_i64(v, ptr)?)),
        }
    }

    #[allow(
        clippy::cast_precision_loss,
        reason = "JSON integers in float slots convert directly to f64 per spec"
    )]
    pub(crate) fn parse_param_or_f64(
        &mut self,
        val: &DocValue,
        ptr: &str,
    ) -> Result<ParamOr<f64>, ()> {
        match val {
            DocValue::Float(f) => Ok(ParamOr::Value(*f)),
            DocValue::Int(n) => Ok(ParamOr::Value(*n as f64)),
            DocValue::Text(s) => {
                if let Some(name) = parse_param_name(s) {
                    Ok(ParamOr::Param(name.to_string()))
                } else {
                    self.push_err(ErrorKind::BadShape, ptr, "expected number or parameter");
                    Err(())
                }
            }
            _ => {
                self.push_err(ErrorKind::BadShape, ptr, "expected number or parameter");
                Err(())
            }
        }
    }

    pub(crate) fn opt_param_or_f64(
        &mut self,
        val: Option<&DocValue>,
        ptr: &str,
    ) -> Result<Option<ParamOr<f64>>, ()> {
        match val {
            None | Some(DocValue::Null) => Ok(None),
            Some(v) => Ok(Some(self.parse_param_or_f64(v, ptr)?)),
        }
    }

    pub(crate) fn parse_operand(&mut self, val: &DocValue, ptr: &str) -> Result<Operand, ()> {
        if let Some(fields) = val.as_object()
            && fields
                .iter()
                .any(|(k, _)| matches!(k.as_str(), "$text" | "$json"))
        {
            if fields.len() != 1 {
                self.push_err(
                    ErrorKind::BadShape,
                    ptr,
                    "wrapper object cannot have extra keys",
                );
                return Err(());
            }
            if fields[0].0 == "$text" {
                let s = self.req_str(Some(&fields[0].1), &join_pointer(ptr, "$text"))?;
                return Ok(Operand::Literal(Literal::Text(s)));
            }
            return Ok(Operand::Literal(doc_to_literal(&fields[0].1)));
        }
        Ok(parse_plain_operand(val))
    }

    pub(crate) fn parse_expr(&mut self, val: &DocValue, ptr: &str) -> Result<Expr, ()> {
        let source = self.req_str(Some(val), ptr)?;
        Ok(Expr {
            source,
            at: Some(Place::Pointer(ptr.to_string())),
        })
    }

    pub(crate) fn parse_order_list(
        &mut self,
        val: &DocValue,
        ptr: &str,
    ) -> Result<Vec<OrderKey>, ()> {
        let Some(items) = val.as_list() else {
            self.push_err(ErrorKind::BadShape, ptr, "expected sort key list");
            return Err(());
        };
        let mut out = Vec::with_capacity(items.len());
        for (i, item) in items.iter().enumerate() {
            let ip = join_index_pointer(ptr, i);
            let Some(fields) = item.as_object() else {
                self.push_err(ErrorKind::BadShape, &ip, "expected sort key object");
                return Err(());
            };
            self.check_unknown_keys(fields, &["field", "expr", "dir", "nulls"], &ip);
            let has_field = item.get("field").is_some();
            let has_expr = item.get("expr").is_some();
            if has_field == has_expr {
                self.push_err(
                    ErrorKind::BadShape,
                    &ip,
                    "sort key must have exactly one of field or expr",
                );
                return Err(());
            }
            let target = if let Some(f) = item.get("field") {
                OrderTarget::Field(self.req_str(Some(f), &join_pointer(&ip, "field"))?)
            } else {
                OrderTarget::Expr(self.parse_expr(
                    item.get("expr").unwrap_or(&DocValue::Null),
                    &join_pointer(&ip, "expr"),
                )?)
            };
            let dir = match self.opt_str(item.get("dir"), &join_pointer(&ip, "dir"))? {
                None => SortDir::Asc,
                Some(d) if d == "asc" => SortDir::Asc,
                Some(d) if d == "desc" => SortDir::Desc,
                Some(_) => {
                    self.push_err(
                        ErrorKind::UnknownWord,
                        &join_pointer(&ip, "dir"),
                        "unknown sort direction",
                    );
                    return Err(());
                }
            };
            let nulls = match self.opt_str(item.get("nulls"), &join_pointer(&ip, "nulls"))? {
                None => None,
                Some(n) if n == "first" => Some(NullsOrder::First),
                Some(n) if n == "last" => Some(NullsOrder::Last),
                Some(_) => {
                    self.push_err(
                        ErrorKind::UnknownWord,
                        &join_pointer(&ip, "nulls"),
                        "unknown nulls order",
                    );
                    return Err(());
                }
            };
            out.push(OrderKey { target, dir, nulls });
        }
        Ok(out)
    }

    pub(crate) fn parse_common_header(
        &mut self,
        doc: &DocValue,
        allow_write: bool,
    ) -> (
        Vec<ParamDecl>,
        BTreeMap<String, Literal>,
        PlanOptions,
        Result<Head, ()>,
    ) {
        let params = match doc.get("params") {
            None | Some(DocValue::Null) => Vec::new(),
            Some(v) => self.parse_params(v, "/params").unwrap_or_default(),
        };
        let given = match doc.get("parameters") {
            None | Some(DocValue::Null) => BTreeMap::new(),
            Some(v) => self.parse_literal_map(v, "/parameters").unwrap_or_default(),
        };
        let options = self.parse_options(doc).unwrap_or_default();
        let head = self.parse_head(doc, allow_write);
        (params, given, options, head)
    }

    pub(crate) fn parse_condition(
        &mut self,
        root: &DocValue,
        root_ptr: &str,
    ) -> Result<Condition, ()> {
        let mut work = vec![CondWork::Enter(root, root_ptr.to_string(), 1)];
        let mut out: Vec<Condition> = Vec::new();
        let depth_cap = MAX_CONDITION_DEPTH.min(self.max_doc_depth);
        while let Some(item) = work.pop() {
            match item {
                CondWork::BuildGroup { is_and, count } => {
                    let start = out.len().saturating_sub(count);
                    let children = out.split_off(start);
                    out.push(if is_and {
                        Condition::And(children)
                    } else {
                        Condition::Or(children)
                    });
                }
                CondWork::BuildNot => {
                    let inner = out.pop().unwrap_or(Condition::And(Vec::new()));
                    out.push(Condition::Not(Box::new(inner)));
                }
                CondWork::Enter(val, ptr, depth) => {
                    if depth > depth_cap {
                        self.push_err(
                            ErrorKind::TooDeep,
                            &ptr,
                            "condition nesting depth limit exceeded",
                        );
                        return Err(());
                    }
                    self.enter_condition_node(val, ptr, depth, &mut work, &mut out)?;
                }
            }
        }
        out.pop().ok_or(())
    }

    fn enter_condition_node<'a>(
        &mut self,
        val: &'a DocValue,
        ptr: String,
        depth: usize,
        work: &mut Vec<CondWork<'a>>,
        out: &mut Vec<Condition>,
    ) -> Result<(), ()> {
        if let DocValue::Text(s) = val {
            out.push(Condition::Expr(Expr {
                source: s.clone(),
                at: Some(Place::Pointer(ptr)),
            }));
            return Ok(());
        }
        let Some(fields) = val.as_object() else {
            self.push_err(
                ErrorKind::BadShape,
                &ptr,
                "expected condition object or expression",
            );
            return Err(());
        };
        if fields.is_empty() {
            self.push_err(ErrorKind::BadShape, &ptr, "condition cannot be empty");
            return Err(());
        }
        let has_test =
            val.get("field").is_some() || val.get("op").is_some() || val.get("value").is_some();
        let has_and = val.get("and").is_some();
        let has_or = val.get("or").is_some();
        let has_not = val.get("not").is_some();
        let has_expr = val.get("expr").is_some();
        let count = usize::from(has_test)
            + usize::from(has_and)
            + usize::from(has_or)
            + usize::from(has_not)
            + usize::from(has_expr);
        if count != 1 {
            self.push_err(
                ErrorKind::BadShape,
                &ptr,
                "condition must use exactly one form",
            );
            return Err(());
        }
        if has_and || has_or {
            let key = if has_and { "and" } else { "or" };
            self.check_unknown_keys(fields, &[key], &ptr);
            let list_ptr = join_pointer(&ptr, key);
            let Some(items) = val.get(key).and_then(DocValue::as_list) else {
                self.push_err(ErrorKind::BadShape, &list_ptr, "expected condition list");
                return Err(());
            };
            if items.is_empty() {
                self.push_err(
                    ErrorKind::BadShape,
                    &list_ptr,
                    "condition list cannot be empty",
                );
                return Err(());
            }
            work.push(CondWork::BuildGroup {
                is_and: has_and,
                count: items.len(),
            });
            for (i, child) in items.iter().enumerate().rev() {
                work.push(CondWork::Enter(
                    child,
                    join_index_pointer(&list_ptr, i),
                    depth + 1,
                ));
            }
        } else if let Some(inner) = val.get("not") {
            self.check_unknown_keys(fields, &["not"], &ptr);
            work.push(CondWork::BuildNot);
            work.push(CondWork::Enter(inner, join_pointer(&ptr, "not"), depth + 1));
        } else if has_expr {
            self.check_unknown_keys(fields, &["expr"], &ptr);
            let expr = self.parse_expr(
                val.get("expr").unwrap_or(&DocValue::Null),
                &join_pointer(&ptr, "expr"),
            )?;
            out.push(Condition::Expr(expr));
        } else {
            self.check_unknown_keys(fields, &["field", "op", "value"], &ptr);
            let field = self.req_str(val.get("field"), &join_pointer(&ptr, "field"))?;
            let op_str = self.req_str(val.get("op"), &join_pointer(&ptr, "op"))?;
            let test_op = self.parse_test_op(&op_str, val.get("value"), &ptr)?;
            out.push(Condition::Test {
                field,
                op: test_op,
                at: Some(Place::Pointer(ptr)),
            });
        }
        Ok(())
    }

    fn parse_in_test_op(
        &mut self,
        op_str: &str,
        value: Option<&DocValue>,
        val_ptr: &str,
    ) -> Result<TestOp, ()> {
        let negated = op_str == "not_in";
        let Some(v) = value else {
            self.push_err(
                ErrorKind::BadShape,
                val_ptr,
                "missing list value for in test",
            );
            return Err(());
        };
        if let DocValue::Text(s) = v
            && let Some(name) = parse_param_name(s)
        {
            return Ok(TestOp::In {
                negated,
                list: InList::Param(name.to_string()),
            });
        }
        let Some(items) = v.as_list() else {
            self.push_err(
                ErrorKind::BadShape,
                val_ptr,
                "expected list or parameter for in test",
            );
            return Err(());
        };
        let mut ops = Vec::with_capacity(items.len());
        for (i, item) in items.iter().enumerate() {
            ops.push(self.parse_operand(item, &join_index_pointer(val_ptr, i))?);
        }
        Ok(TestOp::In {
            negated,
            list: InList::Items(ops),
        })
    }

    fn parse_test_op(
        &mut self,
        op_str: &str,
        value: Option<&DocValue>,
        ptr: &str,
    ) -> Result<TestOp, ()> {
        let val_ptr = join_pointer(ptr, "value");
        match op_str {
            "is_null" => Ok(TestOp::IsNull { negated: false }),
            "is_not_null" => Ok(TestOp::IsNull { negated: true }),
            "==" | "!=" | ">" | ">=" | "<" | "<=" => {
                let cmp = match op_str {
                    "==" => CompareOp::Eq,
                    "!=" => CompareOp::Ne,
                    ">" => CompareOp::Gt,
                    ">=" => CompareOp::Ge,
                    "<" => CompareOp::Lt,
                    _ => CompareOp::Le,
                };
                let Some(v) = value else {
                    self.push_err(ErrorKind::BadShape, &val_ptr, "missing comparison value");
                    return Err(());
                };
                Ok(TestOp::Compare(cmp, self.parse_operand(v, &val_ptr)?))
            }
            "starts_with" | "ends_with" | "contains" | "istarts_with" | "iends_with"
            | "icontains" | "like" | "not_like" | "ilike" | "not_ilike" => {
                let top = match op_str {
                    "starts_with" => TextOp::StartsWith,
                    "ends_with" => TextOp::EndsWith,
                    "contains" => TextOp::Contains,
                    "istarts_with" => TextOp::IStartsWith,
                    "iends_with" => TextOp::IEndsWith,
                    "icontains" => TextOp::IContains,
                    "like" => TextOp::Like,
                    "not_like" => TextOp::NotLike,
                    "ilike" => TextOp::ILike,
                    _ => TextOp::NotILike,
                };
                let Some(v) = value else {
                    self.push_err(ErrorKind::BadShape, &val_ptr, "missing text test value");
                    return Err(());
                };
                Ok(TestOp::Text(top, self.parse_operand(v, &val_ptr)?))
            }
            "in" | "not_in" => self.parse_in_test_op(op_str, value, &val_ptr),
            "between" => {
                let Some(items) = value.and_then(DocValue::as_list) else {
                    self.push_err(
                        ErrorKind::BadShape,
                        &val_ptr,
                        "between requires a two-item list",
                    );
                    return Err(());
                };
                if items.len() != 2 {
                    self.push_err(
                        ErrorKind::BadShape,
                        &val_ptr,
                        "between requires exactly two values",
                    );
                    return Err(());
                }
                let lo = self.parse_operand(&items[0], &join_index_pointer(&val_ptr, 0))?;
                let hi = self.parse_operand(&items[1], &join_index_pointer(&val_ptr, 1))?;
                Ok(TestOp::Between(lo, hi))
            }
            _ => {
                self.push_err(
                    ErrorKind::UnknownOperator,
                    &join_pointer(ptr, "op"),
                    "unknown condition operator",
                );
                Err(())
            }
        }
    }

    pub(crate) fn parse_params(&mut self, val: &DocValue, ptr: &str) -> Result<Vec<ParamDecl>, ()> {
        let Some(items) = val.as_list() else {
            self.push_err(ErrorKind::BadShape, ptr, "params must be a list");
            return Err(());
        };
        let mut out = Vec::with_capacity(items.len());
        for (i, item) in items.iter().enumerate() {
            let ip = join_index_pointer(ptr, i);
            let Some(fields) = item.as_object() else {
                self.push_err(ErrorKind::BadShape, &ip, "param entry must be an object");
                return Err(());
            };
            self.check_unknown_keys(
                fields,
                &["name", "type", "required", "default", "description"],
                &ip,
            );
            let name = self.req_str(item.get("name"), &join_pointer(&ip, "name"))?;
            let ty_ptr = join_pointer(&ip, "type");
            let ty = parse_param_type_str(&self.req_str(item.get("type"), &ty_ptr)?).ok_or_else(
                || {
                    self.push_err(ErrorKind::UnknownWord, &ty_ptr, "unknown parameter type");
                },
            )?;
            let required = self
                .opt_bool(item.get("required"), &join_pointer(&ip, "required"))?
                .unwrap_or(false);
            let default = item.get("default").map(doc_to_literal);
            let description =
                self.opt_param_or_str(item.get("description"), &join_pointer(&ip, "description"))?;
            out.push(ParamDecl {
                name,
                ty,
                required,
                default,
                description,
                at: Some(Place::Pointer(ip)),
            });
        }
        Ok(out)
    }

    pub(crate) fn parse_options(&mut self, root: &DocValue) -> Result<PlanOptions, ()> {
        let project_id = self.opt_str(root.get("projectId"), "/projectId")?;
        let viz = if let Some(v) = root.get("viz") {
            Some(self.parse_viz(v, "/viz")?)
        } else {
            None
        };
        let expand = self.parse_expand_opt(root.get("expand"), "/expand")?;
        let with_formulas = self.opt_flag_or_list(root.get("withFormulas"), "/withFormulas")?;
        let with_functions = self.opt_flag_or_list(root.get("withFunctions"), "/withFunctions")?;
        let omit_pipe_stats = self
            .opt_bool(root.get("omit_pipe_stats"), "/omit_pipe_stats")?
            .unwrap_or(false);
        Ok(PlanOptions {
            project_id,
            viz,
            expand,
            with_formulas,
            with_functions,
            omit_pipe_stats,
        })
    }

    pub(crate) fn parse_viz(&mut self, v: &DocValue, ptr: &str) -> Result<Viz, ()> {
        let Some(fields) = v.as_object() else {
            self.push_err(ErrorKind::BadShape, ptr, "viz must be an object");
            return Err(());
        };
        self.check_unknown_keys(fields, &["type", "config", "autoViz"], ptr);
        let kind = self.opt_str(v.get("type"), &join_pointer(ptr, "type"))?;
        let config = match v.get("config") {
            None | Some(DocValue::Null) => BTreeMap::new(),
            Some(c) => self.parse_literal_map(c, &join_pointer(ptr, "config"))?,
        };
        let auto_viz = self.opt_bool(v.get("autoViz"), &join_pointer(ptr, "autoViz"))?;
        Ok(Viz {
            kind,
            config,
            auto_viz,
        })
    }

    pub(crate) fn parse_expand_opt(
        &mut self,
        val: Option<&DocValue>,
        ptr: &str,
    ) -> Result<Option<Expand>, ()> {
        match val {
            None | Some(DocValue::Null | DocValue::Bool(false)) => Ok(None),
            Some(DocValue::Bool(true)) => Ok(Some(Expand::All)),
            Some(v) => Ok(Some(Expand::Columns(self.parse_str_list(v, ptr)?))),
        }
    }

    pub(crate) fn opt_flag_or_list(
        &mut self,
        val: Option<&DocValue>,
        ptr: &str,
    ) -> Result<Option<FlagOrList>, ()> {
        match val {
            None | Some(DocValue::Null | DocValue::Bool(false)) => Ok(None),
            Some(DocValue::Bool(true)) => Ok(Some(FlagOrList::All)),
            Some(v) => Ok(Some(FlagOrList::Names(self.parse_str_list(v, ptr)?))),
        }
    }

    pub(crate) fn parse_literal_map(
        &mut self,
        val: &DocValue,
        ptr: &str,
    ) -> Result<BTreeMap<String, Literal>, ()> {
        let Some(fields) = val.as_object() else {
            self.push_err(ErrorKind::BadShape, ptr, "expected object");
            return Err(());
        };
        let mut map = BTreeMap::new();
        for (k, v) in fields {
            map.insert(k.clone(), doc_to_literal(v));
        }
        Ok(map)
    }

    pub(crate) fn parse_head(&mut self, root: &DocValue, allow_write: bool) -> Result<Head, ()> {
        let write_val = if allow_write { root.get("write") } else { None };
        if let Some(wv) = write_val {
            let kind = self.req_str(Some(wv), "/write")?;
            let table = self.parse_dataset_name(root.get("from"), "/from")?;
            let wh = match kind.as_str() {
                "insert" => WriteHead::Insert { table },
                "upsert" => {
                    let on = self.req_non_empty_str_list(root.get("on"), "/on")?;
                    WriteHead::Upsert { table, on }
                }
                "update" => {
                    let all = self.opt_bool(root.get("all"), "/all")?.unwrap_or(false);
                    WriteHead::Update { table, all }
                }
                "delete" => {
                    let all = self.opt_bool(root.get("all"), "/all")?.unwrap_or(false);
                    WriteHead::Delete { table, all }
                }
                _ => {
                    self.push_err(ErrorKind::UnknownWord, "/write", "unknown write mode");
                    return Err(());
                }
            };
            return Ok(Head::Write(wh));
        }
        let mut bad_write_flag = false;
        if root.get("on").is_some() {
            self.push_err(
                ErrorKind::BadShape,
                "/on",
                "on is only allowed on write queries",
            );
            bad_write_flag = true;
        }
        if root.get("all").is_some() {
            self.push_err(
                ErrorKind::BadShape,
                "/all",
                "all is only allowed on write queries",
            );
            bad_write_flag = true;
        }
        if bad_write_flag {
            return Err(());
        }
        let Some(from) = root.get("from") else {
            self.push_err(ErrorKind::MissingSource, "/from", "query is missing from");
            return Err(());
        };
        Ok(Head::Source(self.parse_source(from, "/from")?))
    }

    fn parse_dataset_name(&mut self, val: Option<&DocValue>, ptr: &str) -> Result<String, ()> {
        match val {
            Some(DocValue::Text(s)) => Ok(s.clone()),
            Some(DocValue::Object(fields)) => {
                self.check_unknown_keys(fields, &["dataset"], ptr);
                self.req_str(
                    val.and_then(|v| v.get("dataset")),
                    &join_pointer(ptr, "dataset"),
                )
            }
            _ => {
                self.push_err(ErrorKind::MissingSource, ptr, "expected dataset name");
                Err(())
            }
        }
    }

    fn parse_source(&mut self, val: &DocValue, ptr: &str) -> Result<Source, ()> {
        if let DocValue::Text(s) = val {
            return Ok(Source::Dataset(s.clone()));
        }
        let Some(fields) = val.as_object() else {
            self.push_err(ErrorKind::BadShape, ptr, "invalid from source");
            return Err(());
        };
        let has_ds = val.get("dataset").is_some();
        let has_call = val.get("call").is_some();
        let has_walk = val.get("walk").is_some();
        if usize::from(has_ds) + usize::from(has_call) + usize::from(has_walk) != 1 {
            self.push_err(
                ErrorKind::BadShape,
                ptr,
                "from object must specify exactly one of dataset, call, or walk",
            );
            return Err(());
        }
        if has_ds {
            self.check_unknown_keys(fields, &["dataset"], ptr);
            Ok(Source::Dataset(self.req_str(
                val.get("dataset"),
                &join_pointer(ptr, "dataset"),
            )?))
        } else if has_call {
            self.check_unknown_keys(fields, &["call", "args", "named"], ptr);
            let name = self.req_str(val.get("call"), &join_pointer(ptr, "call"))?;
            let args = match val.get("args") {
                None | Some(DocValue::Null) => Vec::new(),
                Some(v) => {
                    let ap = join_pointer(ptr, "args");
                    let Some(items) = v.as_list() else {
                        self.push_err(ErrorKind::BadShape, &ap, "call args must be a list");
                        return Err(());
                    };
                    let mut out = Vec::with_capacity(items.len());
                    for (i, item) in items.iter().enumerate() {
                        out.push(self.parse_operand(item, &join_index_pointer(&ap, i))?);
                    }
                    out
                }
            };
            let named = match val.get("named") {
                None | Some(DocValue::Null) => BTreeMap::new(),
                Some(v) => {
                    let np = join_pointer(ptr, "named");
                    let Some(nf) = v.as_object() else {
                        self.push_err(ErrorKind::BadShape, &np, "call named must be an object");
                        return Err(());
                    };
                    let mut out = BTreeMap::new();
                    for (k, nv) in nf {
                        out.insert(k.clone(), self.parse_operand(nv, &join_pointer(&np, k))?);
                    }
                    out
                }
            };
            Ok(Source::Call { name, args, named })
        } else {
            self.check_unknown_keys(
                fields,
                &[
                    "walk",
                    "start",
                    "links",
                    "direction",
                    "to",
                    "depthFrom",
                    "depth",
                    "rule",
                    "path",
                    "budget",
                    "as",
                ],
                ptr,
            );
            let table = self.req_str(val.get("walk"), &join_pointer(ptr, "walk"))?;
            let start_ptr = join_pointer(ptr, "start");
            let Some(start_items) = val.get("start").and_then(DocValue::as_list) else {
                self.push_err(
                    ErrorKind::BadShape,
                    &start_ptr,
                    "walk source requires start list",
                );
                return Err(());
            };
            let mut start = Vec::with_capacity(start_items.len());
            for (i, item) in start_items.iter().enumerate() {
                start.push(self.parse_operand(item, &join_index_pointer(&start_ptr, i))?);
            }
            let options = self.parse_walk_options(val, ptr)?;
            Ok(Source::Walk(WalkSource {
                table,
                start,
                options,
            }))
        }
    }

    fn parse_walk_options(&mut self, val: &DocValue, ptr: &str) -> Result<WalkOptions, ()> {
        let links = self.req_non_empty_str_list(val.get("links"), &join_pointer(ptr, "links"))?;
        let direction = match self.opt_str(val.get("direction"), &join_pointer(ptr, "direction"))? {
            None => None,
            Some(d) if d == "out" => Some(WalkDir::Out),
            Some(d) if d == "in" => Some(WalkDir::In),
            Some(d) if d == "both" => Some(WalkDir::Both),
            Some(_) => {
                self.push_err(
                    ErrorKind::UnknownWord,
                    &join_pointer(ptr, "direction"),
                    "unknown walk direction",
                );
                return Err(());
            }
        };
        let to = self.opt_str(val.get("to"), &join_pointer(ptr, "to"))?;
        let depth_from =
            self.opt_param_or_i64(val.get("depthFrom"), &join_pointer(ptr, "depthFrom"))?;
        let depth = self.opt_param_or_i64(val.get("depth"), &join_pointer(ptr, "depth"))?;
        let rule = self.opt_str(val.get("rule"), &join_pointer(ptr, "rule"))?;
        let path = self
            .opt_bool(val.get("path"), &join_pointer(ptr, "path"))?
            .unwrap_or(false);
        let budget = if let Some(b) = val.get("budget") {
            let bp = join_pointer(ptr, "budget");
            let Some(bf) = b.as_object() else {
                self.push_err(ErrorKind::BadShape, &bp, "budget must be an object");
                return Err(());
            };
            self.check_unknown_keys(bf, &["rows", "bytes", "ms"], &bp);
            Some(WalkBudget {
                rows: self.opt_param_or_i64(b.get("rows"), &join_pointer(&bp, "rows"))?,
                bytes: self.opt_param_or_i64(b.get("bytes"), &join_pointer(&bp, "bytes"))?,
                ms: self.opt_param_or_i64(b.get("ms"), &join_pointer(&bp, "ms"))?,
            })
        } else {
            None
        };
        let alias = self.opt_str(val.get("as"), &join_pointer(ptr, "as"))?;
        Ok(WalkOptions {
            links,
            direction,
            to,
            depth_from,
            depth,
            rule,
            path,
            budget,
            alias,
        })
    }

    pub(crate) fn parse_agg_list(&mut self, val: &DocValue, ptr: &str) -> Result<Vec<AggSpec>, ()> {
        let Some(items) = val.as_list() else {
            self.push_err(ErrorKind::BadShape, ptr, "aggs must be a list");
            return Err(());
        };
        if items.is_empty() {
            self.push_err(ErrorKind::BadShape, ptr, "aggs cannot be empty");
            return Err(());
        }
        let mut out = Vec::with_capacity(items.len());
        for (i, item) in items.iter().enumerate() {
            let ip = join_index_pointer(ptr, i);
            let Some(fields) = item.as_object() else {
                self.push_err(
                    ErrorKind::BadShape,
                    &ip,
                    "aggregate entry must be an object",
                );
                return Err(());
            };
            self.check_unknown_keys(fields, &["fn", "field", "expr", "args", "as"], &ip);
            let func = self.req_str(item.get("fn"), &join_pointer(&ip, "fn"))?;
            let target = self.req_str(item.get("as"), &join_pointer(&ip, "as"))?;
            let field = self.opt_str(item.get("field"), &join_pointer(&ip, "field"))?;
            let expr = match item.get("expr") {
                None | Some(DocValue::Null) => None,
                Some(ev) => Some(self.parse_expr(ev, &join_pointer(&ip, "expr"))?),
            };
            let args = match item.get("args") {
                None | Some(DocValue::Null) => Vec::new(),
                Some(av) => {
                    let ap = join_pointer(&ip, "args");
                    let Some(list) = av.as_list() else {
                        self.push_err(ErrorKind::BadShape, &ap, "aggregate args must be a list");
                        return Err(());
                    };
                    let mut parsed = Vec::with_capacity(list.len());
                    for (j, arg) in list.iter().enumerate() {
                        parsed.push(self.parse_operand(arg, &join_index_pointer(&ap, j))?);
                    }
                    parsed
                }
            };
            out.push(AggSpec {
                func,
                field,
                expr,
                args,
                target,
            });
        }
        Ok(out)
    }

    pub(crate) fn parse_join_on(
        &mut self,
        val: Option<&DocValue>,
        ptr: &str,
    ) -> Result<JoinOn, ()> {
        let Some(v) = val else {
            self.push_err(ErrorKind::BadShape, ptr, "missing join on object");
            return Err(());
        };
        let Some(fields) = v.as_object() else {
            self.push_err(ErrorKind::BadShape, ptr, "on must be an object");
            return Err(());
        };
        self.check_unknown_keys(fields, &["left", "right"], ptr);
        let left = self.req_str(v.get("left"), &join_pointer(ptr, "left"))?;
        let right = self.req_str(v.get("right"), &join_pointer(ptr, "right"))?;
        Ok(JoinOn { left, right })
    }

    fn parse_join_side(&mut self, val: &DocValue, ptr: &str) -> Result<JoinSide, ()> {
        let alias = self.opt_str(val.get("as"), &join_pointer(ptr, "as"))?;
        let select = self.opt_str_list(val.get("select"), &join_pointer(ptr, "select"))?;
        let filter = match val.get("where") {
            None | Some(DocValue::Null) => None,
            Some(w) => Some(self.parse_condition(w, &join_pointer(ptr, "where"))?),
        };
        let limit = self.opt_param_or_i64(val.get("limit"), &join_pointer(ptr, "limit"))?;
        Ok(JoinSide {
            alias,
            select,
            filter,
            limit,
        })
    }

    fn parse_pipe(&mut self, root_val: &DocValue, root_ptr: &str) -> Vec<Stage> {
        let mut work = vec![PipeWork::EnterPipe {
            val: root_val,
            ptr: root_ptr.to_string(),
            depth: 0,
            top_level: true,
        }];
        let mut stage_out: Vec<Stage> = Vec::new();
        let mut pipe_out: Vec<Vec<Stage>> = Vec::new();

        while let Some(item) = work.pop() {
            match item {
                PipeWork::PopCtx((s, id)) => {
                    self.cur_step = s;
                    self.cur_step_id = id;
                }
                PipeWork::EnterPipe {
                    val,
                    ptr,
                    depth,
                    top_level,
                } => {
                    if depth > MAX_PIPE_DEPTH {
                        self.push_err(ErrorKind::TooDeep, &ptr, "nested pipe depth limit exceeded");
                        pipe_out.push(Vec::new());
                        continue;
                    }
                    let Some(items) = val.as_list() else {
                        self.push_err(ErrorKind::BadShape, &ptr, "pipe must be a list");
                        pipe_out.push(Vec::new());
                        continue;
                    };
                    work.push(PipeWork::FinishPipe {
                        count: items.len(),
                        top_level,
                    });
                    for (i, st) in items.iter().enumerate().rev() {
                        work.push(PipeWork::EnterStage {
                            val: st,
                            ptr: join_index_pointer(&ptr, i),
                            idx: i,
                            depth,
                            top_level,
                        });
                    }
                }
                PipeWork::FinishPipe { count, top_level } => {
                    let take = count.min(stage_out.len());
                    let start = stage_out.len() - take;
                    pipe_out.push(stage_out.split_off(start));
                    if top_level {
                        self.cur_step = None;
                        self.cur_step_id = None;
                    }
                }
                PipeWork::EnterStage {
                    val,
                    ptr,
                    idx,
                    depth,
                    top_level,
                } => self.enter_stage(val, ptr, idx, depth, top_level, &mut work, &mut stage_out),
                PipeWork::Finish(finish) => {
                    self.finish_compound_stage(finish, &mut stage_out, &mut pipe_out);
                }
            }
        }
        pipe_out.pop().unwrap_or_default()
    }

    fn finish_compound_stage(
        &mut self,
        item: CompoundFinish,
        stage_out: &mut Vec<Stage>,
        pipe_out: &mut Vec<Vec<Stage>>,
    ) {
        let (stage, prev_ctx) = match item {
            CompoundFinish::Intersect {
                id,
                from,
                by,
                count,
                ptr,
                prev_ctx,
            } => {
                let take = count.min(pipe_out.len());
                let sources = pipe_out.split_off(pipe_out.len() - take);
                (
                    Stage {
                        id,
                        from,
                        step: Step::Intersect { sources, by },
                        at: Some(Place::Pointer(ptr)),
                    },
                    prev_ctx,
                )
            }
            CompoundFinish::Except {
                id,
                from,
                by,
                ptr,
                prev_ctx,
            } => {
                let right = pipe_out.pop().unwrap_or_default();
                let left = pipe_out.pop().unwrap_or_default();
                (
                    Stage {
                        id,
                        from,
                        step: Step::Except { left, right, by },
                        at: Some(Place::Pointer(ptr)),
                    },
                    prev_ctx,
                )
            }
            CompoundFinish::Merge {
                id,
                from,
                count,
                ptr,
                prev_ctx,
            } => {
                let take = count.min(pipe_out.len());
                let sources = pipe_out.split_off(pipe_out.len() - take);
                (
                    Stage {
                        id,
                        from,
                        step: Step::Merge { sources },
                        at: Some(Place::Pointer(ptr)),
                    },
                    prev_ctx,
                )
            }
            CompoundFinish::Branch {
                id,
                from,
                when,
                has_else,
                ptr,
                prev_ctx,
            } => {
                let else_pipe = if has_else {
                    pipe_out.pop().unwrap_or_default()
                } else {
                    Vec::new()
                };
                let then_pipe = pipe_out.pop().unwrap_or_default();
                (
                    Stage {
                        id,
                        from,
                        step: Step::Branch {
                            when,
                            then_pipe,
                            else_pipe,
                        },
                        at: Some(Place::Pointer(ptr)),
                    },
                    prev_ctx,
                )
            }
        };
        stage_out.push(stage);
        self.cur_step = prev_ctx.0;
        self.cur_step_id = prev_ctx.1;
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "iterative stage dispatch keeps nested pipe state explicit"
    )]
    fn enter_stage<'a>(
        &mut self,
        val: &'a DocValue,
        ptr: String,
        idx: usize,
        depth: usize,
        top_level: bool,
        work: &mut Vec<PipeWork<'a>>,
        stage_out: &mut Vec<Stage>,
    ) {
        if self.errors.len() >= MAX_ERRORS {
            return;
        }
        let prev_ctx = (self.cur_step, self.cur_step_id.clone());
        if top_level {
            self.cur_step = Some(idx);
            self.cur_step_id = val.get("id").and_then(DocValue::as_str).map(String::from);
        }
        let Some((kind, id, from, fields)) = self.parse_stage_header(val, &ptr) else {
            if top_level {
                self.cur_step = prev_ctx.0;
                self.cur_step_id = prev_ctx.1;
            }
            return;
        };
        let pushed_compound = match classify_step(kind) {
            StepGroup::Compound(ck) => self.enter_compound_step(
                ck,
                val,
                fields,
                &ptr,
                id,
                from,
                depth,
                prev_ctx.clone(),
                work,
            ),
            StepGroup::Shape(sk) => {
                if let Ok(step) = self.parse_leaf_shape(sk, val, fields, &ptr) {
                    stage_out.push(Stage {
                        id,
                        from,
                        step,
                        at: Some(Place::Pointer(ptr)),
                    });
                }
                false
            }
            StepGroup::ShapeB(sk) => {
                if let Ok(step) = self.parse_leaf_shape_b(sk, val, fields, &ptr) {
                    stage_out.push(Stage {
                        id,
                        from,
                        step,
                        at: Some(Place::Pointer(ptr)),
                    });
                }
                false
            }
            StepGroup::Agg(ak) => {
                if let Ok(step) = self.parse_leaf_agg_join(ak, val, fields, &ptr) {
                    stage_out.push(Stage {
                        id,
                        from,
                        step,
                        at: Some(Place::Pointer(ptr)),
                    });
                }
                false
            }
            StepGroup::AggB(ak) => {
                if let Ok(step) = self.parse_leaf_agg_b(ak, val, fields, &ptr) {
                    stage_out.push(Stage {
                        id,
                        from,
                        step,
                        at: Some(Place::Pointer(ptr)),
                    });
                }
                false
            }
            StepGroup::CallWrite(ck) => {
                if let Ok(step) = self.parse_leaf_call_write(ck, val, fields, &ptr) {
                    stage_out.push(Stage {
                        id,
                        from,
                        step,
                        at: Some(Place::Pointer(ptr)),
                    });
                }
                false
            }
        };
        if top_level && !pushed_compound {
            work.push(PipeWork::PopCtx(prev_ctx));
        }
    }

    fn parse_stage_header<'a>(&mut self, val: &'a DocValue, ptr: &str) -> Option<StageHeader<'a>> {
        let Some(fields) = val.as_object() else {
            self.push_err(ErrorKind::BadShape, ptr, "step must be an object");
            return None;
        };
        let op_ptr = join_pointer(ptr, "op");
        let Some(op_name) = val.get("op").and_then(DocValue::as_str) else {
            self.push_err(ErrorKind::UnknownStep, &op_ptr, "step is missing valid op");
            return None;
        };
        let Some(kind) = StepKind::from_op(op_name) else {
            self.push_err(ErrorKind::UnknownStep, &op_ptr, "unknown step op");
            return None;
        };
        let id = self.opt_str(val.get("id"), &join_pointer(ptr, "id")).ok()?;
        if let Some(ref name) = id
            && !is_valid_ident(name)
        {
            self.push_err(
                ErrorKind::BadShape,
                &join_pointer(ptr, "id"),
                "invalid stage id",
            );
            return None;
        }
        let from = self
            .opt_str(val.get("from"), &join_pointer(ptr, "from"))
            .ok()?;
        Some((kind, id, from, fields))
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "compound step pushes inner pipes onto the iterative work stack"
    )]
    fn enter_compound_step<'a>(
        &mut self,
        kind: CompoundKind,
        val: &'a DocValue,
        fields: &[(String, DocValue)],
        ptr: &str,
        id: Option<String>,
        from: Option<String>,
        depth: usize,
        prev_ctx: (Option<usize>, Option<String>),
        work: &mut Vec<PipeWork<'a>>,
    ) -> bool {
        match kind {
            CompoundKind::Intersect => {
                self.enter_set_sources(false, val, fields, ptr, id, from, depth, prev_ctx, work)
            }
            CompoundKind::Merge => {
                self.enter_set_sources(true, val, fields, ptr, id, from, depth, prev_ctx, work)
            }
            CompoundKind::Except => {
                self.enter_except_step(val, fields, ptr, id, from, depth, prev_ctx, work)
            }
            CompoundKind::Branch => {
                self.enter_branch_step(val, fields, ptr, id, from, depth, prev_ctx, work)
            }
        }
    }

    #[allow(clippy::too_many_arguments, reason = "iterative compound step helper")]
    fn enter_set_sources<'a>(
        &mut self,
        is_merge: bool,
        val: &'a DocValue,
        fields: &[(String, DocValue)],
        ptr: &str,
        id: Option<String>,
        from: Option<String>,
        depth: usize,
        prev_ctx: (Option<usize>, Option<String>),
        work: &mut Vec<PipeWork<'a>>,
    ) -> bool {
        let allowed: &[&str] = if is_merge {
            &["op", "id", "from", "sources"]
        } else {
            &["op", "id", "from", "sources", "by"]
        };
        self.check_unknown_keys(fields, allowed, ptr);
        let sp = join_pointer(ptr, "sources");
        let Some(sources) = val.get("sources").and_then(DocValue::as_list) else {
            self.push_err(ErrorKind::BadShape, &sp, "step requires sources list");
            return false;
        };
        let min_len = if is_merge { 1 } else { 2 };
        if sources.len() < min_len {
            self.push_err(ErrorKind::BadShape, &sp, "insufficient sources");
            return false;
        }
        let by = if is_merge {
            Vec::new()
        } else if let Ok(b) = self.opt_str_list(val.get("by"), &join_pointer(ptr, "by")) {
            b
        } else {
            return false;
        };
        let Some(inner) = self.collect_source_pipes(sources, &sp, is_merge) else {
            return false;
        };
        let count = inner.len();
        work.push(PipeWork::Finish(if is_merge {
            CompoundFinish::Merge {
                id,
                from,
                count,
                ptr: ptr.to_string(),
                prev_ctx,
            }
        } else {
            CompoundFinish::Intersect {
                id,
                from,
                by,
                count,
                ptr: ptr.to_string(),
                prev_ctx,
            }
        }));
        for (p, pp) in inner.into_iter().rev() {
            work.push(PipeWork::EnterPipe {
                val: p,
                ptr: pp,
                depth: depth + 1,
                top_level: false,
            });
        }
        true
    }

    #[allow(clippy::too_many_arguments, reason = "iterative compound step helper")]
    fn enter_except_step<'a>(
        &mut self,
        val: &'a DocValue,
        fields: &[(String, DocValue)],
        ptr: &str,
        id: Option<String>,
        from: Option<String>,
        depth: usize,
        prev_ctx: (Option<usize>, Option<String>),
        work: &mut Vec<PipeWork<'a>>,
    ) -> bool {
        self.check_unknown_keys(fields, &["op", "id", "from", "left", "right", "by"], ptr);
        let Some((left_pipe, lp)) =
            self.extract_pipe_side(val.get("left"), &join_pointer(ptr, "left"))
        else {
            return false;
        };
        let Some((right_pipe, rp)) =
            self.extract_pipe_side(val.get("right"), &join_pointer(ptr, "right"))
        else {
            return false;
        };
        let Ok(by) = self.opt_str_list(val.get("by"), &join_pointer(ptr, "by")) else {
            return false;
        };
        work.push(PipeWork::Finish(CompoundFinish::Except {
            id,
            from,
            by,
            ptr: ptr.to_string(),
            prev_ctx,
        }));
        work.push(PipeWork::EnterPipe {
            val: right_pipe,
            ptr: rp,
            depth: depth + 1,
            top_level: false,
        });
        work.push(PipeWork::EnterPipe {
            val: left_pipe,
            ptr: lp,
            depth: depth + 1,
            top_level: false,
        });
        true
    }

    #[allow(clippy::too_many_arguments, reason = "iterative compound step helper")]
    fn enter_branch_step<'a>(
        &mut self,
        val: &'a DocValue,
        fields: &[(String, DocValue)],
        ptr: &str,
        id: Option<String>,
        from: Option<String>,
        depth: usize,
        prev_ctx: (Option<usize>, Option<String>),
        work: &mut Vec<PipeWork<'a>>,
    ) -> bool {
        self.check_unknown_keys(fields, &["op", "id", "from", "when", "then", "else"], ptr);
        let Ok(when) = self.parse_expr(
            val.get("when").unwrap_or(&DocValue::Null),
            &join_pointer(ptr, "when"),
        ) else {
            return false;
        };
        let tp = join_pointer(ptr, "then");
        let Some(then_val) = val.get("then") else {
            self.push_err(ErrorKind::BadShape, &tp, "branch requires then pipe");
            return false;
        };
        if then_val.as_list().is_none_or(<[DocValue]>::is_empty) {
            self.push_err(ErrorKind::BadShape, &tp, "branch then pipe cannot be empty");
            return false;
        }
        let else_val = val.get("else").filter(|v| !matches!(v, DocValue::Null));
        work.push(PipeWork::Finish(CompoundFinish::Branch {
            id,
            from,
            when,
            has_else: else_val.is_some(),
            ptr: ptr.to_string(),
            prev_ctx,
        }));
        if let Some(ev) = else_val {
            work.push(PipeWork::EnterPipe {
                val: ev,
                ptr: join_pointer(ptr, "else"),
                depth: depth + 1,
                top_level: false,
            });
        }
        work.push(PipeWork::EnterPipe {
            val: then_val,
            ptr: tp,
            depth: depth + 1,
            top_level: false,
        });
        true
    }

    fn collect_source_pipes<'a>(
        &mut self,
        sources: &'a [DocValue],
        sp: &str,
        non_empty: bool,
    ) -> Option<Vec<(&'a DocValue, String)>> {
        let mut inner = Vec::with_capacity(sources.len());
        for (si, src) in sources.iter().enumerate() {
            let (p, pp) = self.extract_pipe_side(Some(src), &join_index_pointer(sp, si))?;
            if non_empty && p.as_list().is_none_or(<[DocValue]>::is_empty) {
                self.push_err(
                    ErrorKind::BadShape,
                    &pp,
                    "merge source pipe cannot be empty",
                );
                return None;
            }
            inner.push((p, pp));
        }
        Some(inner)
    }

    fn extract_pipe_side<'a>(
        &mut self,
        src: Option<&'a DocValue>,
        ptr: &str,
    ) -> Option<(&'a DocValue, String)> {
        let Some(sf) = src.and_then(DocValue::as_object) else {
            self.push_err(ErrorKind::BadShape, ptr, "expected pipe wrapper object");
            return None;
        };
        self.check_unknown_keys(sf, &["pipe"], ptr);
        let pp = join_pointer(ptr, "pipe");
        let Some(p) = src.and_then(|v| v.get("pipe")) else {
            self.push_err(ErrorKind::BadShape, &pp, "missing pipe field");
            return None;
        };
        Some((p, pp))
    }

    fn parse_leaf_shape(
        &mut self,
        kind: ShapeKind,
        val: &DocValue,
        fields: &[(String, DocValue)],
        ptr: &str,
    ) -> Result<Step, ()> {
        match kind {
            ShapeKind::Filter => {
                self.check_unknown_keys(fields, &["op", "id", "from", "where"], ptr);
                let wp = join_pointer(ptr, "where");
                let Some(w) = val.get("where") else {
                    self.push_err(ErrorKind::BadShape, &wp, "filter requires where condition");
                    return Err(());
                };
                self.parse_condition(w, &wp)
                    .map(|filter| Step::Filter { filter })
            }
            ShapeKind::Project => self.parse_project_step(val, fields, ptr),
            ShapeKind::Rename => (|| {
                self.check_unknown_keys(fields, &["op", "id", "from", "map"], ptr);
                let mp = join_pointer(ptr, "map");
                let Some(mf) = val.get("map").and_then(DocValue::as_object) else {
                    self.push_err(ErrorKind::BadShape, &mp, "rename requires map object");
                    return Err(());
                };
                if mf.is_empty() {
                    self.push_err(ErrorKind::BadShape, &mp, "rename map cannot be empty");
                    return Err(());
                }
                let mut map = Vec::with_capacity(mf.len());
                for (old, new_v) in mf {
                    map.push((
                        old.clone(),
                        self.req_str(Some(new_v), &join_pointer(&mp, old))?,
                    ));
                }
                Ok(Step::Rename { map })
            })(),
            ShapeKind::Drop => (|| {
                self.check_unknown_keys(fields, &["op", "id", "from", "columns"], ptr);
                Ok(Step::Drop {
                    columns: self.req_non_empty_str_list(
                        val.get("columns"),
                        &join_pointer(ptr, "columns"),
                    )?,
                })
            })(),
            ShapeKind::Compute => self.parse_compute_step(val, fields, ptr),
            ShapeKind::Sheet => self.parse_sheet_step(val, fields, ptr),
            ShapeKind::Transform => self.parse_transform_step(val, fields, ptr),
            ShapeKind::Cast => self.parse_cast_step(val, fields, ptr),
            ShapeKind::DropNulls => (|| {
                self.check_unknown_keys(fields, &["op", "id", "from", "columns", "any"], ptr);
                Ok(Step::DropNulls {
                    columns: self
                        .opt_str_list(val.get("columns"), &join_pointer(ptr, "columns"))?,
                    any: self
                        .opt_bool(val.get("any"), &join_pointer(ptr, "any"))?
                        .unwrap_or(true),
                })
            })(),
            ShapeKind::FillNulls => self.parse_fill_nulls_step(val, fields, ptr),
        }
    }

    fn parse_leaf_shape_b(
        &mut self,
        kind: ShapeBKind,
        val: &DocValue,
        fields: &[(String, DocValue)],
        ptr: &str,
    ) -> Result<Step, ()> {
        match kind {
            ShapeBKind::Flatten => (|| {
                self.check_unknown_keys(
                    fields,
                    &[
                        "op",
                        "id",
                        "from",
                        "field",
                        "as",
                        "indexAs",
                        "preserveEmpty",
                    ],
                    ptr,
                );
                Ok(Step::Flatten {
                    field: self.req_str(val.get("field"), &join_pointer(ptr, "field"))?,
                    alias: self.opt_str(val.get("as"), &join_pointer(ptr, "as"))?,
                    index_as: self.opt_str(val.get("indexAs"), &join_pointer(ptr, "indexAs"))?,
                    preserve_empty: self
                        .opt_bool(
                            val.get("preserveEmpty"),
                            &join_pointer(ptr, "preserveEmpty"),
                        )?
                        .unwrap_or(false),
                })
            })(),
            ShapeBKind::UnnestObject => (|| {
                self.check_unknown_keys(
                    fields,
                    &["op", "id", "from", "field", "prefix", "drop"],
                    ptr,
                );
                Ok(Step::UnnestObject {
                    field: self.req_str(val.get("field"), &join_pointer(ptr, "field"))?,
                    prefix: self.opt_str(val.get("prefix"), &join_pointer(ptr, "prefix"))?,
                    drop: self
                        .opt_bool(val.get("drop"), &join_pointer(ptr, "drop"))?
                        .unwrap_or(false),
                })
            })(),
            ShapeBKind::Nest => (|| {
                self.check_unknown_keys(
                    fields,
                    &["op", "id", "from", "by", "into", "include"],
                    ptr,
                );
                Ok(Step::Nest {
                    by: self.req_non_empty_str_list(val.get("by"), &join_pointer(ptr, "by"))?,
                    into: self.req_str(val.get("into"), &join_pointer(ptr, "into"))?,
                    include: self
                        .opt_str_list(val.get("include"), &join_pointer(ptr, "include"))?,
                })
            })(),
            ShapeBKind::Pivot => self.parse_pivot_step(val, fields, ptr),
            ShapeBKind::Unpivot => (|| {
                self.check_unknown_keys(
                    fields,
                    &[
                        "op",
                        "id",
                        "from",
                        "idCols",
                        "valueCols",
                        "nameAs",
                        "valueAs",
                    ],
                    ptr,
                );
                Ok(Step::Unpivot {
                    id_cols: self.opt_str_list(val.get("idCols"), &join_pointer(ptr, "idCols"))?,
                    value_cols: self
                        .opt_str_list(val.get("valueCols"), &join_pointer(ptr, "valueCols"))?,
                    name_as: self.req_str(val.get("nameAs"), &join_pointer(ptr, "nameAs"))?,
                    value_as: self.req_str(val.get("valueAs"), &join_pointer(ptr, "valueAs"))?,
                })
            })(),
            ShapeBKind::Distinct => (|| {
                self.check_unknown_keys(fields, &["op", "id", "from", "by"], ptr);
                Ok(Step::Distinct {
                    by: self.opt_str_list(val.get("by"), &join_pointer(ptr, "by"))?,
                })
            })(),
            ShapeBKind::Dedupe => self.parse_dedupe_step(val, fields, ptr),
            ShapeBKind::Sample => self.parse_sample_step(val, fields, ptr),
        }
    }

    fn parse_leaf_agg_join(
        &mut self,
        kind: AggKind,
        val: &DocValue,
        fields: &[(String, DocValue)],
        ptr: &str,
    ) -> Result<Step, ()> {
        match kind {
            AggKind::Assert => self.parse_assert_step(val, fields, ptr),
            AggKind::TimeBucket => (|| {
                self.check_unknown_keys(
                    fields,
                    &[
                        "op", "id", "from", "field", "interval", "as", "tz", "origin",
                    ],
                    ptr,
                );
                let field = self.req_str(val.get("field"), &join_pointer(ptr, "field"))?;
                let ip = join_pointer(ptr, "interval");
                let Some(iv) = val.get("interval") else {
                    self.push_err(ErrorKind::BadShape, &ip, "missing interval");
                    return Err(());
                };
                Ok(Step::TimeBucket {
                    field,
                    interval: self.parse_param_or_str(iv, &ip)?,
                    target: self.req_str(val.get("as"), &join_pointer(ptr, "as"))?,
                    tz: self.opt_param_or_str(val.get("tz"), &join_pointer(ptr, "tz"))?,
                    origin: self
                        .opt_param_or_str(val.get("origin"), &join_pointer(ptr, "origin"))?,
                })
            })(),
            AggKind::Gapfill => self.parse_gapfill_step(val, fields, ptr),
            AggKind::Sort => (|| {
                self.check_unknown_keys(fields, &["op", "id", "from", "by"], ptr);
                let bp = join_pointer(ptr, "by");
                let Some(b) = val.get("by") else {
                    self.push_err(ErrorKind::BadShape, &bp, "sort requires by list");
                    return Err(());
                };
                let by = self.parse_order_list(b, &bp)?;
                if by.is_empty() {
                    self.push_err(ErrorKind::BadShape, &bp, "sort by cannot be empty");
                    return Err(());
                }
                Ok(Step::Sort { by })
            })(),
            AggKind::Limit | AggKind::Skip => (|| {
                self.check_unknown_keys(fields, &["op", "id", "from", "n"], ptr);
                let np = join_pointer(ptr, "n");
                let Some(nv) = val.get("n") else {
                    self.push_err(ErrorKind::BadShape, &np, "step requires n");
                    return Err(());
                };
                let n = self.parse_param_or_i64(nv, &np)?;
                Ok(if matches!(kind, AggKind::Limit) {
                    Step::Limit { n }
                } else {
                    Step::Skip { n }
                })
            })(),
        }
    }

    fn parse_leaf_agg_b(
        &mut self,
        kind: AggBKind,
        val: &DocValue,
        fields: &[(String, DocValue)],
        ptr: &str,
    ) -> Result<Step, ()> {
        match kind {
            AggBKind::TopPerGroup => (|| {
                self.check_unknown_keys(
                    fields,
                    &["op", "id", "from", "n", "by", "partitionBy"],
                    ptr,
                );
                let np = join_pointer(ptr, "n");
                let Some(nv) = val.get("n") else {
                    self.push_err(ErrorKind::BadShape, &np, "topPerGroup requires n");
                    return Err(());
                };
                let n = self.parse_param_or_i64(nv, &np)?;
                let bp = join_pointer(ptr, "by");
                let Some(bv) = val.get("by") else {
                    self.push_err(ErrorKind::BadShape, &bp, "topPerGroup requires by list");
                    return Err(());
                };
                let by = self.parse_order_list(bv, &bp)?;
                if by.is_empty() {
                    self.push_err(ErrorKind::BadShape, &bp, "topPerGroup by cannot be empty");
                    return Err(());
                }
                Ok(Step::TopPerGroup {
                    n,
                    by,
                    partition_by: self
                        .opt_str_list(val.get("partitionBy"), &join_pointer(ptr, "partitionBy"))?,
                })
            })(),
            AggBKind::GroupBy => (|| {
                self.check_unknown_keys(fields, &["op", "id", "from", "keys"], ptr);
                Ok(Step::GroupBy {
                    keys: self
                        .req_non_empty_str_list(val.get("keys"), &join_pointer(ptr, "keys"))?,
                })
            })(),
            AggBKind::Aggregate => (|| {
                self.check_unknown_keys(fields, &["op", "id", "from", "keys", "aggs"], ptr);
                let keys = self.opt_str_list(val.get("keys"), &join_pointer(ptr, "keys"))?;
                let ap = join_pointer(ptr, "aggs");
                let Some(av) = val.get("aggs") else {
                    self.push_err(ErrorKind::BadShape, &ap, "aggregate requires aggs");
                    return Err(());
                };
                Ok(Step::Aggregate {
                    keys,
                    aggs: self.parse_agg_list(av, &ap)?,
                })
            })(),
            AggBKind::Histogram => (|| {
                self.check_unknown_keys(
                    fields,
                    &[
                        "op", "id", "from", "field", "bins", "min", "max", "asCount", "asStart",
                        "asEnd",
                    ],
                    ptr,
                );
                let field = self.req_str(val.get("field"), &join_pointer(ptr, "field"))?;
                let bp = join_pointer(ptr, "bins");
                let Some(bv) = val.get("bins") else {
                    self.push_err(ErrorKind::BadShape, &bp, "histogram requires bins");
                    return Err(());
                };
                Ok(Step::Histogram {
                    field,
                    bins: self.parse_param_or_i64(bv, &bp)?,
                    min: self.opt_param_or_f64(val.get("min"), &join_pointer(ptr, "min"))?,
                    max: self.opt_param_or_f64(val.get("max"), &join_pointer(ptr, "max"))?,
                    as_count: self.opt_str(val.get("asCount"), &join_pointer(ptr, "asCount"))?,
                    as_start: self.opt_str(val.get("asStart"), &join_pointer(ptr, "asStart"))?,
                    as_end: self.opt_str(val.get("asEnd"), &join_pointer(ptr, "asEnd"))?,
                })
            })(),
            AggBKind::Window => self.parse_window_step(val, fields, ptr),
            AggBKind::Lookup => self.parse_lookup_step(val, fields, ptr),
            AggBKind::Join => self.parse_join_step(val, fields, ptr),
            AggBKind::AsofJoin => self.parse_asof_join_step(val, fields, ptr),
            AggBKind::CrossJoin => (|| {
                self.check_unknown_keys(
                    fields,
                    &[
                        "op", "id", "from", "dataset", "as", "select", "where", "limit",
                    ],
                    ptr,
                );
                Ok(Step::CrossJoin {
                    dataset: self.req_str(val.get("dataset"), &join_pointer(ptr, "dataset"))?,
                    side: self.parse_join_side(val, ptr)?,
                })
            })(),
        }
    }

    fn parse_leaf_call_write(
        &mut self,
        kind: CallWriteKind,
        val: &DocValue,
        fields: &[(String, DocValue)],
        ptr: &str,
    ) -> Result<Step, ()> {
        match kind {
            CallWriteKind::Tap => {
                self.check_unknown_keys(fields, &["op", "id", "from", "label"], ptr);
                Ok(Step::Tap {
                    label: self.opt_str(val.get("label"), &join_pointer(ptr, "label"))?,
                })
            }
            CallWriteKind::CallFunction => self.parse_call_function_step(val, fields, ptr),
            CallWriteKind::CallApp => {
                self.check_unknown_keys(
                    fields,
                    &[
                        "op",
                        "id",
                        "from",
                        "appId",
                        "method",
                        "payload",
                        "capability",
                        "batch",
                        "dataset",
                    ],
                    ptr,
                );
                let app_id = self.req_str(val.get("appId"), &join_pointer(ptr, "appId"))?;
                let method = self.opt_str(val.get("method"), &join_pointer(ptr, "method"))?;
                let payload = match val.get("payload") {
                    None | Some(DocValue::Null) => None,
                    Some(v) => Some(self.parse_literal_map(v, &join_pointer(ptr, "payload"))?),
                };
                Ok(Step::CallApp {
                    app_id,
                    method,
                    payload,
                    capability: self
                        .opt_str(val.get("capability"), &join_pointer(ptr, "capability"))?,
                    batch: self
                        .opt_bool(val.get("batch"), &join_pointer(ptr, "batch"))?
                        .unwrap_or(true),
                    dataset: self.opt_str(val.get("dataset"), &join_pointer(ptr, "dataset"))?,
                })
            }
            CallWriteKind::Algo => {
                self.check_unknown_keys(fields, &["op", "id", "from", "name", "params"], ptr);
                let name = self.req_str(val.get("name"), &join_pointer(ptr, "name"))?;
                let params = match val.get("params") {
                    None | Some(DocValue::Null) => None,
                    Some(v) => Some(self.parse_literal_map(v, &join_pointer(ptr, "params"))?),
                };
                Ok(Step::Algo { name, params })
            }
            CallWriteKind::AsOf => {
                self.check_unknown_keys(fields, &["op", "id", "from", "at"], ptr);
                let ap = join_pointer(ptr, "at");
                let Some(av) = val.get("at") else {
                    self.push_err(ErrorKind::BadShape, &ap, "asOf requires at");
                    return Err(());
                };
                Ok(Step::AsOf {
                    at: self.parse_param_or_str(av, &ap)?,
                })
            }
            CallWriteKind::Match => {
                self.check_unknown_keys(fields, &["op", "id", "from", "columns", "for", "as"], ptr);
                let columns =
                    self.req_non_empty_str_list(val.get("columns"), &join_pointer(ptr, "columns"))?;
                let fp = join_pointer(ptr, "for");
                let Some(fv) = val.get("for") else {
                    self.push_err(ErrorKind::BadShape, &fp, "match requires for query");
                    return Err(());
                };
                Ok(Step::Match {
                    columns,
                    query: self.parse_param_or_str(fv, &fp)?,
                    alias: self.opt_str(val.get("as"), &join_pointer(ptr, "as"))?,
                })
            }
            CallWriteKind::Near => self.parse_near_step(val, fields, ptr),
            CallWriteKind::Walk => self.parse_walk_step(val, fields, ptr),
            CallWriteKind::With => self.parse_with_step(val, fields, ptr),
            CallWriteKind::Set => self.parse_set_step(val, fields, ptr),
            CallWriteKind::Rows => self.parse_rows_step(val, fields, ptr),
            CallWriteKind::Returning => {
                self.check_unknown_keys(fields, &["op", "id", "from", "columns"], ptr);
                Ok(Step::Returning {
                    columns: self.req_non_empty_str_list(
                        val.get("columns"),
                        &join_pointer(ptr, "columns"),
                    )?,
                })
            }
        }
    }

    fn parse_with_step(
        &mut self,
        val: &DocValue,
        fields: &[(String, DocValue)],
        ptr: &str,
    ) -> Result<Step, ()> {
        self.check_unknown_keys(
            fields,
            &[
                "op", "id", "from", "link", "as", "select", "where", "orderBy", "limit",
            ],
            ptr,
        );
        Ok(Step::With {
            link: self.req_str(val.get("link"), &join_pointer(ptr, "link"))?,
            alias: self.opt_str(val.get("as"), &join_pointer(ptr, "as"))?,
            select: self.opt_str_list(val.get("select"), &join_pointer(ptr, "select"))?,
            filter: match val.get("where") {
                None | Some(DocValue::Null) => None,
                Some(w) => Some(self.parse_condition(w, &join_pointer(ptr, "where"))?),
            },
            order_by: match val.get("orderBy") {
                None | Some(DocValue::Null) => Vec::new(),
                Some(o) => self.parse_order_list(o, &join_pointer(ptr, "orderBy"))?,
            },
            limit: self.opt_param_or_i64(val.get("limit"), &join_pointer(ptr, "limit"))?,
        })
    }

    pub(crate) fn parse_select_items(
        &mut self,
        sel: &DocValue,
        sp: &str,
        star_obj_to_all: bool,
    ) -> Result<Vec<SelectItem>, ()> {
        let Some(items) = sel.as_list() else {
            self.push_err(ErrorKind::BadShape, sp, "select must be a list");
            return Err(());
        };
        let mut out = Vec::with_capacity(items.len());
        for (i, item) in items.iter().enumerate() {
            let ip = join_index_pointer(sp, i);
            if let DocValue::Text(s) = item {
                if s == "*" {
                    out.push(SelectItem::All { alias: None });
                } else {
                    out.push(SelectItem::Field {
                        field: s.clone(),
                        alias: None,
                    });
                }
                continue;
            }
            let Some(sf) = item.as_object() else {
                self.push_err(ErrorKind::BadShape, &ip, "invalid select item");
                return Err(());
            };
            self.check_unknown_keys(sf, &["field", "expr", "as"], &ip);
            let hf = item.get("field").is_some();
            let he = item.get("expr").is_some();
            if hf == he {
                self.push_err(ErrorKind::BadShape, &ip, "select item needs field or expr");
                return Err(());
            }
            if hf {
                let field = self.req_str(item.get("field"), &join_pointer(&ip, "field"))?;
                let alias = self.opt_str(item.get("as"), &join_pointer(&ip, "as"))?;
                if star_obj_to_all && field == "*" {
                    out.push(SelectItem::All { alias });
                } else {
                    out.push(SelectItem::Field { field, alias });
                }
            } else {
                let expr = self.parse_expr(
                    item.get("expr").unwrap_or(&DocValue::Null),
                    &join_pointer(&ip, "expr"),
                )?;
                let alias = self.req_str(item.get("as"), &join_pointer(&ip, "as"))?;
                out.push(SelectItem::Expr { expr, alias });
            }
        }
        Ok(out)
    }

    fn parse_project_step(
        &mut self,
        val: &DocValue,
        fields: &[(String, DocValue)],
        ptr: &str,
    ) -> Result<Step, ()> {
        self.check_unknown_keys(fields, &["op", "id", "from", "select", "drop"], ptr);
        let has_select = val.get("select").is_some();
        let has_drop = val.get("drop").is_some();
        if has_select && has_drop {
            self.push_err(
                ErrorKind::BadShape,
                ptr,
                "project cannot have both select and drop",
            );
            return Err(());
        }
        if has_drop {
            let cols = self.parse_str_list(
                val.get("drop").unwrap_or(&DocValue::Null),
                &join_pointer(ptr, "drop"),
            )?;
            return Ok(Step::Project {
                spec: ProjectSpec::Drop(cols),
            });
        }
        let Some(sel) = val.get("select") else {
            return Ok(Step::Project {
                spec: ProjectSpec::Select(vec![SelectItem::All { alias: None }]),
            });
        };
        Ok(Step::Project {
            spec: ProjectSpec::Select(self.parse_select_items(
                sel,
                &join_pointer(ptr, "select"),
                true,
            )?),
        })
    }

    fn parse_compute_step(
        &mut self,
        val: &DocValue,
        fields: &[(String, DocValue)],
        ptr: &str,
    ) -> Result<Step, ()> {
        self.check_unknown_keys(
            fields,
            &["op", "id", "from", "as", "kind", "expr", "formula"],
            ptr,
        );
        let target = self.req_str(val.get("as"), &join_pointer(ptr, "as"))?;
        let has_expr = val.get("expr").is_some();
        let has_formula = val.get("formula").is_some();
        if has_expr && has_formula {
            self.push_err(
                ErrorKind::BadShape,
                ptr,
                "compute cannot have both expr and formula",
            );
            return Err(());
        }
        let kind_ptr = join_pointer(ptr, "kind");
        let source = match self.opt_str(val.get("kind"), &kind_ptr)?.as_deref() {
            None | Some("expr") => {
                if !has_expr {
                    self.push_err(
                        ErrorKind::BadShape,
                        &join_pointer(ptr, "expr"),
                        "compute requires expr",
                    );
                    return Err(());
                }
                ComputeSource::Expr(self.parse_expr(
                    val.get("expr").unwrap_or(&DocValue::Null),
                    &join_pointer(ptr, "expr"),
                )?)
            }
            Some("formula") => {
                if !has_formula {
                    self.push_err(
                        ErrorKind::BadShape,
                        &join_pointer(ptr, "formula"),
                        "compute formula requires formula field",
                    );
                    return Err(());
                }
                ComputeSource::Formula(self.parse_expr(
                    val.get("formula").unwrap_or(&DocValue::Null),
                    &join_pointer(ptr, "formula"),
                )?)
            }
            Some(_) => {
                self.push_err(ErrorKind::UnknownWord, &kind_ptr, "unknown compute kind");
                return Err(());
            }
        };
        Ok(Step::Compute { target, source })
    }

    fn parse_sheet_step(
        &mut self,
        val: &DocValue,
        fields: &[(String, DocValue)],
        ptr: &str,
    ) -> Result<Step, ()> {
        self.check_unknown_keys(
            fields,
            &[
                "op",
                "id",
                "from",
                "formulas",
                "onError",
                "columnBudgetBytes",
            ],
            ptr,
        );
        let fp = join_pointer(ptr, "formulas");
        let Some(items) = val.get("formulas").and_then(DocValue::as_list) else {
            self.push_err(ErrorKind::BadShape, &fp, "sheet requires formulas list");
            return Err(());
        };
        if items.is_empty() {
            self.push_err(ErrorKind::BadShape, &fp, "sheet formulas cannot be empty");
            return Err(());
        }
        let mut formulas = Vec::with_capacity(items.len());
        for (i, item) in items.iter().enumerate() {
            let ip = join_index_pointer(&fp, i);
            let Some(ff) = item.as_object() else {
                self.push_err(ErrorKind::BadShape, &ip, "formula entry must be an object");
                return Err(());
            };
            self.check_unknown_keys(ff, &["as", "expr", "reduce"], &ip);
            let target = self.req_str(item.get("as"), &join_pointer(&ip, "as"))?;
            let he = item.get("expr").is_some();
            let hr = item.get("reduce").is_some();
            if he == hr {
                self.push_err(
                    ErrorKind::BadShape,
                    &ip,
                    "sheet formula needs exactly one of expr or reduce",
                );
                return Err(());
            }
            let (reduce, expr) = if he {
                (
                    false,
                    self.parse_expr(
                        item.get("expr").unwrap_or(&DocValue::Null),
                        &join_pointer(&ip, "expr"),
                    )?,
                )
            } else {
                (
                    true,
                    self.parse_expr(
                        item.get("reduce").unwrap_or(&DocValue::Null),
                        &join_pointer(&ip, "reduce"),
                    )?,
                )
            };
            formulas.push(SheetFormula {
                target,
                reduce,
                expr,
            });
        }
        let ep = join_pointer(ptr, "onError");
        let on_error = match self.opt_str(val.get("onError"), &ep)?.as_deref() {
            None | Some("fail") => SheetErrorMode::Fail,
            Some("null") => SheetErrorMode::Null,
            Some(_) => {
                self.push_err(ErrorKind::UnknownWord, &ep, "unknown sheet onError mode");
                return Err(());
            }
        };
        let column_budget_bytes = self.opt_param_or_i64(
            val.get("columnBudgetBytes"),
            &join_pointer(ptr, "columnBudgetBytes"),
        )?;
        Ok(Step::Sheet {
            formulas,
            on_error,
            column_budget_bytes,
        })
    }

    fn parse_transform_step(
        &mut self,
        val: &DocValue,
        fields: &[(String, DocValue)],
        ptr: &str,
    ) -> Result<Step, ()> {
        self.check_unknown_keys(
            fields,
            &["op", "id", "from", "compute", "drop", "replace"],
            ptr,
        );
        let cp = join_pointer(ptr, "compute");
        let Some(items_raw) = val.get("compute").and_then(DocValue::as_list) else {
            self.push_err(ErrorKind::BadShape, &cp, "transform requires compute list");
            return Err(());
        };
        if items_raw.is_empty() {
            self.push_err(
                ErrorKind::BadShape,
                &cp,
                "transform compute cannot be empty",
            );
            return Err(());
        }
        let mut items = Vec::with_capacity(items_raw.len());
        for (i, item) in items_raw.iter().enumerate() {
            let ip = join_index_pointer(&cp, i);
            let Some(tf) = item.as_object() else {
                self.push_err(
                    ErrorKind::BadShape,
                    &ip,
                    "transform entry must be an object",
                );
                return Err(());
            };
            self.check_unknown_keys(tf, &["as", "expr", "from"], &ip);
            let target = self.req_str(item.get("as"), &join_pointer(&ip, "as"))?;
            let he = item.get("expr").is_some();
            let hf = item.get("from").is_some();
            if he == hf {
                self.push_err(
                    ErrorKind::BadShape,
                    &ip,
                    "transform entry needs exactly one of expr or from",
                );
                return Err(());
            }
            if he {
                items.push(TransformItem::Expr {
                    target,
                    expr: self.parse_expr(
                        item.get("expr").unwrap_or(&DocValue::Null),
                        &join_pointer(&ip, "expr"),
                    )?,
                });
            } else {
                items.push(TransformItem::Copy {
                    target,
                    from: self.req_str(item.get("from"), &join_pointer(&ip, "from"))?,
                });
            }
        }
        let drop = self.opt_str_list(val.get("drop"), &join_pointer(ptr, "drop"))?;
        let replace = self
            .opt_bool(val.get("replace"), &join_pointer(ptr, "replace"))?
            .unwrap_or(false);
        Ok(Step::Transform {
            items,
            drop,
            replace,
        })
    }

    fn parse_cast_step(
        &mut self,
        val: &DocValue,
        fields: &[(String, DocValue)],
        ptr: &str,
    ) -> Result<Step, ()> {
        self.check_unknown_keys(fields, &["op", "id", "from", "casts"], ptr);
        let cp = join_pointer(ptr, "casts");
        let Some(items) = val.get("casts").and_then(DocValue::as_list) else {
            self.push_err(ErrorKind::BadShape, &cp, "cast requires casts list");
            return Err(());
        };
        let mut casts = Vec::with_capacity(items.len());
        for (i, item) in items.iter().enumerate() {
            let ip = join_index_pointer(&cp, i);
            let Some(cf) = item.as_object() else {
                self.push_err(ErrorKind::BadShape, &ip, "cast entry must be an object");
                return Err(());
            };
            self.check_unknown_keys(cf, &["field", "to", "onError"], &ip);
            let field = self.req_str(item.get("field"), &join_pointer(&ip, "field"))?;
            let tp = join_pointer(&ip, "to");
            let to = match self.req_str(item.get("to"), &tp)?.as_str() {
                "int" => CastType::Int,
                "float" => CastType::Float,
                "bool" => CastType::Bool,
                "string" => CastType::String,
                "timestamp" => CastType::Timestamp,
                _ => {
                    self.push_err(ErrorKind::UnknownWord, &tp, "unknown cast target type");
                    return Err(());
                }
            };
            let ep = join_pointer(&ip, "onError");
            let on_error = match self.opt_str(item.get("onError"), &ep)?.as_deref() {
                None => None,
                Some("null") => Some(CastErrorMode::Null),
                Some("skip") => Some(CastErrorMode::Skip),
                Some("fail") => Some(CastErrorMode::Fail),
                Some(_) => {
                    self.push_err(ErrorKind::UnknownWord, &ep, "unknown cast onError mode");
                    return Err(());
                }
            };
            casts.push(CastSpec {
                field,
                to,
                on_error,
            });
        }
        Ok(Step::Cast { casts })
    }

    fn parse_fill_nulls_step(
        &mut self,
        val: &DocValue,
        fields: &[(String, DocValue)],
        ptr: &str,
    ) -> Result<Step, ()> {
        self.check_unknown_keys(
            fields,
            &[
                "op",
                "id",
                "from",
                "columns",
                "method",
                "value",
                "partitionBy",
                "orderBy",
            ],
            ptr,
        );
        let columns = self.opt_str_list(val.get("columns"), &join_pointer(ptr, "columns"))?;
        let mp = join_pointer(ptr, "method");
        let method = match self.opt_str(val.get("method"), &mp)?.as_deref() {
            None | Some("value") => FillMethod::Value,
            Some("zero") => FillMethod::Zero,
            Some("mean") => FillMethod::Mean,
            Some("lastValue") => FillMethod::LastValue,
            Some("nextValue") => FillMethod::NextValue,
            Some(_) => {
                self.push_err(ErrorKind::UnknownWord, &mp, "unknown fillNulls method");
                return Err(());
            }
        };
        let value = match val.get("value") {
            None => None,
            Some(v) => Some(self.parse_operand(v, &join_pointer(ptr, "value"))?),
        };
        let partition_by =
            self.opt_str_list(val.get("partitionBy"), &join_pointer(ptr, "partitionBy"))?;
        let order_by = match val.get("orderBy") {
            None | Some(DocValue::Null) => Vec::new(),
            Some(o) => self.parse_order_list(o, &join_pointer(ptr, "orderBy"))?,
        };
        Ok(Step::FillNulls {
            columns,
            method,
            value,
            partition_by,
            order_by,
        })
    }

    fn parse_pivot_step(
        &mut self,
        val: &DocValue,
        fields: &[(String, DocValue)],
        ptr: &str,
    ) -> Result<Step, ()> {
        self.check_unknown_keys(
            fields,
            &[
                "op",
                "id",
                "from",
                "rowKeys",
                "columnKey",
                "valueField",
                "aggregate",
                "fillValue",
                "prefix",
            ],
            ptr,
        );
        let row_keys = self.opt_str_list(val.get("rowKeys"), &join_pointer(ptr, "rowKeys"))?;
        let column_key = self.req_str(val.get("columnKey"), &join_pointer(ptr, "columnKey"))?;
        let value_field = self.req_str(val.get("valueField"), &join_pointer(ptr, "valueField"))?;
        let ap = join_pointer(ptr, "aggregate");
        let aggregate = match self.opt_str(val.get("aggregate"), &ap)?.as_deref() {
            None | Some("first") => PivotFn::First,
            Some("last") => PivotFn::Last,
            Some("sum") => PivotFn::Sum,
            Some("avg") => PivotFn::Avg,
            Some("count") => PivotFn::Count,
            Some("min") => PivotFn::Min,
            Some("max") => PivotFn::Max,
            Some(_) => {
                self.push_err(ErrorKind::UnknownWord, &ap, "unknown pivot aggregate");
                return Err(());
            }
        };
        let fill_value = match val.get("fillValue") {
            None => None,
            Some(v) => Some(self.parse_operand(v, &join_pointer(ptr, "fillValue"))?),
        };
        let prefix = self.opt_str(val.get("prefix"), &join_pointer(ptr, "prefix"))?;
        Ok(Step::Pivot {
            row_keys,
            column_key,
            value_field,
            aggregate,
            fill_value,
            prefix,
        })
    }

    fn parse_dedupe_step(
        &mut self,
        val: &DocValue,
        fields: &[(String, DocValue)],
        ptr: &str,
    ) -> Result<Step, ()> {
        self.check_unknown_keys(fields, &["op", "id", "from", "by", "keep", "orderBy"], ptr);
        let by = self.req_non_empty_str_list(val.get("by"), &join_pointer(ptr, "by"))?;
        let kp = join_pointer(ptr, "keep");
        let keep = match self.opt_str(val.get("keep"), &kp)?.as_deref() {
            None | Some("first") => DedupeKeep::First,
            Some("last") => DedupeKeep::Last,
            Some(_) => {
                self.push_err(ErrorKind::UnknownWord, &kp, "unknown dedupe keep mode");
                return Err(());
            }
        };
        let order_by = match val.get("orderBy") {
            None | Some(DocValue::Null) => Vec::new(),
            Some(o) => self.parse_order_list(o, &join_pointer(ptr, "orderBy"))?,
        };
        Ok(Step::Dedupe { by, keep, order_by })
    }

    fn parse_sample_step(
        &mut self,
        val: &DocValue,
        fields: &[(String, DocValue)],
        ptr: &str,
    ) -> Result<Step, ()> {
        self.check_unknown_keys(
            fields,
            &["op", "id", "from", "n", "ratio", "seed", "method"],
            ptr,
        );
        let hn = val.get("n").is_some();
        let hr = val.get("ratio").is_some();
        if hn == hr {
            self.push_err(
                ErrorKind::BadShape,
                ptr,
                "sample requires exactly one of n or ratio",
            );
            return Err(());
        }
        let size = if hn {
            SampleSize::Count(self.parse_param_or_i64(
                val.get("n").unwrap_or(&DocValue::Null),
                &join_pointer(ptr, "n"),
            )?)
        } else {
            SampleSize::Ratio(self.parse_param_or_f64(
                val.get("ratio").unwrap_or(&DocValue::Null),
                &join_pointer(ptr, "ratio"),
            )?)
        };
        let seed = self.opt_param_or_i64(val.get("seed"), &join_pointer(ptr, "seed"))?;
        let mp = join_pointer(ptr, "method");
        let method = match self.opt_str(val.get("method"), &mp)?.as_deref() {
            None => None,
            Some("random") => Some(SampleMethod::Random),
            Some("systematic") => Some(SampleMethod::Systematic),
            Some(_) => {
                self.push_err(ErrorKind::UnknownWord, &mp, "unknown sample method");
                return Err(());
            }
        };
        Ok(Step::Sample { size, seed, method })
    }

    fn parse_assert_step(
        &mut self,
        val: &DocValue,
        fields: &[(String, DocValue)],
        ptr: &str,
    ) -> Result<Step, ()> {
        self.check_unknown_keys(
            fields,
            &["op", "id", "from", "expr", "scope", "message"],
            ptr,
        );
        let expr = self.parse_expr(
            val.get("expr").unwrap_or(&DocValue::Null),
            &join_pointer(ptr, "expr"),
        )?;
        let sp = join_pointer(ptr, "scope");
        let scope = match self.opt_str(val.get("scope"), &sp)?.as_deref() {
            None | Some("row") => AssertScope::Row,
            Some("overall") => AssertScope::Overall,
            Some(_) => {
                self.push_err(ErrorKind::UnknownWord, &sp, "unknown assert scope");
                return Err(());
            }
        };
        let message = self.opt_param_or_str(val.get("message"), &join_pointer(ptr, "message"))?;
        Ok(Step::Assert {
            expr,
            scope,
            message,
        })
    }

    fn parse_gapfill_step(
        &mut self,
        val: &DocValue,
        fields: &[(String, DocValue)],
        ptr: &str,
    ) -> Result<Step, ()> {
        self.check_unknown_keys(
            fields,
            &[
                "op", "id", "from", "field", "interval", "start", "end", "to", "method", "value",
                "groupBy", "carry",
            ],
            ptr,
        );
        let field = self.req_str(val.get("field"), &join_pointer(ptr, "field"))?;
        let Some(iv) = val.get("interval") else {
            self.push_err(
                ErrorKind::BadShape,
                &join_pointer(ptr, "interval"),
                "missing interval",
            );
            return Err(());
        };
        let interval = self.parse_param_or_str(iv, &join_pointer(ptr, "interval"))?;
        let start = self.opt_param_or_str(val.get("start"), &join_pointer(ptr, "start"))?;
        let end = self.opt_param_or_str(val.get("end"), &join_pointer(ptr, "end"))?;
        let to = self.opt_param_or_str(val.get("to"), &join_pointer(ptr, "to"))?;
        if end.is_some() && to.is_some() {
            self.push_err(
                ErrorKind::BadShape,
                ptr,
                "gapfill cannot specify both end and to",
            );
            return Err(());
        }
        let mp = join_pointer(ptr, "method");
        let method = match self.opt_str(val.get("method"), &mp)?.as_deref() {
            None => None,
            Some("null") => Some(GapfillMethod::Null),
            Some("zero") => Some(GapfillMethod::Zero),
            Some("lastValue") => Some(GapfillMethod::LastValue),
            Some("value") => Some(GapfillMethod::Value),
            Some(_) => {
                self.push_err(ErrorKind::UnknownWord, &mp, "unknown gapfill method");
                return Err(());
            }
        };
        let value = match val.get("value") {
            None => None,
            Some(v) => Some(self.parse_operand(v, &join_pointer(ptr, "value"))?),
        };
        let group_by = self.opt_str_list(val.get("groupBy"), &join_pointer(ptr, "groupBy"))?;
        let carry = self.opt_str_list(val.get("carry"), &join_pointer(ptr, "carry"))?;
        Ok(Step::Gapfill {
            field,
            interval,
            start,
            end,
            to,
            method,
            value,
            group_by,
            carry,
        })
    }

    fn parse_window_step(
        &mut self,
        val: &DocValue,
        fields: &[(String, DocValue)],
        ptr: &str,
    ) -> Result<Step, ()> {
        self.check_unknown_keys(
            fields,
            &[
                "op",
                "id",
                "from",
                "fn",
                "field",
                "offset",
                "default",
                "partitionBy",
                "orderBy",
                "as",
            ],
            ptr,
        );
        let fp = join_pointer(ptr, "fn");
        let func = self.req_str(val.get("fn"), &fp)?;
        let func_lower = func.to_ascii_lowercase();
        let needs_order = matches!(func_lower.as_str(), "row_number" | "rank" | "dense_rank");
        let needs_field = matches!(
            func_lower.as_str(),
            "lag" | "lead" | "first_value" | "last_value"
        );
        if !needs_order && !needs_field {
            self.push_err(ErrorKind::UnknownFunction, &fp, "unknown window function");
            return Err(());
        }
        let target = self.req_str(val.get("as"), &join_pointer(ptr, "as"))?;
        let field = self.opt_str(val.get("field"), &join_pointer(ptr, "field"))?;
        let offset = self.opt_param_or_i64(val.get("offset"), &join_pointer(ptr, "offset"))?;
        if let Some(ParamOr::Value(n)) = offset
            && n < 1
        {
            self.push_err(
                ErrorKind::BadValue,
                &join_pointer(ptr, "offset"),
                "window offset must be at least 1",
            );
            return Err(());
        }
        let default = match val.get("default") {
            None => None,
            Some(v) => Some(self.parse_operand(v, &join_pointer(ptr, "default"))?),
        };
        let partition_by =
            self.opt_str_list(val.get("partitionBy"), &join_pointer(ptr, "partitionBy"))?;
        let order_by = match val.get("orderBy") {
            None | Some(DocValue::Null) => Vec::new(),
            Some(o) => self.parse_order_list(o, &join_pointer(ptr, "orderBy"))?,
        };
        if needs_order && order_by.is_empty() {
            self.push_err(
                ErrorKind::BadShape,
                &join_pointer(ptr, "orderBy"),
                "window ranking function requires orderBy",
            );
            return Err(());
        }
        if needs_field && field.is_none() {
            self.push_err(
                ErrorKind::BadShape,
                &join_pointer(ptr, "field"),
                "window value function requires field",
            );
            return Err(());
        }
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

    fn parse_lookup_step(
        &mut self,
        val: &DocValue,
        fields: &[(String, DocValue)],
        ptr: &str,
    ) -> Result<Step, ()> {
        self.check_unknown_keys(
            fields,
            &[
                "op",
                "id",
                "from",
                "dataset",
                "on",
                "mode",
                "as",
                "select",
                "where",
                "limit",
                "cacheTtlMs",
            ],
            ptr,
        );
        let dataset = self.req_str(val.get("dataset"), &join_pointer(ptr, "dataset"))?;
        let on = self.parse_join_on(val.get("on"), &join_pointer(ptr, "on"))?;
        let mp = join_pointer(ptr, "mode");
        let mode = match self.opt_str(val.get("mode"), &mp)?.as_deref() {
            None | Some("left") => LookupMode::Left,
            Some("inner") => LookupMode::Inner,
            Some(_) => {
                self.push_err(ErrorKind::UnknownWord, &mp, "unknown lookup mode");
                return Err(());
            }
        };
        let side = self.parse_join_side(val, ptr)?;
        let cache_ttl_ms =
            self.opt_param_or_i64(val.get("cacheTtlMs"), &join_pointer(ptr, "cacheTtlMs"))?;
        Ok(Step::Lookup {
            dataset,
            on,
            mode,
            side,
            cache_ttl_ms,
        })
    }

    fn parse_join_step(
        &mut self,
        val: &DocValue,
        fields: &[(String, DocValue)],
        ptr: &str,
    ) -> Result<Step, ()> {
        self.check_unknown_keys(
            fields,
            &[
                "op", "id", "from", "type", "dataset", "on", "as", "select", "where", "limit",
            ],
            ptr,
        );
        let tp = join_pointer(ptr, "type");
        let join_type = match self.req_str(val.get("type"), &tp)?.as_str() {
            "inner" => JoinType::Inner,
            "left" => JoinType::Left,
            "right" => JoinType::Right,
            "full" => JoinType::Full,
            _ => {
                self.push_err(ErrorKind::UnknownWord, &tp, "unknown join type");
                return Err(());
            }
        };
        let dataset = self.req_str(val.get("dataset"), &join_pointer(ptr, "dataset"))?;
        let on = self.parse_join_on(val.get("on"), &join_pointer(ptr, "on"))?;
        let side = self.parse_join_side(val, ptr)?;
        Ok(Step::Join {
            join_type,
            dataset,
            on,
            side,
        })
    }

    fn parse_asof_join_step(
        &mut self,
        val: &DocValue,
        fields: &[(String, DocValue)],
        ptr: &str,
    ) -> Result<Step, ()> {
        self.check_unknown_keys(
            fields,
            &[
                "op",
                "id",
                "from",
                "dataset",
                "leftTime",
                "rightTime",
                "leftKey",
                "rightKey",
                "direction",
                "tolerance",
                "as",
                "select",
                "where",
                "limit",
            ],
            ptr,
        );
        let dataset = self.req_str(val.get("dataset"), &join_pointer(ptr, "dataset"))?;
        let left_time = self.req_str(val.get("leftTime"), &join_pointer(ptr, "leftTime"))?;
        let right_time = self.req_str(val.get("rightTime"), &join_pointer(ptr, "rightTime"))?;
        let left_key = self.opt_str(val.get("leftKey"), &join_pointer(ptr, "leftKey"))?;
        let right_key = self.opt_str(val.get("rightKey"), &join_pointer(ptr, "rightKey"))?;
        let dp = join_pointer(ptr, "direction");
        let direction = match self.opt_str(val.get("direction"), &dp)?.as_deref() {
            None => None,
            Some("backward") => Some(AsofDir::Backward),
            Some("forward") => Some(AsofDir::Forward),
            Some("nearest") => Some(AsofDir::Nearest),
            Some(_) => {
                self.push_err(ErrorKind::UnknownWord, &dp, "unknown asofJoin direction");
                return Err(());
            }
        };
        let tolerance =
            self.opt_param_or_str(val.get("tolerance"), &join_pointer(ptr, "tolerance"))?;
        let side = self.parse_join_side(val, ptr)?;
        Ok(Step::AsofJoin {
            dataset,
            left_time,
            right_time,
            left_key,
            right_key,
            direction,
            tolerance,
            side,
        })
    }

    fn parse_call_function_step(
        &mut self,
        val: &DocValue,
        fields: &[(String, DocValue)],
        ptr: &str,
    ) -> Result<Step, ()> {
        self.check_unknown_keys(
            fields,
            &[
                "op",
                "id",
                "from",
                "name",
                "args",
                "as",
                "mode",
                "pure",
                "literalArgs",
            ],
            ptr,
        );
        let name = self.req_str(val.get("name"), &join_pointer(ptr, "name"))?;
        let alias = self.opt_str(val.get("as"), &join_pointer(ptr, "as"))?;
        let mp = join_pointer(ptr, "mode");
        let mode = match self.opt_str(val.get("mode"), &mp)?.as_deref() {
            None | Some("perRow") => CallMode::PerRow,
            Some("batch") => CallMode::Batch,
            Some(_) => {
                self.push_err(ErrorKind::UnknownWord, &mp, "unknown callFunction mode");
                return Err(());
            }
        };
        let pure = self
            .opt_bool(val.get("pure"), &join_pointer(ptr, "pure"))?
            .unwrap_or(false);
        let literal_args = self
            .opt_bool(val.get("literalArgs"), &join_pointer(ptr, "literalArgs"))?
            .unwrap_or(false);
        let args = match val.get("args") {
            None | Some(DocValue::Null) => Vec::new(),
            Some(v) => self.parse_call_args(v, literal_args, &join_pointer(ptr, "args"))?,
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

    pub(crate) fn parse_call_args(
        &mut self,
        v: &DocValue,
        literal_args: bool,
        ap: &str,
    ) -> Result<Vec<(String, CallArg)>, ()> {
        let Some(af) = v.as_object() else {
            self.push_err(
                ErrorKind::BadShape,
                ap,
                "callFunction args must be an object",
            );
            return Err(());
        };
        let mut out = Vec::with_capacity(af.len());
        for (k, av) in af {
            let arg_ptr = join_pointer(ap, k);
            let arg = if let Some(obj) = av.as_object() {
                if obj
                    .iter()
                    .any(|(k, _)| matches!(k.as_str(), "$param" | "$text" | "$json"))
                {
                    if obj.len() != 1 {
                        self.push_err(
                            ErrorKind::BadShape,
                            &arg_ptr,
                            "wrapper object cannot have extra keys",
                        );
                        return Err(());
                    }
                    match obj[0].0.as_str() {
                        "$param" => CallArg::Param(
                            self.req_str(Some(&obj[0].1), &join_pointer(&arg_ptr, "$param"))?,
                        ),
                        "$text" => CallArg::Literal(Literal::Text(
                            self.req_str(Some(&obj[0].1), &join_pointer(&arg_ptr, "$text"))?,
                        )),
                        _ => CallArg::Literal(doc_to_literal(&obj[0].1)),
                    }
                } else {
                    CallArg::Literal(doc_to_literal(av))
                }
            } else if let DocValue::Text(s) = av {
                if !literal_args && let Some(col) = parse_param_name(s) {
                    CallArg::Column(col.to_string())
                } else {
                    CallArg::Literal(Literal::Text(s.clone()))
                }
            } else {
                CallArg::Literal(doc_to_literal(av))
            };
            out.push((k.clone(), arg));
        }
        Ok(out)
    }

    fn parse_near_step(
        &mut self,
        val: &DocValue,
        fields: &[(String, DocValue)],
        ptr: &str,
    ) -> Result<Step, ()> {
        self.check_unknown_keys(
            fields,
            &["op", "id", "from", "field", "to", "within", "as"],
            ptr,
        );
        let field = self.req_str(val.get("field"), &join_pointer(ptr, "field"))?;
        let tp = join_pointer(ptr, "to");
        let Some(to_val) = val.get("to") else {
            self.push_err(ErrorKind::BadShape, &tp, "near requires to target");
            return Err(());
        };
        let target = match to_val {
            DocValue::Text(s) => {
                if let Some(name) = parse_param_name(s) {
                    NearTarget::Param(name.to_string())
                } else {
                    NearTarget::Text(s.clone())
                }
            }
            DocValue::List(items) => {
                let mut vec = Vec::with_capacity(items.len());
                for (i, item) in items.iter().enumerate() {
                    vec.push(self.parse_param_or_f64(item, &join_index_pointer(&tp, i))?);
                }
                NearTarget::Vector(vec)
            }
            DocValue::Object(obj) => {
                if obj.iter().any(|(k, _)| k == "$text") {
                    if obj.len() != 1 {
                        self.push_err(
                            ErrorKind::BadShape,
                            &tp,
                            "$text wrapper cannot have extra keys",
                        );
                        return Err(());
                    }
                    NearTarget::Text(self.req_str(Some(&obj[0].1), &join_pointer(&tp, "$text"))?)
                } else {
                    self.check_unknown_keys(obj, &["lat", "lon"], &tp);
                    let lat = self.parse_param_or_f64(
                        to_val.get("lat").unwrap_or(&DocValue::Null),
                        &join_pointer(&tp, "lat"),
                    )?;
                    let lon = self.parse_param_or_f64(
                        to_val.get("lon").unwrap_or(&DocValue::Null),
                        &join_pointer(&tp, "lon"),
                    )?;
                    NearTarget::Point(Point { lat, lon })
                }
            }
            _ => {
                self.push_err(ErrorKind::BadShape, &tp, "invalid near target");
                return Err(());
            }
        };
        let within = self.opt_param_or_f64(val.get("within"), &join_pointer(ptr, "within"))?;
        let alias = self.opt_str(val.get("as"), &join_pointer(ptr, "as"))?;
        Ok(Step::Near {
            field,
            target,
            within,
            alias,
        })
    }

    fn parse_walk_step(
        &mut self,
        val: &DocValue,
        fields: &[(String, DocValue)],
        ptr: &str,
    ) -> Result<Step, ()> {
        self.check_unknown_keys(
            fields,
            &[
                "op",
                "id",
                "from",
                "start",
                "links",
                "direction",
                "to",
                "depthFrom",
                "depth",
                "rule",
                "path",
                "budget",
                "as",
            ],
            ptr,
        );
        let start = if let Some(sv) = val.get("start") {
            let sp = join_pointer(ptr, "start");
            let Some(sf) = sv.as_object() else {
                self.push_err(
                    ErrorKind::BadShape,
                    &sp,
                    "walk step start must be an object",
                );
                return Err(());
            };
            self.check_unknown_keys(sf, &["table", "ids"], &sp);
            let table = self.req_str(sv.get("table"), &join_pointer(&sp, "table"))?;
            let idsp = join_pointer(&sp, "ids");
            let Some(id_items) = sv.get("ids").and_then(DocValue::as_list) else {
                self.push_err(ErrorKind::BadShape, &idsp, "walk start requires ids list");
                return Err(());
            };
            let mut ids = Vec::with_capacity(id_items.len());
            for (i, item) in id_items.iter().enumerate() {
                ids.push(self.parse_operand(item, &join_index_pointer(&idsp, i))?);
            }
            Some(WalkStart { table, ids })
        } else {
            None
        };
        let options = self.parse_walk_options(val, ptr)?;
        Ok(Step::Walk(WalkStep { start, options }))
    }

    fn parse_set_step(
        &mut self,
        val: &DocValue,
        fields: &[(String, DocValue)],
        ptr: &str,
    ) -> Result<Step, ()> {
        self.check_unknown_keys(fields, &["op", "id", "from", "set"], ptr);
        let sp = join_pointer(ptr, "set");
        let Some(sf) = val.get("set").and_then(DocValue::as_object) else {
            self.push_err(
                ErrorKind::BadShape,
                &sp,
                "set requires object of assignments",
            );
            return Err(());
        };
        if sf.is_empty() {
            self.push_err(ErrorKind::BadShape, &sp, "set cannot be empty");
            return Err(());
        }
        let mut assignments = Vec::with_capacity(sf.len());
        for (col, cv) in sf {
            let cp = join_pointer(&sp, col);
            let set_val = if let Some(obj) = cv.as_object() {
                if obj.len() == 1 && obj[0].0 == "$json" {
                    SetValue::Json(doc_to_literal(&obj[0].1))
                } else if obj.len() == 1 && obj[0].0 == "expr" {
                    SetValue::Expr(self.parse_expr(&obj[0].1, &join_pointer(&cp, "expr"))?)
                } else if obj.len() == 1 && obj[0].0 == "$text" {
                    let s = self.req_str(Some(&obj[0].1), &join_pointer(&cp, "$text"))?;
                    SetValue::Operand(Operand::Literal(Literal::Text(s)))
                } else {
                    self.push_err(
                        ErrorKind::BadShape,
                        &cp,
                        "plain object is not allowed in set; use $json wrapper",
                    );
                    return Err(());
                }
            } else if matches!(cv, DocValue::List(_)) {
                SetValue::Operand(Operand::Literal(doc_to_literal(cv)))
            } else {
                SetValue::Operand(parse_plain_operand(cv))
            };
            assignments.push((col.clone(), set_val));
        }
        Ok(Step::Set { assignments })
    }

    fn parse_rows_step(
        &mut self,
        val: &DocValue,
        fields: &[(String, DocValue)],
        ptr: &str,
    ) -> Result<Step, ()> {
        self.check_unknown_keys(fields, &["op", "id", "from", "rows"], ptr);
        let rp = join_pointer(ptr, "rows");
        let Some(rv) = val.get("rows") else {
            self.push_err(ErrorKind::BadShape, &rp, "rows step requires rows value");
            return Err(());
        };
        let input = self.parse_rows_input(rv, &rp)?;
        Ok(Step::Rows { input })
    }

    pub(crate) fn parse_rows_input(&mut self, rv: &DocValue, rp: &str) -> Result<RowsInput, ()> {
        if let DocValue::Text(s) = rv
            && let Some(name) = parse_param_name(s)
        {
            return Ok(RowsInput::Param(name.to_string()));
        }
        let Some(items) = rv.as_list() else {
            self.push_err(
                ErrorKind::BadShape,
                rp,
                "rows must be a list of objects or parameter",
            );
            return Err(());
        };
        let mut rows = Vec::with_capacity(items.len());
        for (i, item) in items.iter().enumerate() {
            rows.push(self.parse_literal_map(item, &join_index_pointer(rp, i))?);
        }
        Ok(RowsInput::List(rows))
    }
}

pub(crate) fn decode_with_doc_reader<T>(
    f: impl FnOnce(&mut Reader) -> Result<T, ()>,
) -> Result<T, (ErrorKind, String)> {
    let mut reader = Reader::new(&DocLimits::CRATE, UnknownKeyPolicy::Error);
    match f(&mut reader) {
        Ok(val) if reader.errors.is_empty() => Ok(val),
        _ => {
            let err = reader.errors.into_iter().next().unwrap_or_else(|| {
                *make_err(ErrorKind::BadDocument, None, "invalid embedded value")
            });
            Err((err.kind, err.message))
        }
    }
}

pub(crate) fn parse_param_type_str(s: &str) -> Option<ParamType> {
    match s {
        "string" => Some(ParamType::String),
        "int32" => Some(ParamType::Int32),
        "int64" => Some(ParamType::Int64),
        "float" => Some(ParamType::Float),
        "bool" => Some(ParamType::Bool),
        "datetime" => Some(ParamType::Datetime),
        _ => None,
    }
}

fn read_document(
    doc: &DocValue,
    limits: &DocLimits,
    unknown_keys: UnknownKeyPolicy,
) -> Result<ReadDocument, Vec<DqlError>> {
    let Some(fields) = doc.as_object() else {
        return Err(vec![*make_err(
            ErrorKind::BadShape,
            Some(String::new()),
            "DQL document root must be an object",
        )]);
    };
    let mut reader = Reader::new(limits, unknown_keys);
    let mode = match doc.get("mode") {
        None => "classic",
        Some(DocValue::Text(m)) => m.as_str(),
        Some(_) => {
            reader.push_err(ErrorKind::BadShape, "/mode", "mode must be a string");
            return Err(reader.errors);
        }
    };
    match mode {
        "pipe" => {
            for &ck in CLASSIC_KEYS {
                if doc.get(ck).is_some() {
                    reader.push_err(
                        ErrorKind::BadShape,
                        &join_pointer("", ck),
                        "classic key is not allowed in pipe mode",
                    );
                }
            }
            reader.check_unknown_keys(fields, PIPE_TOP_KEYS, "");
            let (params, given, options, head) = reader.parse_common_header(doc, true);
            let pipe = match doc.get("pipe") {
                None => Vec::new(),
                Some(v) => reader.parse_pipe(v, "/pipe"),
            };
            let (true, Ok(head)) = (reader.errors.is_empty(), head) else {
                return Err(reader.errors);
            };
            Ok(ReadDocument {
                plan: Plan {
                    params,
                    given,
                    options,
                    head,
                    pipe,
                },
                warnings: reader.warnings,
            })
        }
        "classic" => {
            if doc.get("pipe").is_some() {
                reader.push_err(
                    ErrorKind::BadShape,
                    "/pipe",
                    "pipe key requires mode to be \"pipe\"",
                );
                return Err(reader.errors);
            }
            classic::lower_classic(&mut reader, doc, fields)
        }
        _ => {
            reader.push_err(ErrorKind::UnknownWord, "/mode", "unknown document mode");
            Err(reader.errors)
        }
    }
}

pub(crate) fn parse_param_name(s: &str) -> Option<&str> {
    let rest = s.strip_prefix('$')?;
    if is_valid_ident(rest) {
        Some(rest)
    } else {
        None
    }
}

pub(crate) fn is_valid_ident(s: &str) -> bool {
    let mut bytes = s.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return false;
    }
    bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn parse_plain_operand(val: &DocValue) -> Operand {
    if let DocValue::Text(s) = val
        && let Some(name) = parse_param_name(s)
    {
        return Operand::Param(name.to_string());
    }
    Operand::Literal(doc_to_literal(val))
}

pub(crate) fn doc_to_literal(root: &DocValue) -> Literal {
    enum LitWork<'a> {
        Enter(&'a DocValue),
        FinishList(usize),
        FinishObj(Vec<String>),
    }
    let mut work = vec![LitWork::Enter(root)];
    let mut out: Vec<Literal> = Vec::new();
    while let Some(item) = work.pop() {
        match item {
            LitWork::Enter(val) => match val {
                DocValue::Null => out.push(Literal::Null),
                DocValue::Bool(b) => out.push(Literal::Bool(*b)),
                DocValue::Int(n) => out.push(Literal::Int(*n)),
                DocValue::Float(f) => out.push(Literal::Float(*f)),
                DocValue::Text(s) => out.push(Literal::Text(s.clone())),
                DocValue::List(items) => {
                    work.push(LitWork::FinishList(items.len()));
                    for child in items.iter().rev() {
                        work.push(LitWork::Enter(child));
                    }
                }
                DocValue::Object(fields) => {
                    let keys: Vec<String> = fields.iter().map(|(k, _)| k.clone()).collect();
                    work.push(LitWork::FinishObj(keys));
                    for (_, child) in fields.iter().rev() {
                        work.push(LitWork::Enter(child));
                    }
                }
            },
            LitWork::FinishList(count) => {
                let start = out.len().saturating_sub(count);
                let items = out.split_off(start);
                out.push(Literal::List(items));
            }
            LitWork::FinishObj(keys) => {
                let start = out.len().saturating_sub(keys.len());
                let vals = out.split_off(start);
                let mut map = BTreeMap::new();
                for (k, v) in keys.into_iter().zip(vals) {
                    map.insert(k, v);
                }
                out.push(Literal::Object(map));
            }
        }
    }
    out.pop().unwrap_or(Literal::Null)
}
