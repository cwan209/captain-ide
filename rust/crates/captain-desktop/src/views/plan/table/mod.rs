//! The plan's task table (Luke 12/21, 12/24): one row per subtask saying what it does and what it
//! waits for; its done-when lines, brief, size, model and effort open on a click. All edited in place. The tree is the source of truth
//! (design 12/14): every edit is a `task.*` call on the draft tree and PLAN.md follows from it.
//! `rows`, `ops` and `shape` decide everything without GPUI, so they are tested on Linux; `view`,
//! `cells` and `menu` draw it.

pub mod links;
pub mod map;
pub mod map_layout;
pub mod merge;
pub mod ops;
pub mod rows;
pub mod says;
pub mod shape;

#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod cells;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod groups;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod head;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod menu;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod own_check;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod place;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod view;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub use menu::{RowDrag, WaitDrag};
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub use view::{TableEvent, TaskTable, Typed};
