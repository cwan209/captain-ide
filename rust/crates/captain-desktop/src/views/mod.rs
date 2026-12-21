//! The app's pages. Each line owns its directory (/mnt/project-files/desktop/g1-lines.md); a page's
//! data layer is platform-free so Linux CI tests it, its GPUI view builds where `app` does.

pub mod archive;
pub mod artifacts;
pub mod asks;
pub mod call;
pub mod captain;
pub mod code;
pub mod connectors;
pub mod home;
pub mod library;
pub mod newtask;
pub mod plan;
pub mod report;
pub mod settings;
pub mod sidebar;
pub mod status;
pub mod task;
pub mod tree;
pub mod trial;
pub mod wiki;

pub use call::{Call, failed};
