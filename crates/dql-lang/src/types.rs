//! Values, expressions, intervals, parameters, conditions, and sort keys.

use std::collections::BTreeMap;
use std::fmt;

use crate::error::{ErrorKind, Place};

/// Concrete literal value in a plan.
#[derive(Clone, Debug, PartialEq)]
pub enum Literal {
    /// Empty value.
    Null,
    /// Boolean value.
    Bool(bool),
    /// 64-bit signed integer.
    Int(i64),
    /// 64-bit floating-point number.
    Float(f64),
    /// UTF-8 string.
    Text(String),
    /// Ordered list of literals.
    List(Vec<Literal>),
    /// String-keyed map of literals.
    Object(BTreeMap<String, Literal>),
}

/// Value operand in a condition or call.
#[derive(Clone, Debug, PartialEq)]
pub enum Operand {
    /// Concrete literal value.
    Literal(Literal),
    /// Named parameter reference (`$name`).
    Param(String),
    /// Unquoted word from DQL text.
    BareWord(String),
}

/// Raw DTL expression text and optional source location.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Expr {
    /// Raw expression source text.
    pub source: String,
    /// Optional source location.
    pub at: Option<Place>,
}

/// Either a concrete value or a `$name` parameter reference.
/// For `ParamOr<String>`, `Value("$x")` is the escaped literal text `'$x'` (`{"$text": "$x"}`),
/// and `Param("x")` is the parameter `$x` (`"$x"`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParamOr<T> {
    /// Concrete value.
    Value(T),
    /// Parameter reference name without leading `$`.
    Param(String),
}

/// Geographic coordinate pair.
#[derive(Clone, Debug, PartialEq)]
pub struct Point {
    /// Latitude in degrees (`-90.0..=90.0`).
    pub lat: ParamOr<f64>,
    /// Longitude in degrees (`-180.0..=180.0`).
    pub lon: ParamOr<f64>,
}

/// Supported duration units ordered from largest to smallest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum TimeUnit {
    /// Weeks (`w`), allowed only alone.
    W,
    /// Days (`d`), allowed only alone.
    D,
    /// Hours (`h`).
    H,
    /// Minutes (`m`).
    M,
    /// Seconds (`s`).
    S,
    /// Milliseconds (`ms`).
    Ms,
    /// Microseconds (`us`).
    Us,
    /// Nanoseconds (`ns`).
    Ns,
}

impl TimeUnit {
    fn from_suffix(s: &str) -> Option<Self> {
        match s {
            "w" => Some(Self::W),
            "d" => Some(Self::D),
            "h" => Some(Self::H),
            "m" => Some(Self::M),
            "s" => Some(Self::S),
            "ms" => Some(Self::Ms),
            "us" => Some(Self::Us),
            "ns" => Some(Self::Ns),
            _ => None,
        }
    }

    const fn as_str(self) -> &'static str {
        match self {
            Self::W => "w",
            Self::D => "d",
            Self::H => "h",
            Self::M => "m",
            Self::S => "s",
            Self::Ms => "ms",
            Self::Us => "us",
            Self::Ns => "ns",
        }
    }
}

/// Parsed positive duration in large-to-small canonical order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Interval {
    /// Ordered `(amount, unit)` parts.
    pub parts: Vec<(u64, TimeUnit)>,
}

impl Interval {
    /// Parses a duration string per `spec/dql.md`.
    pub fn parse(text: &str) -> Result<Interval, ErrorKind> {
        if text.is_empty() {
            return Err(ErrorKind::BadValue);
        }
        let bytes = text.as_bytes();
        let mut idx = 0usize;
        let mut parts = Vec::new();
        let mut prev_unit: Option<TimeUnit> = None;

        while idx < bytes.len() {
            let num_start = idx;
            while idx < bytes.len() && bytes[idx].is_ascii_digit() {
                idx += 1;
            }
            if idx == num_start {
                return Err(ErrorKind::BadValue);
            }
            let amount: u64 = text[num_start..idx]
                .parse()
                .map_err(|_| ErrorKind::BadValue)?;
            if amount == 0 {
                return Err(ErrorKind::BadValue);
            }

            let unit_start = idx;
            while idx < bytes.len() && bytes[idx].is_ascii_lowercase() {
                idx += 1;
            }
            let unit = TimeUnit::from_suffix(&text[unit_start..idx]).ok_or(ErrorKind::BadValue)?;
            if let Some(prev) = prev_unit
                && (prev <= TimeUnit::D || unit <= TimeUnit::D || unit <= prev)
            {
                return Err(ErrorKind::BadValue);
            }
            prev_unit = Some(unit);
            parts.push((amount, unit));
        }

        Ok(Interval { parts })
    }
}

impl fmt::Display for Interval {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (amount, unit) in &self.parts {
            write!(f, "{amount}{}", unit.as_str())?;
        }
        Ok(())
    }
}

/// Declared parameter type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParamType {
    /// Text parameter.
    String,
    /// 32-bit integer parameter.
    Int32,
    /// 64-bit integer parameter.
    Int64,
    /// Floating-point parameter.
    Float,
    /// Boolean parameter.
    Bool,
    /// Timestamp parameter.
    Datetime,
}

/// Parameter declaration in the plan header.
#[derive(Clone, Debug, PartialEq)]
pub struct ParamDecl {
    /// Parameter name without leading `$`.
    pub name: String,
    /// Declared type.
    pub ty: ParamType,
    /// Whether callers must supply a value.
    pub required: bool,
    /// Optional default literal.
    pub default: Option<Literal>,
    /// Optional description text or parameter.
    pub description: Option<ParamOr<String>>,
    /// Optional source location.
    pub at: Option<Place>,
}

/// Target type for a `cast` step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CastType {
    /// Integer.
    Int,
    /// Float.
    Float,
    /// Boolean.
    Bool,
    /// Text.
    String,
    /// Timestamp.
    Timestamp,
}

/// Error handling mode for a `cast` entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CastErrorMode {
    /// Replace failed values with `null`.
    Null,
    /// Drop rows with failed casts.
    Skip,
    /// Fail the query.
    Fail,
}

/// Origin classification for a column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColumnOrigin {
    /// Raw column from a source.
    Raw,
    /// Computed column.
    Computed,
    /// Aggregated column.
    Aggregate,
}

/// Comparison operator for a field test.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompareOp {
    /// Equal (`==`).
    Eq,
    /// Not equal (`!=`).
    Ne,
    /// Greater than (`>`).
    Gt,
    /// Greater than or equal (`>=`).
    Ge,
    /// Less than (`<`).
    Lt,
    /// Less than or equal (`<=`).
    Le,
}

/// Text matching operator for a field test.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextOp {
    /// Case-sensitive prefix match.
    StartsWith,
    /// Case-sensitive suffix match.
    EndsWith,
    /// Case-sensitive substring match.
    Contains,
    /// Case-insensitive prefix match.
    IStartsWith,
    /// Case-insensitive suffix match.
    IEndsWith,
    /// Case-insensitive substring match.
    IContains,
    /// Case-sensitive `LIKE` match.
    Like,
    /// Negated case-sensitive `LIKE` match.
    NotLike,
    /// Case-insensitive `LIKE` match.
    ILike,
    /// Negated case-insensitive `LIKE` match.
    NotILike,
}

/// Right-hand side of an `in` or `not_in` test.
#[derive(Clone, Debug, PartialEq)]
pub enum InList {
    /// Inline list of operands.
    Items(Vec<Operand>),
    /// Whole-list parameter reference.
    Param(String),
}

/// Predicate applied to a field in a condition.
#[derive(Clone, Debug, PartialEq)]
pub enum TestOp {
    /// Comparison against an operand.
    Compare(CompareOp, Operand),
    /// Text test against an operand.
    Text(TextOp, Operand),
    /// Set membership test.
    In {
        /// True for `not_in`.
        negated: bool,
        /// Candidate values or parameter.
        list: InList,
    },
    /// Inclusive range test.
    Between(Operand, Operand),
    /// Nullness test.
    IsNull {
        /// True for `is_not_null`.
        negated: bool,
    },
}

/// Filter condition tree.
#[derive(Clone, Debug, PartialEq)]
pub enum Condition {
    /// Single field predicate.
    Test {
        /// Column name.
        field: String,
        /// Predicate operator and operands.
        op: TestOp,
        /// Optional source location.
        at: Option<Place>,
    },
    /// Conjunction of sub-conditions.
    And(Vec<Condition>),
    /// Disjunction of sub-conditions.
    Or(Vec<Condition>),
    /// Negation of a sub-condition.
    Not(Box<Condition>),
    /// Raw DTL expression predicate.
    Expr(Expr),
}

impl Drop for Condition {
    fn drop(&mut self) {
        let mut stack = Vec::new();
        drain_condition_children(self, &mut stack);
        while let Some(mut cond) = stack.pop() {
            drain_condition_children(&mut cond, &mut stack);
        }
    }
}

fn drain_condition_children(cond: &mut Condition, stack: &mut Vec<Condition>) {
    match cond {
        Condition::And(items) | Condition::Or(items) => {
            stack.append(items);
        }
        Condition::Not(inner) => {
            let prev = std::mem::replace(inner.as_mut(), Condition::And(Vec::new()));
            stack.push(prev);
        }
        Condition::Test { .. } | Condition::Expr(_) => {}
    }
}

/// Sort direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortDir {
    /// Ascending order.
    Asc,
    /// Descending order.
    Desc,
}

/// Placement of empty values in sorting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NullsOrder {
    /// Empty values first.
    First,
    /// Empty values last.
    Last,
}

/// Sort key target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OrderTarget {
    /// Column name.
    Field(String),
    /// Expression target.
    Expr(Expr),
}

/// Single sort key entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OrderKey {
    /// Field or expression to sort by.
    pub target: OrderTarget,
    /// Sort direction.
    pub dir: SortDir,
    /// Optional explicit null ordering.
    pub nulls: Option<NullsOrder>,
}
