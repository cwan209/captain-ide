use std::fmt;
use std::str::FromStr;

use crate::error::{CaptainError, ErrorCode};

/// Kinds of id. An id is `<prefix>_<uuidv7 as 32 lowercase hex>`: globally unique and
/// time-sortable. The display short form is the last 8 hex digits, because ids made in the same
/// minute share their first digits (the timestamp).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IdKind {
    Task,
    Run,
    Ask,
    Verdict,
    Comment,
    CommentThread,
    Wiki,
    Artifact,
    CaptainMessage,
    Source,
    Subscription,
    Delivery,
    CleanupJob,
    Checkpoint,
    Token,
    Trial,
    Lesson,
}

impl IdKind {
    pub const ALL: [Self; 17] = [
        Self::Task,
        Self::Run,
        Self::Ask,
        Self::Verdict,
        Self::Comment,
        Self::CommentThread,
        Self::Wiki,
        Self::Artifact,
        Self::CaptainMessage,
        Self::Source,
        Self::Subscription,
        Self::Delivery,
        Self::CleanupJob,
        Self::Checkpoint,
        Self::Token,
        Self::Trial,
        Self::Lesson,
    ];

    /// The name the snapshot's `idPrefixes` uses.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Task => "task",
            Self::Run => "run",
            Self::Ask => "ask",
            Self::Verdict => "verdict",
            Self::Comment => "comment",
            Self::CommentThread => "commentThread",
            Self::Wiki => "wiki",
            Self::Artifact => "artifact",
            Self::CaptainMessage => "captainMessage",
            Self::Source => "source",
            Self::Subscription => "subscription",
            Self::Delivery => "delivery",
            Self::CleanupJob => "cleanupJob",
            Self::Checkpoint => "checkpoint",
            Self::Token => "token",
            Self::Trial => "trial",
            Self::Lesson => "lesson",
        }
    }

    #[must_use]
    pub const fn prefix(self) -> &'static str {
        match self {
            Self::Task => "t",
            Self::Run => "r",
            Self::Ask => "a",
            Self::Verdict => "v",
            Self::Comment => "c",
            Self::CommentThread => "ct",
            Self::Wiki => "w",
            Self::Artifact => "af",
            Self::CaptainMessage => "m",
            Self::Source => "s",
            Self::Subscription => "sb",
            Self::Delivery => "d",
            Self::CleanupJob => "cj",
            Self::Checkpoint => "ck",
            Self::Token => "tk",
            Self::Trial => "tr",
            Self::Lesson => "l",
        }
    }

    fn from_prefix(p: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.prefix() == p)
    }
}

/// A full id. Construct with [`Id::new`] or parse; the inner string is always well formed.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Id(String);

impl Id {
    /// A fresh UUIDv7 id of this kind.
    #[must_use]
    pub fn new(kind: IdKind) -> Self {
        Self(format!(
            "{}_{}",
            kind.prefix(),
            uuid::Uuid::now_v7().simple()
        ))
    }

    #[must_use]
    pub fn kind(&self) -> IdKind {
        // The prefix was checked at construction; Task is unreachable but keeps this total.
        self.0
            .split_once('_')
            .and_then(|(p, _)| IdKind::from_prefix(p))
            .unwrap_or(IdKind::Task)
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Display form: the random tail, unique enough to resolve back.
    #[must_use]
    pub fn short(&self) -> &str {
        &self.0[self.0.len() - 8..]
    }

    /// Parse an id that must be of `kind`.
    pub fn parse_kind(s: &str, kind: IdKind) -> Result<Self, CaptainError> {
        let id: Self = s.parse()?;
        if id.kind() == kind {
            Ok(id)
        } else {
            Err(CaptainError::new(
                ErrorCode::Validation,
                format!("expected a {} id", kind.name()),
            ))
        }
    }
}

impl FromStr for Id {
    type Err = CaptainError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let bad = || CaptainError::new(ErrorCode::Validation, format!("not an id: {s}"));
        let (prefix, hex) = s.split_once('_').ok_or_else(bad)?;
        IdKind::from_prefix(prefix).ok_or_else(bad)?;
        let hex_ok = hex.len() == 32 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        if hex_ok {
            Ok(Self(s.to_owned()))
        } else {
            Err(bad())
        }
    }
}

impl fmt::Display for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl serde::Serialize for Id {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.0)
    }
}

impl<'de> serde::Deserialize<'de> for Id {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_ids_parse_back_and_sort_by_time() {
        let a = Id::new(IdKind::CommentThread);
        let b = Id::new(IdKind::CommentThread);
        assert!(a.as_str().starts_with("ct_"));
        assert_eq!(a.as_str().parse::<Id>().unwrap(), a);
        assert_eq!(a.kind(), IdKind::CommentThread);
        assert!(a < b);
        assert_eq!(a.short().len(), 8);
    }

    #[test]
    fn rejects_bad_ids() {
        for s in [
            "t_123",
            "x_019b1c2e8f4a7c3d9e0f112233445566",
            "t_019B1C2E8F4A7C3D9E0F112233445566",
        ] {
            assert!(s.parse::<Id>().is_err(), "{s}");
        }
        let run = Id::new(IdKind::Run);
        assert!(Id::parse_kind(run.as_str(), IdKind::Task).is_err());
    }
}
