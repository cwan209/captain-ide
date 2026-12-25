//! What could go better across the tasks of one repository. Counting is done here, by rules, and
//! costs nothing: [`gather`] turns the records into [`facts::Facts`]. What of it is worth a change
//! is for a model to judge. The order everywhere: the person's attention, then time, then tokens
//! (Luke 12/25: saving attention is why anyone would use this; saving tokens comes on top).

pub mod answer;
#[cfg(test)]
mod answer_tests;
pub mod facts;
mod families;
mod gather;
#[cfg(test)]
pub(in crate::domains) mod gather_tests;
pub mod judge;
mod pace;
mod shown;
pub mod steps;
mod turns;
