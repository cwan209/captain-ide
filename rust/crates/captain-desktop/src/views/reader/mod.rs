//! Reading a Markdown file in the app (Luke 12/22): headings, tables and diagrams instead of source
//! or another program. This is what happens to a file before it is drawn.
//!
//! An agent wrote the file, so it is only read: nothing in it runs, no picture is fetched from the
//! web, and a link does nothing until it is clicked.

pub mod file;
pub mod text;
