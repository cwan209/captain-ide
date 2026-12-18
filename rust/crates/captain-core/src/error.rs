//! Errors are [`CaptainError`]s with the protocol's codes. A database failure is a bug or a broken
//! file, not something the caller did, so it is `internal`.

use captain_protocol::{CaptainError, ErrorCode};
use serde_json::Value;

pub(crate) fn internal(e: impl std::fmt::Display) -> CaptainError {
    CaptainError::new(ErrorCode::Internal, e.to_string())
}

pub(crate) fn err(code: ErrorCode, message: impl Into<String>) -> CaptainError {
    CaptainError::new(code, message)
}

pub(crate) fn not_found(message: impl Into<String>) -> CaptainError {
    CaptainError::new(ErrorCode::NotFound, message)
}

pub(crate) fn validation(message: impl Into<String>) -> CaptainError {
    CaptainError::new(ErrorCode::Validation, message)
}

pub(crate) fn conflict(message: impl Into<String>) -> CaptainError {
    CaptainError::new(ErrorCode::Conflict, message)
}

pub(crate) fn forbidden(message: impl Into<String>) -> CaptainError {
    CaptainError::new(ErrorCode::Forbidden, message)
}

/// Builder sugar, so call sites read like the TS `new CaptainError(code, message, hint, data)`.
pub(crate) trait ErrorExt {
    fn hint(self, hint: impl Into<String>) -> Self;
    fn data(self, data: Value) -> Self;
}

impl ErrorExt for CaptainError {
    fn hint(self, hint: impl Into<String>) -> Self {
        self.with_hint(hint)
    }
    fn data(self, data: Value) -> Self {
        self.with_data(data)
    }
}

/// `?` on rusqlite and `serde_json` results inside core.
pub(crate) trait OrInternal<T> {
    fn or_internal(self) -> Result<T, CaptainError>;
}

impl<T> OrInternal<T> for rusqlite::Result<T> {
    fn or_internal(self) -> Result<T, CaptainError> {
        self.map_err(internal)
    }
}

impl<T> OrInternal<T> for serde_json::Result<T> {
    fn or_internal(self) -> Result<T, CaptainError> {
        self.map_err(internal)
    }
}

impl<T> OrInternal<T> for std::io::Result<T> {
    fn or_internal(self) -> Result<T, CaptainError> {
        self.map_err(internal)
    }
}
