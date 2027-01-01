//! Tests for Piece 2.6a: runtime values, `DtlDecimal`, comparisons, and Go-exact formatting.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashSet};
use std::error::Error;
use std::sync::Arc;
use std::thread;

use dtl_lang::{
    DateTimeValue, DtlDecimal, EqAccess, FunctionRef, Pos, RuntimeError, RuntimeErrorKind,
    UnknownReason, Value, dtl_cmp, dtl_cmp_access, dtl_cmp_access_with_budget, dtl_eq,
    dtl_eq_access, dtl_eq_access_with_budget, dtl_eq_with_budget, dtl_sort_cmp,
    format_container_value, format_datetime, format_decimal, format_value,
    scan_unknown_with_budget,
};

const MAX_UNSCALED: i128 = 10_i128.pow(38) - 1;
const TEN_POW_38: i128 = 10_i128.pow(38);
const TEN_POW_37: i128 = 10_i128.pow(37);
const TEN_POW_20: i128 = 10_i128.pow(20);
const TEN_POW_19: i128 = 10_i128.pow(19);
const TEN_POW_18: i128 = 10_i128.pow(18);
const ONE_MIB: usize = 1024 * 1024;
const GO_MAX_FLOAT_WHOLE: &str = "100000000000000001097906362944045541740492309677311846336810682903157585404911491537163328978494688899061249669721172515611590283743140088328307009198146046031271664502933027185697489699588559043338384466165001178426897626212945177628091195786707458122783970171784415105291802893207873272974885715430223118336.0";

fn dec(unscaled: i128, scale: u8) -> DtlDecimal {
    DtlDecimal::new(unscaled, scale).expect("valid decimal")
}

fn dval(unscaled: i128, scale: u8) -> Value {
    Value::Decimal(dec(unscaled, scale))
}

fn dparse(text: &str) -> Value {
    Value::Decimal(DtlDecimal::parse(text).expect("valid decimal text"))
}

fn s(text: &str) -> Value {
    Value::String(Arc::from(text))
}

fn u(reason: &str) -> Value {
    Value::Unknown(UnknownReason(Arc::from(reason)))
}

fn ur(reason: &str) -> UnknownReason {
    UnknownReason(Arc::from(reason))
}

fn arr(items: Vec<Value>) -> Value {
    Value::Array(Arc::from(items))
}

fn obj(entries: Vec<(&str, Value)>) -> Value {
    let mut map = BTreeMap::new();
    for (k, v) in entries {
        map.insert(Arc::from(k), v);
    }
    Value::Object(Arc::new(map))
}

fn dt(epoch_secs: i64, nanos: u32, offset_secs: i32, zone: Option<&str>) -> DateTimeValue {
    DateTimeValue {
        epoch_secs,
        nanos,
        offset_secs,
        zone: zone.map(Arc::from),
    }
}

fn next_up(x: f64) -> f64 {
    f64::from_bits(x.to_bits() + 1)
}

fn next_down_neg(x: f64) -> f64 {
    f64::from_bits(x.to_bits() + 1)
}

fn make_dag_array(levels: usize, leaf: Value) -> Value {
    let mut cur = leaf;
    for _ in 0..levels {
        cur = Value::Array(Arc::from(vec![cur.clone(), cur]));
    }
    cur
}

fn make_dag_object(levels: usize, leaf: Value) -> Value {
    let mut cur = leaf;
    for _ in 0..levels {
        let mut map = BTreeMap::new();
        map.insert(Arc::from("a"), cur.clone());
        map.insert(Arc::from("b"), cur);
        cur = Value::Object(Arc::new(map));
    }
    cur
}

fn make_deep_array(depth: usize, leaf: Value) -> Value {
    let mut cur = leaf;
    for _ in 0..depth {
        cur = Value::Array(Arc::from(vec![cur]));
    }
    cur
}

fn make_deep_object(depth: usize, leaf: Value) -> Value {
    let mut cur = leaf;
    for _ in 0..depth {
        let mut map = BTreeMap::new();
        map.insert(Arc::from("n"), cur);
        cur = Value::Object(Arc::new(map));
    }
    cur
}

fn run_on_1mib_stack<F: FnOnce() + Send + 'static>(f: F) {
    thread::Builder::new()
        .stack_size(ONE_MIB)
        .spawn(f)
        .expect("spawn 1 MiB stack thread")
        .join()
        .expect("1 MiB stack thread panicked");
}

fn limit_steps_err() -> RuntimeError {
    RuntimeError {
        kind: RuntimeErrorKind::LimitSteps,
        pos: Pos {
            line: 2,
            column: 5,
            offset: 10,
        },
        message: "step budget exhausted".to_owned(),
        is_final: true,
    }
}

fn assert_err_kind<T: std::fmt::Debug>(res: Result<T, RuntimeError>, expected: RuntimeErrorKind) {
    let err = res.expect_err("expected error");
    assert_eq!(err.kind, expected, "unexpected error: {err}");
}

#[test]
fn runtime_error_kind_names_and_catchability() {
    let all = [
        (RuntimeErrorKind::UndefinedVar, "undefined_var", true),
        (RuntimeErrorKind::UnknownFunction, "unknown_function", true),
        (RuntimeErrorKind::NotComparable, "not_comparable", true),
        (RuntimeErrorKind::DivideByZero, "divide_by_zero", true),
        (RuntimeErrorKind::Overflow, "overflow", true),
        (RuntimeErrorKind::NoField, "no_field", true),
        (RuntimeErrorKind::NotIndexable, "not_indexable", true),
        (RuntimeErrorKind::WrongIndex, "wrong_index", true),
        (RuntimeErrorKind::WrongType, "wrong_type", true),
        (RuntimeErrorKind::NotAFunction, "not_a_function", true),
        (RuntimeErrorKind::WrongRecord, "wrong_record", true),
        (RuntimeErrorKind::BadValue, "bad_value", true),
        (RuntimeErrorKind::Raised, "raised", true),
        (RuntimeErrorKind::LimitTime, "limit_time", false),
        (RuntimeErrorKind::LimitDepth, "limit_depth", false),
        (RuntimeErrorKind::LimitSteps, "limit_steps", false),
        (RuntimeErrorKind::LimitMemory, "limit_memory", false),
        (RuntimeErrorKind::LimitSize, "limit_size", true),
        (RuntimeErrorKind::Cancelled, "cancelled", false),
        (RuntimeErrorKind::AsyncRequired, "async_required", false),
        (RuntimeErrorKind::Denied, "denied", false),
    ];

    assert_eq!(all.len(), 21);
    let mut catchable_count = 0;
    let mut uncatchable_count = 0;
    for (kind, name, catchable) in all {
        assert_eq!(kind.name(), name);
        assert_eq!(kind.is_catchable(), catchable, "variant {kind:?}");
        if catchable {
            catchable_count += 1;
        } else {
            uncatchable_count += 1;
        }
    }
    assert_eq!(catchable_count, 14);
    assert_eq!(uncatchable_count, 7);
}

#[test]
fn runtime_error_display_debug_error_and_is_final() {
    let mut err = RuntimeError {
        kind: RuntimeErrorKind::DivideByZero,
        pos: Pos {
            line: 3,
            column: 7,
            offset: 19,
        },
        message: "cannot divide by zero".to_owned(),
        is_final: false,
    };
    let expected = "divide_by_zero: cannot divide by zero (line 3, column 7)";
    assert_eq!(format!("{err}"), expected);
    assert_eq!(format!("{err:?}"), expected);
    assert!(!err.is_final);
    err.is_final = true;
    assert!(err.is_final);

    let as_err: &dyn Error = &err;
    assert_eq!(as_err.to_string(), expected);
}

#[test]
fn decimal_bounds_new_and_from_i64() {
    assert_eq!(DtlDecimal::MAX_DIGITS, 38);
    assert_eq!(DtlDecimal::MAX_SCALE, 38);

    let zero = DtlDecimal::new(0, 0).expect("0 scale 0");
    assert_eq!(zero.unscaled(), 0);
    assert_eq!(zero.scale(), 0);

    let zero_38 = DtlDecimal::new(0, 38).expect("0 scale 38");
    assert_eq!(zero_38.unscaled(), 0);
    assert_eq!(zero_38.scale(), 38);

    let max_pos = DtlDecimal::new(MAX_UNSCALED, 0).expect("max pos");
    assert_eq!(max_pos.unscaled(), MAX_UNSCALED);
    assert_eq!(max_pos.scale(), 0);

    let max_neg = DtlDecimal::new(-MAX_UNSCALED, 38).expect("max neg");
    assert_eq!(max_neg.unscaled(), -MAX_UNSCALED);
    assert_eq!(max_neg.scale(), 38);

    assert_err_kind(DtlDecimal::new(0, 39), RuntimeErrorKind::BadValue);
    assert_err_kind(DtlDecimal::new(1, 39), RuntimeErrorKind::BadValue);
    assert_err_kind(DtlDecimal::new(TEN_POW_38, 0), RuntimeErrorKind::Overflow);
    assert_err_kind(DtlDecimal::new(-TEN_POW_38, 0), RuntimeErrorKind::Overflow);
    assert_err_kind(DtlDecimal::new(i128::MIN, 0), RuntimeErrorKind::Overflow);
    assert_err_kind(DtlDecimal::new(i128::MAX, 0), RuntimeErrorKind::Overflow);

    for n in [0_i64, 1, -1, i64::MAX, i64::MIN] {
        let d = DtlDecimal::from_i64(n);
        assert_eq!(d.unscaled(), i128::from(n));
        assert_eq!(d.scale(), 0);
    }
}

#[test]
fn decimal_parse_valid_and_invalid() {
    let valid_cases = [
        ("0", 0_i128, 0_u8),
        ("-0", 0, 0),
        ("+0", 0, 0),
        ("1.00", 100, 2),
        ("-0.00", 0, 2),
        (".5", 5, 1),
        ("5.", 5, 0),
        ("+.5", 5, 1),
        ("-.5", -5, 1),
        ("00042.500", 42_500, 3),
    ];
    for (text, unscaled, scale) in valid_cases {
        let d = DtlDecimal::parse(text).unwrap_or_else(|e| panic!("failed on {text:?}: {e}"));
        assert_eq!(d.unscaled(), unscaled, "text {text:?}");
        assert_eq!(d.scale(), scale, "text {text:?}");
    }

    let leading_zeros = format!("{}1", "0".repeat(42));
    assert_eq!(
        DtlDecimal::parse(&leading_zeros).expect("leading zeros"),
        dec(1, 0)
    );

    let nines_38 = "9".repeat(38);
    assert_eq!(
        DtlDecimal::parse(&nines_38).expect("38 nines"),
        dec(MAX_UNSCALED, 0)
    );

    let neg_nines_38 = format!("-{nines_38}");
    assert_eq!(
        DtlDecimal::parse(&neg_nines_38).expect("-38 nines"),
        dec(-MAX_UNSCALED, 0)
    );

    let tiny = format!("0.{}1", "0".repeat(37));
    assert_eq!(DtlDecimal::parse(&tiny).expect("scale 38"), dec(1, 38));

    let bad_syntax = [
        "", ".", "+", "-", "+.", "-.", " 1", "1 ", "1_000", "1e2", "1E-2", "1.2.3", "1a", "١",
    ];
    for text in bad_syntax {
        assert_err_kind(DtlDecimal::parse(text), RuntimeErrorKind::BadValue);
    }

    let scale_39_zero = format!("0.{}", "0".repeat(39));
    let scale_39_one = format!("1.{}", "0".repeat(39));
    let scale_39_big = format!("{}.{}", "9".repeat(39), "0".repeat(39));
    for text in [scale_39_zero, scale_39_one, scale_39_big] {
        assert_err_kind(DtlDecimal::parse(&text), RuntimeErrorKind::BadValue);
    }

    let digits_39 = format!("1{}", "0".repeat(38));
    let neg_digits_39 = format!("-{digits_39}");
    let digits_39_frac = format!("{nines_38}.1");
    for text in [digits_39, neg_digits_39, digits_39_frac] {
        assert_err_kind(DtlDecimal::parse(&text), RuntimeErrorKind::Overflow);
    }
}

#[test]
fn decimal_structural_eq_and_hash() {
    let a = dec(100, 2);
    let b = dec(1, 0);
    let c = dec(100, 2);
    assert_ne!(a, b);
    assert_eq!(a, c);

    let mut set = HashSet::new();
    set.insert(a);
    set.insert(b);
    set.insert(c);
    assert_eq!(set.len(), 2);
}

#[test]
fn decimal_arithmetic_neg_add_sub() {
    assert_eq!(dec(0, 2).checked_neg().expect("neg zero"), dec(0, 2));
    assert_eq!(
        dec(MAX_UNSCALED, 0).checked_neg().expect("neg max"),
        dec(-MAX_UNSCALED, 0)
    );
    assert_eq!(
        dec(-MAX_UNSCALED, 38).checked_neg().expect("neg min"),
        dec(MAX_UNSCALED, 38)
    );

    assert_eq!(
        dec(10, 2).checked_add(dec(20, 2)).expect("0.10 + 0.20"),
        dec(30, 2)
    );
    assert_eq!(
        dec(1, 0).checked_add(dec(25, 2)).expect("1 + 0.25"),
        dec(125, 2)
    );
    assert_eq!(
        dec(120, 2).checked_sub(dec(2, 1)).expect("1.20 - 0.2"),
        dec(100, 2)
    );

    assert_eq!(
        dec(1, 0).checked_sub(dec(1, 38)).expect("1 - 1e-38"),
        dec(MAX_UNSCALED, 38)
    );
    assert_eq!(
        dec(1, 0).checked_add(dec(-1, 38)).expect("1 + -1e-38"),
        dec(MAX_UNSCALED, 38)
    );
    assert_eq!(
        dec(-1, 0).checked_add(dec(1, 38)).expect("-1 + 1e-38"),
        dec(-MAX_UNSCALED, 38)
    );
    assert_eq!(
        dec(-1, 0).checked_sub(dec(-1, 38)).expect("-1 - -1e-38"),
        dec(-MAX_UNSCALED, 38)
    );

    assert_err_kind(
        dec(MAX_UNSCALED, 0).checked_add(dec(1, 0)),
        RuntimeErrorKind::Overflow,
    );
    assert_err_kind(
        dec(MAX_UNSCALED, 0).checked_add(dec(1, 38)),
        RuntimeErrorKind::Overflow,
    );
    assert_err_kind(
        dec(-MAX_UNSCALED, 0).checked_sub(dec(1, 0)),
        RuntimeErrorKind::Overflow,
    );
    assert_err_kind(
        dec(1, 0).checked_add(dec(MAX_UNSCALED, 38)),
        RuntimeErrorKind::Overflow,
    );
}

#[test]
fn decimal_add_sub_opposite_signs_and_multi_limb_borrow() {
    assert_eq!(
        dec(1, 0).checked_add(dec(-2, 0)).expect("1 + -2"),
        dec(-1, 0)
    );
    assert_eq!(
        dec(-1, 0).checked_add(dec(2, 0)).expect("-1 + 2"),
        dec(1, 0)
    );
    assert_eq!(dec(1, 0).checked_sub(dec(2, 0)).expect("1 - 2"), dec(-1, 0));
    assert_eq!(
        dec(-1, 0).checked_sub(dec(-2, 0)).expect("-1 - -2"),
        dec(1, 0)
    );
    assert_eq!(
        dec(TEN_POW_20, 0)
            .checked_sub(dec(1, 0))
            .expect("10^20 - 1"),
        dec(TEN_POW_20 - 1, 0)
    );
}

#[test]
fn decimal_arithmetic_mul() {
    assert_eq!(
        dec(15, 1).checked_mul(dec(20, 1)).expect("1.5 * 2.0"),
        dec(300, 2)
    );
    assert_eq!(
        dec(-15, 1).checked_mul(dec(20, 1)).expect("-1.5 * 2.0"),
        dec(-300, 2)
    );
    assert_eq!(
        dec(0, 1).checked_mul(dec(100, 2)).expect("0.0 * 1.00"),
        dec(0, 3)
    );
    assert_eq!(
        dec(0, 19).checked_mul(dec(0, 19)).expect("scale 38 zero"),
        dec(0, 38)
    );
    assert_eq!(
        dec(MAX_UNSCALED, 0)
            .checked_mul(dec(1, 0))
            .expect("max * 1"),
        dec(MAX_UNSCALED, 0)
    );
    assert_eq!(
        dec(-TEN_POW_19, 10)
            .checked_mul(dec(TEN_POW_18, 10))
            .expect("-1e19 * 1e18"),
        dec(-TEN_POW_37, 20)
    );
    assert_err_kind(
        dec(1, 20).checked_mul(dec(1, 20)),
        RuntimeErrorKind::Overflow,
    );
    assert_err_kind(
        dec(0, 20).checked_mul(dec(1, 20)),
        RuntimeErrorKind::Overflow,
    );
    assert_err_kind(
        dec(TEN_POW_20, 0).checked_mul(dec(TEN_POW_20, 0)),
        RuntimeErrorKind::Overflow,
    );
}

#[test]
fn decimal_arithmetic_div() {
    assert_err_kind(
        dec(1, 0).checked_div(dec(1, 0), 39),
        RuntimeErrorKind::BadValue,
    );
    assert_err_kind(
        dec(1, 0).checked_div(dec(0, 2), 2),
        RuntimeErrorKind::DivideByZero,
    );
    assert_eq!(dec(1, 0).checked_div(dec(2, 0), 0).expect("1/2"), dec(1, 0));
    assert_eq!(
        dec(-1, 0).checked_div(dec(2, 0), 0).expect("-1/2"),
        dec(-1, 0)
    );
    assert_eq!(
        dec(1, 0).checked_div(dec(3, 0), 4).expect("1/3"),
        dec(3333, 4)
    );
    assert_eq!(
        dec(2, 0).checked_div(dec(3, 0), 4).expect("2/3"),
        dec(6667, 4)
    );
    assert_eq!(
        dec(-2, 0).checked_div(dec(3, 0), 4).expect("-2/3"),
        dec(-6667, 4)
    );
    assert_eq!(dec(5, 0).checked_div(dec(2, 0), 0).expect("5/2"), dec(3, 0));
    assert_eq!(
        dec(1, 0).checked_div(dec(200, 0), 2).expect("1/200"),
        dec(1, 2)
    );
    assert_eq!(
        dec(-1, 0).checked_div(dec(200, 0), 2).expect("-1/200"),
        dec(-1, 2)
    );
    assert_eq!(
        dec(1, 0).checked_div(dec(201, 0), 2).expect("1/201"),
        dec(0, 2)
    );
    assert_eq!(dec(0, 0).checked_div(dec(5, 0), 3).expect("0/5"), dec(0, 3));
    assert_err_kind(
        dec(1, 0).checked_div(dec(1, 38), 0),
        RuntimeErrorKind::Overflow,
    );
    assert_eq!(
        dec(1, 38)
            .checked_div(dec(1, 38), 37)
            .expect("1e-38/1e-38 s37"),
        dec(TEN_POW_37, 37)
    );
    assert_err_kind(
        dec(1, 38).checked_div(dec(1, 38), 38),
        RuntimeErrorKind::Overflow,
    );
    assert_eq!(
        dec(1, 38).checked_div(dec(2, 38), 38).expect("0.5 at s38"),
        dec(5 * TEN_POW_37, 38)
    );
    assert_eq!(
        dec(MAX_UNSCALED, 0)
            .checked_div(dec(1, 0), 0)
            .expect("max / 1"),
        dec(MAX_UNSCALED, 0)
    );
}

#[test]
fn decimal_arithmetic_div_boundaries() {
    let exact_high = dec(2 * TEN_POW_37 - 1, 37);
    let exact_prev = dec(2 * TEN_POW_37 - 2, 37);
    assert_eq!(
        exact_high.checked_div(dec(2, 38), 0).expect("10^38 - 5"),
        dec(TEN_POW_38 - 5, 0)
    );
    assert_eq!(
        dec(-(2 * TEN_POW_37 - 1), 37)
            .checked_div(dec(2, 38), 0)
            .expect("-(10^38 - 5)"),
        dec(-(TEN_POW_38 - 5), 0)
    );
    assert_eq!(
        exact_high.checked_div(dec(-2, 38), 0).expect("neg rhs"),
        dec(-(TEN_POW_38 - 5), 0)
    );
    assert_eq!(
        exact_prev.checked_div(dec(2, 38), 0).expect("10^38 - 10"),
        dec(TEN_POW_38 - 10, 0)
    );
    assert_eq!(
        dec(-(2 * TEN_POW_37 - 2), 37)
            .checked_div(dec(2, 38), 0)
            .expect("-(10^38 - 10)"),
        dec(-(TEN_POW_38 - 10), 0)
    );
    assert_err_kind(
        dec(5 * TEN_POW_37, 0).checked_div(dec(5, 1), 0),
        RuntimeErrorKind::Overflow,
    );
    assert_err_kind(
        dec(MAX_UNSCALED, 0).checked_div(dec(1, 1), 0),
        RuntimeErrorKind::Overflow,
    );
    assert_err_kind(
        dec(-MAX_UNSCALED, 0).checked_div(dec(1, 1), 0),
        RuntimeErrorKind::Overflow,
    );
    assert_eq!(
        dec(MAX_UNSCALED, 0)
            .checked_div(dec(2, 0), 0)
            .expect("max / 2 rounds up"),
        dec(5 * TEN_POW_37, 0)
    );
    assert_eq!(
        dec(-MAX_UNSCALED, 0)
            .checked_div(dec(2, 0), 0)
            .expect("-max / 2 rounds away"),
        dec(-5 * TEN_POW_37, 0)
    );
}

#[test]
fn decimal_arithmetic_rem() {
    assert_err_kind(
        dec(5, 0).checked_rem(dec(0, 3)),
        RuntimeErrorKind::DivideByZero,
    );
    assert_eq!(
        dec(-7, 0).checked_rem(dec(2, 0)).expect("-7 % 2"),
        dec(-1, 0)
    );
    assert_eq!(
        dec(7, 0).checked_rem(dec(-2, 0)).expect("7 % -2"),
        dec(1, 0)
    );
    assert_eq!(
        dec(-7, 0).checked_rem(dec(-2, 0)).expect("-7 % -2"),
        dec(-1, 0)
    );
    assert_eq!(
        dec(-6, 0).checked_rem(dec(2, 0)).expect("-6 % 2"),
        dec(0, 0)
    );
    assert_eq!(
        dec(15, 1).checked_rem(dec(4, 1)).expect("1.5 % 0.4"),
        dec(3, 1)
    );
    assert_eq!(
        dec(10, 0).checked_rem(dec(3, 1)).expect("10 % 0.3"),
        dec(1, 1)
    );
    assert_eq!(
        dec(1, 0)
            .checked_rem(dec(MAX_UNSCALED, 38))
            .expect("1 % max_frac"),
        dec(1, 38)
    );
    assert_eq!(
        dec(MAX_UNSCALED, 0)
            .checked_rem(dec(MAX_UNSCALED, 38))
            .expect("max % max_frac"),
        dec(0, 38)
    );
    assert_eq!(
        dec(0, 0).checked_rem(dec(5, 2)).expect("0 % 0.05"),
        dec(0, 2)
    );
}

#[test]
fn dtl_eq_null_spec_case_and_scalars() {
    // covers: Is empty equal to empty?
    assert!(dtl_eq(&Value::Null, &Value::Null));
    assert!(!dtl_eq(&Value::Null, &s("A")));
    assert!(!dtl_eq(&Value::Null, &Value::Int(1)));
    assert_eq!(dtl_eq_access(&Value::Null, &Value::Null), EqAccess::Yes);

    assert!(!dtl_eq(&s("5"), &Value::Int(5)));
    assert!(!dtl_eq(&Value::Bool(true), &Value::Int(1)));
    assert!(dtl_eq(&Value::Int(1), &Value::Float(1.0)));
    assert!(dtl_eq(&Value::Int(0), &Value::Float(-0.0)));
    assert!(dtl_eq(&Value::Float(0.0), &Value::Float(-0.0)));
    assert!(!dtl_eq(
        &Value::Int(9_007_199_254_740_993),
        &Value::Float(9_007_199_254_740_992.0)
    ));
    assert!(!dtl_eq(
        &Value::Int(i64::MAX),
        &Value::Float(9_223_372_036_854_775_808.0)
    ));
    assert!(dtl_eq(
        &Value::Int(i64::MIN),
        &Value::Float(-9_223_372_036_854_775_808.0)
    ));

    assert!(!dtl_eq(&s("é"), &s("e\u{0301}")));
    assert!(dtl_eq(&s("é"), &s("é")));

    let t_plus2 = Value::DateTime(dt(1_773_575_130, 0, 7_200, None));
    let t_utc = Value::DateTime(dt(1_773_575_130, 0, 0, Some("UTC")));
    let t_nano = Value::DateTime(dt(1_773_575_130, 1, 0, Some("UTC")));
    let t_next = Value::DateTime(dt(1_773_575_131, 0, 0, Some("UTC")));
    assert!(dtl_eq(&t_plus2, &t_utc));
    assert!(!dtl_eq(&t_utc, &t_nano));
    assert!(!dtl_eq(&t_utc, &t_next));

    assert!(dtl_eq(
        &arr(vec![Value::Int(1), arr(vec![Value::Float(2.0)])]),
        &arr(vec![Value::Float(1.0), arr(vec![Value::Int(2)])])
    ));
    assert!(dtl_eq(
        &obj(vec![("a", Value::Int(1)), ("b", Value::Int(2))]),
        &obj(vec![("b", Value::Int(2)), ("a", Value::Int(1))])
    ));
    assert!(!dtl_eq(&obj(vec![("a", Value::Null)]), &obj(vec![])));

    assert!(!dtl_eq(&Value::Float(f64::NAN), &Value::Float(f64::NAN)));
    assert!(dtl_eq(&Value::Bool(true), &Value::Bool(true)));
    assert!(!dtl_eq(&Value::Bool(true), &Value::Bool(false)));
    let f = FunctionRef::allocate(1, 0);
    assert!(!dtl_eq(&Value::Function(f), &Value::Function(f)));
    assert!(!dtl_eq(&u("x"), &u("x")));
}

#[test]
fn decimal_int_and_frac_branch_comparisons() {
    assert_eq!(dtl_cmp(&dval(21, 1), &dval(25, 1)), Some(Ordering::Less));
    assert_eq!(dtl_cmp(&dval(31, 1), &dval(29, 1)), Some(Ordering::Greater));
    assert_eq!(dtl_cmp(&dval(35, 1), &dval(25, 1)), Some(Ordering::Greater));
}

#[test]
fn decimal_and_int_vs_float_exact_comparisons() {
    assert!(dtl_eq(&dval(100, 2), &dval(1, 0)));
    assert!(dtl_eq(&dval(0, 0), &dval(0, 38)));
    assert_eq!(
        dtl_cmp(&dval(MAX_UNSCALED, 0), &dval(MAX_UNSCALED, 38)),
        Some(Ordering::Greater)
    );
    assert_eq!(
        dtl_cmp(&dval(MAX_UNSCALED, 0), &Value::Int(i64::MAX)),
        Some(Ordering::Greater)
    );
    assert_eq!(
        dtl_cmp(&dval(0, 5), &Value::Float(-0.0)),
        Some(Ordering::Equal)
    );
    assert_eq!(
        dtl_cmp(&dval(0, 5), &Value::Float(0.0)),
        Some(Ordering::Equal)
    );

    assert_eq!(
        dtl_cmp(&dval(MAX_UNSCALED, 0), &Value::Float(1e38_f64)),
        Some(Ordering::Greater)
    );
    assert_eq!(
        dtl_cmp(&dval(MAX_UNSCALED, 0), &Value::Float(next_up(1e38_f64))),
        Some(Ordering::Less)
    );
    assert_eq!(
        dtl_cmp(&dval(-MAX_UNSCALED, 0), &Value::Float(-1e38_f64)),
        Some(Ordering::Less)
    );
    assert_eq!(
        dtl_cmp(
            &dval(-MAX_UNSCALED, 0),
            &Value::Float(next_down_neg(-1e38_f64))
        ),
        Some(Ordering::Greater)
    );

    assert_eq!(
        dtl_cmp(&dval(1, 38), &Value::Float(1e-38_f64)),
        Some(Ordering::Greater)
    );
    assert_eq!(
        dtl_cmp(&dval(1, 38), &Value::Float(next_up(1e-38_f64))),
        Some(Ordering::Less)
    );
    assert_eq!(
        dtl_cmp(&dval(-1, 38), &Value::Float(-1e-38_f64)),
        Some(Ordering::Less)
    );
    assert_eq!(
        dtl_cmp(&dval(-1, 38), &Value::Float(next_down_neg(-1e-38_f64))),
        Some(Ordering::Greater)
    );
    assert_eq!(
        dtl_cmp(&dval(1, 38), &Value::Float(1e-300_f64)),
        Some(Ordering::Greater)
    );
    assert_eq!(
        dtl_cmp(&dval(1, 38), &Value::Float(f64::from_bits(1))),
        Some(Ordering::Greater)
    );
}

#[test]
fn decimal_dyadic_and_int_vs_float_exact_comparisons() {
    assert!(!dtl_eq(&dparse("0.1"), &Value::Float(0.1)));
    assert_eq!(
        dtl_cmp(&dparse("0.1"), &Value::Float(0.1)),
        Some(Ordering::Less)
    );
    assert!(dtl_eq(&dparse("0.5"), &Value::Float(0.5)));
    assert_eq!(
        dtl_cmp(
            &dparse("9007199254740993"),
            &Value::Float(9_007_199_254_740_992.0)
        ),
        Some(Ordering::Greater)
    );
    assert_eq!(dtl_cmp(&dval(1, 0), &Value::Float(f64::NAN)), None);
    assert!(!dtl_eq(&dval(1, 0), &Value::Float(f64::NAN)));
    assert_eq!(
        dtl_cmp(&dval(1, 0), &Value::Float(f64::INFINITY)),
        Some(Ordering::Less)
    );
    assert_eq!(
        dtl_cmp(&dval(1, 0), &Value::Float(f64::NEG_INFINITY)),
        Some(Ordering::Greater)
    );

    assert_eq!(
        dtl_cmp(
            &Value::Int(i64::MAX),
            &Value::Float(9_223_372_036_854_775_808.0)
        ),
        Some(Ordering::Less)
    );
    assert_eq!(
        dtl_cmp(
            &Value::Int(i64::MIN),
            &Value::Float(-9_223_372_036_854_775_808.0)
        ),
        Some(Ordering::Equal)
    );
    assert_eq!(
        dtl_cmp(&Value::Int(i64::MIN), &Value::Float(-1e20)),
        Some(Ordering::Greater)
    );
    assert_eq!(
        dtl_cmp(
            &Value::Int(9_007_199_254_740_993),
            &Value::Float(9_007_199_254_740_992.0)
        ),
        Some(Ordering::Greater)
    );
    assert_eq!(
        dtl_cmp(&Value::Int(0), &Value::Float(-0.0)),
        Some(Ordering::Equal)
    );
    assert_eq!(
        dtl_cmp(&Value::Int(0), &Value::Float(-0.5)),
        Some(Ordering::Greater)
    );
    assert_eq!(
        dtl_cmp(&Value::Int(0), &Value::Float(0.5)),
        Some(Ordering::Less)
    );
    assert_eq!(
        dtl_cmp(&Value::Int(-1), &Value::Float(-0.5)),
        Some(Ordering::Less)
    );
    assert_eq!(
        dtl_cmp(&Value::Int(0), &Value::Float(f64::INFINITY)),
        Some(Ordering::Less)
    );
    assert_eq!(
        dtl_cmp(&Value::Int(0), &Value::Float(f64::NEG_INFINITY)),
        Some(Ordering::Greater)
    );
    assert_eq!(dtl_cmp(&Value::Int(0), &Value::Float(f64::NAN)), None);
}

#[test]
fn dtl_cmp_strings_datetimes_and_incomparable() {
    assert_eq!(dtl_cmp(&s("Z"), &s("a")), Some(Ordering::Less));
    assert_eq!(dtl_cmp(&s("é"), &s("z")), Some(Ordering::Greater));
    assert_eq!(dtl_cmp(&s("a"), &s("ab")), Some(Ordering::Less));

    let t1 = Value::DateTime(dt(1_773_575_130, 0, 0, Some("UTC")));
    let t2 = Value::DateTime(dt(1_773_575_130, 0, 7_200, None));
    let t3 = Value::DateTime(dt(1_773_575_130, 1, 0, Some("UTC")));
    assert_eq!(dtl_cmp(&t1, &t2), Some(Ordering::Equal));
    assert_eq!(dtl_cmp(&t1, &t3), Some(Ordering::Less));

    let f = FunctionRef::allocate(2, 0);
    let incomp = [
        (Value::Float(f64::NAN), Value::Float(f64::NAN)),
        (Value::Bool(true), Value::Bool(false)),
        (Value::Null, Value::Null),
        (arr(vec![]), arr(vec![])),
        (obj(vec![]), obj(vec![])),
        (Value::Function(f), Value::Function(f)),
        (u("r"), Value::Int(1)),
        (s("1"), Value::Int(1)),
    ];
    for (a, b) in incomp {
        assert_eq!(dtl_cmp(&a, &b), None);
    }
}

#[test]
fn dtl_eq_access_and_cmp_access_unknown_propagation() {
    let nan_arr = arr(vec![Value::Float(f64::NAN)]);
    assert_eq!(dtl_eq_access(&nan_arr, &nan_arr), EqAccess::No);

    let f = FunctionRef::allocate(3, 1);
    let fn_arr = arr(vec![Value::Function(f)]);
    assert_eq!(dtl_eq_access(&fn_arr, &fn_arr), EqAccess::No);

    let p = arr(vec![u("r")]);
    assert_eq!(dtl_eq_access(&p, &p), EqAccess::Unknown(vec![ur("r")]));

    let o = obj(vec![("a", Value::Int(1)), ("b", u("r"))]);
    assert_eq!(dtl_eq_access(&o, &o), EqAccess::Unknown(vec![ur("r")]));

    assert_eq!(
        dtl_eq_access(
            &arr(vec![Value::Int(1), u("r")]),
            &arr(vec![Value::Int(2), Value::Int(3)])
        ),
        EqAccess::Unknown(vec![ur("r")])
    );
    assert_eq!(
        dtl_eq_access(&arr(vec![u("r")]), &arr(vec![])),
        EqAccess::Unknown(vec![ur("r")])
    );
    assert_eq!(
        dtl_eq_access(
            &obj(vec![("a", u("a")), ("b", Value::Int(1))]),
            &obj(vec![("b", Value::Int(2)), ("c", u("b"))])
        ),
        EqAccess::Unknown(vec![ur("a"), ur("b")])
    );
    assert_eq!(
        dtl_eq_access(&arr(vec![u("a"), u("b")]), &arr(vec![u("c"), u("a")])),
        EqAccess::Unknown(vec![ur("a"), ur("c"), ur("b")])
    );
    assert_eq!(
        dtl_eq_access(&arr(vec![u("r")]), &Value::Int(1)),
        EqAccess::Unknown(vec![ur("r")])
    );

    assert_eq!(
        dtl_cmp_access(&Value::Int(1), &Value::Int(2)),
        Ok(Some(Ordering::Less))
    );
    assert_eq!(
        dtl_cmp_access(&Value::Float(f64::NAN), &Value::Int(1)),
        Ok(None)
    );
    assert_eq!(dtl_cmp_access(&Value::Bool(true), &Value::Int(1)), Ok(None));
    assert_eq!(dtl_cmp_access(&u("r"), &Value::Int(1)), Err(vec![ur("r")]));
    assert_eq!(
        dtl_cmp_access(&arr(vec![u("r")]), &arr(vec![Value::Int(1)])),
        Err(vec![ur("r")])
    );
    assert_eq!(
        dtl_cmp_access(&obj(vec![("a", u("x"))]), &obj(vec![("a", u("y"))])),
        Err(vec![ur("x"), ur("y")])
    );
}

#[test]
fn dtl_sort_cmp_total_preorder_and_stability() {
    let f = FunctionRef::allocate(4, 0);
    let t1 = Value::DateTime(dt(100, 0, 0, Some("UTC")));
    let t2 = Value::DateTime(dt(200, 0, 0, Some("UTC")));
    let mut items = vec![
        Value::Null,
        obj(vec![]),
        arr(vec![]),
        Value::Function(f),
        t2.clone(),
        t1.clone(),
        s("b"),
        s("a"),
        Value::Float(f64::INFINITY),
        Value::Bool(true),
        Value::Int(1),
        dval(10, 1),
        Value::Float(0.5),
        dval(1, 1),
        Value::Bool(false),
        Value::Int(0),
        Value::Float(0.0),
        Value::Float(-0.0),
        dval(0, 2),
        dval(-1, 0),
        Value::Float(f64::NEG_INFINITY),
        Value::Float(f64::NAN),
    ];

    items.sort_by(dtl_sort_cmp);

    assert!(matches!(items[0], Value::Float(x) if x.is_nan()));
    assert_eq!(items[1], Value::Float(f64::NEG_INFINITY));
    assert_eq!(items[2], dval(-1, 0));
    assert_eq!(items[3], Value::Bool(false));
    assert_eq!(items[4], Value::Int(0));
    assert_eq!(items[5], Value::Float(0.0));
    assert_eq!(items[6], Value::Float(-0.0));
    assert_eq!(items[7], dval(0, 2));
    assert_eq!(items[8], dval(1, 1));
    assert_eq!(items[9], Value::Float(0.5));
    assert_eq!(items[10], Value::Bool(true));
    assert_eq!(items[11], Value::Int(1));
    assert_eq!(items[12], dval(10, 1));
    assert_eq!(items[13], Value::Float(f64::INFINITY));
    assert_eq!(items[14], s("a"));
    assert_eq!(items[15], s("b"));
    assert_eq!(items[16], t1);
    assert_eq!(items[17], t2);
    assert_eq!(items[18], obj(vec![]));
    assert_eq!(items[19], arr(vec![]));
    assert_eq!(items[20], Value::Function(f));
    assert_eq!(items[21], Value::Null);

    assert_eq!(dtl_sort_cmp(&arr(vec![]), &obj(vec![])), Ordering::Equal);
    assert_eq!(
        dtl_sort_cmp(&arr(vec![]), &Value::Function(f)),
        Ordering::Equal
    );
}

#[test]
fn budget_hooks_and_scan_unknown_preorder_dedup() {
    let mut calls = 0_u64;
    let list_a = arr(vec![Value::Int(1), Value::Int(2), Value::Int(3)]);
    let list_b = arr(vec![Value::Int(1), Value::Int(2), Value::Int(3)]);
    let res = dtl_eq_with_budget(&list_a, &list_b, &mut |n| {
        calls += n;
        Ok(())
    });
    assert_eq!(res, Ok(true));
    assert!(calls > 0);

    let dag_a = make_dag_array(32, Value::Int(1));
    let dag_b = make_dag_array(32, Value::Int(1));
    let mut stop_calls = 0_u32;
    let stop_res = dtl_eq_with_budget(&dag_a, &dag_b, &mut |_| {
        stop_calls += 1;
        if stop_calls == 3 {
            Err(limit_steps_err())
        } else {
            Ok(())
        }
    });
    assert_eq!(stop_res, Err(limit_steps_err()));
    assert_eq!(stop_calls, 3);

    let mut eq_acc_calls = 0_u32;
    let eq_acc_res = dtl_eq_access_with_budget(&dag_a, &dag_b, &mut |_| {
        eq_acc_calls += 1;
        Err(limit_steps_err())
    });
    assert_eq!(eq_acc_res, Err(limit_steps_err()));
    assert_eq!(eq_acc_calls, 1);

    let mut cmp_acc_calls = 0_u32;
    let cmp_acc_res = dtl_cmp_access_with_budget(&dag_a, &dag_b, &mut |_| {
        cmp_acc_calls += 1;
        Err(limit_steps_err())
    });
    assert_eq!(cmp_acc_res, Err(limit_steps_err()));
    assert_eq!(cmp_acc_calls, 1);

    let mut scan_calls = 0_u32;
    let scan_stop = scan_unknown_with_budget(&dag_a, &mut |_| {
        scan_calls += 1;
        Err(limit_steps_err())
    });
    assert_eq!(scan_stop, Err(limit_steps_err()));
    assert_eq!(scan_calls, 1);

    let shared = arr(vec![u("dup"), u("inner")]);
    let mut map = BTreeMap::new();
    map.insert(Arc::from("c"), shared.clone());
    map.insert(Arc::from("b"), u("mid"));
    map.insert(
        Arc::from("a"),
        arr(vec![
            u("first"),
            u("dup"),
            Value::Object(Arc::new(BTreeMap::new())),
        ]),
    );
    let root = arr(vec![
        Value::Object(Arc::new(map)),
        shared,
        u("last"),
        u("first"),
    ]);
    let mut total_scan = 0_u64;
    let reasons = scan_unknown_with_budget(&root, &mut |n| {
        total_scan += n;
        Ok(())
    })
    .expect("scan succeeds");
    assert!(total_scan > 0);
    assert_eq!(
        reasons,
        vec![ur("first"), ur("dup"), ur("mid"), ur("inner"), ur("last")]
    );
}

#[test]
fn datetime_formatting_validation_and_limits() {
    let cases = [
        (
            dt(1_773_582_330, 0, 0, Some("UTC")),
            "2026-03-15 13:45:30 +0000 UTC",
        ),
        (
            dt(1_773_582_330, 500_000_000, 0, Some("UTC")),
            "2026-03-15 13:45:30.5 +0000 UTC",
        ),
        (
            dt(1_773_582_330, 1, 0, Some("UTC")),
            "2026-03-15 13:45:30.000000001 +0000 UTC",
        ),
        (
            dt(1_773_575_130, 0, 7_200, None),
            "2026-03-15 13:45:30 +0200 +0200",
        ),
        (
            dt(1_773_582_330, 0, -14_400, Some("EDT")),
            "2026-03-15 09:45:30 -0400 EDT",
        ),
        (dt(0, 0, -30, None), "1969-12-31 23:59:30 +0000 +0000"),
        (dt(0, 0, -30, Some("")), "1969-12-31 23:59:30 +0000 +0000"),
        (dt(0, 0, 0, Some("UTC")), "1970-01-01 00:00:00 +0000 UTC"),
        (dt(0, 0, 0, None), "1970-01-01 00:00:00 +0000 +0000"),
        (dt(0, 0, 0, Some("")), "1970-01-01 00:00:00 +0000 +0000"),
        (dt(0, 0, -3_601, None), "1969-12-31 22:59:59 -0100 -0100"),
        (dt(0, 0, 3_661, None), "1970-01-01 01:01:01 +0101 +0101"),
        (dt(0, 0, -86_399, None), "1969-12-31 00:00:01 -2359 -2359"),
        (dt(0, 0, 86_399, None), "1970-01-01 23:59:59 +2359 +2359"),
        (
            dt(-62_135_596_800, 0, 0, Some("UTC")),
            "0001-01-01 00:00:00 +0000 UTC",
        ),
        (
            dt(253_402_300_799, 0, 0, Some("UTC")),
            "9999-12-31 23:59:59 +0000 UTC",
        ),
        (
            dt(1_709_210_096, 0, 0, Some("UTC")),
            "2024-02-29 12:34:56 +0000 UTC",
        ),
        (
            dt(1_772_323_200, 0, 0, Some("UTC")),
            "2026-03-01 00:00:00 +0000 UTC",
        ),
    ];
    for (moment, expected) in cases {
        let formatted = format_datetime(&moment, 128).expect("valid datetime");
        assert_eq!(formatted, expected);
        assert!(!formatted.ends_with(' '));
    }

    let invalid = [
        dt(0, 1_000_000_000, 0, Some("UTC")),
        dt(0, 0, 86_400, None),
        dt(0, 0, -86_400, None),
        dt(-62_135_596_801, 0, 0, Some("UTC")),
        dt(253_402_300_800, 0, 0, Some("UTC")),
        dt(i64::MIN, 0, 0, None),
        dt(i64::MAX, 0, 0, None),
        dt(253_402_297_200, 0, 7_200, None),
        dt(-62_135_596_800, 0, -3_600, None),
    ];
    for moment in invalid {
        assert_err_kind(format_datetime(&moment, 128), RuntimeErrorKind::BadValue);
    }

    let utc_dt = dt(1_773_582_330, 0, 0, Some("UTC"));
    assert_err_kind(format_datetime(&utc_dt, 5), RuntimeErrorKind::LimitSize);
    assert_err_kind(format_datetime(&utc_dt, 25), RuntimeErrorKind::LimitSize);
    assert_err_kind(format_datetime(&utc_dt, 28), RuntimeErrorKind::LimitSize);
    assert_eq!(
        format_datetime(&utc_dt, 29).expect("exact len"),
        "2026-03-15 13:45:30 +0000 UTC"
    );

    let bare_dt = dt(1_773_575_130, 0, 7_200, None);
    assert_err_kind(format_datetime(&bare_dt, 25), RuntimeErrorKind::LimitSize);
    assert_err_kind(format_datetime(&bare_dt, 30), RuntimeErrorKind::LimitSize);
    assert_eq!(
        format_datetime(&bare_dt, 31).expect("exact bare len"),
        "2026-03-15 13:45:30 +0200 +0200"
    );
}

#[test]
fn function_ref_type_name_truthiness_and_structural_eq() {
    let f1 = FunctionRef::allocate(7, 3);
    let f2 = FunctionRef::allocate(7, 3);
    assert_eq!(f1.index(), 7);
    assert_eq!(f2.index(), 7);
    assert_eq!(f1, f1);
    assert_ne!(f1, f2);
    assert!(!format!("{f1:?}").contains("run_id: 0"));
    assert!(!format!("{f2:?}").contains("run_id: 0"));

    let moment = Value::DateTime(dt(0, 0, 0, Some("UTC")));
    assert_eq!(Value::Null.type_name(), Some("null"));
    assert_eq!(Value::Bool(false).type_name(), Some("bool"));
    assert_eq!(Value::Int(0).type_name(), Some("int"));
    assert_eq!(Value::Float(0.0).type_name(), Some("float"));
    assert_eq!(dval(0, 0).type_name(), Some("decimal"));
    assert_eq!(s("").type_name(), Some("string"));
    assert_eq!(arr(vec![]).type_name(), Some("array"));
    assert_eq!(obj(vec![]).type_name(), Some("object"));
    assert_eq!(moment.type_name(), Some("datetime"));
    assert_eq!(Value::Function(f1).type_name(), Some("unknown"));
    assert_eq!(u("secret").type_name(), None);

    for falsy in [
        Value::Null,
        Value::Bool(false),
        Value::Int(0),
        Value::Float(0.0),
        Value::Float(-0.0),
        s(""),
        arr(vec![]),
        dval(0, 0),
        dval(0, 5),
        u("reason"),
    ] {
        assert!(!falsy.is_truthy(), "expected falsy for {falsy:?}");
    }

    for truthy in [
        Value::Bool(true),
        Value::Int(1),
        Value::Int(-1),
        obj(vec![]),
        obj(vec![("a", Value::Int(1))]),
        arr(vec![Value::Null]),
        Value::Float(f64::NAN),
        s(" "),
        s("false"),
        s("0"),
        moment.clone(),
        Value::Function(f1),
        dval(1, 38),
        dval(-1, 0),
    ] {
        assert!(truthy.is_truthy(), "expected truthy for {truthy:?}");
    }

    assert_ne!(Value::Int(1), Value::Float(1.0));
    assert_ne!(Value::Float(0.0), Value::Float(-0.0));
    assert_eq!(Value::Float(f64::NAN), Value::Float(f64::NAN));
    assert_ne!(dval(100, 2), dval(1, 0));
    assert_eq!(dval(100, 2), dval(100, 2));
    assert_eq!(Value::Function(f1), Value::Function(f1));
    assert_ne!(Value::Function(f1), Value::Function(f2));
    assert_eq!(u("a"), u("a"));
    assert_ne!(u("a"), u("b"));
    assert_eq!(arr(vec![Value::Int(1)]), arr(vec![Value::Int(1)]));
    assert_ne!(
        arr(vec![Value::Int(1)]),
        arr(vec![Value::Int(1), Value::Int(2)])
    );
    assert_ne!(arr(vec![Value::Int(1)]), arr(vec![Value::Float(1.0)]));
    assert_eq!(
        obj(vec![("a", Value::Int(1))]),
        obj(vec![("a", Value::Int(1))])
    );
    assert_ne!(
        obj(vec![("a", Value::Int(1))]),
        obj(vec![("b", Value::Int(1))])
    );
    assert_ne!(
        obj(vec![("a", Value::Int(1))]),
        obj(vec![("a", Value::Int(2))])
    );
    assert_ne!(Value::Null, Value::Bool(false));
    assert_ne!(moment, Value::Int(0));
}

#[test]
fn go_exact_formatting_top_level() {
    let top_cases = [
        (Value::Null, ""),
        (Value::Bool(true), "true"),
        (Value::Bool(false), "false"),
        (Value::Int(-7), "-7"),
        (Value::Float(2.0), "2.0"),
        (Value::Float(2.5), "2.5"),
        (Value::Float(-0.0), "-0.0"),
        (Value::Float(1_000_000.0), "1000000.0"),
        (Value::Float(1_000_000.5), "1.0000005e+06"),
        (Value::Float(999_999.5), "999999.5"),
        (Value::Float(999_999.0), "999999.0"),
        (Value::Float(1e20), "100000000000000000000.0"),
        (Value::Float(1e21), "1000000000000000000000.0"),
        (Value::Float(0.0001), "0.0001"),
        (Value::Float(0.00001), "1e-05"),
        (Value::Float(-0.00001), "-1e-05"),
        (Value::Float(0.1_f64 + 0.2_f64), "0.30000000000000004"),
        (
            Value::Float(0.099_999_999_999_999_99),
            "0.09999999999999999",
        ),
        (
            Value::Float(0.000_099_999_999_999_999_99),
            "9.999999999999999e-05",
        ),
        (Value::Float(2_f64.powi(-25)), "2.9802322387695312e-08"),
        (
            Value::Float(1_125_899_906_842_624.2_f64),
            "1.1258999068426242e+15",
        ),
        (Value::Float(f64::from_bits(1)), "5e-324"),
        (Value::Float(f64::MIN_POSITIVE), "2.2250738585072014e-308"),
        (Value::Float(f64::NAN), "NaN"),
        (Value::Float(f64::INFINITY), "+Inf"),
        (Value::Float(f64::NEG_INFINITY), "-Inf"),
        (s("a"), "a"),
        (
            arr(vec![
                Value::Int(1),
                Value::Float(2.0),
                Value::Float(2.5),
                s("a b"),
                Value::Null,
                Value::Bool(true),
            ]),
            "[1 2 2.5 a b <nil> true]",
        ),
        (
            arr(vec![Value::Float(1_000_000.0), Value::Float(123_456.7)]),
            "[1e+06 123456.7]",
        ),
        (arr(vec![Value::Float(-0.0)]), "[-0]"),
        (
            obj(vec![
                ("b", arr(vec![Value::Int(1)])),
                ("a", obj(vec![("c", Value::Null)])),
            ]),
            "map[a:map[c:<nil>] b:[1]]",
        ),
        (arr(vec![]), "[]"),
        (obj(vec![]), "map[]"),
        (
            Value::DateTime(dt(1_773_582_330, 0, 0, Some("UTC"))),
            "2026-03-15 13:45:30 +0000 UTC",
        ),
        (
            Value::DateTime(dt(1_773_582_330, 500_000_000, 0, Some("UTC"))),
            "2026-03-15 13:45:30.5 +0000 UTC",
        ),
        (
            Value::DateTime(dt(1_773_575_130, 0, 7_200, None)),
            "2026-03-15 13:45:30 +0200 +0200",
        ),
        (
            Value::DateTime(dt(1_773_582_330, 0, -14_400, Some("EDT"))),
            "2026-03-15 09:45:30 -0400 EDT",
        ),
    ];

    for (val, expected) in top_cases {
        assert_eq!(format_value(&val, 1024).expect("format ok"), expected);
    }
}

#[test]
fn go_exact_formatting_container_and_decimal() {
    assert_eq!(
        format_container_value(&Value::Null, 100).expect("null cont"),
        "<nil>"
    );
    assert_eq!(
        format_container_value(&Value::Float(2.0), 100).expect("2.0 cont"),
        "2"
    );
    assert_eq!(
        format_container_value(&Value::Float(-0.0), 100).expect("-0.0 cont"),
        "-0"
    );
    assert_eq!(
        format_container_value(&Value::Float(1_000_000.0), 100).expect("1e6 cont"),
        "1e+06"
    );
    assert_eq!(
        format_container_value(&Value::Float(999_999.0), 100).expect("999999 cont"),
        "999999"
    );
    assert_eq!(
        format_container_value(&Value::Float(1e20), 100).expect("1e20 cont"),
        "1e+20"
    );
    assert_eq!(
        format_container_value(&Value::Float(f64::MAX), 100).expect("max cont"),
        "1.7976931348623157e+308"
    );
    assert_eq!(
        format_container_value(&Value::Float(1e308), 100).expect("1e308 cont"),
        "1e+308"
    );

    assert_err_kind(
        format_value(&Value::Float(1e308), 100),
        RuntimeErrorKind::LimitSize,
    );
    assert_err_kind(
        format_value(&Value::Float(1e308), 310),
        RuntimeErrorKind::LimitSize,
    );
    let max_whole = format_value(&Value::Float(1e308), 311).expect("1e308 exact");
    assert_eq!(max_whole.len(), 311);
    assert_eq!(max_whole, GO_MAX_FLOAT_WHOLE);

    assert_eq!(format_decimal(dec(0, 0), 1).expect("0"), "0");
    assert_eq!(format_decimal(dec(0, 2), 4).expect("0.00"), "0.00");
    assert_eq!(format_decimal(dec(100, 2), 4).expect("1.00"), "1.00");
    assert_eq!(format_decimal(dec(-5, 3), 6).expect("-0.005"), "-0.005");
    let dec_tiny = format_decimal(dec(1, 38), 40).expect("1e-38");
    assert_eq!(dec_tiny.len(), 40);
    assert_eq!(dec_tiny, format!("0.{}1", "0".repeat(37)));
    let dec_neg_max = format_decimal(dec(-MAX_UNSCALED, 0), 39).expect("-max");
    assert_eq!(dec_neg_max.len(), 39);
    assert_eq!(dec_neg_max, format!("-{}", "9".repeat(38)));
    assert_err_kind(format_decimal(dec(1, 38), 39), RuntimeErrorKind::LimitSize);
    assert_err_kind(
        format_decimal(dec(-MAX_UNSCALED, 0), 38),
        RuntimeErrorKind::LimitSize,
    );
    assert_err_kind(format_decimal(dec(0, 0), 0), RuntimeErrorKind::LimitSize);
}

#[test]
fn go_exact_formatting_errors_and_limits() {
    let f = FunctionRef::allocate(9, 2);
    assert_err_kind(
        format_value(&Value::Function(f), 100),
        RuntimeErrorKind::WrongType,
    );
    assert_err_kind(
        format_container_value(&Value::Function(f), 100),
        RuntimeErrorKind::WrongType,
    );
    assert_err_kind(
        format_value(&arr(vec![Value::Function(f)]), 100),
        RuntimeErrorKind::WrongType,
    );
    assert_err_kind(
        format_value(&obj(vec![("f", Value::Function(f))]), 100),
        RuntimeErrorKind::WrongType,
    );

    let secret = "secret_token_123";
    for bad in [
        format_value(&u(secret), 100),
        format_container_value(&u(secret), 100),
        format_value(&arr(vec![u(secret)]), 100),
        format_value(&obj(vec![("k", u(secret))]), 100),
    ] {
        let err = bad.expect_err("unknown must fail formatting");
        assert_eq!(err.kind, RuntimeErrorKind::BadValue);
        assert!(!err.message.contains(secret));
        assert!(!format!("{err}").contains(secret));
        assert!(!format!("{err:?}").contains(secret));
    }

    assert_eq!(format_value(&Value::Null, 0).expect("null at 0"), "");
    assert_err_kind(format_value(&arr(vec![]), 1), RuntimeErrorKind::LimitSize);
    assert_eq!(format_value(&arr(vec![]), 2).expect("empty list"), "[]");
    assert_err_kind(format_value(&obj(vec![]), 4), RuntimeErrorKind::LimitSize);
    assert_eq!(format_value(&obj(vec![]), 5).expect("empty map"), "map[]");
    assert_err_kind(
        format_value(&obj(vec![("a", Value::Int(1))]), 7),
        RuntimeErrorKind::LimitSize,
    );
    assert_eq!(
        format_value(&obj(vec![("a", Value::Int(1))]), 8).expect("small map"),
        "map[a:1]"
    );
    assert_err_kind(format_value(&s("hello"), 4), RuntimeErrorKind::LimitSize);
    assert_eq!(format_value(&s("hello"), 5).expect("exact str"), "hello");
    assert_err_kind(
        format_container_value(&Value::Null, 4),
        RuntimeErrorKind::LimitSize,
    );
}

#[test]
fn go_exact_formatting_extra_coverage_cases() {
    assert_eq!(
        format_value(&Value::Float(0.0), 100).expect("+0.0 top"),
        "0.0"
    );
    assert_eq!(
        format_container_value(&Value::Float(0.0), 100).expect("+0.0 cont"),
        "0"
    );

    assert_eq!(
        format_value(&dval(12_345, 2), 6).expect("dec top exact"),
        "123.45"
    );
    assert_err_kind(
        format_value(&dval(12_345, 2), 5),
        RuntimeErrorKind::LimitSize,
    );
    assert_eq!(
        format_container_value(&dval(0, 2), 4).expect("dec cont exact"),
        "0.00"
    );
    assert_err_kind(
        format_container_value(&dval(0, 2), 3),
        RuntimeErrorKind::LimitSize,
    );

    assert_err_kind(
        format_value(&Value::Bool(true), 3),
        RuntimeErrorKind::LimitSize,
    );
    assert_eq!(
        format_value(&Value::Bool(true), 4).expect("true exact"),
        "true"
    );
    assert_err_kind(
        format_value(&Value::Bool(false), 3),
        RuntimeErrorKind::LimitSize,
    );
    assert_err_kind(
        format_value(&Value::Bool(false), 4),
        RuntimeErrorKind::LimitSize,
    );
    assert_eq!(
        format_value(&Value::Bool(false), 5).expect("false exact"),
        "false"
    );

    assert_eq!(
        format_container_value(&Value::Float(1000.0_f64), 100).expect("1000.0 cont"),
        "1000"
    );
    assert_eq!(
        format_container_value(&Value::Float(1.5_f64 * 2.0_f64.powi(116)), 100)
            .expect("exp2 == 64 cont"),
        "1.2461512460483586e+35"
    );
    assert_eq!(
        format_container_value(
            &Value::Float(f64::from_bits(0x43f0_0000_0000_0000 - 1)),
            100
        )
        .expect("u64 carry boundary cont"),
        "1.844674407370955e+19"
    );
}

#[test]
fn deep_nesting_and_shared_dags_on_1mib_stack() {
    run_on_1mib_stack(|| {
        let dag_ones_a = make_dag_array(35, Value::Int(1));
        let dag_ones_b = make_dag_array(35, Value::Int(1));
        assert!(dtl_eq(&dag_ones_a, &dag_ones_a));
        assert!(dtl_eq(&dag_ones_a, &dag_ones_b));
        assert_eq!(dtl_eq_access(&dag_ones_a, &dag_ones_a), EqAccess::Yes);
        assert_eq!(dag_ones_a, dag_ones_a);
        assert_eq!(dag_ones_a, dag_ones_b);

        let dag_nan = make_dag_array(35, Value::Float(f64::NAN));
        assert!(!dtl_eq(&dag_nan, &dag_nan));
        assert_eq!(dtl_eq_access(&dag_nan, &dag_nan), EqAccess::No);

        let f = FunctionRef::allocate(10, 0);
        let dag_fn = make_dag_array(35, Value::Function(f));
        assert!(!dtl_eq(&dag_fn, &dag_fn));
        assert_eq!(dtl_eq_access(&dag_fn, &dag_fn), EqAccess::No);

        let dag_unk = make_dag_array(35, u("r"));
        assert_eq!(
            dtl_eq_access(&dag_unk, &dag_unk),
            EqAccess::Unknown(vec![ur("r")])
        );
        assert_eq!(
            dtl_cmp_access(&arr(vec![dag_unk.clone()]), &Value::Int(1)),
            Err(vec![ur("r")])
        );
        assert_eq!(
            dtl_cmp_access(&Value::Int(1), &arr(vec![dag_unk.clone()])),
            Err(vec![ur("r")])
        );
        assert_eq!(
            dtl_cmp_access(&arr(vec![dag_unk.clone()]), &arr(vec![dag_unk.clone()])),
            Err(vec![ur("r")])
        );

        let dag_fmt = make_dag_array(30, Value::Int(1));
        assert_err_kind(format_value(&dag_fmt, 1024), RuntimeErrorKind::LimitSize);

        let dbg_arr = format!("{dag_ones_a:?}");
        assert!(dbg_arr.len() < 100_000, "debug blew up: {}", dbg_arr.len());
        assert!(!dbg_arr.contains("0x"));

        let dag_obj = make_dag_object(35, Value::Int(1));
        let dbg_obj = format!("{dag_obj:?}");
        assert!(dbg_obj.len() < 100_000, "debug blew up: {}", dbg_obj.len());
        assert!(!dbg_obj.contains("0x"));

        let all_variants = arr(vec![
            Value::Null,
            Value::Bool(true),
            Value::Int(42),
            Value::Float(1.5),
            dval(125, 2),
            s("hi"),
            obj(vec![("k", Value::Int(1))]),
            Value::DateTime(dt(0, 0, 0, Some("UTC"))),
            Value::Function(f),
            u("why"),
        ]);
        let dbg_all = format!("{all_variants:?}");
        assert_ne!(dbg_all, "");
        assert!(!dbg_all.contains("0x"));

        let deep_a = make_deep_array(20_000, Value::Int(1));
        let deep_b = make_deep_array(20_000, Value::Int(1));
        assert_eq!(deep_a, deep_b);
        let dbg_deep = format!("{deep_a:?}");
        assert_ne!(dbg_deep, "");
        drop(deep_a);
        drop(deep_b);

        let deep_arr_drop = make_deep_array(25_000, Value::Int(7));
        let shared_arr = deep_arr_drop.clone();
        drop(deep_arr_drop);
        drop(shared_arr);

        let deep_obj_drop = make_deep_object(25_000, Value::Int(7));
        let shared_obj = deep_obj_drop.clone();
        drop(deep_obj_drop);
        drop(shared_obj);
    });
}

#[test]
fn value_coverage_negative_decimal_budget_and_sort_nan() {
    assert_eq!(dtl_cmp(&dval(-2, 0), &dval(-1, 0)), Some(Ordering::Less));
    assert_eq!(dtl_cmp(&dval(-1, 0), &dval(-2, 0)), Some(Ordering::Greater));
    assert_eq!(dtl_cmp(&dval(-2, 0), &dval(-20, 1)), Some(Ordering::Equal));

    for (a, b, expected) in [
        (
            arr(vec![u("a"), Value::Int(1)]),
            arr(vec![Value::Int(1)]),
            EqAccess::Unknown(vec![ur("a")]),
        ),
        (
            arr(vec![Value::Int(1)]),
            arr(vec![u("b"), Value::Int(1)]),
            EqAccess::Unknown(vec![ur("b")]),
        ),
    ] {
        let mut total = 0_u32;
        let full = dtl_eq_access_with_budget(&a, &b, &mut |_| {
            total += 1;
            Ok(())
        });
        assert_eq!(full, Ok(expected));
        assert!(total >= 2);
        for fail_at in 1..=total {
            let mut seen = 0_u32;
            let res = dtl_eq_access_with_budget(&a, &b, &mut |_| {
                seen += 1;
                if seen == fail_at {
                    Err(limit_steps_err())
                } else {
                    Ok(())
                }
            });
            assert_eq!(res, Err(limit_steps_err()));
        }
    }

    let cmp_a = arr(vec![Value::Int(1)]);
    let cmp_b = arr(vec![Value::Int(2)]);
    let mut cmp_total = 0_u32;
    let cmp_full = dtl_cmp_access_with_budget(&cmp_a, &cmp_b, &mut |_| {
        cmp_total += 1;
        Ok(())
    });
    assert_eq!(cmp_full, Ok(Ok(None)));
    assert!(cmp_total >= 2);
    for fail_at in 1..=cmp_total {
        let mut seen = 0_u32;
        let res = dtl_cmp_access_with_budget(&cmp_a, &cmp_b, &mut |_| {
            seen += 1;
            if seen == fail_at {
                Err(limit_steps_err())
            } else {
                Ok(())
            }
        });
        assert_eq!(res, Err(limit_steps_err()));
    }

    assert_eq!(
        dtl_cmp_access_with_budget(&Value::Int(1), &Value::Int(2), &mut |_| {
            Err(limit_steps_err())
        }),
        Err(limit_steps_err())
    );

    assert_eq!(
        dtl_sort_cmp(&Value::Float(f64::NAN), &Value::Float(f64::NAN)),
        Ordering::Equal
    );
    assert_eq!(
        dtl_sort_cmp(&Value::Int(0), &Value::Float(f64::NAN)),
        Ordering::Greater
    );
    assert_eq!(
        dtl_sort_cmp(&Value::Float(f64::NAN), &Value::Int(0)),
        Ordering::Less
    );
}

#[test]
fn h1_object_key_budget_and_memoization() {
    let make_obj_with_last = |count: usize, last_key: &str| {
        let mut map = BTreeMap::new();
        for i in 0..count - 1 {
            map.insert(Arc::from(format!("key_{i:05}")), Value::Int(1));
        }
        map.insert(Arc::from(last_key), Value::Int(1));
        Value::Object(Arc::new(map))
    };

    let big_a = make_obj_with_last(10_000, "key_09999");
    let big_b = make_obj_with_last(10_000, "key_09999_diff");

    let mut eq_steps = 0_u64;
    let eq_res = dtl_eq_with_budget(&big_a, &big_b, &mut |n| {
        eq_steps += n;
        if eq_steps > 5 {
            Err(limit_steps_err())
        } else {
            Ok(())
        }
    });
    assert_eq!(eq_res, Err(limit_steps_err()));

    let mut acc_steps = 0_u64;
    let acc_res = dtl_eq_access_with_budget(&big_a, &big_b, &mut |n| {
        acc_steps += n;
        if acc_steps > 5 {
            Err(limit_steps_err())
        } else {
            Ok(())
        }
    });
    assert_eq!(acc_res, Err(limit_steps_err()));

    let pair_a = arr(vec![big_a.clone(), big_a.clone()]);
    let pair_b = arr(vec![big_a.clone(), big_a]);
    let mut cache_steps = 0_u64;
    let cache_res = dtl_eq_with_budget(&pair_a, &pair_b, &mut |n| {
        cache_steps += n;
        Ok(())
    });
    assert_eq!(cache_res, Ok(true));
    assert!(
        cache_steps <= 25_000,
        "expected proven_eq cache hit, charged {cache_steps} steps"
    );

    let mid_a = make_obj_with_last(1_000, "key_00999");
    let mid_b = make_obj_with_last(1_000, "key_00999_diff");
    let rep_a = arr(vec![mid_a; 50]);
    let rep_b = arr(vec![mid_b; 50]);
    let mut rep_steps = 0_u64;
    let rep_res = dtl_eq_access_with_budget(&rep_a, &rep_b, &mut |n| {
        rep_steps += n;
        Ok(())
    });
    assert_eq!(rep_res, Ok(EqAccess::No));
    assert!(
        rep_steps <= 5_000,
        "expected mismatch memoization, charged {rep_steps} steps"
    );

    let unk_a = obj(vec![
        ("a", Value::Int(1)),
        ("b", u("r1")),
        ("c", Value::Int(2)),
    ]);
    let unk_b = obj(vec![
        ("a", Value::Int(1)),
        ("c", Value::Int(2)),
        ("d", u("r2")),
    ]);
    assert_eq!(
        dtl_eq_access_with_budget(&unk_a, &unk_b, &mut |_| Ok(())),
        Ok(EqAccess::Unknown(vec![ur("r1"), ur("r2")]))
    );
}

#[test]
fn m1_format_minimum_container_size_before_iteration() {
    assert_eq!(
        format_value(&arr(vec![s(""), s("")]), 3).expect("exact [ ]"),
        "[ ]"
    );
    assert_err_kind(
        format_value(&arr(vec![s(""), s("")]), 2),
        RuntimeErrorKind::LimitSize,
    );

    assert_eq!(
        format_value(&obj(vec![("", s(""))]), 6).expect("exact map[:]"),
        "map[:]"
    );
    assert_err_kind(
        format_value(&obj(vec![("", s(""))]), 5),
        RuntimeErrorKind::LimitSize,
    );

    let many_empty = Value::Array(Arc::from(vec![s(""); 100_000]));
    assert_err_kind(format_value(&many_empty, 5), RuntimeErrorKind::LimitSize);

    let mut big_map = BTreeMap::new();
    for i in 0..100_000_usize {
        big_map.insert(Arc::from(format!("k{i}")), s(""));
    }
    assert_err_kind(
        format_value(&Value::Object(Arc::new(big_map)), 5),
        RuntimeErrorKind::LimitSize,
    );
}

#[test]
fn l1_debug_stops_immediately_on_writer_error() {
    use std::fmt::{self, Write};

    struct LimitWriter {
        remaining: usize,
        calls: usize,
    }

    impl Write for LimitWriter {
        fn write_str(&mut self, chunk: &str) -> fmt::Result {
            self.calls += 1;
            if chunk.len() > self.remaining {
                return Err(fmt::Error);
            }
            self.remaining -= chunk.len();
            Ok(())
        }
    }

    let items: Vec<Value> = (0..10_000_i64).map(Value::Int).collect();
    let big_arr = arr(items);

    let mut fail_first = LimitWriter {
        remaining: 0,
        calls: 0,
    };
    assert!(write!(fail_first, "{big_arr:?}").is_err());
    assert_eq!(fail_first.calls, 1);

    let mut fail_after_5 = LimitWriter {
        remaining: 5,
        calls: 0,
    };
    assert!(write!(fail_after_5, "{big_arr:?}").is_err());
    assert!(
        fail_after_5.calls < 20,
        "expected early exit, got {} writes",
        fail_after_5.calls
    );
}

#[test]
fn datetime_century_leap_days() {
    let cases = [
        (
            dt(951_782_400, 0, 0, Some("UTC")),
            "2000-02-29 00:00:00 +0000 UTC",
        ),
        (
            dt(-2_203_977_600, 0, 0, Some("UTC")),
            "1900-02-28 00:00:00 +0000 UTC",
        ),
        (
            dt(-2_203_891_200, 0, 0, Some("UTC")),
            "1900-03-01 00:00:00 +0000 UTC",
        ),
        (
            dt(4_107_456_000, 0, 0, Some("UTC")),
            "2100-02-28 00:00:00 +0000 UTC",
        ),
        (
            dt(4_107_542_400, 0, 0, Some("UTC")),
            "2100-03-01 00:00:00 +0000 UTC",
        ),
    ];
    for (moment, expected) in cases {
        assert_eq!(format_datetime(&moment, 64).expect("valid date"), expected);
    }
}

#[test]
fn object_key_mismatch_eq_and_access_budget() {
    assert!(!dtl_eq(
        &obj(vec![("a", Value::Int(1)), ("b", Value::Int(2))]),
        &obj(vec![("a", Value::Int(1)), ("c", Value::Int(2))]),
    ));

    let left = obj(vec![
        ("a", Value::Int(1)),
        ("b", u("x")),
        ("c", Value::Int(2)),
    ]);
    let right = obj(vec![
        ("a", Value::Int(1)),
        ("d", u("y")),
        ("e", Value::Int(3)),
    ]);
    let mut total = 0_u32;
    let full = dtl_eq_access_with_budget(&left, &right, &mut |_| {
        total += 1;
        Ok(())
    });
    assert_eq!(full, Ok(EqAccess::Unknown(vec![ur("x"), ur("y")])));
    assert!(total >= 2);
    for fail_at in 1..=total {
        let mut seen = 0_u32;
        let res = dtl_eq_access_with_budget(&left, &right, &mut |_| {
            seen += 1;
            if seen == fail_at {
                Err(limit_steps_err())
            } else {
                Ok(())
            }
        });
        assert_eq!(res, Err(limit_steps_err()));
    }
}

#[test]
fn mutation_kills_format() {
    let utc_frac = dt(1_773_582_330, 500_000_000, 0, Some("UTC"));
    assert_err_kind(format_datetime(&utc_frac, 30), RuntimeErrorKind::LimitSize);

    let utc_whole = dt(1_773_582_330, 0, 0, Some("UTC"));
    assert_err_kind(format_datetime(&utc_whole, 25), RuntimeErrorKind::LimitSize);

    let long_zone = "Z".repeat(30);
    let long_zone_dt = dt(1_773_582_330, 0, 0, Some(&long_zone));
    assert_eq!(
        format_datetime(&long_zone_dt, 100).expect("long zone"),
        format!("2026-03-15 13:45:30 +0000 {long_zone}")
    );

    assert_eq!(
        format_container_value(&Value::Float(1.234_567_890_123_456_7e100), 100).expect("1e100"),
        "1.2345678901234567e+100"
    );
    assert_eq!(
        format_container_value(&Value::Float(9.876_543_210_987_654e-200), 100).expect("1e-200"),
        "9.876543210987654e-200"
    );
    assert_eq!(
        format_container_value(&Value::Float(f64::MAX), 100).expect("f64 max"),
        "1.7976931348623157e+308"
    );

    assert_eq!(
        format_container_value(&Value::Float(1.0), 100).expect("1.0 cont"),
        "1"
    );
    assert_eq!(
        format_container_value(&Value::Float(1.5), 100).expect("1.5 cont"),
        "1.5"
    );

    assert_err_kind(
        format_value(&arr(vec![s("x"), dval(123, 0)]), 4),
        RuntimeErrorKind::LimitSize,
    );
    assert_err_kind(
        format_value(&arr(vec![s("x"), Value::DateTime(utc_whole)]), 30),
        RuntimeErrorKind::LimitSize,
    );

    let f = FunctionRef::allocate(0, 0);
    assert_err_kind(
        format_value(
            &arr(vec![
                s("ab"),
                arr(vec![Value::Function(f), Value::Function(f)]),
            ]),
            6,
        ),
        RuntimeErrorKind::LimitSize,
    );
    assert_eq!(
        format_value(&arr(vec![s("ab"), arr(vec![s(""), s("")])]), 8).expect("min array fit"),
        "[ab [ ]]"
    );
    assert_err_kind(
        format_value(
            &arr(vec![
                s("ab"),
                obj(vec![("", Value::Function(f)), ("b", Value::Int(1))]),
            ]),
            10,
        ),
        RuntimeErrorKind::LimitSize,
    );
}

#[test]
fn mutation_kills_value() {
    assert_eq!(
        dec(i128::from(u64::MAX), 0)
            .checked_add(dec(1, 0))
            .expect("u64::MAX + 1"),
        dec(1_i128 << 64, 0)
    );
    assert_eq!(
        dec(1_i128 << 64, 0)
            .checked_sub(dec(1, 0))
            .expect("2^64 - 1"),
        dec(i128::from(u64::MAX), 0)
    );
    assert_eq!(
        dtl_cmp(&dval(1, 0), &Value::Float(1.5e-38_f64)),
        Some(Ordering::Greater)
    );
    assert!(!dtl_eq(&dval(1, 0), &Value::Float(1.5e-38_f64)));

    assert_eq!(
        dec(10_i128.pow(17), 0)
            .checked_mul(dec(10_i128.pow(20), 0))
            .expect("10^17 * 10^20"),
        dec(TEN_POW_37, 0)
    );
    assert_err_kind(
        dec(4, 0).checked_div(dec(1, 38), 0),
        RuntimeErrorKind::Overflow,
    );
    assert_err_kind(
        dec(62_771_017_353_866_807_639, 0).checked_div(dec(1, 38), 0),
        RuntimeErrorKind::Overflow,
    );
    assert_err_kind(
        dec(245_274_364_067_833_404_656, 0).checked_div(dec(21_182_307_503_334_095_817, 38), 38),
        RuntimeErrorKind::Overflow,
    );

    assert_eq!(
        dec(-2, 0).checked_mul(dec(-3, 0)).expect("-2 * -3"),
        dec(6, 0)
    );
    assert_eq!(
        dec(2, 0).checked_mul(dec(-3, 0)).expect("2 * -3"),
        dec(-6, 0)
    );
    assert_eq!(
        dec(-6, 0).checked_div(dec(-2, 0), 0).expect("-6 / -2"),
        dec(3, 0)
    );

    let left_ne = arr(vec![arr(vec![Value::Int(1)]), arr(vec![Value::Int(2)])]);
    let right_ne = arr(vec![arr(vec![Value::Int(1)]), arr(vec![Value::Int(3)])]);
    let right_eq = arr(vec![arr(vec![Value::Int(1)]), arr(vec![Value::Int(2)])]);
    assert_ne!(left_ne, right_ne);
    assert!(!dtl_eq(&left_ne, &right_ne));
    assert_eq!(left_ne, right_eq);
    assert!(dtl_eq(&left_ne, &right_eq));

    let a = arr(vec![Value::Int(1)]);
    let b = arr(vec![Value::Int(2)]);
    let ab = arr(vec![a.clone(), b.clone()]);
    let ba = arr(vec![b, a]);
    assert_ne!(ab, ba);
    assert!(!dtl_eq(&ab, &ba));
    assert_eq!(ab, ab);
    assert!(dtl_eq(&ab, &ab));

    let seq = arr(vec![Value::Int(1), Value::Int(2), Value::Int(3)]);
    assert_eq!(format!("{seq:?}"), "Array([Int(1), Int(2), Int(3)])");
    let map = obj(vec![
        ("a", Value::Int(1)),
        ("b", Value::Int(2)),
        ("c", Value::Int(3)),
    ]);
    assert_eq!(
        format!("{map:?}"),
        "Object({\"a\": Int(1), \"b\": Int(2), \"c\": Int(3)})"
    );
}
