//! The task tree as a picture: the main task with a line to each of its subtasks, one with subtasks
//! of its own opens to them in place, a quieter arrow says who waits for whom, and a camera
//! follows. Data, layout, lines and camera are platform-free maths; `picture` draws them.

pub mod camera;
pub mod flow;
pub mod items;
pub mod lines;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod picture;
pub mod says;
pub mod shape;
