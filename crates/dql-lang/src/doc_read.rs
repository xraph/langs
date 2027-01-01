//! Document reader API and limit types for JSON and YAML DQL documents.

use crate::classic;
use crate::error::{DqlError, Warning};
use crate::json_codec;
use crate::plan::Plan;
use crate::yaml_codec;

/// Document size and expansion limits from `spec/dql.md#8-limits`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DocLimits {
    /// Maximum input length in bytes.
    pub max_bytes: usize,
    /// Maximum expanded YAML byte size after alias resolution (1 MiB).
    pub max_yaml_expanded_bytes: usize,
    /// Maximum container nesting depth before hitting `TooDeep`.
    pub max_doc_depth: usize,
}

impl DocLimits {
    /// Default standalone crate limits (1 MiB input, 1 MiB YAML expansion, depth 128).
    pub const CRATE: DocLimits = DocLimits {
        max_bytes: 1_048_576,
        max_yaml_expanded_bytes: 1_048_576,
        max_doc_depth: 128,
    };

    /// Default Lotaki limits (256 KiB input, 1 MiB YAML expansion, depth 128).
    pub const LOTAKI: DocLimits = DocLimits {
        max_bytes: 262_144,
        max_yaml_expanded_bytes: 1_048_576,
        max_doc_depth: 128,
    };
}

/// Controls whether unknown object keys emit a warning (`Q9`) or an error (saved queries).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnknownKeyPolicy {
    /// Drop unknown keys and emit `WarningKind::UnknownKey`.
    Warn,
    /// Reject unknown keys with `ErrorKind::Unexpected`.
    Error,
}

/// Decoded plan plus any `WarningKind::UnknownKey` warnings collected while reading.
#[derive(Clone, Debug, PartialEq)]
pub struct ReadDocument {
    /// Decoded query plan in pipe form.
    pub plan: Plan,
    /// Warnings collected while reading the document.
    pub warnings: Vec<Warning>,
}

/// Parses a strict JSON DQL document (pipe or classic, lowering classic into `Plan`).
pub fn read_json(
    input: &str,
    limits: &DocLimits,
    unknown_keys: UnknownKeyPolicy,
) -> Result<ReadDocument, Vec<DqlError>> {
    let _ = (input, limits, unknown_keys);
    Err(vec![json_codec::stub_error(), classic::stub_error()])
}

/// Parses a YAML 1.2 (core schema) DQL document (pipe or classic, lowering classic into `Plan`).
pub fn read_yaml(
    input: &str,
    limits: &DocLimits,
    unknown_keys: UnknownKeyPolicy,
) -> Result<ReadDocument, Vec<DqlError>> {
    let _ = (input, limits, unknown_keys);
    Err(vec![yaml_codec::stub_error()])
}
