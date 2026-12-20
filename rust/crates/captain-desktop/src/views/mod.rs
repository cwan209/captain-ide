//! The app's pages. Each line owns its directory (/mnt/project-files/desktop/g1-lines.md); a page's
//! data layer is platform-free so Linux CI tests it, its GPUI view builds where `app` does.
//! **Registration list**: one `pub mod x;` per page directory, alphabetical; register the page's
//! routes in `app/pages.rs`. Colours come from `ui::tone` only (a test checks this directory).

pub mod call;
pub mod code;
pub mod newtask;
pub mod plan;

pub use call::Call;
