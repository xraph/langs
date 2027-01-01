//! Classic DQL document lowering stub.

use crate::error::{DqlError, ErrorKind};

pub(crate) fn stub_error() -> DqlError {
    DqlError {
        kind: ErrorKind::NotSupported,
        at: None,
        step: None,
        step_id: None,
        row: None,
        message: "classic document lowering is not implemented yet".to_string(),
        suggestion: None,
        dtl: None,
    }
}
