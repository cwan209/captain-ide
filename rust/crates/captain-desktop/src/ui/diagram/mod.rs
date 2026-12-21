//! Diagrams drawn from Mermaid flowchart blocks (plan page; Captain chat can reuse it): `parse`
//! reads the text, `layout` places one level of boxes and lines, `compound` nests groups. Both
//! are platform-free so Linux CI tests them.

mod compound;
mod finish;
pub mod layout;
pub use compound::layout;
pub mod parse;
