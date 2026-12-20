//! The app's pages. Each line owns its directory (/mnt/project-files/desktop/g1-lines.md); a page's
//! data layer is platform-free so Linux CI tests it, its GPUI view builds where `app` does.


pub use call::Call;

pub mod call;
pub mod code;
pub mod newtask;
pub mod sidebar;
