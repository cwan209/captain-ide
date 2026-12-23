//! A Captain folder or a repository that was moved, by hand or to a new computer (exploratory I42,
//! 12/23). Rows and git's own registrations hold absolute paths, so its tasks have their work in one
//! place and are looked for in another. A link at the old place makes all of them right again.

use std::path::Path;

use captain_core::WorktreeRecord;
use captain_protocol::{CaptainError, ErrorCode};

use crate::domains::git::cmd::link_back;

/// The task's directory is here, `path`, and its row says it is in a Captain folder that is not
/// there any more. Not "somebody else's directory", which the person would be told to move away.
pub(super) fn check(rec: Option<&WorktreeRecord>, path: &Path) -> Result<(), CaptainError> {
    let Some(old) = rec
        .filter(|r| r.removed_at.is_none())
        .map(|r| Path::new(&r.path))
    else {
        return Ok(());
    };
    if old == path || old.exists() || !path.join(".git").exists() {
        return Ok(());
    }
    // `<captain home>/worktrees/<task>`
    let home = |p: &Path| p.ancestors().nth(2).map(Path::to_path_buf);
    let (Some(was), Some(is)) = (home(old), home(path)) else {
        return Ok(());
    };
    Err(CaptainError::new(
        ErrorCode::Conflict,
        format!(
            "Captain's folder was moved from {} to {}: this task's work is there, but git knows it at the old place. Nothing is lost",
            was.display(),
            is.display()
        ),
    )
    .with_hint(format!(
        "make a link at the old place, then restart the daemon: {}",
        link_back(&format!("'{}'", is.display()), &was)
    )))
}
