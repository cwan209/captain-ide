//! The wiki pages (TUI `panel/wiki*`, web `features/wiki`, design §5.6): the list with search
//! (Chinese substrings too), a page read as markdown with its links both ways and a superseded
//! banner, and editing a page's body with a version check.

#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod draw;
pub mod edit;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod fresh;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod kept;
pub mod model;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod view;

#[cfg(test)]
mod edit_tests;
#[cfg(test)]
mod tests;
