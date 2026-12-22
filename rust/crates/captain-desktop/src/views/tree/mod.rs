//! The box-and-line task tree (TUI `v`, PR #409), as a page and as a compact piece the task page
//! and home embed. Data, layout maths and navigation are platform-free; the GPUI view joins later.

pub mod camera;
pub mod layout;
pub mod lines;
pub mod model;

pub mod flow;

pub mod nav;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod page;
pub mod shape;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod picture;
pub mod shape;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod view;
pub mod viewport;

pub mod items;
