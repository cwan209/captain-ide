//! Plan review (DESKTOP-PLAN §5 G2, line R): PLAN.md with inline comment threads, the approve bar,
//! and the plan tree. The spec is the TUI plan tab (`captain-cli` `panel/task/{plan,plandata,
//! planfetch,review,comments}.rs`); its logic is ported here because the desktop may not depend on
//! `captain-cli`.

pub mod actions;
pub mod anchor;
pub mod data;
pub mod fetch;
pub mod model;
