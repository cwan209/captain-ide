//! Captain.app (docs: /mnt/project-files/desktop/DESKTOP-PLAN.md §3). Platform-free logic (key
//! encoding, the cell model the painter reads, routes, the store's model, pages' data layers)
//! builds everywhere so Linux CI tests it; the GPUI views build on macOS, or on Linux with
//! `--cfg captain_desktop_linux`.

/// A label in both languages: `tr!("计划", "Plan")` (see `ui::lang`). Defined before the modules
/// so every file can use it without an import.
macro_rules! tr {
    ($zh:literal, $en:literal $(,)?) => {
        $crate::ui::lang::pick($zh, $en)
    };
}

/// `format!` in both languages: `trf!("{n} 个任务", "{n} tasks")`; extra arguments serve both.
macro_rules! trf {
    ($zh:literal, $en:literal $(, $($arg:tt)*)?) => {
        if $crate::ui::lang::is_en() {
            format!($en $(, $($arg)*)?)
        } else {
            format!($zh $(, $($arg)*)?)
        }
    };
}

pub mod app;
pub mod demo;
pub mod store;
pub mod term;
pub mod ui;
pub mod views;
