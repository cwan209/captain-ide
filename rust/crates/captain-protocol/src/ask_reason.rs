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
    /// The agent program cannot use the chosen model; the answer is a model's name.
    BadModel,
    /// An error of the agent program ended its turn, and it waits.
    FailedTurn,
    /// Captain is in safe mode after repeated crashes and did not resume this run.
    SafeMode,
    /// The agent waits for the person in its terminal and no other card said so.
    BlockedInTerminal,
    /// A message could not be given to the agent.
    NotDelivered,
    /// Files on disk belong to no task or run.
    OrphanFiles,
    /// A check Captain starts or finishes on its own failed, and nobody checks the task.
    NotChecked,
    /// A worker set its own task blocked.
    WorkerBlocked,
    /// A worker ended its turn twice without handing its task over.
    WorkerQuiet,
    /// The PR of a finished task is in trouble and its agent did not get it out.
    PrNeedsYou,
    /// Finished work did not go out; "Try again" is one of its answers, or there is none.
    WorkNotDelivered,
    /// Work marked done without a passed check is only on its branch; the answers deliver it.
    WorkOffered,
    /// Finished work points at submodule commits that nobody else can fetch.
    SubmoduleNotPushed,
    /// The database cannot be backed up.
    BackupFailed,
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
            Self::BadModel => "bad_model",
            Self::FailedTurn => "failed_turn",
            Self::SafeMode => "safe_mode",
            Self::BlockedInTerminal => "blocked_in_terminal",
            Self::NotDelivered => "not_delivered",
            Self::OrphanFiles => "orphan_files",
            Self::NotChecked => "not_checked",
            Self::WorkerBlocked => "worker_blocked",
            Self::WorkerQuiet => "worker_quiet",
            Self::PrNeedsYou => "pr_needs_you",
            Self::WorkNotDelivered => "work_not_delivered",
            Self::WorkOffered => "work_offered",
            Self::SubmoduleNotPushed => "submodule_not_pushed",
            Self::BackupFailed => "backup_failed",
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
            AskReason::BadModel,
            AskReason::FailedTurn,
            AskReason::SafeMode,
            AskReason::BlockedInTerminal,
            AskReason::NotDelivered,
            AskReason::OrphanFiles,
            AskReason::NotChecked,
            AskReason::WorkerBlocked,
            AskReason::WorkerQuiet,
            AskReason::PrNeedsYou,
            AskReason::WorkNotDelivered,
            AskReason::WorkOffered,
            AskReason::SubmoduleNotPushed,
            AskReason::BackupFailed,
        ] {
            assert_eq!(serde_json::to_value(r).unwrap(), r.as_str());
        }
    }
}
