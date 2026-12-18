use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Error codes and their CLI exit codes (TECH_DESIGN §10.3). Exit 0 is success, 1 is for bugs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    Internal,
    Usage,
    NotFound,
    /// CAS conflict: `data` carries the current value.
    Conflict,
    Forbidden,
    DaemonUnavailable,
    VersionMismatch,
    /// `data` carries the failing fields.
    Validation,
    /// `data` carries a cursor to continue waiting.
    Timeout,
    /// A destructive call without `--yes`.
    ConfirmRequired,
    AmbiguousId,
}

impl ErrorCode {
    pub const ALL: [Self; 11] = [
        Self::Internal,
        Self::Usage,
        Self::NotFound,
        Self::Conflict,
        Self::Forbidden,
        Self::DaemonUnavailable,
        Self::VersionMismatch,
        Self::Validation,
        Self::Timeout,
        Self::ConfirmRequired,
        Self::AmbiguousId,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Internal => "internal",
            Self::Usage => "usage",
            Self::NotFound => "not_found",
            Self::Conflict => "conflict",
            Self::Forbidden => "forbidden",
            Self::DaemonUnavailable => "daemon_unavailable",
            Self::VersionMismatch => "version_mismatch",
            Self::Validation => "validation",
            Self::Timeout => "timeout",
            Self::ConfirmRequired => "confirm_required",
            Self::AmbiguousId => "ambiguous_id",
        }
    }

    #[must_use]
    pub const fn exit_code(self) -> i32 {
        match self {
            Self::Internal => 1,
            Self::Usage | Self::AmbiguousId => 2,
            Self::NotFound => 3,
            Self::Conflict => 4,
            Self::Forbidden => 5,
            Self::DaemonUnavailable | Self::VersionMismatch => 6,
            Self::Validation => 7,
            Self::Timeout => 8,
            Self::ConfirmRequired => 9,
        }
    }
}

/// The `error` member of a response frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ErrorBody {
    pub code: ErrorCode,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

/// Boxed so `Result<T, CaptainError>` stays one pointer wide: with `serde_json`'s `preserve_order`
/// the body is large enough to trip `clippy::result_large_err` on every fallible function.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("{}: {}", .body.code.as_str(), .body.message)]
pub struct CaptainError {
    pub body: Box<ErrorBody>,
}

impl CaptainError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            body: Box::new(ErrorBody {
                code,
                message: message.into(),
                hint: None,
                data: None,
            }),
        }
    }

    #[must_use]
    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.body.hint = Some(hint.into());
        self
    }

    #[must_use]
    pub fn with_data(mut self, data: Value) -> Self {
        self.body.data = Some(data);
        self
    }

    #[must_use]
    pub const fn code(&self) -> ErrorCode {
        self.body.code
    }

    #[must_use]
    pub const fn exit_code(&self) -> i32 {
        self.body.code.exit_code()
    }
}

impl From<ErrorBody> for CaptainError {
    fn from(body: ErrorBody) -> Self {
        Self {
            body: Box::new(body),
        }
    }
}
