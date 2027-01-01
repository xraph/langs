//! YAML 1.2 core-schema codec stub for DQL documents.

use crate::error::{DqlError, ErrorKind};

pub(crate) fn stub_error() -> DqlError {
    DqlError {
        kind: ErrorKind::NotSupported,
        at: None,
        step: None,
        step_id: None,
        row: None,
        message: "YAML document reading is not implemented yet".to_string(),
        suggestion: None,
        dtl: None,
    }
}
