//! Static checking pass for standalone DTL expressions, files, and schema-typed expressions.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;

use crate::builtins_sig::{
    BUILTINS, BuiltinSig, is_deprecated, lambda_param_tys, lookup_builtin, resolve_return,
};
use crate::types::{
    DataDep, DtlType, Stability, UseSite, coalesce_types, decimal_compatible, elem_type_of,
    eq_compatible, merge_types, ord_compatible, resolve_type_expr,
};
use crate::{
    Ast, BinOp, CallArg, CmpOp, ExprId, ExprKind, File, FuncName, Function, Ident, LambdaBody,
    ListItem, ObjectEntry, Pattern, PipeStage, Pos, Span, Standalone, Stmt, StmtId, TextPart,
    TypeId, UnaryOp,
};

/// One column passed to [`check_with_schema`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColumnSpec {
    /// Column name available to the expression.
    pub name: String,
    /// Declared column type.
    pub ty: DtlType,
}

/// Host-provided metadata for one non-built-in function.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostFunctionSpec {
    /// Registered function name (short or namespace-qualified).
    pub name: String,
    /// Minimum required argument count.
    pub min_args: usize,
    /// Maximum allowed argument count, or `None` for variadic functions.
    pub max_args: Option<usize>,
    /// Declared parameter types for schema-mode checking.
    pub takes: Vec<DtlType>,
    /// Declared return type.
    pub returns: DtlType,
    /// Stability classification of the function.
    pub stability: Stability,
    /// Whether calling this function reaches an outside service.
    pub outside_service: bool,
}

/// Options controlling standalone and schema-mode checks.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CheckOptions {
    /// Maximum expression depth; defaults to `256` when `0`.
    pub max_depth: usize,
    /// Enables Lotaki's empty-list total rule (`avg([])` gives `float?`, `sum([])` gives `float`).
    pub empty_totals_null: bool,
    /// Metadata for host-registered functions.
    pub host_functions: Vec<HostFunctionSpec>,
    /// Named DTL helper files checked transitively for `query`, clock/random, and outside calls.
    pub helper_files: BTreeMap<String, File>,
}

/// Machine-readable check and save error kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CheckErrorKind {
    /// Expression depth or flat binary chain exceeded the limit.
    TooDeep,
    /// Reference to a name that is not in scope.
    UndefinedVar,
    /// Call to a function that does not exist in scope.
    UnknownFunction,
    /// Too few or too many arguments passed to a function.
    WrongArity,
    /// Known operand or argument types are incompatible.
    TypeMismatch,
    /// Name declared more than once in the same scope.
    DuplicateVariable,
    /// `match` expression lacks a `_` catch-all arm.
    MatchNotExhaustive,
    /// Call to a removed built-in function.
    DeprecatedBuiltin,
    /// Nullable value used where empty values must be handled first.
    MayBeEmpty,
    /// `query` or outside service call used in a disallowed site.
    NotAllowedHere,
    /// Clock or random function used in a site that requires stability.
    NotStable,
    /// Non-boolean value used where a boolean condition is required.
    NotACondition,
}

impl CheckErrorKind {
    /// Returns the lowercase wire name of this error kind.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::TooDeep => "too_deep",
            Self::UndefinedVar => "undefined_var",
            Self::UnknownFunction => "unknown_function",
            Self::WrongArity => "wrong_arity",
            Self::TypeMismatch => "type_mismatch",
            Self::DuplicateVariable => "duplicate_variable",
            Self::MatchNotExhaustive => "match_not_exhaustive",
            Self::DeprecatedBuiltin => "deprecated_builtin",
            Self::MayBeEmpty => "may_be_empty",
            Self::NotAllowedHere => "not_allowed_here",
            Self::NotStable => "not_stable",
            Self::NotACondition => "not_a_condition",
        }
    }
}

/// Stage that reported a [`CheckError`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CheckStage {
    /// Standalone check stage.
    Check,
    /// Schema-mode save stage.
    Save,
}

/// Error returned when a DTL expression or file fails static checking.
#[derive(Clone, PartialEq, Eq)]
pub struct CheckError {
    /// Stage that emitted the error.
    pub stage: CheckStage,
    /// Machine-readable error category.
    pub kind: CheckErrorKind,
    /// Source location of the error.
    pub pos: Pos,
    /// Human-readable description of the error.
    pub message: String,
    /// Optional deterministic suggestion such as a nearby name.
    pub suggestion: Option<String>,
}

impl fmt::Display for CheckError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}: {} (line {}, column {})",
            self.kind.name(),
            self.message,
            self.pos.line,
            self.pos.column
        )
    }
}

impl fmt::Debug for CheckError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl Error for CheckError {}

/// A free variable name referenced by a checked standalone expression.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct FreeName {
    /// Identifier text (including leading `$` for parameters).
    pub name: String,
    /// Whether this name is a `$param` reference.
    pub is_param: bool,
}

/// Summary returned after checking a standalone expression or file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckedInfo {
    /// Inferred result type.
    pub ty: DtlType,
    /// Highest stability mark observed (`Stable` < `Clock` < `Random`).
    pub stability: Stability,
    /// Whether the expression directly or transitively calls `dataset::query`.
    pub uses_query: bool,
    /// Whether the expression directly or transitively calls an outside service.
    pub uses_outside_service: bool,
    /// External data table dependencies recorded for index rebuild versioning.
    pub data_deps: BTreeSet<DataDep>,
    /// Sorted free names (`global` excluded; `$param` entries marked `is_param: true`).
    pub free: Vec<FreeName>,
    /// Sorted canonical names of every called function (`dataset::query` included).
    pub used_functions: BTreeSet<String>,
    /// Inferred types indexed by `ExprId`.
    pub expr_types: Vec<DtlType>,
}

#[derive(Clone, Copy)]
enum Mode {
    Standalone,
    File,
    Schema(UseSite),
}

impl Mode {
    const fn stage(self) -> CheckStage {
        match self {
            Self::Standalone | Self::File => CheckStage::Check,
            Self::Schema(_) => CheckStage::Save,
        }
    }
    const fn site(self) -> Option<UseSite> {
        match self {
            Self::Schema(site) => Some(site),
            Self::Standalone | Self::File => None,
        }
    }
    const fn require_defined(self) -> bool {
        !matches!(self, Self::Standalone)
    }
}

#[derive(Clone)]
struct FuncSummary {
    name: String,
    min_args: usize,
    max_args: Option<usize>,
    ret: DtlType,
    stability: Stability,
    uses_query: bool,
    uses_outside_service: bool,
    data_deps: BTreeSet<DataDep>,
}

#[derive(Clone)]
struct LocalLambda {
    params: Vec<String>,
    body: LambdaBody,
    captured_vars: BTreeMap<String, DtlType>,
    captured_lambdas: BTreeMap<String, Self>,
}

enum ResolvedCall<'a> {
    LocalLambda(LocalLambda),
    LocalHelper(FuncSummary),
    Host(&'a HostFunctionSpec),
    HelperFile(FuncSummary),
    Builtin(&'static BuiltinSig),
    Query,
}

enum Undo {
    Var(String, Option<DtlType>),
    Lambda(String, Option<LocalLambda>),
}

struct CallState<'a> {
    resolved: ResolvedCall<'a>,
    args: Vec<CallArg>,
    idx: usize,
    arg_tys: Vec<DtlType>,
    span: Span,
    id: ExprId,
}

enum Frame<'a> {
    Expr(ExprId),
    Stmt(StmtId),
    Block {
        stmts: Vec<StmtId>,
        idx: usize,
        has_value: bool,
    },
    RestoreScope {
        undo_mark: usize,
        uses_len: usize,
        prev_declared: Option<BTreeSet<String>>,
    },
    ExitLambda {
        vars: BTreeMap<String, DtlType>,
        lambdas: BTreeMap<String, LocalLambda>,
        declared: BTreeSet<String>,
        uses_len: usize,
    },
    Discard,
    AfterReturn,
    RecordTop(ExprId),
    PopPushAny(ExprId),
    MergeTwo(ExprId),
    PopPushConst(ExprId, DtlType),
    TruncateConst(usize, ExprId, DtlType),
    BinLhs {
        op: BinOp,
        lhs: ExprId,
        rhs: ExprId,
        id: ExprId,
    },
    BinDone {
        op: BinOp,
        lhs: ExprId,
        rhs: ExprId,
        id: ExprId,
    },
    CmpLhs {
        op: CmpOp,
        lhs: ExprId,
        rhs: ExprId,
        id: ExprId,
    },
    CmpDone {
        op: CmpOp,
        lhs: ExprId,
        rhs: ExprId,
        id: ExprId,
    },
    UnaryDone {
        op: UnaryOp,
        id: ExprId,
        span: Span,
    },
    FieldDone {
        name: String,
        optional: bool,
        id: ExprId,
        span: Span,
    },
    IndexBase {
        index: ExprId,
        optional: bool,
        id: ExprId,
        span: Span,
    },
    IndexDone {
        optional: bool,
        id: ExprId,
        span: Span,
    },
    ListDone {
        spread_flags: Vec<bool>,
        id: ExprId,
    },
    LetDone {
        name: Ident,
        value: ExprId,
        body: Option<ExprId>,
        span: Span,
    },
    IfCond {
        cond: ExprId,
        then_b: ExprId,
        else_b: Option<ExprId>,
        id: ExprId,
    },
    IfThen {
        else_b: Option<ExprId>,
        id: ExprId,
        guard: Option<(String, bool)>,
    },
    MatchDone {
        count: usize,
        id: ExprId,
    },
    TryBody {
        catch_b: Option<ExprId>,
        id: ExprId,
    },
    ForList {
        item: Ident,
        index: Option<Ident>,
        body: LambdaBody,
        id: ExprId,
    },
    ForDone(ExprId),
    PipeIn {
        stage: PipeStage,
        id: ExprId,
    },
    CallNext(Box<CallState<'a>>),
    CallArgDone(Box<CallState<'a>>),
    CallDone(Box<CallState<'a>>),
}

struct Effects {
    stability: Stability,
    uses_query: bool,
    uses_outside: bool,
    data_deps: BTreeSet<DataDep>,
}

impl Effects {
    const fn new() -> Self {
        Self {
            stability: Stability::Stable,
            uses_query: false,
            uses_outside: false,
            data_deps: BTreeSet::new(),
        }
    }
}

struct Checker<'a> {
    ast: &'a Ast,
    mode: Mode,
    empty_totals_null: bool,
    host_fns: BTreeMap<String, &'a HostFunctionSpec>,
    helper_files: BTreeMap<String, FuncSummary>,
    local_helpers: BTreeMap<String, FuncSummary>,
    vars: BTreeMap<String, DtlType>,
    lambdas: BTreeMap<String, LocalLambda>,
    block_declared: BTreeSet<String>,
    uses: Vec<Vec<String>>,
    undo: Vec<Undo>,
    effects: Effects,
    free: BTreeSet<FreeName>,
    used_functions: BTreeSet<String>,
    expr_types: Vec<DtlType>,
}

/// Checks a standalone expression with no column list (`stage: Check`).
pub fn check_standalone(expr: &Standalone, opts: &CheckOptions) -> Result<CheckedInfo, CheckError> {
    check_depth_stack(
        &expr.ast,
        vec![(expr.root, 0)],
        eff_depth(opts.max_depth),
        CheckStage::Check,
    )?;
    let mut checker = Checker::new(&expr.ast, Mode::Standalone, opts);
    let ty = checker.eval_root(expr.root)?;
    Ok(checker.into_info(ty))
}

/// Checks a named-function file with no column list (`stage: Check`).
pub fn check_file(file: &File, opts: &CheckOptions) -> Result<CheckedInfo, CheckError> {
    check_file_as(file, None, opts)
}

/// Checks a named-function file, treating the function matching `main_name` (or the last one) as main.
pub fn check_file_as(
    file: &File,
    main_name: Option<&str>,
    opts: &CheckOptions,
) -> Result<CheckedInfo, CheckError> {
    let mut roots = Vec::new();
    for func in &file.functions {
        roots.extend(func.params.iter().filter_map(|p| p.default.map(|d| (d, 0))));
        push_body_children(&file.ast, &func.body, 0, &mut roots);
    }
    check_depth_stack(
        &file.ast,
        roots,
        eff_depth(opts.max_depth),
        CheckStage::Check,
    )?;
    let typedefs: BTreeMap<&str, TypeId> = file
        .typedefs
        .iter()
        .map(|t| (t.name.name.as_str(), t.ty))
        .collect();
    let mut checker = Checker::new(&file.ast, Mode::File, opts);
    let main_idx = main_name
        .and_then(|name| file.functions.iter().rposition(|f| f.name.name == name))
        .or_else(|| file.functions.len().checked_sub(1));
    let main_fn_name = main_idx.map(|i| file.functions[i].name.name.as_str());
    for (idx, func) in file.functions.iter().enumerate() {
        if Some(idx) == main_idx {
            continue;
        }
        let (_, summary) = checker.check_one_function(func, &typedefs)?;
        if Some(func.name.name.as_str()) != main_fn_name {
            checker
                .local_helpers
                .insert(func.name.name.clone(), summary);
        }
    }
    let main_ty = if let Some(idx) = main_idx {
        let (ty, summary) = checker.check_one_function(&file.functions[idx], &typedefs)?;
        checker.effects = Effects {
            stability: summary.stability,
            uses_query: summary.uses_query,
            uses_outside: summary.uses_outside_service,
            data_deps: summary.data_deps,
        };
        ty
    } else {
        checker.effects = Effects::new();
        DtlType::Null
    };
    Ok(checker.into_info(main_ty))
}

/// Checks a standalone expression against any caller-supplied column list and [`UseSite`] (`stage: Save`).
pub fn check_with_schema(
    expr: &Standalone,
    columns: &[ColumnSpec],
    site: UseSite,
    opts: &CheckOptions,
) -> Result<CheckedInfo, CheckError> {
    check_depth_stack(
        &expr.ast,
        vec![(expr.root, 0)],
        eff_depth(opts.max_depth),
        CheckStage::Save,
    )?;
    let mut checker = Checker::new(&expr.ast, Mode::Schema(site), opts);
    for col in columns {
        checker.vars.insert(col.name.clone(), col.ty.clone());
    }
    let ty = checker.eval_root(expr.root)?;
    let final_ty = if site.requires_condition() {
        checker.require_condition(&ty, expr.ast.expr_span(expr.root).start)?;
        DtlType::Bool
    } else {
        ty
    };
    Ok(checker.into_info(final_ty))
}

const fn eff_depth(max_depth: usize) -> usize {
    if max_depth == 0 { 256 } else { max_depth }
}

impl<'a> Checker<'a> {
    fn new(ast: &'a Ast, mode: Mode, opts: &'a CheckOptions) -> Self {
        let host_fns: BTreeMap<String, &'a HostFunctionSpec> = opts
            .host_functions
            .iter()
            .map(|h| (h.name.clone(), h))
            .collect();
        let helper_files = opts
            .helper_files
            .keys()
            .filter_map(|name| {
                compute_helper_summary(name, &opts.helper_files, &host_fns)
                    .map(|s| (name.clone(), s))
            })
            .collect();
        Self {
            ast,
            mode,
            empty_totals_null: opts.empty_totals_null,
            host_fns,
            helper_files,
            local_helpers: BTreeMap::new(),
            vars: BTreeMap::new(),
            lambdas: BTreeMap::new(),
            block_declared: BTreeSet::new(),
            uses: Vec::new(),
            undo: Vec::new(),
            effects: Effects::new(),
            free: BTreeSet::new(),
            used_functions: BTreeSet::new(),
            expr_types: vec![DtlType::Any; ast.exprs().len()],
        }
    }

    fn into_info(self, ty: DtlType) -> CheckedInfo {
        CheckedInfo {
            ty,
            stability: self.effects.stability,
            uses_query: self.effects.uses_query,
            uses_outside_service: self.effects.uses_outside,
            data_deps: self.effects.data_deps,
            free: self.free.into_iter().collect(),
            used_functions: self.used_functions,
            expr_types: self.expr_types,
        }
    }

    fn err(
        &self,
        kind: CheckErrorKind,
        pos: Pos,
        message: String,
        suggestion: Option<String>,
    ) -> CheckError {
        CheckError {
            stage: self.mode.stage(),
            kind,
            pos,
            message,
            suggestion,
        }
    }

    fn check_one_function(
        &mut self,
        func: &Function,
        typedefs: &BTreeMap<&str, TypeId>,
    ) -> Result<(DtlType, FuncSummary), CheckError> {
        for p in &func.params {
            if let Some(d) = p.default {
                self.mode = Mode::Standalone;
                self.eval_root(d)?;
                self.mode = Mode::File;
            }
        }
        let (undo_mark, uses_len) = (self.undo.len(), self.uses.len());
        let prev_declared = std::mem::take(&mut self.block_declared);
        self.effects = Effects::new();
        for p in &func.params {
            if p.name.name == "global" || !self.block_declared.insert(p.name.name.clone()) {
                return Err(self.err(
                    CheckErrorKind::DuplicateVariable,
                    p.name.span.start,
                    format!("duplicate parameter '{}'", p.name.name),
                    None,
                ));
            }
            self.bind_var(
                p.name.name.clone(),
                resolve_type_expr(self.ast, p.ty, typedefs),
            );
        }
        let ty = self.eval_body(&func.body)?;
        let (min_args, max_args) = fn_arity(func);
        let summary = FuncSummary {
            name: func.name.name.clone(),
            min_args,
            max_args,
            ret: resolve_type_expr(self.ast, func.ret, typedefs),
            stability: self.effects.stability,
            uses_query: self.effects.uses_query,
            uses_outside_service: self.effects.uses_outside,
            data_deps: std::mem::take(&mut self.effects.data_deps),
        };
        self.restore_scope(undo_mark, uses_len, Some(prev_declared));
        Ok((ty, summary))
    }

    fn push_block_scope(&mut self, frames: &mut Vec<Frame<'a>>) {
        let (undo_mark, uses_len) = (self.undo.len(), self.uses.len());
        let prev_declared = std::mem::take(&mut self.block_declared);
        frames.push(Frame::RestoreScope {
            undo_mark,
            uses_len,
            prev_declared: Some(prev_declared),
        });
    }

    fn push_inner_scope(&mut self, frames: &mut Vec<Frame<'a>>) {
        frames.push(Frame::RestoreScope {
            undo_mark: self.undo.len(),
            uses_len: self.uses.len(),
            prev_declared: None,
        });
    }

    fn check_arity(
        &self,
        name: &str,
        got: usize,
        min: usize,
        max: Option<usize>,
        pos: Pos,
    ) -> Result<(), CheckError> {
        if got >= min && max.is_none_or(|m| got <= m) {
            Ok(())
        } else {
            Err(self.err(
                CheckErrorKind::WrongArity,
                pos,
                format!("wrong number of arguments for '{name}': got {got}"),
                None,
            ))
        }
    }

    fn bind_var(&mut self, name: String, ty: DtlType) {
        let prev = self.vars.insert(name.clone(), ty);
        self.undo.push(Undo::Var(name, prev));
    }

    fn bind_lambda(&mut self, name: String, lam: LocalLambda) {
        let prev = self.lambdas.insert(name.clone(), lam);
        self.undo.push(Undo::Lambda(name, prev));
    }

    fn restore_scope(
        &mut self,
        undo_mark: usize,
        uses_len: usize,
        prev_declared: Option<BTreeSet<String>>,
    ) {
        while self.undo.len() > undo_mark {
            if let Some(entry) = self.undo.pop() {
                match entry {
                    Undo::Var(n, Some(ty)) => {
                        self.vars.insert(n, ty);
                    }
                    Undo::Var(n, None) => {
                        self.vars.remove(&n);
                    }
                    Undo::Lambda(n, Some(l)) => {
                        self.lambdas.insert(n, l);
                    }
                    Undo::Lambda(n, None) => {
                        self.lambdas.remove(&n);
                    }
                }
            }
        }
        self.uses.truncate(uses_len);
        if let Some(d) = prev_declared {
            self.block_declared = d;
        }
    }

    fn eval_root(&mut self, root: ExprId) -> Result<DtlType, CheckError> {
        let (mut frames, mut vals) = (vec![Frame::Expr(root)], Vec::new());
        self.run(&mut frames, &mut vals)?;
        Ok(vals.pop().unwrap_or(DtlType::Null))
    }

    fn eval_body(&mut self, body: &LambdaBody) -> Result<DtlType, CheckError> {
        let (mut frames, mut vals) = (Vec::new(), Vec::new());
        push_body(body, &mut frames);
        self.run(&mut frames, &mut vals)?;
        Ok(vals.pop().unwrap_or(DtlType::Null))
    }

    fn run(
        &mut self,
        frames: &mut Vec<Frame<'a>>,
        vals: &mut Vec<DtlType>,
    ) -> Result<(), CheckError> {
        while let Some(frame) = frames.pop() {
            match frame {
                Frame::Expr(id) => self.step_expr(id, frames, vals)?,
                Frame::Stmt(id) => self.step_stmt(id, frames),
                Frame::Block {
                    stmts,
                    idx,
                    has_value,
                } => self.step_block(stmts, idx, has_value, frames, vals),
                Frame::RestoreScope {
                    undo_mark,
                    uses_len,
                    prev_declared,
                } => self.restore_scope(undo_mark, uses_len, prev_declared),
                Frame::ExitLambda {
                    vars,
                    lambdas,
                    declared,
                    uses_len,
                } => {
                    (self.vars, self.lambdas, self.block_declared) = (vars, lambdas, declared);
                    self.uses.truncate(uses_len);
                }
                Frame::Discard => {
                    vals.pop();
                }
                Frame::AfterReturn => {
                    while matches!(frames.last(), Some(Frame::Block { .. } | Frame::Discard)) {
                        frames.pop();
                    }
                }
                Frame::RecordTop(id) => {
                    let ty = pop_val(vals);
                    self.record_and_push(id, ty, vals);
                }
                Frame::PopPushAny(id) => {
                    vals.pop();
                    self.record_and_push(id, DtlType::Any, vals);
                }
                Frame::MergeTwo(id) => {
                    let b = pop_val(vals);
                    let a = pop_val(vals);
                    self.record_and_push(id, merge_types(a, b), vals);
                }
                Frame::PopPushConst(id, ty) => {
                    vals.pop();
                    self.record_and_push(id, ty, vals);
                }
                Frame::TruncateConst(count, id, ty) => {
                    vals.truncate(vals.len().saturating_sub(count));
                    self.record_and_push(id, ty, vals);
                }
                other => self.step_op_or_compound(other, frames, vals)?,
            }
        }
        Ok(())
    }

    fn step_op_or_compound(
        &mut self,
        frame: Frame<'a>,
        frames: &mut Vec<Frame<'a>>,
        vals: &mut Vec<DtlType>,
    ) -> Result<(), CheckError> {
        match frame {
            Frame::BinLhs { op, lhs, rhs, id } => {
                self.step_bin_lhs(op, lhs, rhs, id, frames, vals)?;
            }
            Frame::BinDone { op, lhs, rhs, id } => {
                let (r, l) = (pop_val(vals), pop_val(vals));
                let res = self.check_binary(op, lhs, rhs, l, r)?;
                self.record_and_push(id, res, vals);
            }
            Frame::CmpLhs { op, lhs, rhs, id } => {
                frames.push(Frame::CmpDone { op, lhs, rhs, id });
                frames.push(Frame::Expr(rhs));
            }
            Frame::CmpDone { op, lhs, rhs, id } => {
                let (r, l) = (pop_val(vals), pop_val(vals));
                let res = self.check_compare(op, lhs, rhs, &l, &r)?;
                self.record_and_push(id, res, vals);
            }
            Frame::UnaryDone { op, id, span } => {
                let ty = pop_val(vals);
                let res = self.check_unary(op, ty, span.start)?;
                self.record_and_push(id, res, vals);
            }
            Frame::FieldDone {
                name,
                optional,
                id,
                span,
            } => {
                let base = pop_val(vals);
                let res = self.check_field(&base, &name, optional, span.start)?;
                self.record_and_push(id, res, vals);
            }
            Frame::IndexBase {
                index,
                optional,
                id,
                span,
            } => {
                frames.push(Frame::IndexDone { optional, id, span });
                frames.push(Frame::Expr(index));
            }
            Frame::IndexDone { optional, id, span } => {
                let (idx_ty, base) = (pop_val(vals), pop_val(vals));
                let res = self.check_index(&base, &idx_ty, optional, span.start)?;
                self.record_and_push(id, res, vals);
            }
            other => self.step_compound_frame(other, frames, vals)?,
        }
        Ok(())
    }

    fn step_block(
        &self,
        stmts: Vec<StmtId>,
        idx: usize,
        has_value: bool,
        frames: &mut Vec<Frame<'a>>,
        vals: &mut Vec<DtlType>,
    ) {
        if let Some(&stmt_id) = stmts.get(idx) {
            let is_expr = matches!(self.ast.stmt(stmt_id), Some((Stmt::Expr(_), _)));
            let is_ret = matches!(self.ast.stmt(stmt_id), Some((Stmt::Return { .. }, _)));
            if idx + 1 < stmts.len() && !is_ret {
                frames.push(Frame::Block {
                    stmts,
                    idx: idx + 1,
                    has_value: is_expr,
                });
                if is_expr {
                    frames.push(Frame::Discard);
                }
            } else if !is_expr && !is_ret {
                vals.push(DtlType::Null);
            }
            frames.push(Frame::Stmt(stmt_id));
        } else if !has_value {
            vals.push(DtlType::Null);
        }
    }

    fn step_compound_frame(
        &mut self,
        frame: Frame<'a>,
        frames: &mut Vec<Frame<'a>>,
        vals: &mut Vec<DtlType>,
    ) -> Result<(), CheckError> {
        match frame {
            Frame::ListDone { spread_flags, id } => {
                let start = vals.len().saturating_sub(spread_flags.len());
                let mut elem: Option<DtlType> = None;
                for (ty, spread) in vals.drain(start..).zip(spread_flags) {
                    let next = if spread { elem_type_of(&ty) } else { ty };
                    elem = Some(match elem {
                        None => next,
                        Some(prev) => merge_types(prev, next),
                    });
                }
                self.record_and_push(
                    id,
                    DtlType::Array(Box::new(elem.unwrap_or(DtlType::Any))),
                    vals,
                );
            }
            Frame::LetDone {
                name,
                value,
                body,
                span,
            } => {
                let ty = pop_val(vals);
                if let Some(body_id) = body {
                    self.push_inner_scope(frames);
                    frames.push(Frame::Expr(body_id));
                } else if name.name == "global" || !self.block_declared.insert(name.name.clone()) {
                    return Err(self.err(
                        CheckErrorKind::DuplicateVariable,
                        span.start,
                        format!("variable '{}' is already declared in this block", name.name),
                        None,
                    ));
                }
                let maybe_lam = self.extract_local_lambda(value);
                self.bind_var(name.name.clone(), ty);
                if let Some(lam) = maybe_lam {
                    self.bind_lambda(name.name, lam);
                }
            }
            Frame::IfCond {
                cond,
                then_b,
                else_b,
                id,
            } => {
                let cond_ty = pop_val(vals);
                if self.mode.site().is_some() {
                    self.require_condition(&cond_ty, self.ast.expr_span(cond).start)?;
                }
                let guard = self
                    .mode
                    .site()
                    .and_then(|_| extract_null_guard(self.ast, cond));
                frames.push(Frame::IfThen {
                    else_b,
                    id,
                    guard: guard.clone(),
                });
                if let Some((ref name, true)) = guard {
                    self.push_narrowed(name, frames);
                }
                frames.push(Frame::Expr(then_b));
            }
            Frame::IfThen { else_b, id, guard } => {
                if let Some(else_id) = else_b {
                    frames.push(Frame::MergeTwo(id));
                    if let Some((ref name, false)) = guard {
                        self.push_narrowed(name, frames);
                    }
                    frames.push(Frame::Expr(else_id));
                } else {
                    let ty = pop_val(vals);
                    self.record_and_push(id, ty.make_nullable(), vals);
                }
            }
            other => self.step_tail_frame(other, frames, vals)?,
        }
        Ok(())
    }

    fn step_tail_frame(
        &mut self,
        frame: Frame<'a>,
        frames: &mut Vec<Frame<'a>>,
        vals: &mut Vec<DtlType>,
    ) -> Result<(), CheckError> {
        match frame {
            Frame::MatchDone { count, id } => {
                let start = vals.len().saturating_sub(count);
                let res = vals
                    .drain(start..)
                    .reduce(merge_types)
                    .unwrap_or(DtlType::Null);
                self.record_and_push(id, res, vals);
            }
            Frame::TryBody { catch_b, id } => {
                if let Some(catch_id) = catch_b {
                    frames.push(Frame::MergeTwo(id));
                    frames.push(Frame::Expr(catch_id));
                } else {
                    let ty = pop_val(vals);
                    self.record_and_push(id, ty.make_nullable(), vals);
                }
            }
            Frame::ForList {
                item,
                index,
                body,
                id,
            } => {
                let list_ty = pop_val(vals);
                let elem_ty = if self.mode.site().is_some() {
                    elem_type_of(&list_ty)
                } else {
                    DtlType::Any
                };
                frames.push(Frame::ForDone(id));
                self.push_block_scope(frames);
                self.block_declared.insert(item.name.clone());
                self.bind_var(item.name, elem_ty);
                if let Some(idx) = index {
                    self.block_declared.insert(idx.name.clone());
                    self.bind_var(idx.name, DtlType::Int);
                }
                push_body(&body, frames);
            }
            Frame::ForDone(id) => {
                let ty = pop_val(vals);
                self.record_and_push(id, DtlType::Array(Box::new(ty)), vals);
            }
            Frame::PipeIn { stage, id } => self.step_pipe_in(stage, id, frames, vals)?,
            Frame::CallNext(state) => self.step_call_next(state, frames),
            Frame::CallArgDone(mut state) => {
                let ty = pop_val(vals);
                state.arg_tys.push(
                    if matches!(state.args.get(state.idx), Some(CallArg::Implicit { .. })) {
                        DtlType::Function
                    } else {
                        ty
                    },
                );
                state.idx += 1;
                frames.push(Frame::CallNext(state));
            }
            Frame::CallDone(state) => {
                self.step_finish_call(
                    state.resolved,
                    &state.arg_tys,
                    state.span,
                    state.id,
                    frames,
                    vals,
                )?;
            }
            _ => {}
        }
        Ok(())
    }

    fn step_pipe_in(
        &self,
        stage: PipeStage,
        id: ExprId,
        frames: &mut Vec<Frame<'a>>,
        vals: &mut Vec<DtlType>,
    ) -> Result<(), CheckError> {
        let input_ty = pop_val(vals);
        match stage {
            PipeStage::Call { func, args, span } => {
                let resolved = self.resolve_call(&func, 1 + args.len())?;
                frames.push(Frame::CallNext(Box::new(CallState {
                    resolved,
                    args,
                    idx: 0,
                    arg_tys: vec![input_ty],
                    span,
                    id,
                })));
            }
            PipeStage::Expr(stage_expr) => {
                frames.push(Frame::PopPushAny(id));
                frames.push(Frame::Expr(stage_expr));
            }
        }
        Ok(())
    }

    fn step_call_next(&mut self, state: Box<CallState<'a>>, frames: &mut Vec<Frame<'a>>) {
        let Some(arg) = state.args.get(state.idx).cloned() else {
            frames.push(Frame::CallDone(state));
            return;
        };
        let param_tys = match (&state.resolved, self.mode.site()) {
            (ResolvedCall::Builtin(sig), Some(_)) => lambda_param_tys(sig, &state.arg_tys),
            _ => None,
        };
        frames.push(Frame::CallArgDone(state));
        match arg {
            CallArg::Expr(arg_id) => {
                if let Some(ptys) = param_tys
                    && let Some((params, body)) = self.as_lambda(arg_id)
                {
                    self.push_block_scope(frames);
                    for (i, p) in params.iter().enumerate() {
                        self.block_declared.insert(p.name.clone());
                        self.bind_var(p.name.clone(), ptys.get(i).cloned().unwrap_or(DtlType::Any));
                    }
                    push_body(&body, frames);
                } else {
                    frames.push(Frame::Expr(arg_id));
                }
            }
            CallArg::Implicit { rhs, .. } => frames.push(Frame::Expr(rhs)),
        }
    }

    fn record_and_push(&mut self, id: ExprId, ty: DtlType, vals: &mut Vec<DtlType>) {
        if let Some(slot) = self.expr_types.get_mut(id.0 as usize) {
            *slot = ty.clone();
        }
        vals.push(ty);
    }

    fn push_narrowed(&mut self, name: &str, frames: &mut Vec<Frame<'a>>) {
        if let Some(DtlType::Nullable(inner)) = self.vars.get(name).cloned() {
            self.push_inner_scope(frames);
            self.bind_var(name.to_owned(), *inner);
        }
    }

    fn step_expr(
        &mut self,
        id: ExprId,
        frames: &mut Vec<Frame<'a>>,
        vals: &mut Vec<DtlType>,
    ) -> Result<(), CheckError> {
        let Some((kind, span)) = self.ast.expr(id) else {
            vals.push(DtlType::Any);
            return Ok(());
        };
        match kind {
            ExprKind::Null | ExprKind::Unit => self.record_and_push(id, DtlType::Null, vals),
            ExprKind::Bool(_) => self.record_and_push(id, DtlType::Bool, vals),
            ExprKind::Int(_) => self.record_and_push(id, DtlType::Int, vals),
            ExprKind::Float { .. } => self.record_and_push(id, DtlType::Float, vals),
            ExprKind::Text(parts) => {
                let exprs: Vec<ExprId> = parts
                    .iter()
                    .filter_map(|p| {
                        if let TextPart::Expr(e) = p {
                            Some(*e)
                        } else {
                            None
                        }
                    })
                    .collect();
                frames.push(Frame::TruncateConst(exprs.len(), id, DtlType::String));
                frames.extend(exprs.into_iter().rev().map(Frame::Expr));
            }
            ExprKind::Var(fn_name) => {
                let ty = self.read_var(fn_name)?;
                self.record_and_push(id, ty, vals);
            }
            ExprKind::Call { func, args } => {
                let resolved = self.resolve_call(func, args.len())?;
                frames.push(Frame::CallNext(Box::new(CallState {
                    resolved,
                    args: args.clone(),
                    idx: 0,
                    arg_tys: Vec::with_capacity(args.len()),
                    span,
                    id,
                })));
            }
            ExprKind::Pipe { input, stage } => {
                frames.push(Frame::PipeIn {
                    stage: stage.clone(),
                    id,
                });
                frames.push(Frame::Expr(*input));
            }
            ExprKind::Binary { op, lhs, rhs } => {
                frames.push(Frame::BinLhs {
                    op: *op,
                    lhs: *lhs,
                    rhs: *rhs,
                    id,
                });
                frames.push(Frame::Expr(*lhs));
            }
            ExprKind::Compare { op, lhs, rhs } => {
                frames.push(Frame::CmpLhs {
                    op: *op,
                    lhs: *lhs,
                    rhs: *rhs,
                    id,
                });
                frames.push(Frame::Expr(*lhs));
            }
            other => self.step_compound_expr(id, span, other, frames)?,
        }
        Ok(())
    }

    fn step_compound_expr(
        &mut self,
        id: ExprId,
        span: Span,
        kind: &ExprKind,
        frames: &mut Vec<Frame<'a>>,
    ) -> Result<(), CheckError> {
        match kind {
            ExprKind::Unary { op, expr } => {
                frames.push(Frame::UnaryDone { op: *op, id, span });
                frames.push(Frame::Expr(*expr));
            }
            ExprKind::Field {
                base,
                name,
                optional,
            } => {
                frames.push(Frame::FieldDone {
                    name: name.clone(),
                    optional: *optional,
                    id,
                    span,
                });
                frames.push(Frame::Expr(*base));
            }
            ExprKind::Index {
                base,
                index,
                optional,
            } => {
                frames.push(Frame::IndexBase {
                    index: *index,
                    optional: *optional,
                    id,
                    span,
                });
                frames.push(Frame::Expr(*base));
            }
            ExprKind::List(items) => {
                frames.push(Frame::ListDone {
                    spread_flags: items
                        .iter()
                        .map(|i| matches!(i, ListItem::Spread(_)))
                        .collect(),
                    id,
                });
                frames.extend(items.iter().rev().map(|i| {
                    Frame::Expr(match i {
                        ListItem::Expr(e) | ListItem::Spread(e) => *e,
                    })
                }));
            }
            ExprKind::Object(entries) => {
                let mut exprs = Vec::new();
                for entry in entries {
                    match entry {
                        ObjectEntry::KeyValue { value, .. } | ObjectEntry::Spread(value) => {
                            exprs.push(*value);
                        }
                        ObjectEntry::Shorthand(ident) => {
                            self.read_short_name(&ident.name, ident.span.start)?;
                        }
                    }
                }
                frames.push(Frame::TruncateConst(exprs.len(), id, DtlType::Object));
                frames.extend(exprs.into_iter().rev().map(Frame::Expr));
            }
            ExprKind::Lambda { params, body } => {
                frames.push(Frame::PopPushAny(id));
                self.push_block_scope(frames);
                for p in params {
                    self.block_declared.insert(p.name.clone());
                    self.bind_var(p.name.clone(), DtlType::Any);
                }
                push_body(body, frames);
            }
            other => self.step_control_expr(id, span, other, frames)?,
        }
        Ok(())
    }

    fn step_control_expr(
        &mut self,
        id: ExprId,
        span: Span,
        kind: &ExprKind,
        frames: &mut Vec<Frame<'a>>,
    ) -> Result<(), CheckError> {
        match kind {
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => {
                frames.push(Frame::IfCond {
                    cond: *cond,
                    then_b: *then_branch,
                    else_b: *else_branch,
                    id,
                });
                frames.push(Frame::Expr(*cond));
            }
            ExprKind::Match { scrutinee, arms } => {
                if !arms
                    .iter()
                    .any(|arm| matches!(arm.pattern, Pattern::Wildcard(_)))
                {
                    return Err(self.err(
                        CheckErrorKind::MatchNotExhaustive,
                        span.start,
                        "match expression requires a '_' catch-all arm".to_owned(),
                        None,
                    ));
                }
                frames.push(Frame::MatchDone {
                    count: arms.len(),
                    id,
                });
                for arm in arms.iter().rev() {
                    frames.push(Frame::Expr(arm.body));
                    for pe in pattern_exprs(&arm.pattern) {
                        frames.push(Frame::Discard);
                        frames.push(Frame::Expr(pe));
                    }
                }
                frames.push(Frame::Discard);
                frames.push(Frame::Expr(*scrutinee));
            }
            ExprKind::Try { body, catch_branch } => {
                frames.push(Frame::TryBody {
                    catch_b: *catch_branch,
                    id,
                });
                frames.push(Frame::Expr(*body));
            }
            ExprKind::Raise(inner) => {
                frames.push(Frame::PopPushAny(id));
                frames.push(Frame::Expr(*inner));
            }
            ExprKind::LetIn { name, value, body } => {
                if name.name == "global" {
                    return Err(self.err(
                        CheckErrorKind::DuplicateVariable,
                        name.span.start,
                        "cannot redefine 'global'".to_owned(),
                        None,
                    ));
                }
                frames.push(Frame::RecordTop(id));
                frames.push(Frame::LetDone {
                    name: name.clone(),
                    value: *value,
                    body: Some(*body),
                    span: name.span,
                });
                frames.push(Frame::Expr(*value));
            }
            ExprKind::For {
                item,
                index,
                list,
                body,
            } => {
                frames.push(Frame::ForList {
                    item: item.clone(),
                    index: index.clone(),
                    body: body.clone(),
                    id,
                });
                frames.push(Frame::Expr(*list));
            }
            ExprKind::Query(arg) => {
                self.record_query(span.start)?;
                frames.push(Frame::PopPushConst(
                    id,
                    DtlType::Array(Box::new(DtlType::Object)),
                ));
                frames.push(Frame::Expr(*arg));
            }
            _ => {}
        }
        Ok(())
    }

    fn step_stmt(&mut self, id: StmtId, frames: &mut Vec<Frame<'a>>) {
        let Some((stmt, span)) = self.ast.stmt(id) else {
            return;
        };
        match stmt {
            Stmt::Expr(expr_id) => frames.push(Frame::Expr(*expr_id)),
            Stmt::Let { name, value, .. } => {
                frames.push(Frame::LetDone {
                    name: name.clone(),
                    value: *value,
                    body: None,
                    span,
                });
                frames.push(Frame::Expr(*value));
            }
            Stmt::Use { segments, .. } => self.uses.push(segments.clone()),
            Stmt::Return { value, .. } => {
                frames.push(Frame::AfterReturn);
                frames.push(Frame::Expr(*value));
            }
        }
    }

    fn step_bin_lhs(
        &mut self,
        op: BinOp,
        lhs: ExprId,
        rhs: ExprId,
        id: ExprId,
        frames: &mut Vec<Frame<'a>>,
        vals: &[DtlType],
    ) -> Result<(), CheckError> {
        frames.push(Frame::BinDone { op, lhs, rhs, id });
        if self.mode.site().is_some() && matches!(op, BinOp::And | BinOp::Or) {
            if let Some(lhs_ty) = vals.last() {
                self.require_condition(lhs_ty, self.ast.expr_span(lhs).start)?;
            }
            if let Some((name, when_true)) = extract_null_guard(self.ast, lhs)
                && ((op == BinOp::And && when_true) || (op == BinOp::Or && !when_true))
            {
                self.push_narrowed(&name, frames);
            }
        }
        frames.push(Frame::Expr(rhs));
        Ok(())
    }

    fn step_finish_call(
        &mut self,
        resolved: ResolvedCall<'a>,
        arg_tys: &[DtlType],
        span: Span,
        id: ExprId,
        frames: &mut Vec<Frame<'a>>,
        vals: &mut Vec<DtlType>,
    ) -> Result<(), CheckError> {
        match resolved {
            ResolvedCall::LocalLambda(lam) => {
                if self.mode.site().is_some() {
                    let (vars, lambdas, declared, uses_len) = (
                        std::mem::take(&mut self.vars),
                        std::mem::take(&mut self.lambdas),
                        std::mem::take(&mut self.block_declared),
                        self.uses.len(),
                    );
                    self.vars = lam.captured_vars;
                    self.lambdas = lam.captured_lambdas;
                    for (i, param) in lam.params.iter().enumerate() {
                        self.block_declared.insert(param.clone());
                        self.vars.insert(
                            param.clone(),
                            arg_tys.get(i).cloned().unwrap_or(DtlType::Any),
                        );
                    }
                    frames.push(Frame::RecordTop(id));
                    frames.push(Frame::ExitLambda {
                        vars,
                        lambdas,
                        declared,
                        uses_len,
                    });
                    push_body(&lam.body, frames);
                } else {
                    self.record_and_push(id, DtlType::Any, vals);
                }
            }
            ResolvedCall::LocalHelper(s) | ResolvedCall::HelperFile(s) => {
                let is_file = matches!(self.mode, Mode::Schema(_));
                self.check_call_restrictions(arg_tys, false, false, span.start)?;
                self.apply_summary(&s, span.start)?;
                if is_file && self.helper_files.contains_key(&s.name) {
                    self.used_functions.insert(s.name);
                }
                self.record_and_push(id, s.ret, vals);
            }
            ResolvedCall::Host(hf) => {
                self.check_call_restrictions(arg_tys, false, false, span.start)?;
                self.record_stability(hf.stability, span.start)?;
                if hf.outside_service {
                    self.record_outside(span.start)?;
                }
                self.used_functions.insert(hf.name.clone());
                self.record_and_push(id, hf.returns.clone(), vals);
            }
            ResolvedCall::Builtin(sig) => {
                self.check_call_restrictions(
                    arg_tys,
                    sig.json_allowed,
                    sig.name == "len",
                    span.start,
                )?;
                self.record_stability(sig.stability, span.start)?;
                if let Some(dep) = sig.data_dep {
                    self.effects.data_deps.insert(dep);
                }
                self.used_functions.insert(sig.name.to_owned());
                self.record_and_push(
                    id,
                    resolve_return(sig, arg_tys, self.empty_totals_null),
                    vals,
                );
            }
            ResolvedCall::Query => {
                self.check_call_restrictions(arg_tys, false, false, span.start)?;
                self.record_query(span.start)?;
                self.record_and_push(id, DtlType::Array(Box::new(DtlType::Object)), vals);
            }
        }
        Ok(())
    }

    fn apply_summary(&mut self, s: &FuncSummary, pos: Pos) -> Result<(), CheckError> {
        self.record_stability(s.stability, pos)?;
        if s.uses_query {
            self.record_query(pos)?;
        }
        if s.uses_outside_service {
            self.record_outside(pos)?;
        }
        self.effects.data_deps.extend(s.data_deps.iter().copied());
        Ok(())
    }

    fn record_query(&mut self, pos: Pos) -> Result<(), CheckError> {
        self.effects.uses_query = true;
        self.used_functions.insert("dataset::query".to_owned());
        if self.mode.site().is_some_and(|s| !s.allows_query()) {
            return Err(self.err(
                CheckErrorKind::NotAllowedHere,
                pos,
                "dataset::query is not allowed here".to_owned(),
                None,
            ));
        }
        Ok(())
    }

    fn record_outside(&mut self, pos: Pos) -> Result<(), CheckError> {
        self.effects.uses_outside = true;
        if self.mode.site().is_some_and(|s| !s.allows_outside()) {
            return Err(self.err(
                CheckErrorKind::NotAllowedHere,
                pos,
                "outside service calls are not allowed here".to_owned(),
                None,
            ));
        }
        Ok(())
    }

    fn record_stability(&mut self, stability: Stability, pos: Pos) -> Result<(), CheckError> {
        self.effects.stability = self.effects.stability.join(stability);
        if self.mode.site().is_some_and(UseSite::requires_stable) && stability != Stability::Stable
        {
            return Err(self.err(
                CheckErrorKind::NotStable,
                pos,
                "clock or random functions are not allowed here".to_owned(),
                None,
            ));
        }
        Ok(())
    }

    fn check_call_restrictions(
        &self,
        arg_tys: &[DtlType],
        allow_json: bool,
        allow_bytes: bool,
        pos: Pos,
    ) -> Result<(), CheckError> {
        if !allow_json
            && self.mode.site() == Some(UseSite::AccessRule)
            && arg_tys.iter().any(|t| t.unwrap_nullable().is_json())
        {
            return Err(self.err(
                CheckErrorKind::TypeMismatch,
                pos,
                "json value cannot be passed to this function in an access rule".to_owned(),
                None,
            ));
        }
        if !allow_bytes
            && self.mode.site().is_some()
            && arg_tys
                .iter()
                .any(|t| matches!(t.unwrap_nullable(), DtlType::Bytes))
        {
            return Err(self.err(
                CheckErrorKind::TypeMismatch,
                pos,
                "bytes only supports '==', '!=', and 'len'".to_owned(),
                None,
            ));
        }
        Ok(())
    }

    fn require_condition(&self, ty: &DtlType, pos: Pos) -> Result<(), CheckError> {
        match ty {
            DtlType::Bool | DtlType::Any | DtlType::Json => Ok(()),
            DtlType::Nullable(inner) if matches!(inner.as_ref(), DtlType::Bool) => Err(self.err(
                CheckErrorKind::MayBeEmpty,
                pos,
                "condition may be empty".to_owned(),
                None,
            )),
            _ => Err(self.err(
                CheckErrorKind::NotACondition,
                pos,
                "expected a boolean condition".to_owned(),
                None,
            )),
        }
    }

    fn read_var(&mut self, fn_name: &FuncName) -> Result<DtlType, CheckError> {
        if fn_name.package.is_none() && fn_name.path.len() == 1 {
            return self.read_short_name(&fn_name.path[0], fn_name.span.start);
        }
        let full = format_func_name(fn_name);
        if self.mode.require_defined() {
            return Err(self.err(
                CheckErrorKind::UndefinedVar,
                fn_name.span.start,
                format!("undefined variable '{full}'"),
                None,
            ));
        }
        self.free.insert(FreeName {
            name: full,
            is_param: false,
        });
        Ok(DtlType::Any)
    }

    fn read_short_name(&mut self, name: &str, pos: Pos) -> Result<DtlType, CheckError> {
        if name == "global" {
            return Ok(DtlType::Object);
        }
        if let Some(ty) = self.vars.get(name) {
            return Ok(ty.clone());
        }
        if self.mode.require_defined() {
            return Err(self.err(
                CheckErrorKind::UndefinedVar,
                pos,
                format!("undefined variable '{name}'"),
                suggest_best(name, self.vars.keys().cloned()),
            ));
        }
        self.free.insert(FreeName {
            name: name.to_owned(),
            is_param: name.starts_with('$'),
        });
        Ok(DtlType::Any)
    }

    fn extract_local_lambda(&self, expr_id: ExprId) -> Option<LocalLambda> {
        let (kind, _) = self.ast.expr(expr_id)?;
        let cap = self.mode.site().is_some();
        match kind {
            ExprKind::Lambda { params, body } => Some(LocalLambda {
                params: params.iter().map(|p| p.name.clone()).collect(),
                body: body.clone(),
                captured_vars: if cap {
                    self.vars.clone()
                } else {
                    BTreeMap::new()
                },
                captured_lambdas: if cap {
                    self.lambdas.clone()
                } else {
                    BTreeMap::new()
                },
            }),
            ExprKind::Var(fn_name) if fn_name.package.is_none() && fn_name.path.len() == 1 => {
                self.lambdas.get(&fn_name.path[0]).cloned()
            }
            _ => None,
        }
    }

    fn as_lambda(&self, expr_id: ExprId) -> Option<(Vec<Ident>, LambdaBody)> {
        match self.ast.expr(expr_id)? {
            (ExprKind::Lambda { params, body }, _) => Some((params.clone(), body.clone())),
            _ => None,
        }
    }

    fn resolve_call(&self, func: &FuncName, argc: usize) -> Result<ResolvedCall<'a>, CheckError> {
        let pos = func.span.start;
        if func.package.is_none() && func.path.len() == 1 {
            let short = &func.path[0];
            if let Some(lam) = self.lambdas.get(short) {
                return Ok(ResolvedCall::LocalLambda(lam.clone()));
            }
            if let Some(h) = self.local_helpers.get(short) {
                self.check_arity(short, argc, h.min_args, h.max_args, pos)?;
                return Ok(ResolvedCall::LocalHelper(h.clone()));
            }
            for segs in self.uses.iter().rev() {
                if let Some(res) = self.resolve_used(segs, short, argc, pos)? {
                    return Ok(res);
                }
            }
        }
        let full = format_func_name(func);
        if full == "dataset::query" {
            self.check_arity(&full, argc, 1, Some(1), pos)?;
            return Ok(ResolvedCall::Query);
        }
        if let Some(&hf) = self.host_fns.get(&full) {
            self.check_arity(&full, argc, hf.min_args, hf.max_args, pos)?;
            return Ok(ResolvedCall::Host(hf));
        }
        if let Some(s) = self.helper_files.get(&full) {
            self.check_arity(&full, argc, s.min_args, s.max_args, pos)?;
            return Ok(ResolvedCall::HelperFile(s.clone()));
        }
        if let Some(sig) = lookup_builtin(&full) {
            self.check_arity(sig.name, argc, sig.min_args, sig.max_args, pos)?;
            return Ok(ResolvedCall::Builtin(sig));
        }
        if is_deprecated(&full) {
            return Err(self.err(
                CheckErrorKind::DeprecatedBuiltin,
                pos,
                format!("built-in '{full}' has been removed"),
                None,
            ));
        }
        Err(self.err(
            CheckErrorKind::UnknownFunction,
            pos,
            format!("unknown function '{full}'"),
            suggest_best(&full, self.function_candidates()),
        ))
    }

    fn resolve_used(
        &self,
        segs: &[String],
        short: &str,
        argc: usize,
        pos: Pos,
    ) -> Result<Option<ResolvedCall<'a>>, CheckError> {
        let (dot, colon) = (segs.join("."), segs.join("::"));
        if let Some((_, &hf)) = self
            .host_fns
            .iter()
            .find(|(n, _)| matches_used_ns(n, &dot, &colon, short))
        {
            self.check_arity(&hf.name, argc, hf.min_args, hf.max_args, pos)?;
            return Ok(Some(ResolvedCall::Host(hf)));
        }
        if let Some((_, s)) = self
            .helper_files
            .iter()
            .find(|(n, _)| matches_used_ns(n, &dot, &colon, short))
        {
            self.check_arity(&s.name, argc, s.min_args, s.max_args, pos)?;
            return Ok(Some(ResolvedCall::HelperFile(s.clone())));
        }
        if let Some(sig) = lookup_builtin(&format!("{colon}::{short}")) {
            self.check_arity(sig.name, argc, sig.min_args, sig.max_args, pos)?;
            return Ok(Some(ResolvedCall::Builtin(sig)));
        }
        Ok(None)
    }

    fn function_candidates(&self) -> Vec<String> {
        self.lambdas
            .keys()
            .chain(self.local_helpers.keys())
            .chain(self.host_fns.keys())
            .chain(self.helper_files.keys())
            .cloned()
            .chain(std::iter::once("dataset::query".to_owned()))
            .chain(BUILTINS.iter().map(|s| s.name.to_owned()))
            .collect()
    }

    fn check_binary(
        &self,
        op: BinOp,
        lhs_id: ExprId,
        rhs_id: ExprId,
        lhs: DtlType,
        rhs: DtlType,
    ) -> Result<DtlType, CheckError> {
        let pos = op_pos(self.ast.expr_span(lhs_id), self.ast.expr_span(rhs_id));
        if self.mode.site().is_none() {
            return self.check_binary_standalone(op, &lhs, &rhs, pos);
        }
        match op {
            BinOp::Coalesce => Ok(coalesce_types(lhs, rhs)),
            BinOp::And | BinOp::Or => {
                self.require_condition(&rhs, self.ast.expr_span(rhs_id).start)?;
                Ok(DtlType::Bool)
            }
            BinOp::Concat => {
                if lhs.is_nullable() || rhs.is_nullable() {
                    return Err(self.err(
                        CheckErrorKind::MayBeEmpty,
                        pos,
                        "value may be empty".to_owned(),
                        None,
                    ));
                }
                if lhs == DtlType::Bytes || rhs == DtlType::Bytes {
                    return Err(self.err(
                        CheckErrorKind::TypeMismatch,
                        pos,
                        "bytes does not support '++'".to_owned(),
                        None,
                    ));
                }
                Ok(DtlType::String)
            }
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem => {
                if lhs.is_nullable() || rhs.is_nullable() {
                    return Err(self.err(
                        CheckErrorKind::MayBeEmpty,
                        pos,
                        "arithmetic operand may be empty".to_owned(),
                        None,
                    ));
                }
                if lhs == DtlType::Bytes || rhs == DtlType::Bytes {
                    return Err(self.err(
                        CheckErrorKind::TypeMismatch,
                        pos,
                        "bytes does not support arithmetic".to_owned(),
                        None,
                    ));
                }
                if lhs.is_json() || rhs.is_json() {
                    return Ok(DtlType::Json);
                }
                if lhs == DtlType::Any || rhs == DtlType::Any {
                    return Ok(DtlType::Any);
                }
                if op == BinOp::Add && lhs == DtlType::String && rhs == DtlType::String {
                    return Ok(DtlType::String);
                }
                if lhs == DtlType::Decimal || rhs == DtlType::Decimal {
                    return if decimal_compatible(self.ast, lhs_id, rhs_id, &lhs, &rhs) {
                        Ok(DtlType::Decimal)
                    } else {
                        Err(self.err(
                            CheckErrorKind::TypeMismatch,
                            pos,
                            "cannot mix decimal with float".to_owned(),
                            None,
                        ))
                    };
                }
                numeric_result(&lhs, &rhs).ok_or_else(|| {
                    self.err(
                        CheckErrorKind::TypeMismatch,
                        pos,
                        "incompatible operand types".to_owned(),
                        None,
                    )
                })
            }
        }
    }

    fn check_binary_standalone(
        &self,
        op: BinOp,
        lhs: &DtlType,
        rhs: &DtlType,
        pos: Pos,
    ) -> Result<DtlType, CheckError> {
        match op {
            BinOp::Coalesce => Ok(coalesce_types(lhs.clone(), rhs.clone())),
            BinOp::And | BinOp::Or => Ok(DtlType::Bool),
            BinOp::Concat => Ok(DtlType::String),
            BinOp::Add
                if (lhs == &DtlType::String && rhs.is_num())
                    || (rhs == &DtlType::String && lhs.is_num()) =>
            {
                Err(self.err(
                    CheckErrorKind::TypeMismatch,
                    pos,
                    "cannot add text and number".to_owned(),
                    None,
                ))
            }
            BinOp::Add if lhs == &DtlType::String && rhs == &DtlType::String => Ok(DtlType::String),
            BinOp::Add => Ok(numeric_result(lhs, rhs).unwrap_or(DtlType::Any)),
            BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem => {
                if lhs == &DtlType::String || rhs == &DtlType::String {
                    return Err(self.err(
                        CheckErrorKind::TypeMismatch,
                        pos,
                        "cannot do arithmetic on text".to_owned(),
                        None,
                    ));
                }
                Ok(numeric_result(lhs, rhs).unwrap_or(DtlType::Any))
            }
        }
    }

    fn check_compare(
        &self,
        op: CmpOp,
        lhs_id: ExprId,
        rhs_id: ExprId,
        lhs: &DtlType,
        rhs: &DtlType,
    ) -> Result<DtlType, CheckError> {
        if self.mode.site().is_none() {
            return Ok(DtlType::Bool);
        }
        let pos = op_pos(self.ast.expr_span(lhs_id), self.ast.expr_span(rhs_id));
        match op {
            CmpOp::Eq | CmpOp::Ne => {
                if eq_compatible(self.ast, lhs_id, rhs_id, lhs, rhs) {
                    Ok(DtlType::Bool)
                } else {
                    Err(self.err(
                        CheckErrorKind::TypeMismatch,
                        pos,
                        "incompatible types for equality comparison".to_owned(),
                        None,
                    ))
                }
            }
            CmpOp::Lt | CmpOp::Le | CmpOp::Gt | CmpOp::Ge => {
                if lhs.is_nullable() || rhs.is_nullable() {
                    return Err(self.err(
                        CheckErrorKind::MayBeEmpty,
                        pos,
                        "ordered value may be empty".to_owned(),
                        None,
                    ));
                }
                if ord_compatible(self.ast, lhs_id, rhs_id, lhs, rhs) {
                    Ok(DtlType::Bool)
                } else {
                    Err(self.err(
                        CheckErrorKind::TypeMismatch,
                        pos,
                        "incompatible types for ordering comparison".to_owned(),
                        None,
                    ))
                }
            }
            CmpOp::In => self.check_in(lhs_id, rhs_id, lhs, rhs, pos),
        }
    }

    fn check_in(
        &self,
        lhs_id: ExprId,
        rhs_id: ExprId,
        lhs: &DtlType,
        rhs: &DtlType,
        pos: Pos,
    ) -> Result<DtlType, CheckError> {
        if rhs.is_nullable() {
            return Err(self.err(
                CheckErrorKind::MayBeEmpty,
                pos,
                "right side of 'in' may be empty".to_owned(),
                None,
            ));
        }
        if lhs.unwrap_nullable() == &DtlType::Bytes {
            return Err(self.err(
                CheckErrorKind::TypeMismatch,
                pos,
                "bytes does not support 'in'".to_owned(),
                None,
            ));
        }
        match rhs {
            DtlType::Array(elem) if eq_compatible(self.ast, lhs_id, rhs_id, lhs, elem) => {
                Ok(DtlType::Bool)
            }
            DtlType::Object | DtlType::Record(_) | DtlType::Json | DtlType::Any => {
                Ok(DtlType::Bool)
            }
            _ => Err(self.err(
                CheckErrorKind::TypeMismatch,
                pos,
                "incompatible types for 'in'".to_owned(),
                None,
            )),
        }
    }

    fn check_unary(&self, op: UnaryOp, ty: DtlType, pos: Pos) -> Result<DtlType, CheckError> {
        if matches!(op, UnaryOp::Not | UnaryOp::Bang) {
            if self.mode.site().is_some() {
                self.require_condition(&ty, pos)?;
            }
            return Ok(DtlType::Bool);
        }
        if self.mode.site().is_none() {
            return Ok(if ty.is_num() { ty } else { DtlType::Any });
        }
        if ty.is_nullable() {
            return Err(self.err(
                CheckErrorKind::MayBeEmpty,
                pos,
                "negated value may be empty".to_owned(),
                None,
            ));
        }
        match ty {
            DtlType::Int | DtlType::Float | DtlType::Decimal | DtlType::Json | DtlType::Any => {
                Ok(ty)
            }
            _ => Err(self.err(
                CheckErrorKind::TypeMismatch,
                pos,
                "cannot negate non-number".to_owned(),
                None,
            )),
        }
    }

    fn check_field(
        &self,
        base: &DtlType,
        name: &str,
        optional: bool,
        pos: Pos,
    ) -> Result<DtlType, CheckError> {
        if self.mode.site().is_none() {
            return Ok(DtlType::Any);
        }
        if base.is_nullable() && !optional {
            return Err(self.err(
                CheckErrorKind::MayBeEmpty,
                pos,
                "base value may be empty".to_owned(),
                None,
            ));
        }
        let res = match base.unwrap_nullable() {
            DtlType::Json => DtlType::Json,
            DtlType::Object | DtlType::Any => DtlType::Any,
            DtlType::Record(fields) => fields
                .iter()
                .find(|(n, _, _)| n == name)
                .map(|(_, _, t)| t.clone())
                .ok_or_else(|| {
                    self.err(
                        CheckErrorKind::TypeMismatch,
                        pos,
                        format!("unknown field '{name}'"),
                        None,
                    )
                })?,
            _ => {
                return Err(self.err(
                    CheckErrorKind::TypeMismatch,
                    pos,
                    "cannot read field on non-object".to_owned(),
                    None,
                ));
            }
        };
        Ok(if optional && base.is_nullable() {
            res.make_nullable()
        } else {
            res
        })
    }

    fn check_index(
        &self,
        base: &DtlType,
        idx: &DtlType,
        optional: bool,
        pos: Pos,
    ) -> Result<DtlType, CheckError> {
        if self.mode.site().is_none() {
            return Ok(DtlType::Any);
        }
        if base.is_nullable() && !optional {
            return Err(self.err(
                CheckErrorKind::MayBeEmpty,
                pos,
                "indexed value may be empty".to_owned(),
                None,
            ));
        }
        let res = match base.unwrap_nullable() {
            DtlType::Array(elem) if matches!(idx, DtlType::Int | DtlType::Any | DtlType::Json) => {
                elem.as_ref().clone()
            }
            DtlType::Array(_) => {
                return Err(self.err(
                    CheckErrorKind::TypeMismatch,
                    pos,
                    "list index must be an integer".to_owned(),
                    None,
                ));
            }
            DtlType::Object | DtlType::Record(_) | DtlType::Any => DtlType::Any,
            DtlType::Json => DtlType::Json,
            _ => {
                return Err(self.err(
                    CheckErrorKind::TypeMismatch,
                    pos,
                    "value cannot be indexed".to_owned(),
                    None,
                ));
            }
        };
        Ok(if optional && base.is_nullable() {
            res.make_nullable()
        } else {
            res
        })
    }
}

fn numeric_result(lhs: &DtlType, rhs: &DtlType) -> Option<DtlType> {
    if lhs == &DtlType::Int && rhs == &DtlType::Int {
        Some(DtlType::Int)
    } else if lhs.is_num() && rhs.is_num() {
        Some(DtlType::Float)
    } else {
        None
    }
}

fn extract_null_guard(ast: &Ast, expr_id: ExprId) -> Option<(String, bool)> {
    let (mut cur, mut invert) = (expr_id, false);
    loop {
        match ast.expr(cur)?.0 {
            ExprKind::Unary {
                op: UnaryOp::Not | UnaryOp::Bang,
                expr,
            } => {
                invert = !invert;
                cur = *expr;
            }
            ExprKind::Compare {
                op: op @ (CmpOp::Eq | CmpOp::Ne),
                lhs,
                rhs,
            } => {
                let name = if matches!(ast.expr(*rhs).map(|(k, _)| k), Some(ExprKind::Null)) {
                    short_var_name(ast, *lhs)?
                } else if matches!(ast.expr(*lhs).map(|(k, _)| k), Some(ExprKind::Null)) {
                    short_var_name(ast, *rhs)?
                } else {
                    return None;
                };
                return Some((name, (*op == CmpOp::Ne) ^ invert));
            }
            ExprKind::Call { func, args }
                if func.package.is_none()
                    && func.path.len() == 1
                    && matches!(func.path[0].as_str(), "is_null" | "is_blank")
                    && args.len() == 1 =>
            {
                let CallArg::Expr(arg_id) = args[0] else {
                    return None;
                };
                return Some((short_var_name(ast, arg_id)?, invert));
            }
            _ => return None,
        }
    }
}

fn short_var_name(ast: &Ast, id: ExprId) -> Option<String> {
    match ast.expr(id)?.0 {
        ExprKind::Var(f) if f.package.is_none() && f.path.len() == 1 => Some(f.path[0].clone()),
        _ => None,
    }
}

fn pop_val(vals: &mut Vec<DtlType>) -> DtlType {
    vals.pop().unwrap_or(DtlType::Any)
}

fn format_func_name(func: &FuncName) -> String {
    let joined = func.path.join("::");
    match &func.package {
        Some(pkg) => format!("{pkg}:{joined}"),
        None => joined,
    }
}

fn matches_used_ns(full_name: &str, dot_ns: &str, colon_ns: &str, short: &str) -> bool {
    let after_pkg = full_name
        .split_once(':')
        .and_then(|(p, r)| (!r.starts_with(':') && !p.contains("::")).then_some(r))
        .unwrap_or(full_name);
    after_pkg
        .rsplit_once("::")
        .is_some_and(|(ns, leaf)| leaf == short && (ns == dot_ns || ns == colon_ns))
}

fn op_pos(lhs: Span, rhs: Span) -> Pos {
    if rhs.start.line == lhs.end.line && rhs.start.offset > lhs.end.offset {
        let pad = (rhs.start.offset - lhs.end.offset - 1) / 2;
        #[allow(
            clippy::cast_possible_truncation,
            reason = "source length is bounded well below u32::MAX bytes"
        )]
        Pos {
            line: lhs.end.line,
            column: lhs.end.column + pad as u32,
            offset: lhs.end.offset + pad,
        }
    } else {
        lhs.end
    }
}

fn levenshtein(a: &str, b: &str) -> usize {
    let b_chars: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b_chars.len()).collect();
    let mut curr = vec![0usize; b_chars.len() + 1];
    for (i, ac) in a.chars().enumerate() {
        curr[0] = i + 1;
        for (j, &bc) in b_chars.iter().enumerate() {
            curr[j + 1] = (prev[j + 1] + 1)
                .min(curr[j] + 1)
                .min(prev[j] + usize::from(ac != bc));
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b_chars.len()]
}

fn suggest_best(target: &str, candidates: impl IntoIterator<Item = String>) -> Option<String> {
    let max_dist = if target.chars().count() <= 4 { 1 } else { 2 };
    let sorted: BTreeSet<String> = candidates.into_iter().collect();
    let mut best: Option<(usize, String)> = None;
    for cand in sorted {
        let dist = levenshtein(target, &cand);
        if dist > 0 && dist <= max_dist && best.as_ref().is_none_or(|(d, _)| dist < *d) {
            best = Some((dist, cand));
        }
    }
    best.map(|(_, name)| name)
}

fn push_body(body: &LambdaBody, frames: &mut Vec<Frame<'_>>) {
    match body {
        LambdaBody::Expr(id) => frames.push(Frame::Expr(*id)),
        LambdaBody::Block(stmts) => frames.push(Frame::Block {
            stmts: stmts.clone(),
            idx: 0,
            has_value: false,
        }),
    }
}

fn pattern_exprs(pattern: &Pattern) -> Vec<ExprId> {
    match pattern {
        Pattern::Wildcard(_) => Vec::new(),
        Pattern::Compare { value, .. } | Pattern::Value(value) => vec![value.expr],
        Pattern::Range { start, end, .. } => vec![end.expr, start.expr],
    }
}

fn check_depth_stack(
    ast: &Ast,
    mut stack: Vec<(ExprId, usize)>,
    max_depth: usize,
    stage: CheckStage,
) -> Result<(), CheckError> {
    while let Some((id, depth)) = stack.pop() {
        if depth >= max_depth {
            return Err(CheckError {
                stage,
                kind: CheckErrorKind::TooDeep,
                pos: Pos {
                    line: 1,
                    column: 1,
                    offset: 0,
                },
                message: format!("expression depth exceeds maximum {max_depth}"),
                suggestion: None,
            });
        }
        if let Some((kind, _)) = ast.expr(id) {
            push_expr_children(ast, kind, depth + 1, &mut stack);
        }
    }
    Ok(())
}

fn push_expr_children(ast: &Ast, kind: &ExprKind, next: usize, stack: &mut Vec<(ExprId, usize)>) {
    match kind {
        ExprKind::Null
        | ExprKind::Unit
        | ExprKind::Bool(_)
        | ExprKind::Int(_)
        | ExprKind::Float { .. }
        | ExprKind::Var(_) => {}
        ExprKind::Text(parts) => stack.extend(parts.iter().filter_map(|p| {
            if let TextPart::Expr(e) = p {
                Some((*e, next))
            } else {
                None
            }
        })),
        ExprKind::Call { args, .. } => stack.extend(args.iter().map(|a| {
            (
                match a {
                    CallArg::Expr(e) | CallArg::Implicit { rhs: e, .. } => *e,
                },
                next,
            )
        })),
        ExprKind::Pipe { input, stage } => {
            stack.push((*input, next));
            match stage {
                PipeStage::Call { args, .. } => stack.extend(args.iter().map(|a| {
                    (
                        match a {
                            CallArg::Expr(e) | CallArg::Implicit { rhs: e, .. } => *e,
                        },
                        next,
                    )
                })),
                PipeStage::Expr(e) => stack.push((*e, next)),
            }
        }
        ExprKind::Binary { lhs, rhs, .. }
        | ExprKind::Compare { lhs, rhs, .. }
        | ExprKind::Index {
            base: lhs,
            index: rhs,
            ..
        }
        | ExprKind::LetIn {
            value: lhs,
            body: rhs,
            ..
        } => {
            stack.push((*lhs, next));
            stack.push((*rhs, next));
        }
        ExprKind::Unary { expr, .. }
        | ExprKind::Field { base: expr, .. }
        | ExprKind::Raise(expr)
        | ExprKind::Query(expr) => stack.push((*expr, next)),
        ExprKind::List(items) => stack.extend(items.iter().map(|i| {
            (
                match i {
                    ListItem::Expr(e) | ListItem::Spread(e) => *e,
                },
                next,
            )
        })),
        ExprKind::Object(entries) => stack.extend(entries.iter().filter_map(|e| match e {
            ObjectEntry::KeyValue { value, .. } | ObjectEntry::Spread(value) => {
                Some((*value, next))
            }
            ObjectEntry::Shorthand(_) => None,
        })),
        ExprKind::Lambda { body, .. } => push_body_children(ast, body, next, stack),
        ExprKind::If {
            cond,
            then_branch,
            else_branch,
        } => {
            stack.push((*cond, next));
            stack.push((*then_branch, next));
            stack.extend(else_branch.map(|e| (e, next)));
        }
        ExprKind::Match { scrutinee, arms } => {
            stack.push((*scrutinee, next));
            for arm in arms {
                stack.extend(pattern_exprs(&arm.pattern).into_iter().map(|e| (e, next)));
                stack.push((arm.body, next));
            }
        }
        ExprKind::Try { body, catch_branch } => {
            stack.push((*body, next));
            stack.extend(catch_branch.map(|e| (e, next)));
        }
        ExprKind::For { list, body, .. } => {
            stack.push((*list, next));
            push_body_children(ast, body, next, stack);
        }
    }
}

fn push_body_children(ast: &Ast, body: &LambdaBody, next: usize, stack: &mut Vec<(ExprId, usize)>) {
    match body {
        LambdaBody::Expr(e) => stack.push((*e, next)),
        LambdaBody::Block(stmts) => {
            for &sid in stmts {
                if let Some((
                    Stmt::Expr(e) | Stmt::Let { value: e, .. } | Stmt::Return { value: e, .. },
                    _,
                )) = ast.stmt(sid)
                {
                    stack.push((*e, next));
                }
            }
        }
    }
}

fn compute_helper_summary(
    entry_name: &str,
    helper_files: &BTreeMap<String, File>,
    host_fns: &BTreeMap<String, &HostFunctionSpec>,
) -> Option<FuncSummary> {
    let entry_file = helper_files.get(entry_name)?;
    let main_fn = entry_file
        .functions
        .iter()
        .find(|f| f.name.name == entry_name)
        .or_else(|| entry_file.functions.last())?;
    let typedefs: BTreeMap<&str, TypeId> = entry_file
        .typedefs
        .iter()
        .map(|t| (t.name.name.as_str(), t.ty))
        .collect();
    let mut effects = Effects::new();
    let mut visited = BTreeSet::new();
    let mut worklist = vec![entry_name.to_owned()];
    while let Some(cur_name) = worklist.pop() {
        if !visited.insert(cur_name.clone()) {
            continue;
        }
        let Some(file) = helper_files.get(&cur_name) else {
            continue;
        };
        let mut stack = Vec::new();
        for func in &file.functions {
            stack.extend(func.params.iter().filter_map(|p| p.default.map(|d| (d, 0))));
            push_body_children(&file.ast, &func.body, 0, &mut stack);
        }
        while let Some((eid, _)) = stack.pop() {
            let Some((kind, _)) = file.ast.expr(eid) else {
                continue;
            };
            match kind {
                ExprKind::Query(_) => effects.uses_query = true,
                ExprKind::Call { func, .. }
                | ExprKind::Pipe {
                    stage: PipeStage::Call { func, .. },
                    ..
                } => {
                    let name = format_func_name(func);
                    if name == "dataset::query" {
                        effects.uses_query = true;
                    } else if let Some(hf) = host_fns.get(&name) {
                        effects.stability = effects.stability.join(hf.stability);
                        effects.uses_outside |= hf.outside_service;
                    } else if helper_files.contains_key(&name) {
                        if !visited.contains(&name) {
                            worklist.push(name);
                        }
                    } else if let Some(sig) = lookup_builtin(&name) {
                        effects.stability = effects.stability.join(sig.stability);
                        effects.data_deps.extend(sig.data_dep);
                    }
                }
                _ => {}
            }
            push_expr_children(&file.ast, kind, 0, &mut stack);
        }
    }
    let (min_args, max_args) = fn_arity(main_fn);
    Some(FuncSummary {
        name: entry_name.to_owned(),
        min_args,
        max_args,
        ret: resolve_type_expr(&entry_file.ast, main_fn.ret, &typedefs),
        stability: effects.stability,
        uses_query: effects.uses_query,
        uses_outside_service: effects.uses_outside,
        data_deps: effects.data_deps,
    })
}

fn fn_arity(func: &Function) -> (usize, Option<usize>) {
    let min_args = func
        .params
        .iter()
        .filter(|p| !p.rest && p.default.is_none())
        .count();
    let max_args = (!func.params.iter().any(|p| p.rest)).then_some(func.params.len());
    (min_args, max_args)
}
