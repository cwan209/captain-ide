//! Captain core (TECH_DESIGN §4.3, §5): the `SQLite` database, its migrations, and the command layer.
//!
//! - [`Core`] owns one connection. Commands (`&mut self`) are the only write path: each runs in one
//!   synchronous transaction with its events and idempotency record, and returns the events it wrote
//!   so the daemon can publish them. Queries take `&self`.
//! - The database file and schema are the TS daemon's: migrations 0001–0016 are its SQL verbatim
//!   (a test compares them), so this crate opens an existing `~/.captain/captain.db`. New migrations
//!   continue from 0017.
//! - Nothing here does IO beyond the database and its backups; the daemon does the rest after a
//!   command commits.

mod backup;
mod check;
mod db;
mod error;
mod events;
mod json;
mod model;
mod sql;
mod time;
mod tx;

pub mod domains;

pub use backup::{
    BackupInfo, BackupKind, DEFAULT_DAILY_KEEP, DEFAULT_PREMIGRATE_KEEP, list_backups,
    parse_backup_name, prune_backups,
};
pub use check::{NOT_REPLAYED, StateCheck};
pub use db::{MIGRATIONS, Migration, OpenOptions, damaged, restore_newest};
pub use domains::asks::{AskListParams, AskTreesResult, CreateAskParams, PermissionAsk};
pub use domains::browser::{BROWSER_EVENTS, BrowserRecordParams, BrowserRecorded};
pub use domains::captain::{AddMessageParams, CaptainHistoryParams, CheckpointParams, Page};
pub use domains::cleanup::{CleanupItem, CleanupItemKind, CleanupJob, CleanupResult, CleanupState};
pub use domains::comments::{
    AddCommentParams, CodeCommentInput, CommentListParams, ReviewParams, ReviewResult,
    locate as locate_quote,
};
pub use domains::meta::DaemonStart;
pub use domains::plans::{PlanView, plan_markdown};
pub use domains::pr_moved::PrMoved;
pub use domains::runs::{
    CreateRunParams, RunCostResult, RunListParams, StartedParams, TouchParams, TransitionParams,
    UpdateRunParams, UsageParams,
};
pub use domains::scope::TaskRef;
pub use domains::sources::{
    AddSourceParams, AddWatchParams, FiredParams, ItemState, ObserveParams, ObservedChange,
    ObservedItem, PollFailedParams, SetSourceParams, SourceItem,
};
pub use domains::tasks::derive::{
    DeriveInput, RunBrief, SchedulePositions, derive_nodes, display_state_of, schedule_positions,
};
pub use domains::tasks::{
    DeleteResult, HistoryItem, HistoryPage, MoveParams, PickResult, TaskCreateParams, TaskGet,
    TaskPatch, TaskTree, TaskTreeParams, UpdateParams,
};
pub use domains::verdicts::RecordVerdictParams;
pub use domains::worktrees::{RecordWorktreeParams, TaskCommit, WorktreeRecord};
pub use events::{ReadEventsParams, TailParams, TailResult};
pub use model::*;
pub use time::now_iso;
pub use tx::{CommandOutput, Ctx, Event, stable_stringify};

use captain_protocol::{CaptainError, Id, IdKind};
use rusqlite::Connection;

/// Result of every core call.
pub type Result<T> = std::result::Result<T, CaptainError>;

type NewId = Box<dyn FnMut(IdKind) -> String + Send>;
type NewCmdId = Box<dyn FnMut() -> String + Send>;

/// The only door into the database (§4.3). Send, not Sync: the daemon keeps it behind a lock.
pub struct Core {
    conn: Connection,
    nodes: domains::tasks::NodesCache,
    new_id: NewId,
    new_cmd_id: NewCmdId,
}

impl std::fmt::Debug for Core {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Core")
            .field("path", &self.conn.path())
            .finish_non_exhaustive()
    }
}

impl Core {
    fn with_conn(conn: Connection) -> Self {
        Self {
            conn,
            nodes: domains::tasks::NodesCache::default(),
            new_id: Box::new(|kind| Id::new(kind).to_string()),
            new_cmd_id: Box::new(uuid_v4_like),
        }
    }

    /// Replace the id generators: tests and replays want ids they can predict.
    #[must_use]
    pub fn with_ids(
        mut self,
        new_id: impl FnMut(IdKind) -> String + Send + 'static,
        new_cmd_id: impl FnMut() -> String + Send + 'static,
    ) -> Self {
        self.new_id = Box::new(new_id);
        self.new_cmd_id = Box::new(new_cmd_id);
        self
    }
}

/// Command ids only group the events of one call; TS used `randomUUID`. A UUIDv7 in the same
/// 8-4-4-4-12 form is as unique and sorts by time.
fn uuid_v4_like() -> String {
    let hex = Id::new(IdKind::Task).as_str()[2..].to_owned();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}
