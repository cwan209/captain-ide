//! What tasks made (design §5.6): PRs, plans and reports, evidence, as a shelf of the library, each
//! with its text here when it has one and opening where it lives.

#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod find;
pub mod model;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod preview;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod view;

#[cfg(test)]
mod tests;
