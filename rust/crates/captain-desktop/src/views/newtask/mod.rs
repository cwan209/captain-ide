//! New task (⌘N): the TUI's `^b c` form (`captain-cli/src/panel/newtask.rs`) as one page instead
//! of a step-by-step prompt. Same rules: 先做计划 (the default) makes a draft that waits for its plan
//! to be approved; 直接跑 makes the same draft and approves it at once, so it needs a brief and
//! acceptance criteria now. A workspace that is not itself a repository asks which repository,
//! offers `+name` for a new one (`repo.create`, a GitHub remote goes through Needs you), or none.

pub mod flow;
pub mod form;

pub use flow::{Flow, Step};
pub use form::{Field, Form, Mode, NewTask, RepoChoice, Repos};

#[cfg(test)]
mod tests;

#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod page;
