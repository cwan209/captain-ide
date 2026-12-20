//! The app's pages. Each line owns its directory (/mnt/project-files/desktop/g1-lines.md); a page's
//! data layer is platform-free so Linux CI tests it, its GPUI view builds where `app` does.
//!
//! Every line's module is declared here already (empty until the line fills it), so no line edits
//! this file: it was a merge hot spot. A new page module goes inside a line's own directory.
//! Register a page's routes in `app/pages.rs`. Colours come from `ui::tone` only (a test checks).

pub mod archive; // D
pub mod artifacts; // C
pub mod asks; // H
pub mod call; // N: shared call helper
pub mod captain; // H
pub mod code; // C
pub mod connectors; // N
pub mod home; // H
pub mod newtask; // N
pub mod plan; // R
pub mod report; // E
pub mod settings; // N
pub mod sidebar; // H
pub mod status; // D: shared task status
pub mod task; // P
pub mod tree; // D
pub mod trial; // E
pub mod wiki; // C

pub use call::{Call, failed};
