//! 报告问题: problems the person noted while using the app, each a picture of the window and one
//! sentence. They stay under the Captain home; a PDF of them is made only when asked for. The
//! pictures show the person's work, so nothing here sends one anywhere; [`send`] posts the sentences
//! alone, and only when the person presses send.

pub mod airdrop;
pub mod black_out;
pub mod facts;
pub mod pdf;
pub mod send;
pub mod store;
