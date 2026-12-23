//! The task tree as a picture: work runs from left to right into the main task, a subtask with its
//! own subtasks opens in place into a frame, and a camera follows. Data, layout, lines and camera
//! are platform-free maths; `picture` draws them.

pub mod camera;
pub mod flow;
pub mod items;
pub mod lines;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod picture;
pub mod shape;
