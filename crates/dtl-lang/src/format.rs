//! Go-exact text formatting for DTL values, decimals, and moments.

use crate::value::{DateTimeValue, DtlDecimal, RuntimeError, RuntimeErrorKind, Value, err_at};

/// Formats a top-level DTL value using Go-exact rules within `max_string_bytes`.
pub fn format_value(_value: &Value, _max_string_bytes: usize) -> Result<String, RuntimeError> {
    Err(err_at(RuntimeErrorKind::BadValue, "not implemented"))
}

/// Formats a DTL value as it appears inside a list or object (`%v`).
pub fn format_container_value(
    _value: &Value,
    _max_string_bytes: usize,
) -> Result<String, RuntimeError> {
    Err(err_at(RuntimeErrorKind::BadValue, "not implemented"))
}

/// Formats a decimal in plain notation preserving trailing zeros, without an exponent.
pub fn format_decimal(
    _decimal: DtlDecimal,
    _max_string_bytes: usize,
) -> Result<String, RuntimeError> {
    Err(err_at(RuntimeErrorKind::BadValue, "not implemented"))
}

/// Validates and formats a moment using Go-exact layout rules within `max_string_bytes`.
pub fn format_datetime(
    _dt: &DateTimeValue,
    _max_string_bytes: usize,
) -> Result<String, RuntimeError> {
    Err(err_at(RuntimeErrorKind::BadValue, "not implemented"))
}
