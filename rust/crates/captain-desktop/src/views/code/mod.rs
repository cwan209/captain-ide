//! The task page's code tab (TUI `panel/task/code.rs`, web `features/code`): the selected node's
//! changed files, a side-by-side diff, and a read-only file browser for a tree without a repository
//! or for reading around a change.

pub mod changed;
pub mod editor_line;
pub mod flipped;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod grammars;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod half;
pub mod inner;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod inner_draw;
pub mod jump;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod list_edge;
pub mod list_size;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod live;
pub mod model;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod note;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod notes;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod notes_view;
pub mod patches;
pub mod place;
pub mod repo;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod repo_view;
pub mod review;
pub mod state;
pub mod test_files;
pub mod tree;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod view;

#[cfg(all(test, any(target_os = "macos", captain_desktop_linux)))]
mod highlight_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tree_tests;
