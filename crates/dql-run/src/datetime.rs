//! Strict RFC 3339 timestamp parser returning [`DateTimeValue`].

use dql_lang::{DqlError, ErrorKind, Place};
use dtl_lang::DateTimeValue;

/// Parses a strict RFC 3339 timestamp into a [`DateTimeValue`].
#[allow(
    clippy::result_large_err,
    reason = "public API specified by brief 2.10 returns DqlError directly"
)]
pub fn parse_rfc3339(_text: &str, place: Place) -> Result<DateTimeValue, DqlError> {
    Err(DqlError {
        kind: ErrorKind::NotSupported,
        at: Some(place),
        step: None,
        step_id: None,
        row: None,
        message: String::from("dql-run stub"),
        suggestion: None,
        dtl: None,
    })
}
