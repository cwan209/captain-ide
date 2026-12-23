//! Why the daemon raised a card (`ask.reason`, 1.50.0). The daemon finds its own cards again by it
//! and clients choose their words by it; `body` is for people, and its wording may change.
//!
//! A new card that anything but a person has to recognise gets a code here. On the wire a code is
//! text: a client older than the daemon meets codes it does not know and falls back to `body`.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AskReason {
    /// A finished subtask's branch does not merge into its parent's.
    MergeConflict,
    /// Merging finished subtasks failed before git got to a conflict (the repository moved).
    MergeFailed,
    /// A task could not start; the scheduler waits for a change to it.
    StartFailed,
    /// An agent program ended before it did anything.
    EndedAtStart,
    /// Nothing moves a task and nothing said so.
    Stalled,
    /// The usage limit is reached; no new agent starts.
    UsageLimit,
    /// The disk is almost full; no new agent starts.
    DiskLow,
    /// The disk was full for a while and Captain restarted itself.
    DiskWasFull,
    /// The web port cannot be opened.
    PortTaken,
}

impl AskReason {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MergeConflict => "merge_conflict",
            Self::MergeFailed => "merge_failed",
            Self::StartFailed => "start_failed",
            Self::EndedAtStart => "ended_at_start",
            Self::Stalled => "stalled",
            Self::UsageLimit => "usage_limit",
            Self::DiskLow => "disk_low",
            Self::DiskWasFull => "disk_was_full",
            Self::PortTaken => "port_taken",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::AskReason;

    #[test]
    fn a_code_reads_the_same_on_the_wire() {
        for r in [
            AskReason::MergeConflict,
            AskReason::MergeFailed,
            AskReason::StartFailed,
            AskReason::EndedAtStart,
            AskReason::Stalled,
            AskReason::UsageLimit,
            AskReason::DiskLow,
            AskReason::DiskWasFull,
            AskReason::PortTaken,
        ] {
            assert_eq!(serde_json::to_value(r).unwrap(), r.as_str());
        }
    }
}
