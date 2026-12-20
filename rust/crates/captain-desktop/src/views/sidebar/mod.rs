//! The left sidebar: Home, Needs you with its count, the main tasks with the current one unfolded,
//! and the entries at the bottom. Platform-free state here; the GPUI view draws it.

pub mod rows;
pub mod shape;
pub mod unseen;

#[cfg(test)]
mod tests;
