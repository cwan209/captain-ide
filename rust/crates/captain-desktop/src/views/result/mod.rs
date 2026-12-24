//! The task page's 结果 tab (Luke 12/22): what came out of the task, on one page a person can read
//! without the terminal: whether it holds, the agent's own answer, the files, each criterion and
//! what each subtask ended with. Time and cost stay on 报告, pull requests on the strip above.

pub mod dropped;
pub mod model;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod page;
