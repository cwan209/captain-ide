//! What finished tasks taught (`lesson.*`), as a shelf of the library: the person keeps, rewords or
//! drops each one there. No card asks for it: a lesson can wait, work cannot.

pub mod model;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod view;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod waiting;
