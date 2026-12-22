//! 报告问题: press the title bar's button (or ⇧⌘R), the window's picture opens in a box to black
//! parts out and say one sentence ([`compose`]); the list ([`page`]) packs them into one PDF.
//! [`crate::problems`] keeps them on disk. Nothing is sent from here on its own; [`send`] shows the
//! words first.

pub mod compose;
pub mod page;
pub mod send;
pub mod shelf;
