//! The task page's code tab (TUI `panel/task/code.rs`, web `features/code`): the selected node's
//! changed files, a side-by-side diff, and a read-only file browser for a tree without a repository
//! or for reading around a change.

pub mod model;

#[cfg(test)]
mod tests;
