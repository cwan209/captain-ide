//! Diagrams drawn from Mermaid flowchart blocks (plan page; Captain chat can reuse it): `parse`
//! reads the text, `layout` places one level of boxes and lines, `compound` nests groups (all
//! platform-free, so Linux CI tests them); `view` draws them in a Markdown document.

mod compound;
mod finish;
pub mod layout;
pub use compound::layout;
pub mod parse;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod view;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub use view::with_diagrams;
