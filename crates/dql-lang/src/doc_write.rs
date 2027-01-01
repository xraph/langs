//! Document writer stubs for JSON and YAML 1.2 pipe-form output.

use crate::error::{DqlError, ErrorKind};
use crate::plan::Plan;

/// Writes a `Plan` as a canonical pipe-form JSON string.
#[allow(
    clippy::result_large_err,
    reason = "public write_json signature specified by brief 2.8 returns DqlError directly"
)]
pub fn write_json(plan: &Plan) -> Result<String, DqlError> {
    let _ = plan;
    Err(DqlError {
        kind: ErrorKind::NotSupported,
        at: None,
        step: None,
        step_id: None,
        row: None,
        message: "JSON document writing is not implemented yet".to_string(),
        suggestion: None,
        dtl: None,
    })
}

/// Writes a `Plan` as a canonical pipe-form YAML 1.2 string.
#[allow(
    clippy::result_large_err,
    reason = "public write_yaml signature specified by brief 2.8 returns DqlError directly"
)]
pub fn write_yaml(plan: &Plan) -> Result<String, DqlError> {
    let _ = plan;
    Err(DqlError {
        kind: ErrorKind::NotSupported,
        at: None,
        step: None,
        step_id: None,
        row: None,
        message: "YAML document writing is not implemented yet".to_string(),
        suggestion: None,
        dtl: None,
    })
}
