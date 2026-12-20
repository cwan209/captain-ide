//! The task page's code tab (TUI `panel/task/code.rs`, web `features/code`): the selected node's
//! changed files, a side-by-side diff, and a read-only file browser for a tree without a repository
//! or for reading around a change.

pub mod model;
pub mod state;
pub mod tree;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod view;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tree_tests;
