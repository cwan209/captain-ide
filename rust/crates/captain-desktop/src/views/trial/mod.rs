//! The task page's 试验 tab (line E, TECH_DESIGN §21): a leaf's model trials side by side,
//! Eval launches with their estimate, diffs between variants, pick, stats. The data side
//! (here) is platform-free; the GPUI view joins it once the app frame's page contract is in.

pub mod diff;
pub mod labels;
pub mod launch;
pub mod model;
mod reply;
pub mod req;
pub mod state;

#[cfg(test)]
mod launch_tests;
#[cfg(test)]
mod req_tests;
#[cfg(test)]
mod state_tests;
#[cfg(test)]
mod tests;
