//! What finished tasks taught (`lesson.*`), as a shelf of the library, where the person rewords or
//! drops them, and those a task got on its page. No card asks for it: a lesson can wait, work cannot.

#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod given;
pub mod model;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod view;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod waiting;
