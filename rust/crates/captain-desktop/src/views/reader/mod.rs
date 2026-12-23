//! Reading a Markdown file in the app (Luke 12/22): headings, tables and diagrams instead of source
//! or another program. [`doc::Doc`] is the text, for any page that has some; [`page`] is the route
//! `Reader { path }`, one file on this Mac.
//!
//! An agent wrote the file, so it is only read: nothing in it runs, no picture is fetched from the
//! web, and a link does nothing until it is clicked.

#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod doc;
pub mod file;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod page;
pub mod text;
