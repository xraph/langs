//! Reads, checks and runs DTL, the expression language.

use std::error::Error;
use std::fmt;

mod builtins_sig;
mod check;
mod format;
mod lexer;
mod parser;
mod types;
mod value;

pub use check::{
    CheckError, CheckErrorKind, CheckOptions, CheckStage, CheckedInfo, ColumnSpec, FreeName,
    HostFunctionSpec, check_file, check_file_as, check_standalone, check_with_schema,
};
pub use format::{format_container_value, format_datetime, format_decimal, format_value};
pub use types::{DataDep, DtlType, Stability, UseSite};
pub use value::{
    DateTimeValue, DtlDecimal, EqAccess, FunctionRef, RuntimeError, RuntimeErrorKind, TriBool,
    UnknownReason, Value, dtl_cmp, dtl_cmp_access, dtl_cmp_access_with_budget, dtl_eq,
    dtl_eq_access, dtl_eq_access_with_budget, dtl_eq_with_budget, dtl_sort_cmp,
    scan_unknown_with_budget,
};

/// A 1-based line, 1-based UTF-8 byte column, and 0-based byte offset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pos {
    /// 1-based line number.
    pub line: u32,
    /// 1-based UTF-8 byte column.
    pub column: u32,
    /// 0-based UTF-8 byte offset from the start of the source.
    pub offset: usize,
}

/// A half-open source range from `start` to `end`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    /// Inclusive start position.
    pub start: Pos,
    /// Exclusive end position.
    pub end: Pos,
}

/// Limits enforced while reading a DTL source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParseLimits {
    /// Maximum source length in UTF-8 bytes.
    pub max_bytes: usize,
    /// Maximum expression and type nesting depth.
    pub max_depth: usize,
    /// Maximum nested text interpolation depth.
    pub max_text_depth: usize,
}

impl ParseLimits {
    /// Default limits for standalone use of `dtl-lang`.
    pub const CRATE: Self = Self {
        max_bytes: 1_048_576,
        max_depth: 256,
        max_text_depth: 64,
    };

    /// Limits used inside Lotaki.
    pub const LOTAKI: Self = Self {
        max_bytes: 65_536,
        max_depth: 256,
        max_text_depth: 64,
    };
}

/// Stable error kind reported by the DTL reader.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ParseErrorKind {
    /// Syntax error or leftover input.
    Syntax,
    /// Expression, type, or text interpolation nesting exceeded the limit.
    TooDeep,
    /// Source byte length exceeded the limit.
    SourceTooLong,
}

impl ParseErrorKind {
    /// Returns the lowercase wire name of this error kind.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Syntax => "syntax",
            Self::TooDeep => "too_deep",
            Self::SourceTooLong => "source_too_long",
        }
    }
}

/// Safe diagnostic hint that never implies an automatic correction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hint {
    /// DTL has no `not in` operator.
    NoNotIn,
    /// DTL operators are written in lower case.
    LowercaseOperators,
}

/// Error returned when a DTL source cannot be parsed.
#[derive(Clone, PartialEq, Eq)]
pub struct ParseError {
    /// Error category.
    pub kind: ParseErrorKind,
    /// Location in the source where the error was reported.
    pub pos: Pos,
    /// Human-readable description of the error.
    pub message: String,
    /// Safe single-word lowercase operator correction, if proven valid.
    pub correction: Option<String>,
    /// Optional safe hint independent of `correction`.
    pub hint: Option<Hint>,
}

impl fmt::Display for ParseError {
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

impl fmt::Debug for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl Error for ParseError {}

/// Arena index of an expression node inside [`Ast`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ExprId(pub u32);

/// Arena index of a statement node inside [`Ast`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StmtId(pub u32);

/// Arena index of a type expression node inside [`Ast`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TypeId(pub u32);

/// A plain, namespaced, or package-scoped name reference.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FuncName {
    /// Optional package prefix before `:` in `team:lib::name`.
    pub package: Option<String>,
    /// Namespace and identifier segments separated by `::`.
    pub path: Vec<String>,
    /// Source span covering the full name.
    pub span: Span,
}

/// Binary operator in order of precedence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    /// Null-coalescing `??`.
    Coalesce,
    /// Logical `or` or `||`.
    Or,
    /// Logical `and` or `&&`.
    And,
    /// Addition or text joining `+`.
    Add,
    /// Subtraction `-`.
    Sub,
    /// Forced text concatenation `++`.
    Concat,
    /// Multiplication `*`.
    Mul,
    /// Division `/`.
    Div,
    /// Remainder `%`.
    Rem,
}

/// Non-chaining comparison operator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CmpOp {
    /// Equality `==`.
    Eq,
    /// Inequality `!=`.
    Ne,
    /// Less than `<`.
    Lt,
    /// Less than or equal `<=`.
    Le,
    /// Greater than `>`.
    Gt,
    /// Greater than or equal `>=`.
    Ge,
    /// Membership `in`.
    In,
}

/// Comparison operator allowed in implicit call arguments and match patterns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImplicitOp {
    /// Equality `==`.
    Eq,
    /// Inequality `!=`.
    Ne,
    /// Less than `<`.
    Lt,
    /// Less than or equal `<=`.
    Le,
    /// Greater than `>`.
    Gt,
    /// Greater than or equal `>=`.
    Ge,
}

/// Prefix unary operator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnaryOp {
    /// Level-5 logical negation (`not` or leading `!`).
    Not,
    /// Level-9 arithmetic negation (`-`).
    Neg,
    /// Level-9 logical negation after another operator (`!`).
    Bang,
}

/// Argument passed to a function call or pipe stage call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallArg {
    /// Ordinary argument expression.
    Expr(ExprId),
    /// Implicit lambda argument such as `> 1`.
    Implicit {
        /// Comparison operator.
        op: ImplicitOp,
        /// Right-hand expression.
        rhs: ExprId,
        /// Source span of the implicit argument.
        span: Span,
    },
}

/// Right-hand stage of a pipe expression.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PipeStage {
    /// Function call stage such as `f` or `f(a)`.
    Call {
        /// Called function name.
        func: FuncName,
        /// Additional arguments after the piped input.
        args: Vec<CallArg>,
        /// Source span of the stage.
        span: Span,
    },
    /// Expression stage evaluated to a callable lambda.
    Expr(ExprId),
}

/// Piece of a double-quoted text literal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextPart {
    /// Literal text segment after escape handling.
    Literal(String),
    /// Interpolated `{expr}` segment.
    Expr(ExprId),
}

/// Entry inside a list literal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ListItem {
    /// Single element expression.
    Expr(ExprId),
    /// Spread element `...expr`.
    Spread(ExprId),
}

/// A declared or bound name with the span where it is introduced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ident {
    /// Identifier text.
    pub name: String,
    /// Source span of the identifier.
    pub span: Span,
}

/// Entry inside an object literal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ObjectEntry {
    /// Explicit `key: value` entry.
    KeyValue {
        /// Key text (identifier, keyword, or string literal content).
        key: String,
        /// Source span of the key token.
        key_span: Span,
        /// Entry value expression.
        value: ExprId,
    },
    /// Shorthand `{name}` entry.
    Shorthand(Ident),
    /// Spread `...expr` entry.
    Spread(ExprId),
}

/// Operand inside a match pattern, with an optional leading minus.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatternValue {
    /// Whether a leading `-` negates the operand.
    pub neg: bool,
    /// Operand value expression.
    pub expr: ExprId,
    /// Source span of the pattern value.
    pub span: Span,
}

/// Pattern on a `when` arm of a `match` expression.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pattern {
    /// Catch-all `_` pattern.
    Wildcard(Span),
    /// Comparison pattern such as `< 10` or `!= null`.
    Compare {
        /// Comparison operator.
        op: ImplicitOp,
        /// Compared operand.
        value: PatternValue,
        /// Source span of the pattern.
        span: Span,
    },
    /// Exact value pattern.
    Value(PatternValue),
    /// Inclusive range pattern `start..end`.
    Range {
        /// Lower bound operand.
        start: PatternValue,
        /// Upper bound operand.
        end: PatternValue,
        /// Source span of the pattern.
        span: Span,
    },
}

/// A single `when pattern => body` arm inside a `match` expression.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MatchArm {
    /// Arm pattern.
    pub pattern: Pattern,
    /// Arm body expression.
    pub body: ExprId,
    /// Source span of the arm.
    pub span: Span,
}

/// Body of a named function, `fn(...)` lambda, or `for` loop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LambdaBody {
    /// Single expression body.
    Expr(ExprId),
    /// Sequence of statements in a block.
    Block(Vec<StmtId>),
}

/// Statement inside a block body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stmt {
    /// Bare expression statement.
    Expr(ExprId),
    /// `let name = value` binding statement.
    Let {
        /// Bound name.
        name: Ident,
        /// Bound value expression.
        value: ExprId,
        /// Source span of the statement.
        span: Span,
    },
    /// `use seg.seg-seg` namespace import statement.
    Use {
        /// Namespace path segments separated by `.` or `-`.
        segments: Vec<String>,
        /// Source span of the statement.
        span: Span,
    },
    /// `return value` statement.
    Return {
        /// Returned expression.
        value: ExprId,
        /// Source span of the statement.
        span: Span,
    },
}

/// Field declaration inside a `record { ... }` type expression.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordField {
    /// Field name.
    pub name: Ident,
    /// Whether the field is marked optional with `?`.
    pub optional: bool,
    /// Field type.
    pub ty: TypeId,
    /// Source span of the field declaration.
    pub span: Span,
}

/// Type expression used in `type` definitions and function signatures.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TypeExpr {
    /// Named type such as `int` or `User`.
    Named(String),
    /// Structural `record { ... }` type.
    Record(Vec<RecordField>),
    /// List type `T[]`.
    List(TypeId),
}

/// Top-level `type Name = ...` definition in a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypeDef {
    /// Defined type name.
    pub name: Ident,
    /// Target type expression.
    pub ty: TypeId,
    /// Source span of the definition.
    pub span: Span,
}

/// Parameter declaration in a named function signature.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Param {
    /// Whether the parameter collects remaining arguments with `...`.
    pub rest: bool,
    /// Parameter name.
    pub name: Ident,
    /// Declared parameter type.
    pub ty: TypeId,
    /// Optional default value expression.
    pub default: Option<ExprId>,
    /// Source span of the parameter declaration.
    pub span: Span,
}

/// Top-level named `fn` declaration in a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Function {
    /// Function name.
    pub name: Ident,
    /// Parameter list.
    pub params: Vec<Param>,
    /// Declared return type.
    pub ret: TypeId,
    /// Function body.
    pub body: LambdaBody,
    /// Source span of the function declaration.
    pub span: Span,
}

/// Expression node stored in [`Ast`].
#[derive(Clone, Debug, PartialEq)]
pub enum ExprKind {
    /// `null` literal.
    Null,
    /// `()` literal (evaluates to `null`).
    Unit,
    /// Boolean literal `true` or `false`.
    Bool(bool),
    /// Signed 64-bit integer literal.
    Int(i64),
    /// Floating-point literal with its original source digits preserved.
    Float {
        /// Parsed finite `f64` value.
        value: f64,
        /// Exact raw source text of the literal.
        raw: String,
    },
    /// Double-quoted text literal with optional interpolations.
    Text(Vec<TextPart>),
    /// Variable or scoped name reference.
    Var(FuncName),
    /// Direct function call.
    Call {
        /// Called function name.
        func: FuncName,
        /// Call arguments.
        args: Vec<CallArg>,
    },
    /// Pipe expression `input | stage`.
    Pipe {
        /// Left-hand piped expression.
        input: ExprId,
        /// Right-hand pipe stage.
        stage: PipeStage,
    },
    /// Left-associative binary operation.
    Binary {
        /// Binary operator.
        op: BinOp,
        /// Left operand.
        lhs: ExprId,
        /// Right operand.
        rhs: ExprId,
    },
    /// Non-chaining comparison or `in` operation.
    Compare {
        /// Comparison operator.
        op: CmpOp,
        /// Left operand.
        lhs: ExprId,
        /// Right operand.
        rhs: ExprId,
    },
    /// Prefix unary operation.
    Unary {
        /// Unary operator.
        op: UnaryOp,
        /// Operand expression.
        expr: ExprId,
    },
    /// Field access `base.name` or `base?.name`.
    Field {
        /// Base expression.
        base: ExprId,
        /// Field name.
        name: String,
        /// Whether optional chaining `?.` was used.
        optional: bool,
    },
    /// Index access `base[index]` or `base?.[index]`.
    Index {
        /// Base expression.
        base: ExprId,
        /// Index expression.
        index: ExprId,
        /// Whether optional chaining `?.[` was used.
        optional: bool,
    },
    /// List literal `[...]`.
    List(Vec<ListItem>),
    /// Object literal `{...}`.
    Object(Vec<ObjectEntry>),
    /// Anonymous lambda expression.
    Lambda {
        /// Parameter names.
        params: Vec<Ident>,
        /// Lambda body.
        body: LambdaBody,
    },
    /// Conditional `if cond then then_branch [else else_branch]`.
    If {
        /// Condition expression.
        cond: ExprId,
        /// Then-branch expression.
        then_branch: ExprId,
        /// Optional else-branch expression.
        else_branch: Option<ExprId>,
    },
    /// Pattern-matching `match scrutinee: arms`.
    Match {
        /// Scrutinee expression.
        scrutinee: ExprId,
        /// Match arms in source order.
        arms: Vec<MatchArm>,
    },
    /// Error-handling `try body [catch catch_branch]`.
    Try {
        /// Protected expression.
        body: ExprId,
        /// Optional fallback expression.
        catch_branch: Option<ExprId>,
    },
    /// Explicit error `raise expr`.
    Raise(ExprId),
    /// Expression-level `let name = value in body`.
    LetIn {
        /// Bound name.
        name: Ident,
        /// Bound value expression.
        value: ExprId,
        /// Body expression.
        body: ExprId,
    },
    /// List comprehension `for item [, index] in list: body`.
    For {
        /// Loop element binding.
        item: Ident,
        /// Optional 0-based index binding.
        index: Option<Ident>,
        /// Source list expression.
        list: ExprId,
        /// Loop body.
        body: LambdaBody,
    },
    /// Dataset query `query(expr)`.
    Query(ExprId),
}

/// Flat arena holding all nodes and spans of one parsed source.
#[derive(Clone, Debug, PartialEq)]
pub struct Ast {
    exprs: Vec<(ExprKind, Span)>,
    stmts: Vec<(Stmt, Span)>,
    types: Vec<(TypeExpr, Span)>,
}

impl Ast {
    /// Looks up an expression node and its span by id.
    #[must_use]
    pub fn expr(&self, id: ExprId) -> Option<(&ExprKind, Span)> {
        self.exprs
            .get(id.0 as usize)
            .map(|(kind, span)| (kind, *span))
    }

    /// Looks up a statement node and its span by id.
    #[must_use]
    pub fn stmt(&self, id: StmtId) -> Option<(&Stmt, Span)> {
        self.stmts
            .get(id.0 as usize)
            .map(|(stmt, span)| (stmt, *span))
    }

    /// Looks up a type expression node and its span by id.
    #[must_use]
    pub fn ty(&self, id: TypeId) -> Option<(&TypeExpr, Span)> {
        self.types.get(id.0 as usize).map(|(ty, span)| (ty, *span))
    }

    /// Returns all expression nodes and spans in arena order.
    #[must_use]
    pub fn exprs(&self) -> &[(ExprKind, Span)] {
        &self.exprs
    }

    /// Returns all statement nodes and spans in arena order.
    #[must_use]
    pub fn stmts(&self) -> &[(Stmt, Span)] {
        &self.stmts
    }

    /// Returns all type expression nodes and spans in arena order.
    #[must_use]
    pub fn types(&self) -> &[(TypeExpr, Span)] {
        &self.types
    }

    pub(crate) fn new() -> Self {
        Self {
            exprs: Vec::new(),
            stmts: Vec::new(),
            types: Vec::new(),
        }
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "source length is bounded well below u32::MAX nodes"
    )]
    pub(crate) fn push_expr(&mut self, kind: ExprKind, span: Span) -> ExprId {
        let id = ExprId(self.exprs.len() as u32);
        self.exprs.push((kind, span));
        id
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "source length is bounded well below u32::MAX nodes"
    )]
    pub(crate) fn push_stmt(&mut self, stmt: Stmt, span: Span) -> StmtId {
        let id = StmtId(self.stmts.len() as u32);
        self.stmts.push((stmt, span));
        id
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "source length is bounded well below u32::MAX nodes"
    )]
    pub(crate) fn push_type(&mut self, ty: TypeExpr, span: Span) -> TypeId {
        let id = TypeId(self.types.len() as u32);
        self.types.push((ty, span));
        id
    }

    pub(crate) fn expr_span(&self, id: ExprId) -> Span {
        self.exprs[id.0 as usize].1
    }

    pub(crate) fn expr_at(&self, id: ExprId) -> (&ExprKind, Span) {
        let (kind, span) = &self.exprs[id.0 as usize];
        (kind, *span)
    }

    pub(crate) fn stmt_at(&self, id: StmtId) -> (&Stmt, Span) {
        let (stmt, span) = &self.stmts[id.0 as usize];
        (stmt, *span)
    }

    pub(crate) fn ty_span(&self, id: TypeId) -> Span {
        self.types[id.0 as usize].1
    }
}

/// Parsed standalone DTL expression.
#[derive(Clone, Debug, PartialEq)]
pub struct Standalone {
    /// Arena containing all parsed nodes.
    pub ast: Ast,
    /// Root expression id.
    pub root: ExprId,
}

/// Parsed DTL file containing type definitions and named functions.
#[derive(Clone, Debug, PartialEq)]
pub struct File {
    /// Arena containing all parsed nodes.
    pub ast: Ast,
    /// Top-level type definitions in source order.
    pub typedefs: Vec<TypeDef>,
    /// Top-level named functions in source order.
    pub functions: Vec<Function>,
}

/// Parses a standalone DTL expression using the supplied limits.
pub fn parse_expr(source: &str, limits: &ParseLimits) -> Result<Standalone, ParseError> {
    parser::parse_standalone_entry(source, limits, &[])
}

/// Parses a standalone DTL expression with caller-declared boolean variable names.
pub fn parse_expr_with_bools(
    source: &str,
    limits: &ParseLimits,
    bool_names: &[&str],
) -> Result<Standalone, ParseError> {
    parser::parse_standalone_entry(source, limits, bool_names)
}

/// Parses a DTL file containing optional type definitions and at least one named function.
pub fn parse_file(source: &str, limits: &ParseLimits) -> Result<File, ParseError> {
    parser::parse_file_entry(source, limits)
}
