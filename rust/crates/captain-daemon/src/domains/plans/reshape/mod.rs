//! Reshape checks, shadow mode (design: tree-optimizer.md, Luke 12/21). While a tree runs, a
//! finished subtask, a merge conflict, a second failed check or a worker far over its budget is a
//! reason to ask whether the rest of the tree should change: split, merge, drop, reorder. A
//! read-only plan checker answers, with the running tree and its numbers inline, and leaves its
//! suggestions as `reshape:*` comments on the nodes. Nothing changes the tree and nobody is told:
//! the trial measures whether the suggestions would have been worth acting on before a leader may.

pub mod brief;
pub mod signals;
pub mod triggers;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod triggers_tests;

pub use brief::ReshapeInput;

/// The label of a reshape suggestion's comment thread: `reshape:<kind>`.
pub const RESHAPE_LABEL: &str = "reshape";

/// How the task log names a check.
#[must_use]
pub fn what(reshape: bool) -> &'static str {
    if reshape {
        "reshape check"
    } else {
        "plan check"
    }
}
