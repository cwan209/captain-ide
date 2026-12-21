//! Diagrams drawn from Mermaid flowchart blocks (plan page; Captain chat can reuse it): `parse`
//! reads the text, `layout` places boxes and lines. Both are platform-free so Linux CI tests them.

mod finish;
pub mod layout;
pub mod parse;
