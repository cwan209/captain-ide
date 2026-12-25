//! The app's pages. Each line owns its directory (/mnt/project-files/desktop/g1-lines.md); a page's
//! data layer is platform-free so Linux CI tests it, its GPUI view builds where `app` does.

pub mod archive;
pub mod artifacts;
pub mod asks;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod between;
pub mod call;
pub mod captain;
pub mod check;
pub mod code;
pub mod connectors;
pub mod home;
pub mod improve;
pub mod lessons;
pub mod library;
pub mod newtask;
pub mod plan;
pub mod problem;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod problems;
pub mod reader;
pub mod report;
pub mod result;
pub mod score;
pub mod settings;
pub mod sidebar;
pub mod standing;
pub mod status;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod status_mark;
pub mod task;
pub mod tree;
pub mod trial;
pub mod web;
pub mod wiki;

pub use call::{Call, failed};
