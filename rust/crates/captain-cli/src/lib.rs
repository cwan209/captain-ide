//! `capi`: the Captain CLI. Commands are generated from the protocol method table; `hook`,
//! `daemon run` and `run attach` are hand-written (they work without, or below, the table).

pub mod app;
pub mod args;
pub mod commands;
pub mod ends_tree;
pub mod fields;
pub mod file_args;
pub mod help;
pub mod improve;
pub mod invalid;
pub mod lists;
pub mod local;
pub mod meant;
pub mod meta;
pub mod output;
pub mod report;
pub mod result;
pub mod steps;
pub mod text;
pub mod tree;
pub mod upkeep;
pub mod version;
pub mod wiki;
