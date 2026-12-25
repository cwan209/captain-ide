//! The task page's 结果 tab (Luke 12/22): what came out of the task, on one page a person can read
//! without the terminal: whether it holds, the start of the agent's own answer, the files and what
//! each subtask ended with. The rest of the answer and the criteria that hold are folded (Luke
//! 12/25). Time and cost stay on 报告, pull requests on the strip above.

pub mod dropped;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod made;
pub mod model;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod page;
pub mod shots;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod shots_view;
pub mod sites;
pub mod sql;
pub mod tables;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod tables_view;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod web;
pub mod words;
