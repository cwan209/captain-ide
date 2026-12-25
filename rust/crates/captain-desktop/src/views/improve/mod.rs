//! What could go better in the repository of a task (`task.improve`, 1.74.0): how often the person
//! was called back after they approved a plan, and at most three points, each drawn as the steps
//! now and the steps after the change. `model` is platform-free; `block` is the GPUI side.

#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod block;
pub mod model;
