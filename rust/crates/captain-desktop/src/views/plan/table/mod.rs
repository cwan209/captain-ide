//! The plan's task table (Luke 12/21): one row per subtask with its size, model and effort,
//! what it waits for and its done-when lines, edited in place. The tree is the source of truth
//! (design 12/14): every edit is a `task.*` call on the draft tree and PLAN.md follows from it.
//! `rows`, `ops` and `shape` decide everything without GPUI, so they are tested on Linux.

pub mod ops;
pub mod rows;
pub mod shape;
