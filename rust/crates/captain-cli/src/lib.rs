//! `capi`: the Captain CLI. Commands are generated from the protocol method table; `hook`,
//! `daemon run` and `run attach` are hand-written (they work without, or below, the table).

pub mod app;
pub mod args;
pub mod commands;
pub mod fields;
pub mod file_args;
pub mod help;
pub mod local;
pub mod meta;
pub mod output;
pub mod panel;
pub mod report;
pub mod text;
pub mod upkeep;
pub mod version;
pub mod wiki;
