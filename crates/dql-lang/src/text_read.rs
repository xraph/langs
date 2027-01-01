//! DQL text reader types and entry point (stub).

use crate::error::{DqlError, ErrorKind, Warning};
use crate::plan::Plan;

/// Size and nesting limits for DQL text parsing from `spec/dql.md#8-limits`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextLimits {
    /// Maximum input length in bytes.
    pub max_bytes: usize,
    /// Maximum inner pipe nesting depth before hitting `TooDeep`.
    pub max_pipe_depth: usize,
    /// Maximum condition nesting depth before hitting `TooDeep`.
    pub max_condition_depth: usize,
}

impl TextLimits {
    /// Default standalone crate limits (1 MiB input, pipe depth 8, condition depth 64).
    pub const CRATE: TextLimits = TextLimits {
        max_bytes: 1_048_576,
        max_pipe_depth: 8,
        max_condition_depth: 64,
    };

    /// Default Lotaki limits (256 KiB input, pipe depth 8, condition depth 64).
    pub const LOTAKI: TextLimits = TextLimits {
        max_bytes: 262_144,
        max_pipe_depth: 8,
        max_condition_depth: 64,
    };
}

/// Decoded plan plus any warnings collected while reading DQL text.
#[derive(Clone, Debug, PartialEq)]
pub struct ReadText {
    /// Decoded query plan in pipe form.
    pub plan: Plan,
    /// Warnings collected while reading (such as `WarningKind::CommentHidesSteps`).
    pub warnings: Vec<Warning>,
}

/// Parses complete DQL text into a `Plan` with `Place::Text` spans and warnings.
pub fn read_text(_input: &str, _limits: &TextLimits) -> Result<ReadText, Vec<DqlError>> {
    Err(vec![DqlError {
        kind: ErrorKind::NotSupported,
        at: None,
        step: None,
        step_id: None,
        row: None,
        message: "text reader is not yet implemented".to_string(),
        suggestion: None,
        dtl: None,
    }])
}
