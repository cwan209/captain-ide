//! The git domain (TECH_DESIGN §4.4): the daemon's only way to run git and gh, worktrees per task,
//! integration of finished subtasks and the draft PR of a finished tree.

mod checkout_state;
pub mod cmd;
mod fast_forward;
mod hiccup;
pub mod integration;
pub mod land;
mod leftover;
mod moved;
pub mod outputs;
pub mod repo_guard;
pub mod send_back;
pub mod ship;
mod swap;
pub mod worktrees;

pub use cmd::{
    GhOptions, GitError, GitOptions, GitPin, git, git_ok, git_ok_untrimmed, run_gh, safe_args,
};
pub use worktrees::{
    CHINESE_DOCS_REPO, IntegrationMode, MergeProblem, NOT_CHINESE_REPO, RepoOf, RepoWrites,
    StillShips, SubtreeWorktrees, TaskPlace, Worktrees, branch_of, branch_target,
};
