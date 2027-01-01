//! Static checking pass for standalone DTL expressions, files, and schema-typed expressions.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::error::Error;
use std::fmt;

use crate::builtins_sig::{
    BUILTINS, BuiltinSig, RetKind, builtin_allows_nested_json, has_decimal_float_mix,
    is_deprecated, lambda_param_tys, lookup_builtin, resolve_return,
};
use crate::types::{
    DataDep, DtlType, MAX_RECORD_DEPTH, MAX_RECORD_NODES, Stability, UseSite,
    coalesce_strict_compatible, decimal_compatible, elem_type_of, eq_compatible,
    extract_plain_string, is_decimal_float_pair, is_numeric_literal, ord_compatible,
    record_budget_stats, record_field_insert, resolve_type_expr, try_coalesce_types,
    try_merge_types,
};
use crate::{
    Ast, BinOp, CallArg, CmpOp, ExprId, ExprKind, File, FuncName, Function, Ident, LambdaBody,
    ListItem, MatchArm, ObjectEntry, Pattern, PipeStage, Pos, Span, Standalone, Stmt, StmtId,
    TextPart, TypeId, UnaryOp,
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

    fn merge(&mut self, other: &Self) {
        self.stability = self.stability.join(other.stability);
        self.uses_query |= other.uses_query;
        self.uses_outside |= other.uses_outside;
        self.data_deps.extend(other.data_deps.iter().copied());
    }
}

#[derive(Clone)]
struct FuncSummary {
    name: String,
    min_args: usize,
    max_args: Option<usize>,
    ret: DtlType,
    effects: Effects,
    used_functions: BTreeSet<String>,
}

struct DirectHelper<'a> {
    name: String,
    min_args: usize,
    max_args: Option<usize>,
    ret: DtlType,
    effects: Effects,
    deps: Vec<(String, &'a File)>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct ScopeId(usize);

enum ScopeBinding {
    Var(DtlType),
    Lambda(DtlType, LocalLambda),
}

struct ScopeNode {
    parent: Option<ScopeId>,
    name: String,
    binding: ScopeBinding,
}

#[derive(Clone)]
struct LocalLambda {
    body_id: ExprId,
    params: Vec<String>,
    body: LambdaBody,
    captured_scope: Option<ScopeId>,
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

type MemoKey = (Option<ScopeId>, ExprId, Vec<DtlType>);

struct SavedEnv {
    vars: BTreeMap<String, DtlType>,
    lambdas: BTreeMap<String, LocalLambda>,
    declared: BTreeSet<String>,
    scope: Option<ScopeId>,
    uses_len: usize,
    memo_key: MemoKey,
}

struct CallState<'a> {
    resolved: ResolvedCall<'a>,
    pipe_input: Option<ExprId>,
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
    },
    RestoreScope {
        undo_mark: usize,
        uses_len: usize,
        scope: Option<ScopeId>,
        prev_declared: Option<BTreeSet<String>>,
    },
    ExitLambda(Box<SavedEnv>),
    Discard,
    RecordTop(ExprId),
    PopPushAny(ExprId),
    MergeTwo(ExprId),
    PopPushConst(ExprId, DtlType),
    TruncateConst(usize, ExprId, DtlType),
    Op(OpFrame),
    Mid(MidFrame),
    Tail(TailFrame<'a>),
}

enum OpFrame {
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
        base_id: ExprId,
        name: String,
        optional: bool,
        id: ExprId,
        span: Span,
    },
    IndexBase {
        base_id: ExprId,
        index: ExprId,
        optional: bool,
        id: ExprId,
        span: Span,
    },
    IndexDone {
        base_id: ExprId,
        index: ExprId,
        optional: bool,
        id: ExprId,
        span: Span,
    },
}

enum ObjItem {
    KeyValue(String),
    Spread,
    Shorthand(String, DtlType),
}

enum MidFrame {
    ListDone {
        spread_flags: Vec<bool>,
        id: ExprId,
    },
    ObjectDone {
        entries: Vec<ObjItem>,
        expr_count: usize,
        id: ExprId,
    },
    TextDone {
        count: usize,
        id: ExprId,
        span: Span,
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
}

enum TailFrame<'a> {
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
        input: ExprId,
        stage: PipeStage,
        id: ExprId,
    },
    CallNext(Box<CallState<'a>>),
    CallArgDone(Box<CallState<'a>>),
    CallDone(Box<CallState<'a>>),
}

enum ScanItem {
    Expr(ExprId),
    Block { stmts: Vec<StmtId>, idx: usize },
    Stmt(StmtId),
    TruncateUses(usize),
}

struct Checker<'a> {
    ast: &'a Ast,
    mode: Mode,
    max_depth: usize,
    empty_totals_null: bool,
    host_fns: BTreeMap<String, &'a HostFunctionSpec>,
    raw_helper_files: &'a BTreeMap<String, File>,
    direct_helpers: BTreeMap<String, Option<DirectHelper<'a>>>,
    helper_summaries: BTreeMap<String, Option<FuncSummary>>,
    local_helpers: BTreeMap<String, FuncSummary>,
    vars: BTreeMap<String, DtlType>,
    lambdas: BTreeMap<String, LocalLambda>,
    scopes: Vec<ScopeNode>,
    current_scope: Option<ScopeId>,
    lambda_memo: HashMap<MemoKey, DtlType>,
    lambda_call_depth: usize,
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
    let max_depth = eff_depth(opts.max_depth);
    check_depth_stack(
        &expr.ast,
        vec![(expr.root, 0)],
        max_depth,
        CheckStage::Check,
    )?;
    let mut checker = Checker::new(&expr.ast, Mode::Standalone, max_depth, opts);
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
    let max_depth = eff_depth(opts.max_depth);
    let mut roots = Vec::new();
    for func in &file.functions {
        roots.extend(func.params.iter().filter_map(|p| p.default.map(|d| (d, 0))));
        push_body_children(&file.ast, &func.body, 0, &mut roots);
    }
    check_depth_stack(&file.ast, roots, max_depth, CheckStage::Check)?;
    let typedefs: BTreeMap<&str, TypeId> = file
        .typedefs
        .iter()
        .map(|t| (t.name.name.as_str(), t.ty))
        .collect();
    let mut checker = Checker::new(&file.ast, Mode::File, max_depth, opts);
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
        checker.effects = summary.effects;
        checker.used_functions = summary.used_functions;
        ty
    } else {
        checker.effects = Effects::new();
        checker.used_functions.clear();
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
    let max_depth = eff_depth(opts.max_depth);
    check_depth_stack(&expr.ast, vec![(expr.root, 0)], max_depth, CheckStage::Save)?;
    let mut checker = Checker::new(&expr.ast, Mode::Schema(site), max_depth, opts);
    for col in columns {
        checker.bind_var_in_arena(col.name.clone(), col.ty.clone());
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
    fn new(ast: &'a Ast, mode: Mode, max_depth: usize, opts: &'a CheckOptions) -> Self {
        let host_fns: BTreeMap<String, &'a HostFunctionSpec> = opts
            .host_functions
            .iter()
            .map(|h| (h.name.clone(), h))
            .collect();
        Self {
            ast,
            mode,
            max_depth,
            empty_totals_null: opts.empty_totals_null,
            host_fns,
            raw_helper_files: &opts.helper_files,
            direct_helpers: BTreeMap::new(),
            helper_summaries: BTreeMap::new(),
            local_helpers: BTreeMap::new(),
            vars: BTreeMap::new(),
            lambdas: BTreeMap::new(),
            scopes: Vec::new(),
            current_scope: None,
            lambda_memo: HashMap::new(),
            lambda_call_depth: 0,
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
        let (undo_mark, uses_len, scope) = (self.undo.len(), self.uses.len(), self.current_scope);
        let prev_declared = std::mem::take(&mut self.block_declared);
        let prev_used = std::mem::take(&mut self.used_functions);
        self.effects = Effects::new();
        for p in &func.params {
            if let Some(d) = p.default {
                self.mode = Mode::Standalone;
                self.eval_root(d)?;
                self.mode = Mode::File;
            }
            if p.name.name == "global" || !self.block_declared.insert(p.name.name.clone()) {
                return Err(self.err(
                    CheckErrorKind::DuplicateVariable,
                    p.name.span.start,
                    format!("duplicate parameter '{}'", p.name.name),
                    None,
                ));
            }
            self.bind_non_lambda(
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
            effects: std::mem::replace(&mut self.effects, Effects::new()),
            used_functions: std::mem::replace(&mut self.used_functions, prev_used),
        };
        self.restore_scope(undo_mark, uses_len, scope, Some(prev_declared));
        Ok((ty, summary))
    }

    fn push_block_scope(&mut self, frames: &mut Vec<Frame<'a>>) {
        let (undo_mark, uses_len, scope) = (self.undo.len(), self.uses.len(), self.current_scope);
        let prev_declared = std::mem::take(&mut self.block_declared);
        frames.push(Frame::RestoreScope {
            undo_mark,
            uses_len,
            scope,
            prev_declared: Some(prev_declared),
        });
    }

    fn push_inner_scope(&mut self, frames: &mut Vec<Frame<'a>>) {
        frames.push(Frame::RestoreScope {
            undo_mark: self.undo.len(),
            uses_len: self.uses.len(),
            scope: self.current_scope,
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

    fn bind_var_in_arena(&mut self, name: String, ty: DtlType) {
        let id = ScopeId(self.scopes.len());
        self.scopes.push(ScopeNode {
            parent: self.current_scope,
            name: name.clone(),
            binding: ScopeBinding::Var(ty.clone()),
        });
        self.current_scope = Some(id);
        self.vars.insert(name, ty);
    }

    fn bind_non_lambda(&mut self, name: String, ty: DtlType) {
        let id = ScopeId(self.scopes.len());
        self.scopes.push(ScopeNode {
            parent: self.current_scope,
            name: name.clone(),
            binding: ScopeBinding::Var(ty.clone()),
        });
        self.current_scope = Some(id);
        let prev = self.vars.insert(name.clone(), ty);
        self.undo.push(Undo::Var(name.clone(), prev));
        if let Some(prev_lam) = self.lambdas.remove(&name) {
            self.undo.push(Undo::Lambda(name, Some(prev_lam)));
        }
    }

    fn bind_with_lambda(&mut self, name: String, ty: DtlType, lam: LocalLambda) {
        let id = ScopeId(self.scopes.len());
        self.scopes.push(ScopeNode {
            parent: self.current_scope,
            name: name.clone(),
            binding: ScopeBinding::Lambda(ty.clone(), lam.clone()),
        });
        self.current_scope = Some(id);
        let prev_var = self.vars.insert(name.clone(), ty);
        self.undo.push(Undo::Var(name.clone(), prev_var));
        let prev_lam = self.lambdas.insert(name.clone(), lam);
        self.undo.push(Undo::Lambda(name, prev_lam));
    }

    fn bind_param_list(&mut self, params: &[Ident], tys: &[DtlType]) -> Result<(), CheckError> {
        for (i, p) in params.iter().enumerate() {
            if p.name == "global" || !self.block_declared.insert(p.name.clone()) {
                return Err(self.err(
                    CheckErrorKind::DuplicateVariable,
                    p.span.start,
                    format!("duplicate parameter '{}'", p.name),
                    None,
                ));
            }
            self.bind_non_lambda(p.name.clone(), tys.get(i).cloned().unwrap_or(DtlType::Any));
        }
        Ok(())
    }

    fn restore_scope(
        &mut self,
        undo_mark: usize,
        uses_len: usize,
        scope: Option<ScopeId>,
        prev_declared: Option<BTreeSet<String>>,
    ) {
        for entry in self.undo.drain(undo_mark..).rev() {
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
        self.uses.truncate(uses_len);
        self.current_scope = scope;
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
                Frame::Block { stmts, idx } => self.step_block(stmts, idx, frames, vals),
                Frame::RestoreScope {
                    undo_mark,
                    uses_len,
                    scope,
                    prev_declared,
                } => self.restore_scope(undo_mark, uses_len, scope, prev_declared),
                Frame::ExitLambda(env) => {
                    let res = vals.last().cloned().unwrap_or(DtlType::Any);
                    self.lambda_memo.insert(env.memo_key, res);
                    self.vars = env.vars;
                    self.lambdas = env.lambdas;
                    self.block_declared = env.declared;
                    self.current_scope = env.scope;
                    self.uses.truncate(env.uses_len);
                    self.lambda_call_depth = self.lambda_call_depth.saturating_sub(1);
                }
                Frame::Discard => {
                    vals.pop();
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
                    let span = self.ast.expr_span(id);
                    if self.mode.site().is_some() && is_decimal_float_pair(&a, &b) {
                        return Err(self.err(
                            CheckErrorKind::TypeMismatch,
                            span.start,
                            "cannot mix decimal with float".to_owned(),
                            None,
                        ));
                    }
                    let merged = self.merge_two_checked(a, b, span.start)?;
                    self.record_and_push(id, merged, vals);
                }
                Frame::PopPushConst(id, ty) => {
                    vals.pop();
                    self.record_and_push(id, ty, vals);
                }
                Frame::TruncateConst(count, id, ty) => {
                    vals.truncate(vals.len().saturating_sub(count));
                    self.record_and_push(id, ty, vals);
                }
                Frame::Op(op) => self.step_op_frame(op, frames, vals)?,
                Frame::Mid(mid) => self.step_mid_frame(mid, frames, vals)?,
                Frame::Tail(tail) => self.step_tail_frame(tail, frames, vals)?,
            }
        }
        Ok(())
    }

    fn step_op_frame(
        &mut self,
        op_frame: OpFrame,
        frames: &mut Vec<Frame<'a>>,
        vals: &mut Vec<DtlType>,
    ) -> Result<(), CheckError> {
        match op_frame {
            OpFrame::BinLhs { op, lhs, rhs, id } => {
                self.step_bin_lhs(op, lhs, rhs, id, frames, vals)?;
            }
            OpFrame::BinDone { op, lhs, rhs, id } => {
                let (r, l) = (pop_val(vals), pop_val(vals));
                let res = self.check_binary(op, lhs, rhs, l, r)?;
                self.record_and_push(id, res, vals);
            }
            OpFrame::CmpLhs { op, lhs, rhs, id } => {
                frames.push(Frame::Op(OpFrame::CmpDone { op, lhs, rhs, id }));
                frames.push(Frame::Expr(rhs));
            }
            OpFrame::CmpDone { op, lhs, rhs, id } => {
                let (r, l) = (pop_val(vals), pop_val(vals));
                let res = self.check_compare(op, lhs, rhs, &l, &r)?;
                self.record_and_push(id, res, vals);
            }
            OpFrame::UnaryDone { op, id, span } => {
                let ty = pop_val(vals);
                let res = self.check_unary(op, ty, span.start)?;
                self.record_and_push(id, res, vals);
            }
            OpFrame::FieldDone {
                base_id,
                name,
                optional,
                id,
                span,
            } => {
                let base = pop_val(vals);
                let opt = optional || is_optional_chain(self.ast, base_id);
                let res = self.check_field(&base, &name, opt, span.start)?;
                self.record_and_push(id, res, vals);
            }
            OpFrame::IndexBase {
                base_id,
                index,
                optional,
                id,
                span,
            } => {
                frames.push(Frame::Op(OpFrame::IndexDone {
                    base_id,
                    index,
                    optional,
                    id,
                    span,
                }));
                frames.push(Frame::Expr(index));
            }
            OpFrame::IndexDone {
                base_id,
                index,
                optional,
                id,
                span,
            } => {
                let (idx_ty, base) = (pop_val(vals), pop_val(vals));
                let opt = optional || is_optional_chain(self.ast, base_id);
                let res = self.check_index(&base, &idx_ty, index, opt, span.start)?;
                self.record_and_push(id, res, vals);
            }
        }
        Ok(())
    }

    fn step_block(
        &self,
        stmts: Vec<StmtId>,
        idx: usize,
        frames: &mut Vec<Frame<'a>>,
        vals: &mut Vec<DtlType>,
    ) {
        if let Some(&stmt_id) = stmts.get(idx) {
            let stmt = self.ast.stmt_at(stmt_id).0;
            let is_expr = matches!(stmt, Stmt::Expr(_));
            let is_ret = matches!(stmt, Stmt::Return { .. });
            if idx + 1 < stmts.len() && !is_ret {
                frames.push(Frame::Block {
                    stmts,
                    idx: idx + 1,
                });
                if is_expr {
                    frames.push(Frame::Discard);
                }
            } else if !is_expr && !is_ret {
                vals.push(DtlType::Null);
            }
            frames.push(Frame::Stmt(stmt_id));
        } else {
            vals.push(DtlType::Null);
        }
    }

    fn step_mid_frame(
        &mut self,
        mid: MidFrame,
        frames: &mut Vec<Frame<'a>>,
        vals: &mut Vec<DtlType>,
    ) -> Result<(), CheckError> {
        match mid {
            MidFrame::ListDone { spread_flags, id } => {
                let start = vals.len().saturating_sub(spread_flags.len());
                let pos = self.ast.expr_span(id).start;
                let mut elem: Option<DtlType> = None;
                for (ty, spread) in vals.drain(start..).zip(spread_flags) {
                    if spread && self.mode.site().is_some() && ty.is_nullable() {
                        return Err(self.err(
                            CheckErrorKind::MayBeEmpty,
                            pos,
                            "list spread may be empty".to_owned(),
                            None,
                        ));
                    }
                    let next = if spread { elem_type_of(&ty) } else { ty };
                    elem = Some(match elem {
                        None => next,
                        Some(prev) => self.merge_two_checked(prev, next, pos)?,
                    });
                }
                self.record_and_push(
                    id,
                    DtlType::Array(Box::new(elem.unwrap_or(DtlType::Any))),
                    vals,
                );
            }
            MidFrame::ObjectDone {
                entries,
                expr_count,
                id,
            } => self.step_object_done(entries, expr_count, id, vals)?,
            MidFrame::TextDone { count, id, span } => {
                let start = vals.len().saturating_sub(count);
                for ty in vals.drain(start..) {
                    self.check_value_escape(&ty, span.start, "text interpolation")?;
                }
                self.record_and_push(id, DtlType::String, vals);
            }
            MidFrame::LetDone {
                name,
                value,
                body,
                span,
            } => self.step_let_done(name, value, body, span, frames, vals)?,
            MidFrame::IfCond {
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
                frames.push(Frame::Mid(MidFrame::IfThen {
                    else_b,
                    id,
                    guard: guard.clone(),
                }));
                if let Some((ref name, true)) = guard {
                    self.push_narrowed(name, frames);
                }
                frames.push(Frame::Expr(then_b));
            }
            MidFrame::IfThen { else_b, id, guard } => {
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
        }
        Ok(())
    }

    fn step_object_done(
        &mut self,
        entries: Vec<ObjItem>,
        expr_count: usize,
        id: ExprId,
        vals: &mut Vec<DtlType>,
    ) -> Result<(), CheckError> {
        let pos = self.ast.expr_span(id).start;
        let start = vals.len().saturating_sub(expr_count);
        let drained: Vec<DtlType> = vals.drain(start..).collect();
        let mut iter = drained.into_iter();
        let mut fields = Vec::new();
        let mut counts = Vec::new();
        let mut total_nodes = 1usize;
        let mut saw_opaque_spread = false;
        let mut saw_json_spread = false;
        for entry in entries {
            let (k, opt, ty) = match entry {
                ObjItem::KeyValue(k) => (k, false, iter.next().unwrap_or(DtlType::Any)),
                ObjItem::Shorthand(k, ty) => (k, false, ty),
                ObjItem::Spread => {
                    let sp_ty = iter.next().unwrap_or(DtlType::Any);
                    if sp_ty.is_nullable() {
                        return Err(self.err(
                            CheckErrorKind::MayBeEmpty,
                            pos,
                            "spread value may be empty".to_owned(),
                            None,
                        ));
                    }
                    if sp_ty.contains_bytes() {
                        return Err(self.err(
                            CheckErrorKind::TypeMismatch,
                            pos,
                            "bytes does not support object spread".to_owned(),
                            None,
                        ));
                    }
                    if sp_ty.contains_json() {
                        saw_json_spread = true;
                    } else if let DtlType::Record(sf) = sp_ty {
                        for (k, opt, fty) in sf {
                            if !record_field_insert(
                                &mut fields,
                                &mut counts,
                                &mut total_nodes,
                                k,
                                opt,
                                fty,
                            ) {
                                return Err(self.record_too_deep(pos));
                            }
                        }
                    } else {
                        saw_opaque_spread = true;
                    }
                    continue;
                }
            };
            if !record_field_insert(&mut fields, &mut counts, &mut total_nodes, k, opt, ty) {
                return Err(self.record_too_deep(pos));
            }
        }
        let out = if saw_json_spread {
            DtlType::Json
        } else if saw_opaque_spread
            && !fields
                .iter()
                .any(|(_, _, t)| t.contains_json() || t.contains_bytes() || t.is_nullable())
        {
            DtlType::Object
        } else {
            DtlType::Record(fields)
        };
        self.record_and_push(id, out, vals);
        Ok(())
    }

    fn step_tail_frame(
        &mut self,
        tail: TailFrame<'a>,
        frames: &mut Vec<Frame<'a>>,
        vals: &mut Vec<DtlType>,
    ) -> Result<(), CheckError> {
        match tail {
            TailFrame::MatchDone { count, id } => {
                let start = vals.len().saturating_sub(count);
                let mut acc: Option<DtlType> = None;
                let span = self.ast.expr_span(id);
                for ty in vals.drain(start..) {
                    acc = Some(match acc {
                        None => ty,
                        Some(prev) => {
                            if self.mode.site().is_some() && is_decimal_float_pair(&prev, &ty) {
                                return Err(self.err(
                                    CheckErrorKind::TypeMismatch,
                                    span.start,
                                    "cannot mix decimal with float".to_owned(),
                                    None,
                                ));
                            }
                            self.merge_two_checked(prev, ty, span.start)?
                        }
                    });
                }
                self.record_and_push(id, acc.unwrap_or(DtlType::Null), vals);
            }
            TailFrame::TryBody { catch_b, id } => {
                if let Some(catch_id) = catch_b {
                    frames.push(Frame::MergeTwo(id));
                    frames.push(Frame::Expr(catch_id));
                } else {
                    let ty = pop_val(vals);
                    self.record_and_push(id, ty.make_nullable(), vals);
                }
            }
            TailFrame::ForList {
                item,
                index,
                body,
                id,
            } => self.step_for_list(item, index, &body, id, frames, vals)?,
            TailFrame::ForDone(id) => {
                let ty = pop_val(vals);
                self.record_and_push(id, DtlType::Array(Box::new(ty)), vals);
            }
            TailFrame::PipeIn { input, stage, id } => {
                self.step_pipe_in(input, stage, id, frames, vals)?;
            }
            TailFrame::CallNext(state) => self.step_call_next(state, frames)?,
            TailFrame::CallArgDone(mut state) => {
                let ty = pop_val(vals);
                state.arg_tys.push(
                    if matches!(state.args.get(state.idx), Some(CallArg::Implicit { .. })) {
                        DtlType::Function
                    } else {
                        ty
                    },
                );
                state.idx += 1;
                frames.push(Frame::Tail(TailFrame::CallNext(state)));
            }
            TailFrame::CallDone(state) => {
                self.step_finish_call(
                    state.resolved,
                    state.pipe_input,
                    &state.args,
                    &state.arg_tys,
                    state.span,
                    state.id,
                    frames,
                    vals,
                )?;
            }
        }
        Ok(())
    }

    fn step_let_done(
        &mut self,
        name: Ident,
        value: ExprId,
        body: Option<ExprId>,
        span: Span,
        frames: &mut Vec<Frame<'a>>,
        vals: &mut Vec<DtlType>,
    ) -> Result<(), CheckError> {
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
        if let Some(lam) = self.extract_local_lambda(value) {
            self.bind_with_lambda(name.name, ty, lam);
        } else {
            self.bind_non_lambda(name.name, ty);
        }
        Ok(())
    }

    fn step_for_list(
        &mut self,
        item: Ident,
        index: Option<Ident>,
        body: &LambdaBody,
        id: ExprId,
        frames: &mut Vec<Frame<'a>>,
        vals: &mut Vec<DtlType>,
    ) -> Result<(), CheckError> {
        let list_ty = pop_val(vals);
        let elem_ty = if self.mode.site().is_some() {
            elem_type_of(&list_ty)
        } else {
            DtlType::Any
        };
        frames.push(Frame::Tail(TailFrame::ForDone(id)));
        self.push_block_scope(frames);
        if item.name == "global" {
            return Err(self.err(
                CheckErrorKind::DuplicateVariable,
                item.span.start,
                "cannot redefine 'global'".to_owned(),
                None,
            ));
        }
        self.block_declared.insert(item.name.clone());
        self.bind_non_lambda(item.name, elem_ty);
        if let Some(idx) = index {
            if idx.name == "global" || !self.block_declared.insert(idx.name.clone()) {
                return Err(self.err(
                    CheckErrorKind::DuplicateVariable,
                    idx.span.start,
                    format!("duplicate loop binding '{}'", idx.name),
                    None,
                ));
            }
            self.bind_non_lambda(idx.name, DtlType::Int);
        }
        push_body(body, frames);
        Ok(())
    }

    fn step_pipe_in(
        &mut self,
        input: ExprId,
        stage: PipeStage,
        id: ExprId,
        frames: &mut Vec<Frame<'a>>,
        vals: &mut Vec<DtlType>,
    ) -> Result<(), CheckError> {
        let input_ty = pop_val(vals);
        match stage {
            PipeStage::Call { func, args, span } => {
                let resolved = self.resolve_call(&func, 1 + args.len())?;
                frames.push(Frame::Tail(TailFrame::CallNext(Box::new(CallState {
                    resolved,
                    pipe_input: Some(input),
                    args,
                    idx: 0,
                    arg_tys: vec![input_ty],
                    span,
                    id,
                }))));
            }
            PipeStage::Expr(stage_expr) => {
                let kind = self.ast.expr_at(stage_expr).0;
                if let ExprKind::Lambda { params, body } = kind {
                    self.expr_types[stage_expr.0 as usize] = DtlType::Function;
                    frames.push(Frame::RecordTop(id));
                    self.push_block_scope(frames);
                    self.bind_param_list(params, &[input_ty])?;
                    push_body(body, frames);
                } else if let ExprKind::Var(fn_name) = kind
                    && fn_name.package.is_none()
                    && fn_name.path.len() == 1
                    && let Some(lam) = self.lambdas.get(&fn_name.path[0]).cloned()
                {
                    self.expr_types[stage_expr.0 as usize] = DtlType::Function;
                    self.invoke_local_lambda(&lam, &[input_ty], id, frames, vals)?;
                } else {
                    if self.mode.site().is_some() {
                        let pos = self.ast.expr_span(stage_expr).start;
                        self.check_value_escape(&input_ty, pos, "pipe stage")?;
                        if input_ty.is_nullable() {
                            return Err(self.err(
                                CheckErrorKind::MayBeEmpty,
                                pos,
                                "piped value may be empty".to_owned(),
                                None,
                            ));
                        }
                    }
                    frames.push(Frame::PopPushAny(id));
                    frames.push(Frame::Expr(stage_expr));
                }
            }
        }
        Ok(())
    }

    fn step_call_next(
        &mut self,
        state: Box<CallState<'a>>,
        frames: &mut Vec<Frame<'a>>,
    ) -> Result<(), CheckError> {
        let Some(arg) = state.args.get(state.idx).cloned() else {
            frames.push(Frame::Tail(TailFrame::CallDone(state)));
            return Ok(());
        };
        let param_tys = match (&state.resolved, self.mode.site()) {
            (ResolvedCall::Builtin(sig), Some(_)) => lambda_param_tys(sig, &state.arg_tys),
            _ => None,
        };
        frames.push(Frame::Tail(TailFrame::CallArgDone(state)));
        match arg {
            CallArg::Expr(arg_id) => {
                if let Some(ptys) = param_tys
                    && let Some((params, body)) = self.as_lambda(arg_id)
                {
                    self.push_block_scope(frames);
                    self.bind_param_list(&params, &ptys)?;
                    push_body(&body, frames);
                } else {
                    frames.push(Frame::Expr(arg_id));
                }
            }
            CallArg::Implicit { rhs, .. } => frames.push(Frame::Expr(rhs)),
        }
        Ok(())
    }

    fn record_and_push(&mut self, id: ExprId, ty: DtlType, vals: &mut Vec<DtlType>) {
        self.expr_types[id.0 as usize] = ty.clone();
        vals.push(ty);
    }

    fn push_narrowed(&mut self, name: &str, frames: &mut Vec<Frame<'a>>) {
        if let Some(DtlType::Nullable(inner)) = self.vars.get(name).cloned() {
            self.push_inner_scope(frames);
            self.bind_non_lambda(name.to_owned(), *inner);
        }
    }

    fn step_expr(
        &mut self,
        id: ExprId,
        frames: &mut Vec<Frame<'a>>,
        vals: &mut Vec<DtlType>,
    ) -> Result<(), CheckError> {
        let (kind, span) = self.ast.expr_at(id);
        match kind {
            ExprKind::Null | ExprKind::Unit => self.record_and_push(id, DtlType::Null, vals),
            ExprKind::Bool(_) => self.record_and_push(id, DtlType::Bool, vals),
            ExprKind::Int(_) => self.record_and_push(id, DtlType::Int, vals),
            ExprKind::Float { .. } => self.record_and_push(id, DtlType::Float, vals),
            ExprKind::Text(parts) => step_text(id, span, parts, frames),
            ExprKind::Var(fn_name) => {
                let ty = self.read_var(fn_name)?;
                self.record_and_push(id, ty, vals);
            }
            ExprKind::Call { func, args } => self.step_call(id, span, func, args, frames)?,
            ExprKind::Pipe { input, stage } => step_pipe(id, *input, stage, frames),
            ExprKind::Binary { op, lhs, rhs } => {
                frames.push(Frame::Op(OpFrame::BinLhs {
                    op: *op,
                    lhs: *lhs,
                    rhs: *rhs,
                    id,
                }));
                frames.push(Frame::Expr(*lhs));
            }
            ExprKind::Compare { op, lhs, rhs } => {
                frames.push(Frame::Op(OpFrame::CmpLhs {
                    op: *op,
                    lhs: *lhs,
                    rhs: *rhs,
                    id,
                }));
                frames.push(Frame::Expr(*lhs));
            }
            ExprKind::Unary { op, expr } => {
                frames.push(Frame::Op(OpFrame::UnaryDone { op: *op, id, span }));
                frames.push(Frame::Expr(*expr));
            }
            ExprKind::Field {
                base,
                name,
                optional,
            } => step_field(id, span, *base, name, *optional, frames),
            ExprKind::Index {
                base,
                index,
                optional,
            } => step_index(id, span, *base, *index, *optional, frames),
            ExprKind::List(items) => step_list(id, items, frames),
            ExprKind::Object(entries) => self.step_object(id, entries, frames)?,
            ExprKind::Lambda { params, body } => self.step_lambda(id, params, body, frames)?,
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => step_if(id, *cond, *then_branch, *else_branch, frames),
            ExprKind::Match { scrutinee, arms } => {
                self.step_match(id, span, *scrutinee, arms, frames)?;
            }
            ExprKind::Try { body, catch_branch } => {
                frames.push(Frame::Tail(TailFrame::TryBody {
                    catch_b: *catch_branch,
                    id,
                }));
                frames.push(Frame::Expr(*body));
            }
            ExprKind::Raise(inner) => {
                frames.push(Frame::PopPushAny(id));
                frames.push(Frame::Expr(*inner));
            }
            ExprKind::LetIn { name, value, body } => {
                self.step_let_in(id, name, *value, *body, frames)?;
            }
            ExprKind::For {
                item,
                index,
                list,
                body,
            } => {
                frames.push(Frame::Tail(TailFrame::ForList {
                    item: item.clone(),
                    index: index.clone(),
                    body: body.clone(),
                    id,
                }));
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
        }
        Ok(())
    }

    fn step_call(
        &mut self,
        id: ExprId,
        span: Span,
        func: &FuncName,
        args: &[CallArg],
        frames: &mut Vec<Frame<'a>>,
    ) -> Result<(), CheckError> {
        let resolved = self.resolve_call(func, args.len())?;
        frames.push(Frame::Tail(TailFrame::CallNext(Box::new(CallState {
            resolved,
            pipe_input: None,
            args: args.to_vec(),
            idx: 0,
            arg_tys: Vec::with_capacity(args.len()),
            span,
            id,
        }))));
        Ok(())
    }

    fn step_object(
        &mut self,
        id: ExprId,
        entries: &[ObjectEntry],
        frames: &mut Vec<Frame<'a>>,
    ) -> Result<(), CheckError> {
        let mut exprs = Vec::new();
        let mut items = Vec::new();
        for entry in entries {
            match entry {
                ObjectEntry::KeyValue { key, value, .. } => {
                    items.push(ObjItem::KeyValue(key.clone()));
                    exprs.push(*value);
                }
                ObjectEntry::Spread(value) => {
                    items.push(ObjItem::Spread);
                    exprs.push(*value);
                }
                ObjectEntry::Shorthand(ident) => {
                    let ty = self.read_short_name(&ident.name, ident.span.start)?;
                    items.push(ObjItem::Shorthand(ident.name.clone(), ty));
                }
            }
        }
        if self.mode.site().is_some() {
            frames.push(Frame::Mid(MidFrame::ObjectDone {
                entries: items,
                expr_count: exprs.len(),
                id,
            }));
        } else {
            frames.push(Frame::TruncateConst(exprs.len(), id, DtlType::Object));
        }
        frames.extend(exprs.into_iter().rev().map(Frame::Expr));
        Ok(())
    }

    fn step_lambda(
        &mut self,
        id: ExprId,
        params: &[Ident],
        body: &LambdaBody,
        frames: &mut Vec<Frame<'a>>,
    ) -> Result<(), CheckError> {
        frames.push(Frame::PopPushAny(id));
        self.push_block_scope(frames);
        let any_tys = vec![DtlType::Any; params.len()];
        self.bind_param_list(params, &any_tys)?;
        push_body(body, frames);
        Ok(())
    }

    fn step_match(
        &self,
        id: ExprId,
        span: Span,
        scrutinee: ExprId,
        arms: &[MatchArm],
        frames: &mut Vec<Frame<'a>>,
    ) -> Result<(), CheckError> {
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
        frames.push(Frame::Tail(TailFrame::MatchDone {
            count: arms.len(),
            id,
        }));
        for arm in arms.iter().rev() {
            frames.push(Frame::Expr(arm.body));
            for pe in pattern_exprs(&arm.pattern) {
                frames.push(Frame::Discard);
                frames.push(Frame::Expr(pe));
            }
        }
        frames.push(Frame::Discard);
        frames.push(Frame::Expr(scrutinee));
        Ok(())
    }

    fn step_let_in(
        &self,
        id: ExprId,
        name: &Ident,
        value: ExprId,
        body: ExprId,
        frames: &mut Vec<Frame<'a>>,
    ) -> Result<(), CheckError> {
        if name.name == "global" {
            return Err(self.err(
                CheckErrorKind::DuplicateVariable,
                name.span.start,
                "cannot redefine 'global'".to_owned(),
                None,
            ));
        }
        frames.push(Frame::RecordTop(id));
        frames.push(Frame::Mid(MidFrame::LetDone {
            name: name.clone(),
            value,
            body: Some(body),
            span: name.span,
        }));
        frames.push(Frame::Expr(value));
        Ok(())
    }

    fn step_stmt(&mut self, id: StmtId, frames: &mut Vec<Frame<'a>>) {
        let (stmt, span) = self.ast.stmt_at(id);
        match stmt {
            Stmt::Expr(expr_id) => frames.push(Frame::Expr(*expr_id)),
            Stmt::Let { name, value, .. } => {
                frames.push(Frame::Mid(MidFrame::LetDone {
                    name: name.clone(),
                    value: *value,
                    body: None,
                    span,
                }));
                frames.push(Frame::Expr(*value));
            }
            Stmt::Use { segments, .. } => self.uses.push(segments.clone()),
            Stmt::Return { value, .. } => frames.push(Frame::Expr(*value)),
        }
    }

    fn step_bin_lhs(
        &mut self,
        op: BinOp,
        lhs: ExprId,
        rhs: ExprId,
        id: ExprId,
        frames: &mut Vec<Frame<'a>>,
        vals: &mut [DtlType],
    ) -> Result<(), CheckError> {
        frames.push(Frame::Op(OpFrame::BinDone { op, lhs, rhs, id }));
        if self.mode.site().is_some() && matches!(op, BinOp::And | BinOp::Or) {
            let lhs_ty = vals.last().cloned().unwrap_or(DtlType::Any);
            self.require_condition(&lhs_ty, self.ast.expr_span(lhs).start)?;
            if let Some((name, when_true)) = extract_null_guard(self.ast, lhs)
                && ((op == BinOp::And && when_true) || (op == BinOp::Or && !when_true))
            {
                self.push_narrowed(&name, frames);
            }
        }
        frames.push(Frame::Expr(rhs));
        Ok(())
    }

    fn invoke_local_lambda(
        &mut self,
        lam: &LocalLambda,
        arg_tys: &[DtlType],
        id: ExprId,
        frames: &mut Vec<Frame<'a>>,
        vals: &mut Vec<DtlType>,
    ) -> Result<(), CheckError> {
        if self.mode.site().is_none() {
            self.record_and_push(id, DtlType::Any, vals);
            return Ok(());
        }
        let pos = self.ast.expr_span(id).start;
        for arg_ty in arg_tys {
            self.ensure_record_budget(arg_ty, pos)?;
        }
        let memo_key = (lam.captured_scope, lam.body_id, arg_tys.to_vec());
        if let Some(cached) = self.lambda_memo.get(&memo_key).cloned() {
            self.record_and_push(id, cached, vals);
            return Ok(());
        }
        if self.lambda_call_depth >= self.max_depth {
            return Err(self.err(
                CheckErrorKind::TooDeep,
                self.ast.expr_span(id).start,
                format!("lambda call depth exceeds maximum {}", self.max_depth),
                None,
            ));
        }
        self.lambda_call_depth += 1;
        let saved = SavedEnv {
            vars: std::mem::take(&mut self.vars),
            lambdas: std::mem::take(&mut self.lambdas),
            declared: std::mem::take(&mut self.block_declared),
            scope: self.current_scope,
            uses_len: self.uses.len(),
            memo_key,
        };
        self.current_scope = lam.captured_scope;
        self.rebuild_env_from_scope(lam.captured_scope);
        for (i, param) in lam.params.iter().enumerate() {
            self.block_declared.insert(param.clone());
            let ty = arg_tys.get(i).cloned().unwrap_or(DtlType::Any);
            self.vars.insert(param.clone(), ty);
            self.lambdas.remove(param);
        }
        frames.push(Frame::RecordTop(id));
        frames.push(Frame::ExitLambda(Box::new(saved)));
        push_body(&lam.body, frames);
        Ok(())
    }

    fn rebuild_env_from_scope(&mut self, scope: Option<ScopeId>) {
        let mut chain = Vec::new();
        let mut cur = scope;
        while let Some(sid) = cur {
            chain.push(sid);
            cur = self.scopes[sid.0].parent;
        }
        for sid in chain.into_iter().rev() {
            let node = &self.scopes[sid.0];
            match &node.binding {
                ScopeBinding::Var(ty) => {
                    self.vars.insert(node.name.clone(), ty.clone());
                    self.lambdas.remove(&node.name);
                }
                ScopeBinding::Lambda(ty, lam) => {
                    self.vars.insert(node.name.clone(), ty.clone());
                    self.lambdas.insert(node.name.clone(), lam.clone());
                }
            }
        }
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "call completion needs pipe/arg expressions alongside resolved target and state"
    )]
    fn step_finish_call(
        &mut self,
        resolved: ResolvedCall<'a>,
        pipe_input: Option<ExprId>,
        args: &[CallArg],
        arg_tys: &[DtlType],
        span: Span,
        id: ExprId,
        frames: &mut Vec<Frame<'a>>,
        vals: &mut Vec<DtlType>,
    ) -> Result<(), CheckError> {
        match resolved {
            ResolvedCall::LocalLambda(lam) => {
                self.invoke_local_lambda(&lam, arg_tys, id, frames, vals)?;
            }
            ResolvedCall::LocalHelper(s) => {
                self.effects.merge(&s.effects);
                self.used_functions.extend(s.used_functions);
                self.record_and_push(id, s.ret, vals);
            }
            ResolvedCall::HelperFile(s) => {
                self.check_call_restrictions(arg_tys, false, false, false, span.start)?;
                self.apply_summary(&s, span.start)?;
                self.used_functions.insert(s.name);
                self.record_and_push(id, s.ret, vals);
            }
            ResolvedCall::Host(hf) => {
                self.check_call_restrictions(arg_tys, false, false, false, span.start)?;
                if self.mode.site().is_some() {
                    for (got, want) in arg_tys.iter().zip(&hf.takes) {
                        self.check_param_compat(got, want, span.start)?;
                    }
                }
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
                    builtin_allows_nested_json(sig.name),
                    sig.name == "len",
                    span.start,
                )?;
                let bad_dec_mix = self.mode.site().is_some()
                    && match sig.ret {
                        RetKind::DecimalOrFloat => has_decimal_float_mix(arg_tys),
                        RetKind::Coalesce => {
                            !self.coalesce_args_decimal_ok(pipe_input, args, arg_tys)
                        }
                        _ => false,
                    };
                if bad_dec_mix {
                    return Err(self.err(
                        CheckErrorKind::TypeMismatch,
                        span.start,
                        "cannot mix decimal with float".to_owned(),
                        None,
                    ));
                }
                self.record_stability(sig.stability, span.start)?;
                if let Some(dep) = sig.data_dep {
                    self.effects.data_deps.insert(dep);
                }
                self.used_functions.insert(sig.name.to_owned());
                let raw_ret = resolve_return(sig, arg_tys, self.empty_totals_null)
                    .ok_or_else(|| self.record_too_deep(span.start))?;
                let ret = if self.mode.site().is_some() && matches!(sig.ret, RetKind::Coalesce) {
                    coalesce_decimal_result(arg_tys, raw_ret)
                } else {
                    raw_ret
                };
                self.record_and_push(id, ret, vals);
            }
            ResolvedCall::Query => {
                self.record_query(span.start)?;
                self.check_call_restrictions(arg_tys, false, false, false, span.start)?;
                self.record_and_push(id, DtlType::Array(Box::new(DtlType::Object)), vals);
            }
        }
        Ok(())
    }

    fn check_param_compat(
        &self,
        got: &DtlType,
        want: &DtlType,
        pos: Pos,
    ) -> Result<(), CheckError> {
        if want == &DtlType::Any || got == &DtlType::Any || got.is_json() {
            return Ok(());
        }
        if got.is_nullable() && !want.is_nullable() {
            return Err(self.err(
                CheckErrorKind::MayBeEmpty,
                pos,
                "argument may be empty".to_owned(),
                None,
            ));
        }
        let (a, b) = (got.unwrap_nullable(), want.unwrap_nullable());
        let ok = a == b
            || (a.is_num() && b.is_num())
            || matches!(
                (a, b),
                (DtlType::Int, DtlType::Decimal) | (DtlType::Decimal, DtlType::Int)
            );
        if ok {
            Ok(())
        } else {
            Err(self.err(
                CheckErrorKind::TypeMismatch,
                pos,
                "argument type does not match parameter".to_owned(),
                None,
            ))
        }
    }

    fn apply_summary(&mut self, s: &FuncSummary, pos: Pos) -> Result<(), CheckError> {
        self.record_stability(s.effects.stability, pos)?;
        if s.effects.uses_query {
            self.record_query(pos)?;
        }
        if s.effects.uses_outside {
            self.record_outside(pos)?;
        }
        self.effects
            .data_deps
            .extend(s.effects.data_deps.iter().copied());
        self.used_functions.extend(s.used_functions.iter().cloned());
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

    fn check_value_escape(&self, ty: &DtlType, pos: Pos, ctx: &str) -> Result<(), CheckError> {
        if self.mode.site() == Some(UseSite::AccessRule) && ty.contains_json() {
            return Err(self.err(
                CheckErrorKind::TypeMismatch,
                pos,
                format!("json value cannot be used in {ctx} in an access rule"),
                None,
            ));
        }
        if self.mode.site().is_some() && ty.contains_bytes() {
            return Err(self.err(
                CheckErrorKind::TypeMismatch,
                pos,
                "bytes only supports '==', '!=', and 'len'".to_owned(),
                None,
            ));
        }
        Ok(())
    }

    fn coalesce_args_decimal_ok(
        &self,
        pipe_input: Option<ExprId>,
        args: &[CallArg],
        arg_tys: &[DtlType],
    ) -> bool {
        if !has_decimal_float_mix(arg_tys) {
            return true;
        }
        let shift = usize::from(pipe_input.is_some());
        arg_tys.iter().enumerate().all(|(i, ty)| {
            if !matches!(ty.unwrap_nullable(), DtlType::Float) {
                return !matches!(ty.unwrap_nullable(), DtlType::Array(_));
            }
            let eid = if i == 0 && pipe_input.is_some() {
                pipe_input
            } else {
                args.get(i - shift).map(|a| match a {
                    CallArg::Expr(e) | CallArg::Implicit { rhs: e, .. } => *e,
                })
            };
            eid.is_some_and(|id| is_numeric_literal(self.ast, id))
        })
    }

    fn record_too_deep(&self, pos: Pos) -> CheckError {
        self.err(
            CheckErrorKind::TooDeep,
            pos,
            "record type exceeds maximum size".to_owned(),
            None,
        )
    }

    fn ensure_record_budget(&self, ty: &DtlType, pos: Pos) -> Result<(), CheckError> {
        if record_budget_stats(ty, MAX_RECORD_DEPTH, MAX_RECORD_NODES).is_some() {
            Ok(())
        } else {
            Err(self.record_too_deep(pos))
        }
    }

    fn merge_two_checked(
        &self,
        left: DtlType,
        right: DtlType,
        pos: Pos,
    ) -> Result<DtlType, CheckError> {
        try_merge_types(left, right).ok_or_else(|| self.record_too_deep(pos))
    }

    fn coalesce_checked(
        &self,
        left: DtlType,
        right: DtlType,
        pos: Pos,
    ) -> Result<DtlType, CheckError> {
        try_coalesce_types(left, right).ok_or_else(|| self.record_too_deep(pos))
    }

    fn check_call_restrictions(
        &self,
        arg_tys: &[DtlType],
        allow_json: bool,
        allow_nested_json: bool,
        allow_bytes: bool,
        pos: Pos,
    ) -> Result<(), CheckError> {
        if self.mode.site() == Some(UseSite::AccessRule)
            && arg_tys.iter().any(|t| {
                t.contains_json()
                    && (!allow_json || (!allow_nested_json && !t.unwrap_nullable().is_json()))
            })
        {
            return Err(self.err(
                CheckErrorKind::TypeMismatch,
                pos,
                "json value cannot be passed to this function in an access rule".to_owned(),
                None,
            ));
        }
        if !allow_bytes && self.mode.site().is_some() && arg_tys.iter().any(DtlType::contains_bytes)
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
        let kind = self.ast.expr_at(expr_id).0;
        match kind {
            ExprKind::Lambda { params, body } => Some(LocalLambda {
                body_id: expr_id,
                params: params.iter().map(|p| p.name.clone()).collect(),
                body: body.clone(),
                captured_scope: self.current_scope,
            }),
            ExprKind::Var(fn_name) if fn_name.package.is_none() && fn_name.path.len() == 1 => {
                self.lambdas.get(&fn_name.path[0]).cloned()
            }
            _ => None,
        }
    }

    fn as_lambda(&self, expr_id: ExprId) -> Option<(Vec<Ident>, LambdaBody)> {
        match self.ast.expr_at(expr_id).0 {
            ExprKind::Lambda { params, body } => Some((params.clone(), body.clone())),
            _ => None,
        }
    }

    fn resolve_call(
        &mut self,
        func: &FuncName,
        argc: usize,
    ) -> Result<ResolvedCall<'a>, CheckError> {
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
            let uses_copy = self.uses.clone();
            for segs in uses_copy.iter().rev() {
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
        if let Some(file) = self.raw_helper_files.get(&full)
            && let Some(s) = self.get_helper_summary(&full, file)?
        {
            self.check_arity(&full, argc, s.min_args, s.max_args, pos)?;
            return Ok(ResolvedCall::HelperFile(s));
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
        &mut self,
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
        if let Some((name, file)) = self
            .raw_helper_files
            .iter()
            .find(|(n, _)| matches_used_ns(n, &dot, &colon, short))
            .map(|(n, f)| (n.clone(), f))
            && let Some(s) = self.get_helper_summary(&name, file)?
        {
            self.check_arity(&s.name, argc, s.min_args, s.max_args, pos)?;
            return Ok(Some(ResolvedCall::HelperFile(s)));
        }
        if let Some(sig) = lookup_builtin(&format!("{colon}::{short}")) {
            self.check_arity(sig.name, argc, sig.min_args, sig.max_args, pos)?;
            return Ok(Some(ResolvedCall::Builtin(sig)));
        }
        Ok(None)
    }

    fn get_direct_helper(
        &mut self,
        name: &str,
        file: &'a File,
    ) -> Result<Option<&DirectHelper<'a>>, CheckError> {
        if !self.direct_helpers.contains_key(name) {
            let entry = self.scan_direct_helper(name, file)?;
            self.direct_helpers.insert(name.to_owned(), entry);
        }
        Ok(self.direct_helpers.get(name).and_then(Option::as_ref))
    }

    fn get_helper_summary(
        &mut self,
        entry_name: &str,
        entry_file: &'a File,
    ) -> Result<Option<FuncSummary>, CheckError> {
        if let Some(cached) = self.helper_summaries.get(entry_name) {
            return Ok(cached.clone());
        }
        let Some((name, min_args, max_args, ret)) = self
            .get_direct_helper(entry_name, entry_file)?
            .map(|d| (d.name.clone(), d.min_args, d.max_args, d.ret.clone()))
        else {
            self.helper_summaries.insert(entry_name.to_owned(), None);
            return Ok(None);
        };
        let mut effects = Effects::new();
        let mut visited = BTreeSet::new();
        let mut worklist = vec![(entry_name.to_owned(), entry_file)];
        while let Some((cur, cur_file)) = worklist.pop() {
            if !visited.insert(cur.clone()) {
                continue;
            }
            if let Some(Some(done)) = self.helper_summaries.get(&cur) {
                effects.merge(&done.effects);
                continue;
            }
            if let Some(direct) = self.get_direct_helper(&cur, cur_file)? {
                effects.merge(&direct.effects);
                worklist.extend(direct.deps.iter().cloned());
            }
        }
        let summary = FuncSummary {
            name,
            min_args,
            max_args,
            ret,
            effects,
            used_functions: BTreeSet::new(),
        };
        self.helper_summaries
            .insert(entry_name.to_owned(), Some(summary.clone()));
        Ok(Some(summary))
    }

    fn scan_direct_helper(
        &self,
        entry_name: &str,
        file: &File,
    ) -> Result<Option<DirectHelper<'a>>, CheckError> {
        let Some(main_idx) = file
            .functions
            .iter()
            .rposition(|f| f.name.name == entry_name)
            .or_else(|| file.functions.len().checked_sub(1))
        else {
            return Ok(None);
        };
        let main_fn = &file.functions[main_idx];
        let main_name = main_fn.name.name.as_str();
        let typedefs: BTreeMap<&str, TypeId> = file
            .typedefs
            .iter()
            .map(|t| (t.name.name.as_str(), t.ty))
            .collect();
        let (min_args, max_args) = fn_arity(main_fn);
        let ret = resolve_type_expr(&file.ast, main_fn.ret, &typedefs);
        let mut effects = Effects::new();
        let mut deps = Vec::new();
        let mut fn_done = BTreeSet::new();
        let mut fn_worklist = vec![main_idx];
        while let Some(f_idx) = fn_worklist.pop() {
            if !fn_done.insert(f_idx) {
                continue;
            }
            let func = &file.functions[f_idx];
            let mut roots: Vec<(ExprId, usize)> = func
                .params
                .iter()
                .filter_map(|p| p.default.map(|d| (d, 0)))
                .collect();
            push_body_children(&file.ast, &func.body, 0, &mut roots);
            check_depth_stack(&file.ast, roots, self.max_depth, self.mode.stage())?;
            let mut active_uses: Vec<Vec<String>> = Vec::new();
            let mut scan = Vec::new();
            for p in &func.params {
                if let Some(d) = p.default {
                    scan.push(ScanItem::Expr(d));
                }
            }
            push_scan_body(&func.body, &mut scan);
            self.run_helper_scan(
                file,
                main_idx,
                main_name,
                f_idx,
                &mut scan,
                &mut active_uses,
                &mut effects,
                &mut deps,
                &mut fn_worklist,
            );
        }
        Ok(Some(DirectHelper {
            name: entry_name.to_owned(),
            min_args,
            max_args,
            ret,
            effects,
            deps,
        }))
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "helper scanner shares mutable effect and worklist accumulators"
    )]
    fn run_helper_scan(
        &self,
        file: &File,
        main_idx: usize,
        main_name: &str,
        f_idx: usize,
        scan: &mut Vec<ScanItem>,
        active_uses: &mut Vec<Vec<String>>,
        effects: &mut Effects,
        deps: &mut Vec<(String, &'a File)>,
        fn_worklist: &mut Vec<usize>,
    ) {
        while let Some(item) = scan.pop() {
            match item {
                ScanItem::TruncateUses(len) => active_uses.truncate(len),
                ScanItem::Block { stmts, idx } => {
                    if let Some(&sid) = stmts.get(idx) {
                        let is_ret = matches!(file.ast.stmt_at(sid).0, Stmt::Return { .. });
                        if !is_ret && idx + 1 < stmts.len() {
                            scan.push(ScanItem::Block {
                                stmts,
                                idx: idx + 1,
                            });
                        }
                        scan.push(ScanItem::Stmt(sid));
                    }
                }
                ScanItem::Stmt(sid) => match file.ast.stmt_at(sid).0 {
                    Stmt::Expr(e) | Stmt::Let { value: e, .. } | Stmt::Return { value: e, .. } => {
                        scan.push(ScanItem::Expr(*e));
                    }
                    Stmt::Use { segments, .. } => active_uses.push(segments.clone()),
                },
                ScanItem::Expr(eid) => {
                    let kind = file.ast.expr_at(eid).0;
                    match kind {
                        ExprKind::Query(_) => effects.uses_query = true,
                        ExprKind::Call { func, .. }
                        | ExprKind::Pipe {
                            stage: PipeStage::Call { func, .. },
                            ..
                        } => self.record_helper_callee(
                            file,
                            main_idx,
                            main_name,
                            f_idx,
                            func,
                            active_uses,
                            effects,
                            deps,
                            fn_worklist,
                        ),
                        _ => {}
                    }
                    push_scan_children(kind, active_uses.len(), scan);
                }
            }
        }
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "callee resolution shares scanner context and output accumulators"
    )]
    fn record_helper_callee(
        &self,
        file: &File,
        main_idx: usize,
        main_name: &str,
        f_idx: usize,
        callee: &FuncName,
        active_uses: &[Vec<String>],
        effects: &mut Effects,
        deps: &mut Vec<(String, &'a File)>,
        fn_worklist: &mut Vec<usize>,
    ) {
        if callee.package.is_none() && callee.path.len() == 1 {
            let short = &callee.path[0];
            if short != main_name
                && let Some(local_idx) = file.functions.iter().rposition(|f| f.name.name == *short)
                && local_idx != main_idx
                && (f_idx == main_idx || local_idx < f_idx)
            {
                fn_worklist.push(local_idx);
                return;
            }
            for segs in active_uses.iter().rev() {
                let (dot, colon) = (segs.join("."), segs.join("::"));
                if let Some((_, &hf)) = self
                    .host_fns
                    .iter()
                    .find(|(n, _)| matches_used_ns(n, &dot, &colon, short))
                {
                    effects.stability = effects.stability.join(hf.stability);
                    effects.uses_outside |= hf.outside_service;
                    return;
                }
                if let Some((name, hfile)) = self
                    .raw_helper_files
                    .iter()
                    .find(|(n, _)| matches_used_ns(n, &dot, &colon, short))
                {
                    deps.push((name.clone(), hfile));
                    return;
                }
                if let Some(sig) = lookup_builtin(&format!("{colon}::{short}")) {
                    effects.stability = effects.stability.join(sig.stability);
                    effects.data_deps.extend(sig.data_dep);
                    return;
                }
            }
        }
        let full = format_func_name(callee);
        if full == "dataset::query" {
            effects.uses_query = true;
        } else if let Some(hf) = self.host_fns.get(&full) {
            effects.stability = effects.stability.join(hf.stability);
            effects.uses_outside |= hf.outside_service;
        } else if let Some(hfile) = self.raw_helper_files.get(&full) {
            deps.push((full, hfile));
        } else if let Some(sig) = lookup_builtin(&full) {
            effects.stability = effects.stability.join(sig.stability);
            effects.data_deps.extend(sig.data_dep);
        }
    }

    fn function_candidates(&self) -> Vec<String> {
        self.lambdas
            .keys()
            .chain(self.local_helpers.keys())
            .chain(self.host_fns.keys())
            .chain(self.raw_helper_files.keys())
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
            BinOp::Coalesce => {
                if !coalesce_strict_compatible(self.ast, lhs_id, rhs_id, &lhs, &rhs) {
                    return Err(self.err(
                        CheckErrorKind::TypeMismatch,
                        pos,
                        "incompatible types for '??'".to_owned(),
                        None,
                    ));
                }
                let pair = [lhs, rhs];
                let merged = self.coalesce_checked(pair[0].clone(), pair[1].clone(), pos)?;
                Ok(coalesce_decimal_result(&pair, merged))
            }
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
                self.check_value_escape(&lhs, pos, "'++'")?;
                self.check_value_escape(&rhs, pos, "'++'")?;
                Ok(DtlType::String)
            }
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem => {
                self.check_arith_schema(op, lhs_id, rhs_id, &lhs, &rhs, pos)
            }
        }
    }

    fn check_arith_schema(
        &self,
        op: BinOp,
        lhs_id: ExprId,
        rhs_id: ExprId,
        lhs: &DtlType,
        rhs: &DtlType,
        pos: Pos,
    ) -> Result<DtlType, CheckError> {
        if lhs.is_nullable() || rhs.is_nullable() {
            return Err(self.err(
                CheckErrorKind::MayBeEmpty,
                pos,
                "arithmetic operand may be empty".to_owned(),
                None,
            ));
        }
        if lhs == &DtlType::Bytes || rhs == &DtlType::Bytes {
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
        if lhs == &DtlType::Any || rhs == &DtlType::Any {
            return Ok(DtlType::Any);
        }
        if op == BinOp::Add && lhs == &DtlType::String && rhs == &DtlType::String {
            return Ok(DtlType::String);
        }
        if lhs == &DtlType::Decimal || rhs == &DtlType::Decimal {
            return if decimal_compatible(self.ast, lhs_id, rhs_id, lhs, rhs) {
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
        numeric_result(lhs, rhs).ok_or_else(|| {
            self.err(
                CheckErrorKind::TypeMismatch,
                pos,
                "incompatible operand types".to_owned(),
                None,
            )
        })
    }

    fn check_binary_standalone(
        &self,
        op: BinOp,
        lhs: &DtlType,
        rhs: &DtlType,
        pos: Pos,
    ) -> Result<DtlType, CheckError> {
        match op {
            BinOp::Coalesce => self.coalesce_checked(lhs.clone(), rhs.clone(), pos),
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
            DtlType::Array(elem) => {
                let ok = if let ExprKind::List(items) = self.ast.expr_at(rhs_id).0 {
                    for item in items {
                        if let ListItem::Spread(sid) = item
                            && elem_type_of(&self.expr_types[sid.0 as usize]).is_nullable()
                        {
                            return Err(self.err(
                                CheckErrorKind::MayBeEmpty,
                                pos,
                                "list spread element may be empty".to_owned(),
                                None,
                            ));
                        }
                    }
                    items.iter().all(|item| match item {
                        ListItem::Expr(eid) => eq_compatible(
                            self.ast,
                            lhs_id,
                            *eid,
                            lhs,
                            &self.expr_types[eid.0 as usize],
                        ),
                        ListItem::Spread(sid) => eq_compatible(
                            self.ast,
                            lhs_id,
                            *sid,
                            lhs,
                            &elem_type_of(&self.expr_types[sid.0 as usize]),
                        ),
                    })
                } else {
                    eq_compatible(self.ast, lhs_id, rhs_id, lhs, elem)
                };
                if ok {
                    Ok(DtlType::Bool)
                } else {
                    Err(self.err(
                        CheckErrorKind::TypeMismatch,
                        pos,
                        "incompatible types for 'in'".to_owned(),
                        None,
                    ))
                }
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
                .rev()
                .find(|(n, _, _)| n == name)
                .map(|(_, opt, t)| record_field_ty(*opt, t))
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
        idx_id: ExprId,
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
        if idx.contains_bytes() {
            return Err(self.err(
                CheckErrorKind::TypeMismatch,
                pos,
                "bytes only supports '==', '!=', and 'len'".to_owned(),
                None,
            ));
        }
        let res = match base.unwrap_nullable() {
            DtlType::Array(elem) => {
                if idx.is_nullable() {
                    return Err(self.err(
                        CheckErrorKind::MayBeEmpty,
                        pos,
                        "list index may be empty".to_owned(),
                        None,
                    ));
                }
                if !matches!(idx, DtlType::Int | DtlType::Any | DtlType::Json) {
                    return Err(self.err(
                        CheckErrorKind::TypeMismatch,
                        pos,
                        "list index must be an integer".to_owned(),
                        None,
                    ));
                }
                elem.as_ref().clone()
            }
            DtlType::Record(fields) => {
                if let Some(key) = extract_plain_string(self.ast, idx_id) {
                    fields
                        .iter()
                        .rev()
                        .find(|(n, _, _)| n == &key)
                        .map_or(DtlType::Any, |(_, opt, t)| record_field_ty(*opt, t))
                } else {
                    let mut acc: Option<DtlType> = None;
                    for (_, opt, fty) in fields {
                        let next = record_field_ty(*opt, fty);
                        acc = Some(match acc {
                            None => next,
                            Some(prev) => self.merge_two_checked(prev, next, pos)?,
                        });
                    }
                    acc.unwrap_or(DtlType::Null)
                }
            }
            DtlType::Object | DtlType::Any => DtlType::Any,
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

fn record_field_ty(opt: bool, ty: &DtlType) -> DtlType {
    if opt {
        ty.clone().make_nullable()
    } else {
        ty.clone()
    }
}

fn coalesce_decimal_result(arg_tys: &[DtlType], ret: DtlType) -> DtlType {
    let all_num_or_null = arg_tys.iter().all(|t| {
        matches!(
            t.unwrap_nullable(),
            DtlType::Decimal | DtlType::Int | DtlType::Float | DtlType::Null
        )
    });
    let has_dec = arg_tys
        .iter()
        .any(|t| t.unwrap_nullable() == &DtlType::Decimal);
    let has_flt = arg_tys
        .iter()
        .any(|t| t.unwrap_nullable() == &DtlType::Float);
    if all_num_or_null && has_dec && has_flt {
        if ret.is_nullable() {
            DtlType::Decimal.make_nullable()
        } else {
            DtlType::Decimal
        }
    } else {
        ret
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

fn is_optional_chain(ast: &Ast, mut id: ExprId) -> bool {
    loop {
        match ast.expr_at(id).0 {
            ExprKind::Field { base, optional, .. } | ExprKind::Index { base, optional, .. } => {
                if *optional {
                    return true;
                }
                id = *base;
            }
            _ => return false,
        }
    }
}

fn extract_null_guard(ast: &Ast, expr_id: ExprId) -> Option<(String, bool)> {
    let (mut cur, mut invert) = (expr_id, false);
    loop {
        match ast.expr_at(cur).0 {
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
    match ast.expr_at(id).0 {
        ExprKind::Var(f) if f.package.is_none() && f.path.len() == 1 => Some(f.path[0].clone()),
        _ => None,
    }
}

fn step_field(
    id: ExprId,
    span: Span,
    base_id: ExprId,
    name: &str,
    optional: bool,
    frames: &mut Vec<Frame<'_>>,
) {
    frames.push(Frame::Op(OpFrame::FieldDone {
        base_id,
        name: name.to_owned(),
        optional,
        id,
        span,
    }));
    frames.push(Frame::Expr(base_id));
}

fn step_index(
    id: ExprId,
    span: Span,
    base_id: ExprId,
    index: ExprId,
    optional: bool,
    frames: &mut Vec<Frame<'_>>,
) {
    frames.push(Frame::Op(OpFrame::IndexBase {
        base_id,
        index,
        optional,
        id,
        span,
    }));
    frames.push(Frame::Expr(base_id));
}

fn step_if(
    id: ExprId,
    cond: ExprId,
    then_branch: ExprId,
    else_branch: Option<ExprId>,
    frames: &mut Vec<Frame<'_>>,
) {
    frames.push(Frame::Mid(MidFrame::IfCond {
        cond,
        then_b: then_branch,
        else_b: else_branch,
        id,
    }));
    frames.push(Frame::Expr(cond));
}

fn step_pipe(id: ExprId, input: ExprId, stage: &PipeStage, frames: &mut Vec<Frame<'_>>) {
    frames.push(Frame::Tail(TailFrame::PipeIn {
        input,
        stage: stage.clone(),
        id,
    }));
    frames.push(Frame::Expr(input));
}

fn step_text(id: ExprId, span: Span, parts: &[TextPart], frames: &mut Vec<Frame<'_>>) {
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
    frames.push(Frame::Mid(MidFrame::TextDone {
        count: exprs.len(),
        id,
        span,
    }));
    frames.extend(exprs.into_iter().rev().map(Frame::Expr));
}

fn step_list(id: ExprId, items: &[ListItem], frames: &mut Vec<Frame<'_>>) {
    frames.push(Frame::Mid(MidFrame::ListDone {
        spread_flags: items
            .iter()
            .map(|i| matches!(i, ListItem::Spread(_)))
            .collect(),
        id,
    }));
    frames.extend(items.iter().rev().map(|i| {
        Frame::Expr(match i {
            ListItem::Expr(e) | ListItem::Spread(e) => *e,
        })
    }));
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
    let target_len = target.chars().count();
    let max_dist = if target_len <= 4 { 1 } else { 2 };
    let sorted: BTreeSet<String> = candidates.into_iter().collect();
    let mut best: Option<(usize, String)> = None;
    for cand in sorted {
        if cand.chars().count().abs_diff(target_len) > max_dist {
            continue;
        }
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
        }),
    }
}

fn push_scan_body(body: &LambdaBody, scan: &mut Vec<ScanItem>) {
    match body {
        LambdaBody::Expr(id) => scan.push(ScanItem::Expr(*id)),
        LambdaBody::Block(stmts) => scan.push(ScanItem::Block {
            stmts: stmts.clone(),
            idx: 0,
        }),
    }
}

fn push_scan_children(kind: &ExprKind, uses_len: usize, scan: &mut Vec<ScanItem>) {
    let mut tmp = Vec::new();
    match kind {
        ExprKind::Lambda { body, .. } => {
            scan.push(ScanItem::TruncateUses(uses_len));
            push_scan_body(body, scan);
        }
        ExprKind::For { list, body, .. } => {
            scan.push(ScanItem::TruncateUses(uses_len));
            push_scan_body(body, scan);
            scan.push(ScanItem::Expr(*list));
        }
        _ => {
            push_expr_children_no_block(kind, &mut tmp);
            scan.extend(tmp.into_iter().map(ScanItem::Expr));
        }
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
        push_expr_children(ast, ast.expr_at(id).0, depth + 1, &mut stack);
    }
    Ok(())
}

fn push_expr_children_no_block(kind: &ExprKind, out: &mut Vec<ExprId>) {
    match kind {
        ExprKind::Null
        | ExprKind::Unit
        | ExprKind::Bool(_)
        | ExprKind::Int(_)
        | ExprKind::Float { .. }
        | ExprKind::Var(_)
        | ExprKind::Lambda { .. }
        | ExprKind::For { .. } => {}
        ExprKind::Text(parts) => out.extend(parts.iter().filter_map(|p| {
            if let TextPart::Expr(e) = p {
                Some(*e)
            } else {
                None
            }
        })),
        ExprKind::Call { args, .. } => out.extend(args.iter().map(|a| match a {
            CallArg::Expr(e) | CallArg::Implicit { rhs: e, .. } => *e,
        })),
        ExprKind::Pipe { input, stage } => {
            out.push(*input);
            match stage {
                PipeStage::Call { args, .. } => out.extend(args.iter().map(|a| match a {
                    CallArg::Expr(e) | CallArg::Implicit { rhs: e, .. } => *e,
                })),
                PipeStage::Expr(e) => out.push(*e),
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
            out.push(*lhs);
            out.push(*rhs);
        }
        ExprKind::Unary { expr, .. }
        | ExprKind::Field { base: expr, .. }
        | ExprKind::Raise(expr)
        | ExprKind::Query(expr) => out.push(*expr),
        ExprKind::List(items) => out.extend(items.iter().map(|i| match i {
            ListItem::Expr(e) | ListItem::Spread(e) => *e,
        })),
        ExprKind::Object(entries) => out.extend(entries.iter().filter_map(|e| match e {
            ObjectEntry::KeyValue { value, .. } | ObjectEntry::Spread(value) => Some(*value),
            ObjectEntry::Shorthand(_) => None,
        })),
        ExprKind::If {
            cond,
            then_branch,
            else_branch,
        } => {
            out.push(*cond);
            out.push(*then_branch);
            out.extend(*else_branch);
        }
        ExprKind::Match { scrutinee, arms } => {
            out.push(*scrutinee);
            for arm in arms {
                out.extend(pattern_exprs(&arm.pattern));
                out.push(arm.body);
            }
        }
        ExprKind::Try { body, catch_branch } => {
            out.push(*body);
            out.extend(*catch_branch);
        }
    }
}

fn push_expr_children(ast: &Ast, kind: &ExprKind, next: usize, stack: &mut Vec<(ExprId, usize)>) {
    match kind {
        ExprKind::Lambda { body, .. } => push_body_children(ast, body, next, stack),
        ExprKind::For { list, body, .. } => {
            stack.push((*list, next));
            push_body_children(ast, body, next, stack);
        }
        _ => {
            let mut tmp = Vec::new();
            push_expr_children_no_block(kind, &mut tmp);
            stack.extend(tmp.into_iter().map(|e| (e, next)));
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

fn fn_arity(func: &Function) -> (usize, Option<usize>) {
    let min_args = func
        .params
        .iter()
        .filter(|p| !p.rest && p.default.is_none())
        .count();
    let max_args = (!func.params.iter().any(|p| p.rest)).then_some(func.params.len());
    (min_args, max_args)
}
