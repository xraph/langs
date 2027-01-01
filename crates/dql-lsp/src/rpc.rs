//! LSP `Content-Length` framing, pure-std JSON codec, and stdio transport loop.

use std::error::Error;
use std::fmt;
use std::io::{BufRead, Write};

use crate::LanguageMode;

/// Default maximum LSP message payload size in bytes (4 MiB).
pub const DEFAULT_MAX_MESSAGE_BYTES: usize = 4 * 1024 * 1024;
/// Default maximum bytes allowed for a single LSP header line (8 KiB).
pub const MAX_HEADER_LINE_BYTES: usize = 8 * 1024;
/// Default maximum number of LSP headers before the blank line.
pub const MAX_HEADERS: usize = 32;

/// Error category returned by framing and stdio helpers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RpcErrorKind {
    /// Underlying I/O error.
    Io,
    /// Malformed or oversized header block or `Content-Length` value.
    InvalidHeader,
    /// Body size exceeded the configured maximum payload size.
    PayloadTooLarge,
    /// Stream ended mid-header or mid-body.
    UnexpectedEof,
    /// Header or body bytes were not valid UTF-8.
    InvalidUtf8,
    /// JSON-RPC protocol violation.
    Protocol,
}

/// Framing or stdio transport error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RpcError {
    /// Machine-readable error category.
    pub kind: RpcErrorKind,
    /// Human-readable error message.
    pub message: String,
}

impl fmt::Display for RpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl Error for RpcError {}

/// Reads one `Content-Length`-framed LSP message (`Ok(None)` on clean EOF).
///
/// `max_bytes == 0` defaults to [`DEFAULT_MAX_MESSAGE_BYTES`] (4 MiB).
pub fn read_frame<R: BufRead>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Option<String>, RpcError> {
    let _ = (reader, max_bytes);
    Ok(None)
}

/// Writes one `Content-Length`-framed LSP message.
pub fn write_frame<W: Write>(writer: &mut W, payload: &str) -> Result<(), RpcError> {
    let _ = (writer, payload);
    Ok(())
}

/// Runs a blocking stdio LSP loop until `exit` or EOF, returning the LSP exit code.
pub fn run_stdio(mode: LanguageMode) -> Result<u8, RpcError> {
    let _ = mode;
    Ok(0)
}
