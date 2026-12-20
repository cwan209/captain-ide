//! What a task and its subtasks produced (web `task-detail/Artifacts.tsx`, design §1 right column,
//! §5.6): PRs, plans and reports, wiki pages, evidence, grouped by type, each opening where it lives.

pub mod model;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod view;

#[cfg(test)]
mod tests;
