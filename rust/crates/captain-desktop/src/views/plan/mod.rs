//! Plan review (DESKTOP-PLAN §5 G2, line R): PLAN.md with inline comment threads, the approve bar,
//! and the task table. The spec is the TUI plan tab (`captain-cli` `panel/task/{plan,plandata,
//! planfetch,review,comments}.rs`); its logic is ported here because the desktop may not depend on
//! `captain-cli`.

pub mod actions;
pub mod anchor;
pub mod changed;
pub mod data;
pub mod edits;
pub mod facts;
pub mod fetch;
pub mod fold;
pub mod labels;
pub mod marks;
pub mod mockup;
pub mod model;
pub mod parts;
pub mod pieces;
pub mod plain;
pub mod round;
pub mod sections;
pub mod split;
pub mod table;

#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod answers;
#[cfg(all(test, any(target_os = "macos", captain_desktop_linux)))]
mod answers_tests;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod approve;
#[cfg(all(test, any(target_os = "macos", captain_desktop_linux)))]
mod approve_tests;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod bar;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod beside;
#[cfg(all(test, any(target_os = "macos", captain_desktop_linux)))]
mod beside_tests;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod comments;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod document;
#[cfg(all(test, any(target_os = "macos", captain_desktop_linux)))]
mod document_tests;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub use document::Document;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod flow;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod marked;
#[cfg(all(test, any(target_os = "macos", captain_desktop_linux)))]
mod marked_tests;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod merging;
#[cfg(all(test, any(target_os = "macos", captain_desktop_linux)))]
mod merging_tests;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod mockup_small;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod mockup_view;
#[cfg(all(test, any(target_os = "macos", captain_desktop_linux)))]
mod mockup_view_tests;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod opening;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod page;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub use page::PlanPage;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod breakdown;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod compare;
#[cfg(all(test, any(target_os = "macos", captain_desktop_linux)))]
mod compare_tests;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod compose;
#[cfg(all(test, any(target_os = "macos", captain_desktop_linux)))]
mod compose_tests;
#[cfg(all(test, any(target_os = "macos", captain_desktop_linux)))]
mod diagram_tests;
#[cfg(all(test, any(target_os = "macos", captain_desktop_linux)))]
mod links_tests;
#[cfg(all(test, any(target_os = "macos", captain_desktop_linux)))]
mod page_tests;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod parts_view;
#[cfg(all(test, any(target_os = "macos", captain_desktop_linux)))]
mod parts_view_tests;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod picks;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod read_plans;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod round_bar;
#[cfg(all(test, any(target_os = "macos", captain_desktop_linux)))]
mod round_bar_tests;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod side;
#[cfg(all(test, any(target_os = "macos", captain_desktop_linux)))]
mod side_tests;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod swaps;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod table_edit;
#[cfg(all(test, any(target_os = "macos", captain_desktop_linux)))]
mod table_group_tests;
#[cfg(all(test, any(target_os = "macos", captain_desktop_linux)))]
mod table_place_tests;
#[cfg(all(test, any(target_os = "macos", captain_desktop_linux)))]
mod table_tests;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod threads;
#[cfg(all(test, any(target_os = "macos", captain_desktop_linux)))]
mod threads_tests;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod toc;
#[cfg(all(test, any(target_os = "macos", captain_desktop_linux)))]
mod toc_tests;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod unread;
#[cfg(all(test, any(target_os = "macos", captain_desktop_linux)))]
mod unread_tests;
