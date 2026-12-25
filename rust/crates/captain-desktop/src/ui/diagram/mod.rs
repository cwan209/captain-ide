//! Diagrams drawn from Mermaid blocks (plan page, Captain's chat). Flowcharts: `parse`
//! reads the text, `layout` places one level of boxes and lines, `compound` nests groups (all
//! platform-free, so Linux CI tests them); `view` draws them in a Markdown document. Sequence
//! diagrams have the same three parts: `sequence`, `sequence_layout`, `sequence_view`; so have
//! entity-relationship diagrams: `erd`, `erd_layout`, `erd_view`. `fit` shrinks any into a narrow
//! panel; `page` shows one on its own, to zoom and drag (`zoom` has the arithmetic).

mod compound;
pub mod erd;
pub mod erd_layout;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod erd_view;
mod finish;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod fit;
pub mod layout;
pub use compound::layout;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod page;
pub mod parse;
pub mod sequence;
pub mod sequence_layout;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod sequence_view;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod view;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub use view::{Drawing, OnOpen, Pick, clickable, with_diagrams, with_opening_diagrams};
pub mod zoom;
