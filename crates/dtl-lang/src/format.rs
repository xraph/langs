//! Go-exact text formatting for DTL values, decimals, and moments.

use std::cmp::Ordering;
use std::collections::btree_map;
use std::fmt::Write;
use std::iter;
use std::sync::Arc;

use crate::value::{DateTimeValue, DtlDecimal, RuntimeError, RuntimeErrorKind, Value, err_at};

const MIN_EPOCH_SECS: i64 = -62_135_596_800;
const MAX_EPOCH_SECS: i64 = 253_402_300_799;
const SECS_PER_DAY: i64 = 86_400;
const TEN_POW_19: u64 = 10_000_000_000_000_000_000;

fn limit_err() -> RuntimeError {
    err_at(
        RuntimeErrorKind::LimitSize,
        "formatted value exceeds size limit",
    )
}

fn ensure_len(len: usize, max_bytes: usize) -> Result<(), RuntimeError> {
    if len <= max_bytes {
        Ok(())
    } else {
        Err(limit_err())
    }
}

fn check_append(out: &mut String, chunk: &str, max_bytes: usize) -> Result<(), RuntimeError> {
    if chunk.len() <= max_bytes - out.len() {
        out.push_str(chunk);
        Ok(())
    } else {
        Err(limit_err())
    }
}

/// Formats a top-level DTL value using Go-exact rules within `max_string_bytes`.
pub fn format_value(value: &Value, max_string_bytes: usize) -> Result<String, RuntimeError> {
    format_impl(value, true, max_string_bytes)
}

/// Formats a DTL value as it appears inside a list or object (`%v`).
pub fn format_container_value(
    value: &Value,
    max_string_bytes: usize,
) -> Result<String, RuntimeError> {
    format_impl(value, false, max_string_bytes)
}

/// Formats a decimal in plain notation preserving trailing zeros, without an exponent.
pub fn format_decimal(
    decimal: DtlDecimal,
    max_string_bytes: usize,
) -> Result<String, RuntimeError> {
    let neg = decimal.unscaled() < 0;
    let digits = decimal.unscaled().unsigned_abs().to_string();
    let scale = usize::from(decimal.scale());
    let sign_len = usize::from(neg);
    let total_len = if scale == 0 {
        sign_len + digits.len()
    } else if digits.len() <= scale {
        sign_len + 2 + scale
    } else {
        sign_len + digits.len() + 1
    };
    ensure_len(total_len, max_string_bytes)?;

    let mut out = String::with_capacity(total_len);
    if neg {
        out.push('-');
    }
    if scale == 0 {
        out.push_str(&digits);
    } else if digits.len() <= scale {
        out.push_str("0.");
        out.extend(iter::repeat_n('0', scale - digits.len()));
        out.push_str(&digits);
    } else {
        let split = digits.len() - scale;
        out.push_str(&digits[..split]);
        out.push('.');
        out.push_str(&digits[split..]);
    }
    Ok(out)
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "month is in 1..=12 and day is in 1..=31"
    )]
    (year, m as u32, d as u32)
}

/// Validates and formats a moment using Go-exact layout rules within `max_string_bytes`.
pub fn format_datetime(
    dt: &DateTimeValue,
    max_string_bytes: usize,
) -> Result<String, RuntimeError> {
    if dt.nanos >= 1_000_000_000 {
        return Err(err_at(
            RuntimeErrorKind::BadValue,
            "datetime nanoseconds out of range",
        ));
    }
    if !(-86_399..=86_399).contains(&dt.offset_secs) {
        return Err(err_at(
            RuntimeErrorKind::BadValue,
            "datetime offset out of range",
        ));
    }
    if !(MIN_EPOCH_SECS..=MAX_EPOCH_SECS).contains(&dt.epoch_secs) {
        return Err(err_at(
            RuntimeErrorKind::BadValue,
            "datetime year out of range",
        ));
    }
    let local_secs = dt
        .epoch_secs
        .checked_add(i64::from(dt.offset_secs))
        .filter(|s| (MIN_EPOCH_SECS..=MAX_EPOCH_SECS).contains(s))
        .ok_or_else(|| {
            err_at(
                RuntimeErrorKind::BadValue,
                "datetime local year out of range",
            )
        })?;

    let days = local_secs.div_euclid(SECS_PER_DAY);
    let secs_of_day = local_secs.rem_euclid(SECS_PER_DAY);
    let (year, month, day) = civil_from_days(days);
    let hour = secs_of_day / 3600;
    let minute = (secs_of_day % 3600) / 60;
    let second = secs_of_day % 60;

    let frac_buf = (dt.nanos != 0).then(|| format!("{:09}", dt.nanos));
    let frac = frac_buf.as_deref().map_or("", |s| s.trim_end_matches('0'));
    let frac_len = if frac.is_empty() { 0 } else { 1 + frac.len() };
    let base_len = 19 + frac_len + 6;
    ensure_len(base_len, max_string_bytes)?;

    let offset_mins = dt.offset_secs / 60;
    let sign = if offset_mins >= 0 { '+' } else { '-' };
    let abs_mins = offset_mins.unsigned_abs();
    let bare_offset = format!("{sign}{:02}{:02}", abs_mins / 60, abs_mins % 60);
    let zone = match dt.zone.as_deref() {
        Some(z) if !z.is_empty() => z,
        _ => bare_offset.as_str(),
    };
    let rem = max_string_bytes - base_len;
    if rem == 0 || zone.len() > rem - 1 {
        return Err(limit_err());
    }
    let total_len = base_len + 1 + zone.len();

    let mut out = String::with_capacity(total_len);
    let _ = write!(
        out,
        "{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}"
    );
    if !frac.is_empty() {
        out.push('.');
        out.push_str(frac);
    }
    let _ = write!(out, " {bare_offset} {zone}");
    Ok(out)
}

#[derive(Clone)]
struct BigUint(Vec<u64>);

impl BigUint {
    fn from_u64(value: u64) -> Self {
        Self(vec![value])
    }

    fn trim(&mut self) {
        while self.0.last() == Some(&0) {
            self.0.pop();
        }
    }

    fn shl_bits(&mut self, bits: u32) {
        let word_shift = (bits / 64) as usize;
        let bit_shift = bits % 64;
        if bit_shift > 0 {
            let mut carry = 0_u64;
            for limb in &mut self.0 {
                let next_carry = *limb >> (64 - bit_shift);
                *limb = (*limb << bit_shift) | carry;
                carry = next_carry;
            }
            if carry != 0 {
                self.0.push(carry);
            }
        }
        if word_shift > 0 {
            self.0.splice(0..0, iter::repeat_n(0_u64, word_shift));
        }
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "product is split into lower 64-bit limb and upper 64-bit carry"
    )]
    fn mul_small(&mut self, factor: u64) {
        let mut carry = 0_u128;
        let f = u128::from(factor);
        for limb in &mut self.0 {
            let prod = u128::from(*limb) * f + carry;
            *limb = prod as u64;
            carry = prod >> 64;
        }
        if carry != 0 {
            self.0.push(carry as u64);
        }
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "sum is split into lower 64-bit limb and carry bit"
    )]
    fn add(&self, other: &Self) -> Self {
        let len = self.0.len().max(other.0.len());
        let mut out = Vec::with_capacity(len + 1);
        let mut carry = 0_u128;
        for i in 0..len {
            let a = u128::from(self.0.get(i).copied().unwrap_or(0));
            let b = u128::from(other.0.get(i).copied().unwrap_or(0));
            let sum = a + b + carry;
            out.push(sum as u64);
            carry = sum >> 64;
        }
        if carry != 0 {
            out.push(carry as u64);
        }
        Self(out)
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "result in each limb is normalized into 0..2^64 before conversion"
    )]
    fn sub_assign(&mut self, other: &Self) {
        let mut borrow = 0_i128;
        for i in 0..self.0.len() {
            let a = i128::from(self.0[i]);
            let b = i128::from(other.0.get(i).copied().unwrap_or(0));
            let diff = a - b - borrow;
            if diff < 0 {
                self.0[i] = (diff + (1_i128 << 64)) as u64;
                borrow = 1;
            } else {
                self.0[i] = diff as u64;
                borrow = 0;
            }
        }
        self.trim();
    }

    fn cmp_val(&self, other: &Self) -> Ordering {
        if self.0.len() != other.0.len() {
            return self.0.len().cmp(&other.0.len());
        }
        for i in (0..self.0.len()).rev() {
            match self.0[i].cmp(&other.0[i]) {
                Ordering::Equal => {}
                ord => return ord,
            }
        }
        Ordering::Equal
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "quotient of 128-bit value divided by TEN_POW_19 fits in u64"
    )]
    fn div_mod_u64(&mut self, divisor: u64) -> u64 {
        let mut rem = 0_u128;
        let d = u128::from(divisor);
        for limb in self.0.iter_mut().rev() {
            let cur = (rem << 64) | u128::from(*limb);
            *limb = (cur / d) as u64;
            rem = cur % d;
        }
        self.trim();
        rem as u64
    }

    fn into_decimal_string(mut self) -> String {
        let mut chunks = Vec::new();
        while !self.0.is_empty() {
            chunks.push(self.div_mod_u64(TEN_POW_19));
        }
        let mut out = String::new();
        for (i, chunk) in chunks.into_iter().rev().enumerate() {
            if i == 0 {
                let _ = write!(out, "{chunk}");
            } else {
                let _ = write!(out, "{chunk:019}");
            }
        }
        out
    }
}

fn decompose_positive_f64(abs_f: f64) -> (u64, i32, bool, bool) {
    let bits = abs_f.to_bits();
    #[allow(
        clippy::cast_possible_truncation,
        reason = "exponent field is masked to 11 bits (0..=2047)"
    )]
    let raw_exp = ((bits >> 52) & 0x7ff) as i32;
    let frac = bits & ((1_u64 << 52) - 1);
    let (mantissa, exp2) = if raw_exp == 0 {
        (frac, -1074)
    } else {
        ((1_u64 << 52) | frac, raw_exp - 1075)
    };
    let even = mantissa.is_multiple_of(2);
    let lower_tight = frac == 0 && raw_exp > 1;
    (mantissa, exp2, even, lower_tight)
}

fn meets_high(r: &BigUint, m_plus: &BigUint, s: &BigUint, even: bool) -> bool {
    let ord = r.add(m_plus).cmp_val(s);
    if even {
        ord != Ordering::Less
    } else {
        ord == Ordering::Greater
    }
}

fn dragon4(abs_f: f64) -> (String, i32) {
    let (mantissa, exp2, even, lower_tight) = decompose_positive_f64(abs_f);
    let (r0, s0, mp0, mm0) = if lower_tight {
        (mantissa << 2, 4_u64, 2_u64, 1_u64)
    } else {
        (mantissa << 1, 2_u64, 1_u64, 1_u64)
    };
    let mut r = BigUint::from_u64(r0);
    let mut s = BigUint::from_u64(s0);
    let mut m_plus = BigUint::from_u64(mp0);
    let mut m_minus = BigUint::from_u64(mm0);
    if exp2 >= 0 {
        let sh = exp2.unsigned_abs();
        r.shl_bits(sh);
        m_plus.shl_bits(sh);
        m_minus.shl_bits(sh);
    } else {
        s.shl_bits(exp2.unsigned_abs());
    }

    let mut k = 0_i32;
    while meets_high(&r, &m_plus, &s, even) {
        s.mul_small(10);
        k += 1;
    }
    loop {
        let mut r10 = r.clone();
        r10.mul_small(10);
        let mut mp10 = m_plus.clone();
        mp10.mul_small(10);
        if meets_high(&r10, &mp10, &s, even) {
            break;
        }
        r = r10;
        m_plus = mp10;
        m_minus.mul_small(10);
        k -= 1;
    }

    let mut digits = String::new();
    loop {
        r.mul_small(10);
        m_plus.mul_small(10);
        m_minus.mul_small(10);
        let mut digit = 0_u8;
        while r.cmp_val(&s) != Ordering::Less {
            r.sub_assign(&s);
            digit += 1;
        }
        let low_ord = r.cmp_val(&m_minus);
        let tc1 = if even {
            low_ord != Ordering::Greater
        } else {
            low_ord == Ordering::Less
        };
        let tc2 = meets_high(&r, &m_plus, &s, even);
        match (tc1, tc2) {
            (false, false) => digits.push((b'0' + digit) as char),
            (true, false) => {
                digits.push((b'0' + digit) as char);
                break;
            }
            (false, true) => {
                digits.push((b'0' + digit + 1) as char);
                break;
            }
            (true, true) => {
                let mut r2 = r;
                r2.shl_bits(1);
                let round_up = match r2.cmp_val(&s) {
                    Ordering::Less => false,
                    Ordering::Greater => true,
                    Ordering::Equal => !digit.is_multiple_of(2),
                };
                digits.push((b'0' + digit + u8::from(round_up)) as char);
                break;
            }
        }
    }
    (digits, k - 1)
}

fn format_exact_whole_f64(abs_f: f64) -> String {
    let (mantissa, exp2, _, _) = decompose_positive_f64(abs_f);
    let val = if exp2 >= 0 {
        let mut v = BigUint::from_u64(mantissa);
        v.shl_bits(exp2.unsigned_abs());
        v
    } else {
        BigUint::from_u64(mantissa >> exp2.unsigned_abs())
    };
    val.into_decimal_string()
}

fn format_float(
    x: f64,
    top_level: bool,
    max_bytes: usize,
    out: &mut String,
) -> Result<(), RuntimeError> {
    if x.is_nan() {
        return check_append(out, "NaN", max_bytes);
    }
    if x.is_infinite() {
        return check_append(
            out,
            if x.is_sign_negative() { "-Inf" } else { "+Inf" },
            max_bytes,
        );
    }
    let mut buf = String::new();
    if x.is_sign_negative() {
        buf.push('-');
    }
    if x == 0.0 {
        buf.push_str(if top_level { "0.0" } else { "0" });
        return check_append(out, &buf, max_bytes);
    }
    let abs_f = x.abs();
    if top_level && abs_f.fract() == 0.0 {
        buf.push_str(&format_exact_whole_f64(abs_f));
        buf.push_str(".0");
        return check_append(out, &buf, max_bytes);
    }
    let (digits, exp10) = dragon4(abs_f);
    if !(-4..6).contains(&exp10) {
        buf.push_str(&digits[..1]);
        if digits.len() > 1 {
            buf.push('.');
            buf.push_str(&digits[1..]);
        }
        let sign = if exp10 < 0 { '-' } else { '+' };
        let _ = write!(buf, "e{sign}{:02}", exp10.unsigned_abs());
    } else if exp10 < 0 {
        buf.push_str("0.");
        buf.extend(iter::repeat_n('0', exp10.unsigned_abs() as usize - 1));
        buf.push_str(&digits);
    } else {
        let int_digits = exp10.unsigned_abs() as usize + 1;
        if digits.len() <= int_digits {
            buf.push_str(&digits);
            buf.extend(iter::repeat_n('0', int_digits - digits.len()));
        } else {
            buf.push_str(&digits[..int_digits]);
            buf.push('.');
            buf.push_str(&digits[int_digits..]);
        }
    }
    check_append(out, &buf, max_bytes)
}

enum FmtFrame<'a> {
    Val(&'a Value, bool),
    Array {
        items: &'a [Value],
        idx: usize,
    },
    Object {
        iter: btree_map::Iter<'a, Arc<str>, Value>,
        need_sep: bool,
    },
}

fn format_impl(
    root: &Value,
    top_level: bool,
    max_string_bytes: usize,
) -> Result<String, RuntimeError> {
    let mut stack = vec![FmtFrame::Val(root, top_level)];
    let mut out = String::new();
    while let Some(frame) = stack.pop() {
        let step_res =
            match frame {
                FmtFrame::Array { items, mut idx } => {
                    if idx == items.len() {
                        check_append(&mut out, "]", max_string_bytes)
                    } else {
                        let item = &items[idx];
                        let sep = idx > 0;
                        idx += 1;
                        stack.push(FmtFrame::Array { items, idx });
                        stack.push(FmtFrame::Val(item, false));
                        if sep {
                            check_append(&mut out, " ", max_string_bytes)
                        } else {
                            Ok(())
                        }
                    }
                }
                FmtFrame::Object { mut iter, need_sep } => {
                    if let Some((k, v)) = iter.next() {
                        stack.push(FmtFrame::Object {
                            iter,
                            need_sep: true,
                        });
                        stack.push(FmtFrame::Val(v, false));
                        let sep_res = if need_sep {
                            check_append(&mut out, " ", max_string_bytes)
                        } else {
                            Ok(())
                        };
                        sep_res
                            .and_then(|()| check_append(&mut out, k, max_string_bytes))
                            .and_then(|()| check_append(&mut out, ":", max_string_bytes))
                    } else {
                        check_append(&mut out, "]", max_string_bytes)
                    }
                }
                FmtFrame::Val(val, is_top) => {
                    match val {
                        Value::Null => check_append(
                            &mut out,
                            if is_top { "" } else { "<nil>" },
                            max_string_bytes,
                        ),
                        Value::Bool(b) => check_append(
                            &mut out,
                            if *b { "true" } else { "false" },
                            max_string_bytes,
                        ),
                        Value::Int(n) => check_append(&mut out, &n.to_string(), max_string_bytes),
                        Value::Float(x) => format_float(*x, is_top, max_string_bytes, &mut out),
                        Value::Decimal(d) => format_decimal(*d, max_string_bytes - out.len())
                            .map(|t| out.push_str(&t)),
                        Value::String(s) => check_append(&mut out, s, max_string_bytes),
                        Value::DateTime(dt) => format_datetime(dt, max_string_bytes - out.len())
                            .map(|t| out.push_str(&t)),
                        Value::Function(_) => Err(err_at(
                            RuntimeErrorKind::WrongType,
                            "cannot format function value",
                        )),
                        Value::Unknown(_) => Err(err_at(
                            RuntimeErrorKind::BadValue,
                            "cannot format unknown value",
                        )),
                        Value::Array(items) => check_append(&mut out, "[", max_string_bytes)
                            .and_then(|()| {
                                if items.is_empty() {
                                    check_append(&mut out, "]", max_string_bytes)
                                } else if max_string_bytes - out.len() < items.len() {
                                    Err(limit_err())
                                } else {
                                    stack.push(FmtFrame::Array { items, idx: 0 });
                                    Ok(())
                                }
                            }),
                        Value::Object(map) => check_append(&mut out, "map[", max_string_bytes)
                            .and_then(|()| {
                                if map.is_empty() {
                                    check_append(&mut out, "]", max_string_bytes)
                                } else if (max_string_bytes - out.len()) / 2 < map.len() {
                                    Err(limit_err())
                                } else {
                                    stack.push(FmtFrame::Object {
                                        iter: map.iter(),
                                        need_sep: false,
                                    });
                                    Ok(())
                                }
                            }),
                    }
                }
            };
        step_res?;
    }
    Ok(out)
}
