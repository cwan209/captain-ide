//! The task page (line P): tree list, terminal, links, and the task menu every page shares.
//! The data modules are platform-free; the GPUI views build where `app` does.

pub mod detail;
pub mod menu;
pub mod rows;

#[cfg(test)]
pub(crate) mod fixtures;
