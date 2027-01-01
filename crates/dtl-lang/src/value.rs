//! Runtime values, exact decimals, moments, errors, and comparisons for DTL.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashSet, btree_map};
use std::error::Error;
use std::fmt;
use std::iter;
use std::mem;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

use crate::Pos;

static NEXT_RUN_ID: AtomicU64 = AtomicU64::new(1);

const TEN_POW_38: u128 = 10_u128.pow(38);
const TWO_POW_63: f64 = 9_223_372_036_854_775_808.0;

/// Machine-readable category of a DTL runtime error.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RuntimeErrorKind {
    /// Reference to a variable that is not defined.
    UndefinedVar,
    /// Call to a function that does not exist.
    UnknownFunction,
    /// Ordering attempted on incompatible value types.
    NotComparable,
    /// Division or remainder by zero.
    DivideByZero,
    /// Numeric value exceeded representable bounds.
    Overflow,
    /// Field access on a value that has no fields.
    NoField,
    /// Index access on a value that cannot be indexed.
    NotIndexable,
    /// Invalid index type for a list.
    WrongIndex,
    /// Value had the wrong type for an operation or built-in.
    WrongType,
    /// Value was called where a function was required.
    NotAFunction,
    /// Argument failed record parameter validation.
    WrongRecord,
    /// Value had an acceptable type but invalid contents.
    BadValue,
    /// Error raised explicitly by `raise`.
    Raised,
    /// Execution exceeded the wall-clock time limit.
    LimitTime,
    /// Call nesting exceeded the depth limit.
    LimitDepth,
    /// Execution exceeded the step limit.
    LimitSteps,
    /// Execution exceeded the memory limit.
    LimitMemory,
    /// Produced string, list, or output exceeded a size limit.
    LimitSize,
    /// Caller cancelled the evaluation.
    Cancelled,
    /// Async host function was invoked from a synchronous run.
    AsyncRequired,
    /// Host policy denied entry to a function.
    Denied,
}

impl RuntimeErrorKind {
    /// Returns the lowercase wire name of this error kind.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::UndefinedVar => "undefined_var",
            Self::UnknownFunction => "unknown_function",
            Self::NotComparable => "not_comparable",
            Self::DivideByZero => "divide_by_zero",
            Self::Overflow => "overflow",
            Self::NoField => "no_field",
            Self::NotIndexable => "not_indexable",
            Self::WrongIndex => "wrong_index",
            Self::WrongType => "wrong_type",
            Self::NotAFunction => "not_a_function",
            Self::WrongRecord => "wrong_record",
            Self::BadValue => "bad_value",
            Self::Raised => "raised",
            Self::LimitTime => "limit_time",
            Self::LimitDepth => "limit_depth",
            Self::LimitSteps => "limit_steps",
            Self::LimitMemory => "limit_memory",
            Self::LimitSize => "limit_size",
            Self::Cancelled => "cancelled",
            Self::AsyncRequired => "async_required",
            Self::Denied => "denied",
        }
    }

    /// Returns whether `try`/`catch` may intercept this error kind.
    #[must_use]
    pub const fn is_catchable(self) -> bool {
        !matches!(
            self,
            Self::LimitTime
                | Self::LimitDepth
                | Self::LimitSteps
                | Self::LimitMemory
                | Self::Cancelled
                | Self::AsyncRequired
                | Self::Denied
        )
    }
}

/// Error produced while running or formatting DTL values.
#[derive(Clone, PartialEq, Eq)]
pub struct RuntimeError {
    /// Error category.
    pub kind: RuntimeErrorKind,
    /// Source position associated with the error.
    pub pos: Pos,
    /// Human-readable diagnostic message.
    pub message: String,
    /// When true, `try`/`catch` cannot intercept this error.
    pub is_final: bool,
}

impl fmt::Display for RuntimeError {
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

impl fmt::Debug for RuntimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl Error for RuntimeError {}

pub(crate) fn err_at(kind: RuntimeErrorKind, message: &str) -> RuntimeError {
    RuntimeError {
        kind,
        pos: Pos {
            line: 1,
            column: 1,
            offset: 0,
        },
        message: message.to_owned(),
        is_final: false,
    }
}

/// Fixed-width unsigned 384-bit integer (little-endian limbs) for overflow-free decimal math.
#[derive(Clone, Copy)]
struct U384([u64; 6]);

impl U384 {
    #[allow(
        clippy::cast_possible_truncation,
        reason = "extracts low and high 64-bit limbs from u128"
    )]
    const fn from_u128(value: u128) -> Self {
        Self([value as u64, (value >> 64) as u64, 0, 0, 0, 0])
    }

    fn cmp_limbs(self, rhs: Self) -> Ordering {
        for i in (0..6).rev() {
            match self.0[i].cmp(&rhs.0[i]) {
                Ordering::Equal => {}
                ord => return ord,
            }
        }
        Ordering::Equal
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "sum is masked into the lower 64-bit limb and carry shifted right"
    )]
    fn add_limbs(mut self, rhs: Self) -> Self {
        let mut carry = 0_u128;
        for i in 0..6 {
            let sum = u128::from(self.0[i]) + u128::from(rhs.0[i]) + carry;
            self.0[i] = sum as u64;
            carry = sum >> 64;
        }
        self
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "result in each limb is normalized into 0..2^64 before conversion"
    )]
    fn sub_limbs(mut self, rhs: Self) -> Self {
        let mut borrow = 0_i128;
        for i in 0..6 {
            let diff = i128::from(self.0[i]) - i128::from(rhs.0[i]) - borrow;
            if diff < 0 {
                self.0[i] = (diff + (1_i128 << 64)) as u64;
                borrow = 1;
            } else {
                self.0[i] = diff as u64;
                borrow = 0;
            }
        }
        self
    }

    fn shl_bits(mut self, mut bits: u32) -> Self {
        while bits >= 64 {
            self.0.rotate_right(1);
            self.0[0] = 0;
            bits -= 64;
        }
        if bits > 0 {
            let mut carry = 0_u64;
            for limb in &mut self.0 {
                let next_carry = *limb >> (64 - bits);
                *limb = (*limb << bits) | carry;
                carry = next_carry;
            }
        }
        self
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "product is split into lower 64-bit limb and upper 64-bit carry"
    )]
    fn mul_u64(mut self, rhs: u64) -> Self {
        let mut carry = 0_u128;
        let rhs = u128::from(rhs);
        for limb in &mut self.0 {
            let prod = u128::from(*limb) * rhs + carry;
            *limb = prod as u64;
            carry = prod >> 64;
        }
        self
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "extracts low and high 64-bit halves of u128"
    )]
    fn mul_u128(self, rhs: u128) -> Self {
        let p_lo = self.mul_u64(rhs as u64);
        let hi = (rhs >> 64) as u64;
        if hi == 0 {
            p_lo
        } else {
            p_lo.add_limbs(self.mul_u64(hi).shl_bits(64))
        }
    }

    fn mul_pow(mut self, base: u64, mut exp: u32, chunk: u32) -> Self {
        while exp > 0 {
            let step = exp.min(chunk);
            self = self.mul_u64(base.pow(step));
            exp -= step;
        }
        self
    }

    fn div_mod(self, den: Self) -> (Self, Self) {
        let mut q = Self::from_u128(0);
        let mut r = Self::from_u128(0);
        for bit in (0..384_usize).rev() {
            r = r.shl_bits(1);
            if (self.0[bit / 64] >> (bit % 64)) & 1 != 0 {
                r.0[0] |= 1;
            }
            if r.cmp_limbs(den) != Ordering::Less {
                r = r.sub_limbs(den);
                q.0[bit / 64] |= 1_u64 << (bit % 64);
            }
        }
        (q, r)
    }

    fn to_u128_if_lt_pow38(self) -> Option<u128> {
        if self.0[2] != 0 || self.0[3] != 0 || self.0[4] != 0 || self.0[5] != 0 {
            return None;
        }
        let val = u128::from(self.0[0]) | (u128::from(self.0[1]) << 64);
        (val < TEN_POW_38).then_some(val)
    }
}

/// Fixed-scale base-10 decimal (`unscaled * 10^-scale`) with at most 38 digits and scale 38.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DtlDecimal {
    unscaled: i128,
    scale: u8,
}

impl DtlDecimal {
    /// Maximum number of decimal digits allowed in `unscaled`.
    pub const MAX_DIGITS: u8 = 38;
    /// Maximum fractional scale allowed.
    pub const MAX_SCALE: u8 = 38;

    /// Constructs a validated decimal value.
    pub fn new(unscaled: i128, scale: u8) -> Result<Self, RuntimeError> {
        if scale > Self::MAX_SCALE {
            return Err(err_at(
                RuntimeErrorKind::BadValue,
                "decimal scale exceeds 38",
            ));
        }
        if unscaled.unsigned_abs() >= TEN_POW_38 {
            return Err(err_at(
                RuntimeErrorKind::Overflow,
                "decimal exceeds 38 digits",
            ));
        }
        Ok(Self { unscaled, scale })
    }

    /// Parses a plain decimal string without exponents, underscores, or whitespace.
    pub fn parse(text: &str) -> Result<Self, RuntimeError> {
        let bytes = text.as_bytes();
        let (neg, rest) = match bytes.first() {
            Some(b'-') => (true, &bytes[1..]),
            Some(b'+') => (false, &bytes[1..]),
            Some(_) => (false, bytes),
            None => return Err(err_at(RuntimeErrorKind::BadValue, "empty decimal text")),
        };
        let mut seen_dot = false;
        let mut digits = 0_usize;
        let mut scale = 0_usize;
        let mut mag = 0_u128;
        let mut overflow = false;
        for &b in rest {
            match b {
                b'.' if !seen_dot => seen_dot = true,
                b'0'..=b'9' => {
                    digits += 1;
                    if seen_dot {
                        scale += 1;
                    }
                    if !overflow {
                        match mag
                            .checked_mul(10)
                            .and_then(|v| v.checked_add(u128::from(b - b'0')))
                        {
                            Some(next) if next < TEN_POW_38 => mag = next,
                            _ => overflow = true,
                        }
                    }
                }
                _ => return Err(err_at(RuntimeErrorKind::BadValue, "invalid decimal syntax")),
            }
        }
        if digits == 0 {
            return Err(err_at(RuntimeErrorKind::BadValue, "decimal has no digits"));
        }
        if scale > usize::from(Self::MAX_SCALE) {
            return Err(err_at(
                RuntimeErrorKind::BadValue,
                "decimal scale exceeds 38",
            ));
        }
        if overflow {
            return Err(err_at(
                RuntimeErrorKind::Overflow,
                "decimal exceeds 38 digits",
            ));
        }
        #[allow(
            clippy::cast_possible_truncation,
            reason = "scale was checked to be at most 38"
        )]
        Ok(Self::from_signed_u128(mag, neg, scale as u8))
    }

    /// Converts a signed 64-bit integer into a scale-0 decimal.
    #[must_use]
    pub const fn from_i64(n: i64) -> Self {
        Self {
            unscaled: n as i128,
            scale: 0,
        }
    }

    /// Returns the signed unscaled integer coefficient.
    #[must_use]
    pub const fn unscaled(self) -> i128 {
        self.unscaled
    }

    /// Returns the base-10 fractional scale.
    #[must_use]
    pub const fn scale(self) -> u8 {
        self.scale
    }

    /// Negates this decimal while preserving its scale.
    #[allow(
        clippy::unnecessary_wraps,
        reason = "public signature returns Result to match checked decimal operations"
    )]
    pub fn checked_neg(self) -> Result<Self, RuntimeError> {
        Ok(Self {
            unscaled: -self.unscaled,
            scale: self.scale,
        })
    }

    /// Adds two decimals, rescaling to `max(self.scale, rhs.scale)`.
    pub fn checked_add(self, rhs: Self) -> Result<Self, RuntimeError> {
        self.signed_add_sub(rhs, false)
    }

    /// Subtracts `rhs` from `self`, rescaling to `max(self.scale, rhs.scale)`.
    pub fn checked_sub(self, rhs: Self) -> Result<Self, RuntimeError> {
        self.signed_add_sub(rhs, true)
    }

    /// Multiplies two decimals with `scale = self.scale + rhs.scale`.
    pub fn checked_mul(self, rhs: Self) -> Result<Self, RuntimeError> {
        let scale = self.scale + rhs.scale;
        if scale > Self::MAX_SCALE {
            return Err(err_at(
                RuntimeErrorKind::Overflow,
                "decimal scale exceeds 38",
            ));
        }
        let mag =
            U384::from_u128(self.unscaled.unsigned_abs()).mul_u128(rhs.unscaled.unsigned_abs());
        let neg = (self.unscaled < 0) ^ (rhs.unscaled < 0);
        Self::from_magnitude(mag, neg, scale)
    }

    /// Divides `self` by `rhs` at `div_scale`, rounding half away from zero.
    pub fn checked_div(self, rhs: Self, div_scale: u8) -> Result<Self, RuntimeError> {
        if div_scale > Self::MAX_SCALE {
            return Err(err_at(
                RuntimeErrorKind::BadValue,
                "decimal scale exceeds 38",
            ));
        }
        if rhs.unscaled == 0 {
            return Err(err_at(RuntimeErrorKind::DivideByZero, "division by zero"));
        }
        let num = U384::from_u128(self.unscaled.unsigned_abs()).mul_pow(
            10,
            u32::from(div_scale) + u32::from(rhs.scale),
            19,
        );
        let den =
            U384::from_u128(rhs.unscaled.unsigned_abs()).mul_pow(10, u32::from(self.scale), 19);
        let (q, r) = num.div_mod(den);
        // Proof that rounding cannot overflow: let k = div_scale + rhs.scale - self.scale.
        // Having |rhs|*10^38 - |self|*10^k <= |rhs|/2 with positive integer operands forces
        // |self| >= 10^38 when k <= 38, and forces an integer in (0, 0.5) when k > 38.
        let val = q
            .to_u128_if_lt_pow38()
            .ok_or_else(|| err_at(RuntimeErrorKind::Overflow, "decimal exceeds 38 digits"))?;
        let round_up = r.shl_bits(1).cmp_limbs(den) != Ordering::Less;
        let neg = (self.unscaled < 0) ^ (rhs.unscaled < 0);
        Ok(Self::from_signed_u128(
            val + u128::from(round_up),
            neg,
            div_scale,
        ))
    }

    /// Computes the exact remainder at `max(self.scale, rhs.scale)`.
    pub fn checked_rem(self, rhs: Self) -> Result<Self, RuntimeError> {
        if rhs.unscaled == 0 {
            return Err(err_at(RuntimeErrorKind::DivideByZero, "remainder by zero"));
        }
        let scale = self.scale.max(rhs.scale);
        let num = U384::from_u128(self.unscaled.unsigned_abs()).mul_pow(
            10,
            u32::from(scale - self.scale),
            19,
        );
        let den = U384::from_u128(rhs.unscaled.unsigned_abs()).mul_pow(
            10,
            u32::from(scale - rhs.scale),
            19,
        );
        let (_, r) = num.div_mod(den);
        Self::from_magnitude(r, self.unscaled < 0, scale)
    }

    fn signed_add_sub(self, rhs: Self, sub_rhs: bool) -> Result<Self, RuntimeError> {
        let scale = self.scale.max(rhs.scale);
        let a = U384::from_u128(self.unscaled.unsigned_abs()).mul_pow(
            10,
            u32::from(scale - self.scale),
            19,
        );
        let b = U384::from_u128(rhs.unscaled.unsigned_abs()).mul_pow(
            10,
            u32::from(scale - rhs.scale),
            19,
        );
        let a_neg = self.unscaled < 0;
        let b_neg = (rhs.unscaled < 0) ^ sub_rhs;
        let (mag, neg) = if a_neg == b_neg {
            (a.add_limbs(b), a_neg)
        } else if a.cmp_limbs(b) == Ordering::Less {
            (b.sub_limbs(a), b_neg)
        } else {
            (a.sub_limbs(b), a_neg)
        };
        Self::from_magnitude(mag, neg, scale)
    }

    #[allow(
        clippy::cast_possible_wrap,
        reason = "mag is strictly less than 10^38, which fits in positive i128"
    )]
    const fn from_signed_u128(mag: u128, neg: bool, scale: u8) -> Self {
        let unscaled = if neg && mag != 0 {
            -(mag as i128)
        } else {
            mag as i128
        };
        Self { unscaled, scale }
    }

    fn from_magnitude(mag: U384, neg: bool, scale: u8) -> Result<Self, RuntimeError> {
        let val = mag
            .to_u128_if_lt_pow38()
            .ok_or_else(|| err_at(RuntimeErrorKind::Overflow, "decimal exceeds 38 digits"))?;
        Ok(Self::from_signed_u128(val, neg, scale))
    }
}

/// Instant in UTC paired with a display offset and optional zone label.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DateTimeValue {
    /// Seconds since the Unix epoch in UTC.
    pub epoch_secs: i64,
    /// Nanosecond component within the second (`0..1_000_000_000`).
    pub nanos: u32,
    /// Display offset from UTC in seconds (`-86_399..=86_399`).
    pub offset_secs: i32,
    /// Optional zone name; `None` or `Some("")` repeats the bare offset.
    pub zone: Option<Arc<str>>,
}

/// Opaque handle identifying a closure bound within one evaluation run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FunctionRef {
    run_id: u64,
    index: u32,
    generation: u32,
}

impl FunctionRef {
    /// Allocates a function reference tagged with a fresh monotonic run id starting at 1.
    #[must_use]
    pub fn allocate(index: u32, generation: u32) -> Self {
        Self {
            run_id: next_run_id(),
            index,
            generation,
        }
    }

    /// Returns the arena slot index of this function handle.
    #[must_use]
    pub const fn index(self) -> u32 {
        self.index
    }
}

pub(crate) fn next_run_id() -> u64 {
    NEXT_RUN_ID.fetch_add(1, AtomicOrdering::Relaxed)
}

/// Static cause attached to an unknown fact in access-rule evaluation mode.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct UnknownReason(pub Arc<str>);

/// Immutable DTL runtime value with `O(1)` cloning via `Arc`.
#[derive(Clone)]
pub enum Value {
    /// Empty `null` value.
    Null,
    /// Boolean value.
    Bool(bool),
    /// Signed 64-bit integer value.
    Int(i64),
    /// IEEE 754 binary64 floating-point value.
    Float(f64),
    /// Fixed-scale base-10 decimal value.
    Decimal(DtlDecimal),
    /// Immutable UTF-8 text value.
    String(Arc<str>),
    /// Immutable list of values.
    Array(Arc<[Value]>),
    /// Immutable object mapping sorted UTF-8 keys to values.
    Object(Arc<BTreeMap<Arc<str>, Value>>),
    /// Timestamp with display offset and optional zone name.
    DateTime(DateTimeValue),
    /// Opaque closure reference.
    Function(FunctionRef),
    /// Unknown fact used in three-valued access-rule evaluation.
    Unknown(UnknownReason),
}

impl Drop for Value {
    fn drop(&mut self) {
        let mut stack = Vec::new();
        self.drain_unique_children(&mut stack);
        while let Some(mut child) = stack.pop() {
            child.drain_unique_children(&mut stack);
        }
    }
}

impl Value {
    fn drain_unique_children(&mut self, stack: &mut Vec<Self>) {
        match self {
            Self::Array(arc) => {
                if let Some(items) = Arc::get_mut(arc) {
                    for item in items {
                        if matches!(item, Self::Array(_) | Self::Object(_)) {
                            stack.push(mem::replace(item, Self::Null));
                        }
                    }
                }
            }
            Self::Object(arc) => {
                if let Some(map) = Arc::get_mut(arc) {
                    for val in map.values_mut() {
                        if matches!(val, Self::Array(_) | Self::Object(_)) {
                            stack.push(mem::replace(val, Self::Null));
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// Returns the DTL type name, or `None` for `Value::Unknown`.
    #[must_use]
    pub const fn type_name(&self) -> Option<&'static str> {
        match self {
            Self::Null => Some("null"),
            Self::Bool(_) => Some("bool"),
            Self::Int(_) => Some("int"),
            Self::Float(_) => Some("float"),
            Self::Decimal(_) => Some("decimal"),
            Self::String(_) => Some("string"),
            Self::Array(_) => Some("array"),
            Self::Object(_) => Some("object"),
            Self::DateTime(_) => Some("datetime"),
            Self::Function(_) => Some("unknown"),
            Self::Unknown(_) => None,
        }
    }

    /// Returns whether this value counts as true in standard DTL evaluation.
    #[must_use]
    pub fn is_truthy(&self) -> bool {
        match self {
            Self::Null | Self::Bool(false) | Self::Unknown(_) => false,
            Self::Int(n) => *n != 0,
            Self::Float(x) => *x != 0.0,
            Self::Decimal(d) => d.unscaled != 0,
            Self::String(s) => !s.is_empty(),
            Self::Array(items) => !items.is_empty(),
            Self::Bool(true) | Self::Object(_) | Self::DateTime(_) | Self::Function(_) => true,
        }
    }
}

fn canonical_pair(pa: usize, pb: usize) -> (usize, usize) {
    if pa <= pb { (pa, pb) } else { (pb, pa) }
}

enum CursorStep<'a> {
    Matched(PairCursor<'a>, &'a Value, &'a Value),
    KeyMismatch {
        vx: &'a Value,
        ix: btree_map::Iter<'a, Arc<str>, Value>,
        vy: &'a Value,
        iy: btree_map::Iter<'a, Arc<str>, Value>,
    },
}

enum PairCursor<'a> {
    Array {
        ax: &'a [Value],
        ay: &'a [Value],
        idx: usize,
    },
    Object {
        ix: btree_map::Iter<'a, Arc<str>, Value>,
        iy: btree_map::Iter<'a, Arc<str>, Value>,
    },
}

impl<'a> PairCursor<'a> {
    fn open(a: &'a Value, b: &'a Value) -> Option<(Self, (usize, usize))> {
        match (a, b) {
            (Value::Array(ax), Value::Array(ay)) if ax.len() == ay.len() => Some((
                Self::Array { ax, ay, idx: 0 },
                (Arc::as_ptr(ax).addr(), Arc::as_ptr(ay).addr()),
            )),
            (Value::Object(ox), Value::Object(oy)) if ox.len() == oy.len() => Some((
                Self::Object {
                    ix: ox.iter(),
                    iy: oy.iter(),
                },
                (Arc::as_ptr(ox).addr(), Arc::as_ptr(oy).addr()),
            )),
            _ => None,
        }
    }

    fn next_step(self) -> Option<CursorStep<'a>> {
        match self {
            Self::Array { ax, ay, mut idx } => {
                if idx >= ax.len() {
                    None
                } else {
                    let i = idx;
                    idx += 1;
                    Some(CursorStep::Matched(
                        Self::Array { ax, ay, idx },
                        &ax[i],
                        &ay[i],
                    ))
                }
            }
            Self::Object { mut ix, mut iy } => match (ix.next(), iy.next()) {
                (Some((kx, vx)), Some((ky, vy))) => {
                    if kx == ky {
                        Some(CursorStep::Matched(Self::Object { ix, iy }, vx, vy))
                    } else {
                        Some(CursorStep::KeyMismatch { vx, ix, vy, iy })
                    }
                }
                _ => None,
            },
        }
    }
}

enum ContainerRef<'a> {
    Array(&'a [Value], usize),
    Object(&'a BTreeMap<Arc<str>, Value>, usize),
}

impl<'a> ContainerRef<'a> {
    fn of(value: &'a Value) -> Option<Self> {
        match value {
            Value::Array(items) => Some(Self::Array(items, Arc::as_ptr(items).addr())),
            Value::Object(map) => Some(Self::Object(map, Arc::as_ptr(map).addr())),
            _ => None,
        }
    }

    const fn addr(&self) -> usize {
        match self {
            Self::Array(_, addr) | Self::Object(_, addr) => *addr,
        }
    }

    fn push_rev(self, stack: &mut Vec<&'a Value>) {
        match self {
            Self::Array(items, _) => stack.extend(items.iter().rev()),
            Self::Object(map, _) => stack.extend(map.values().rev()),
        }
    }
}

fn structural_eq_scalar(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Int(x), Value::Int(y)) => x == y,
        (Value::Float(x), Value::Float(y)) => x.to_bits() == y.to_bits(),
        (Value::Decimal(x), Value::Decimal(y)) => x == y,
        (Value::String(x), Value::String(y)) => x == y,
        (Value::DateTime(x), Value::DateTime(y)) => x == y,
        (Value::Function(x), Value::Function(y)) => x == y,
        (Value::Unknown(x), Value::Unknown(y)) => x == y,
        _ => false,
    }
}

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        enum EqItem<'a> {
            Compare(&'a Value, &'a Value),
            Cursor(PairCursor<'a>),
        }

        let mut stack = vec![EqItem::Compare(self, other)];
        let mut visited = HashSet::new();
        while let Some(item) = stack.pop() {
            match item {
                EqItem::Compare(a, b) => {
                    if let Some((cursor, (pa, pb))) = PairCursor::open(a, b) {
                        if pa == pb || !visited.insert(canonical_pair(pa, pb)) {
                            continue;
                        }
                        stack.push(EqItem::Cursor(cursor));
                    } else if !structural_eq_scalar(a, b) {
                        return false;
                    }
                }
                EqItem::Cursor(cursor) => match cursor.next_step() {
                    None => {}
                    Some(CursorStep::Matched(rest, vx, vy)) => {
                        stack.push(EqItem::Cursor(rest));
                        stack.push(EqItem::Compare(vx, vy));
                    }
                    Some(CursorStep::KeyMismatch { .. }) => return false,
                },
            }
        }
        true
    }
}

enum DebugFrame<'a> {
    Val(&'a Value),
    Array {
        items: &'a [Value],
        idx: usize,
    },
    Object {
        iter: btree_map::Iter<'a, Arc<str>, Value>,
        need_sep: bool,
    },
}

impl fmt::Debug for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut stack = vec![DebugFrame::Val(self)];
        let mut visited = HashSet::new();
        while let Some(frame) = stack.pop() {
            let step_res = match frame {
                DebugFrame::Array { items, mut idx } => {
                    if idx == items.len() {
                        f.write_str("])")
                    } else {
                        let sep = idx > 0;
                        let item = &items[idx];
                        idx += 1;
                        stack.push(DebugFrame::Array { items, idx });
                        stack.push(DebugFrame::Val(item));
                        if sep { f.write_str(", ") } else { Ok(()) }
                    }
                }
                DebugFrame::Object { mut iter, need_sep } => {
                    if let Some((k, v)) = iter.next() {
                        stack.push(DebugFrame::Object {
                            iter,
                            need_sep: true,
                        });
                        stack.push(DebugFrame::Val(v));
                        let sep_res = if need_sep { f.write_str(", ") } else { Ok(()) };
                        sep_res.and_then(|()| write!(f, "{k:?}: "))
                    } else {
                        f.write_str("})")
                    }
                }
                DebugFrame::Val(val) => match val {
                    Self::Null => f.write_str("Null"),
                    Self::Bool(b) => write!(f, "Bool({b})"),
                    Self::Int(n) => write!(f, "Int({n})"),
                    Self::Float(x) => write!(f, "Float({x:?})"),
                    Self::Decimal(d) => write!(f, "Decimal({d:?})"),
                    Self::String(s) => write!(f, "String({s:?})"),
                    Self::DateTime(dt) => write!(f, "DateTime({dt:?})"),
                    Self::Function(fr) => write!(f, "Function({fr:?})"),
                    Self::Unknown(r) => write!(f, "Unknown({r:?})"),
                    Self::Array(items) => {
                        if visited.insert(Arc::as_ptr(items).addr()) {
                            stack.push(DebugFrame::Array { items, idx: 0 });
                            f.write_str("Array([")
                        } else {
                            f.write_str("Array(<shared>)")
                        }
                    }
                    Self::Object(map) => {
                        if visited.insert(Arc::as_ptr(map).addr()) {
                            stack.push(DebugFrame::Object {
                                iter: map.iter(),
                                need_sep: false,
                            });
                            f.write_str("Object({")
                        } else {
                            f.write_str("Object(<shared>)")
                        }
                    }
                },
            };
            step_res?;
        }
        Ok(())
    }
}

/// Three-valued result of an access-rule evaluation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TriBool {
    /// Rule evaluated to true.
    Yes,
    /// Rule evaluated to false or null.
    No,
    /// Rule depended on unknown facts or a limit.
    Unknown(Vec<UnknownReason>),
}

/// Three-valued equality result for access-rule mode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EqAccess {
    /// Values are definitely equal.
    Yes,
    /// Values are definitely not equal.
    No,
    /// Equality depends on one or more unknown facts.
    Unknown(Vec<UnknownReason>),
}

#[derive(Clone, Copy)]
enum NumVal {
    Int(i64),
    Float(f64),
    Dec(DtlDecimal),
}

fn split_decimal(d: DtlDecimal) -> (u128, u128) {
    let mag = d.unscaled.unsigned_abs();
    let p = 10_u128.pow(u32::from(d.scale));
    let frac_factor = 10_u128.pow(u32::from(DtlDecimal::MAX_SCALE - d.scale));
    (mag / p, (mag % p) * frac_factor)
}

fn cmp_decimal(a: DtlDecimal, b: DtlDecimal) -> Ordering {
    match (a.unscaled.cmp(&0), b.unscaled.cmp(&0)) {
        (Ordering::Less, Ordering::Less) => split_decimal(b).cmp(&split_decimal(a)),
        (Ordering::Greater, Ordering::Greater) => split_decimal(a).cmp(&split_decimal(b)),
        (sa, sb) => sa.cmp(&sb),
    }
}

fn cmp_decimal_f64(d: DtlDecimal, f: f64) -> Option<Ordering> {
    if f.is_nan() {
        return None;
    }
    if f == f64::INFINITY {
        return Some(Ordering::Less);
    }
    if f == f64::NEG_INFINITY {
        return Some(Ordering::Greater);
    }
    let f_sign = if f == 0.0 {
        Ordering::Equal
    } else if f < 0.0 {
        Ordering::Less
    } else {
        Ordering::Greater
    };
    match (d.unscaled.cmp(&0), f_sign) {
        (Ordering::Equal, Ordering::Equal) => return Some(Ordering::Equal),
        (Ordering::Less, Ordering::Equal | Ordering::Greater)
        | (Ordering::Equal, Ordering::Greater) => return Some(Ordering::Less),
        (Ordering::Greater, Ordering::Equal | Ordering::Less)
        | (Ordering::Equal, Ordering::Less) => return Some(Ordering::Greater),
        (Ordering::Less, Ordering::Less) | (Ordering::Greater, Ordering::Greater) => {}
    }
    let abs_f = f.abs();
    let mag_ord = if abs_f > 1e38_f64 {
        Ordering::Less
    } else if abs_f <= 1e-38_f64 {
        Ordering::Greater
    } else {
        let bits = abs_f.to_bits();
        #[allow(
            clippy::cast_possible_truncation,
            reason = "exponent field is masked to 11 bits (0..=2047)"
        )]
        let exp2 = (((bits >> 52) & 0x7ff) as i32) - 1023 - 52;
        let mantissa = (bits & ((1_u64 << 52) - 1)) | (1_u64 << 52);
        let lhs = U384::from_u128(u128::from(mantissa)).mul_pow(5, u32::from(d.scale), 27);
        let rhs = U384::from_u128(d.unscaled.unsigned_abs());
        let k = exp2 + i32::from(d.scale);
        if k >= 0 {
            rhs.cmp_limbs(lhs.shl_bits(k.unsigned_abs()))
        } else {
            rhs.shl_bits(k.unsigned_abs()).cmp_limbs(lhs)
        }
    };
    Some(if d.unscaled < 0 {
        mag_ord.reverse()
    } else {
        mag_ord
    })
}

#[allow(
    clippy::float_cmp,
    reason = "exact comparison against -2^63 which is exactly representable in IEEE 754 binary64"
)]
fn cmp_i64_f64(i: i64, f: f64) -> Option<Ordering> {
    if f.is_nan() {
        return None;
    }
    if f >= TWO_POW_63 {
        return Some(Ordering::Less);
    }
    if f < -TWO_POW_63 {
        return Some(Ordering::Greater);
    }
    if f == -TWO_POW_63 {
        return Some(i.cmp(&i64::MIN));
    }
    let t_f = f.trunc();
    #[allow(
        clippy::cast_possible_truncation,
        reason = "f is strictly between -2^63 and 2^63 so trunc fits in i64"
    )]
    let t = t_f as i64;
    match i.cmp(&t) {
        Ordering::Equal => t_f.partial_cmp(&f),
        ord => Some(ord),
    }
}

fn cmp_num_val(a: NumVal, b: NumVal) -> Option<Ordering> {
    match (a, b) {
        (NumVal::Int(x), NumVal::Int(y)) => Some(x.cmp(&y)),
        (NumVal::Float(x), NumVal::Float(y)) => x.partial_cmp(&y),
        (NumVal::Dec(x), NumVal::Dec(y)) => Some(cmp_decimal(x, y)),
        (NumVal::Int(x), NumVal::Float(y)) => cmp_i64_f64(x, y),
        (NumVal::Float(x), NumVal::Int(y)) => cmp_i64_f64(y, x).map(Ordering::reverse),
        (NumVal::Int(x), NumVal::Dec(y)) => Some(cmp_decimal(DtlDecimal::from_i64(x), y)),
        (NumVal::Dec(x), NumVal::Int(y)) => Some(cmp_decimal(x, DtlDecimal::from_i64(y))),
        (NumVal::Dec(x), NumVal::Float(y)) => cmp_decimal_f64(x, y),
        (NumVal::Float(x), NumVal::Dec(y)) => cmp_decimal_f64(y, x).map(Ordering::reverse),
    }
}

fn as_num_val(v: &Value, bool_as_int: bool) -> Option<NumVal> {
    match v {
        Value::Int(n) => Some(NumVal::Int(*n)),
        Value::Float(x) => Some(NumVal::Float(*x)),
        Value::Decimal(d) => Some(NumVal::Dec(*d)),
        Value::Bool(b) if bool_as_int => Some(NumVal::Int(i64::from(*b))),
        _ => None,
    }
}

fn dtl_eq_scalar(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::String(x), Value::String(y)) => x == y,
        (Value::DateTime(x), Value::DateTime(y)) => {
            x.epoch_secs == y.epoch_secs && x.nanos == y.nanos
        }
        _ => match (as_num_val(a, false), as_num_val(b, false)) {
            (Some(na), Some(nb)) => cmp_num_val(na, nb) == Some(Ordering::Equal),
            _ => false,
        },
    }
}

fn scan_unknown_into(
    root: &Value,
    visited: &mut HashSet<usize>,
    out: &mut Vec<UnknownReason>,
    seen: &mut HashSet<Arc<str>>,
    step: &mut dyn FnMut(u64) -> Result<(), RuntimeError>,
) -> Result<(), RuntimeError> {
    let mut stack = vec![root];
    while let Some(cur) = stack.pop() {
        step(1)?;
        if let Value::Unknown(reason) = cur {
            if seen.insert(Arc::clone(&reason.0)) {
                out.push(reason.clone());
            }
        } else if let Some(container) = ContainerRef::of(cur)
            && visited.insert(container.addr())
        {
            container.push_rev(&mut stack);
        }
    }
    Ok(())
}

/// Iterative DTL equality (`==`), distinct from structural `PartialEq`.
#[must_use]
pub fn dtl_eq(a: &Value, b: &Value) -> bool {
    dtl_eq_with_budget(a, b, &mut |_| Ok(())).unwrap_or(false)
}

/// Budget-checked iterative DTL equality (`==`).
pub fn dtl_eq_with_budget(
    a: &Value,
    b: &Value,
    step: &mut dyn FnMut(u64) -> Result<(), RuntimeError>,
) -> Result<bool, RuntimeError> {
    enum EqFrame<'a> {
        Compare(&'a Value, &'a Value),
        Cursor {
            cursor: PairCursor<'a>,
            key: (usize, usize),
        },
    }

    let mut stack = vec![EqFrame::Compare(a, b)];
    let mut proven_eq = HashSet::new();
    while let Some(frame) = stack.pop() {
        step(1)?;
        match frame {
            EqFrame::Compare(x, y) => {
                if let Some((cursor, (pa, pb))) = PairCursor::open(x, y) {
                    let key = canonical_pair(pa, pb);
                    if proven_eq.contains(&key) {
                        continue;
                    }
                    stack.push(EqFrame::Cursor { cursor, key });
                } else if !dtl_eq_scalar(x, y) {
                    return Ok(false);
                }
            }
            EqFrame::Cursor { cursor, key } => match cursor.next_step() {
                None => {
                    proven_eq.insert(key);
                }
                Some(CursorStep::Matched(rest, vx, vy)) => {
                    stack.push(EqFrame::Cursor { cursor: rest, key });
                    stack.push(EqFrame::Compare(vx, vy));
                }
                Some(CursorStep::KeyMismatch { .. }) => return Ok(false),
            },
        }
    }
    Ok(true)
}

/// Iterative access-mode DTL equality (`==`).
#[must_use]
pub fn dtl_eq_access(a: &Value, b: &Value) -> EqAccess {
    dtl_eq_access_with_budget(a, b, &mut |_| Ok(())).unwrap_or(EqAccess::No)
}

/// Budget-checked iterative access-mode DTL equality (`==`).
pub fn dtl_eq_access_with_budget(
    a: &Value,
    b: &Value,
    step: &mut dyn FnMut(u64) -> Result<(), RuntimeError>,
) -> Result<EqAccess, RuntimeError> {
    enum AccessFrame<'a> {
        Compare(&'a Value, &'a Value),
        Cursor(PairCursor<'a>),
    }

    let mut stack = vec![AccessFrame::Compare(a, b)];
    let mut visited_pairs = HashSet::new();
    let mut scan_visited = HashSet::new();
    let mut reasons = Vec::new();
    let mut seen_reasons = HashSet::new();
    let mut all_yes = true;
    while let Some(frame) = stack.pop() {
        step(1)?;
        match frame {
            AccessFrame::Compare(x, y) => {
                if let Some((cursor, addrs)) = PairCursor::open(x, y) {
                    if visited_pairs.insert(addrs) {
                        stack.push(AccessFrame::Cursor(cursor));
                    }
                } else if !dtl_eq_scalar(x, y) {
                    all_yes = false;
                    scan_unknown_into(x, &mut scan_visited, &mut reasons, &mut seen_reasons, step)?;
                    scan_unknown_into(y, &mut scan_visited, &mut reasons, &mut seen_reasons, step)?;
                }
            }
            AccessFrame::Cursor(cursor) => match cursor.next_step() {
                None => {}
                Some(CursorStep::Matched(rest, vx, vy)) => {
                    stack.push(AccessFrame::Cursor(rest));
                    stack.push(AccessFrame::Compare(vx, vy));
                }
                Some(CursorStep::KeyMismatch { vx, ix, vy, iy }) => {
                    all_yes = false;
                    for v in iter::once(vx)
                        .chain(ix.map(|(_, v)| v))
                        .chain(iter::once(vy))
                        .chain(iy.map(|(_, v)| v))
                    {
                        scan_unknown_into(
                            v,
                            &mut scan_visited,
                            &mut reasons,
                            &mut seen_reasons,
                            step,
                        )?;
                    }
                }
            },
        }
    }
    if !reasons.is_empty() {
        Ok(EqAccess::Unknown(reasons))
    } else if all_yes {
        Ok(EqAccess::Yes)
    } else {
        Ok(EqAccess::No)
    }
}

/// Exact ordering for numbers, texts, and moments; `None` for `NaN` or incomparable types.
#[must_use]
pub fn dtl_cmp(a: &Value, b: &Value) -> Option<Ordering> {
    match (a, b) {
        (Value::String(x), Value::String(y)) => Some(x.cmp(y)),
        (Value::DateTime(x), Value::DateTime(y)) => {
            Some((x.epoch_secs, x.nanos).cmp(&(y.epoch_secs, y.nanos)))
        }
        _ => match (as_num_val(a, false), as_num_val(b, false)) {
            (Some(na), Some(nb)) => cmp_num_val(na, nb),
            _ => None,
        },
    }
}

/// Access-mode ordering returning deduplicated first-seen unknown reasons on any `Unknown`.
pub fn dtl_cmp_access(a: &Value, b: &Value) -> Result<Option<Ordering>, Vec<UnknownReason>> {
    dtl_cmp_access_with_budget(a, b, &mut |_| Ok(())).unwrap_or(Ok(None))
}

/// Budget-checked access-mode ordering returning deduplicated first-seen unknown reasons.
pub fn dtl_cmp_access_with_budget(
    a: &Value,
    b: &Value,
    step: &mut dyn FnMut(u64) -> Result<(), RuntimeError>,
) -> Result<Result<Option<Ordering>, Vec<UnknownReason>>, RuntimeError> {
    let mut reasons = Vec::new();
    let needs_scan = matches!(a, Value::Unknown(_) | Value::Array(_) | Value::Object(_))
        || matches!(b, Value::Unknown(_) | Value::Array(_) | Value::Object(_));
    if needs_scan {
        let mut visited = HashSet::new();
        let mut seen = HashSet::new();
        scan_unknown_into(a, &mut visited, &mut reasons, &mut seen, step)?;
        scan_unknown_into(b, &mut visited, &mut reasons, &mut seen, step)?;
    } else {
        step(1)?;
    }
    if reasons.is_empty() {
        Ok(Ok(dtl_cmp(a, b)))
    } else {
        Ok(Err(reasons))
    }
}

/// Budget-checked iterative scan returning deduplicated first-seen unknown reasons.
pub fn scan_unknown_with_budget(
    value: &Value,
    step: &mut dyn FnMut(u64) -> Result<(), RuntimeError>,
) -> Result<Vec<UnknownReason>, RuntimeError> {
    let mut visited = HashSet::new();
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    scan_unknown_into(value, &mut visited, &mut out, &mut seen, step)?;
    Ok(out)
}

const fn sort_rank(v: &Value) -> u8 {
    match v {
        Value::Int(_) | Value::Float(_) | Value::Decimal(_) | Value::Bool(_) => 0,
        Value::String(_) => 1,
        Value::DateTime(_) => 2,
        Value::Array(_) | Value::Object(_) | Value::Function(_) | Value::Unknown(_) => 3,
        Value::Null => 4,
    }
}

/// Total preorder used by `sort`, `sort_by`, `min`, `max`, and `mode`.
#[must_use]
pub fn dtl_sort_cmp(a: &Value, b: &Value) -> Ordering {
    let ra = sort_rank(a);
    let rb = sort_rank(b);
    if ra != rb {
        return ra.cmp(&rb);
    }
    match (a, b) {
        (Value::Float(x), Value::Float(y)) if x.is_nan() && y.is_nan() => Ordering::Equal,
        (Value::Float(x), _) if x.is_nan() => Ordering::Less,
        (_, Value::Float(y)) if y.is_nan() => Ordering::Greater,
        (Value::String(x), Value::String(y)) => x.cmp(y),
        (Value::DateTime(x), Value::DateTime(y)) => {
            (x.epoch_secs, x.nanos).cmp(&(y.epoch_secs, y.nanos))
        }
        _ => match (as_num_val(a, true), as_num_val(b, true)) {
            (Some(na), Some(nb)) => cmp_num_val(na, nb).unwrap_or(Ordering::Equal),
            _ => Ordering::Equal,
        },
    }
}
