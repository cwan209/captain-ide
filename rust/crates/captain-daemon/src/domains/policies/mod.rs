//! Policies on what agents say and do (TECH_DESIGN §12), outside the agent's own hooks.

pub mod reply_style;
pub mod service;
pub mod typed_input;

pub use service::ReplyStylePolicy;
pub use typed_input::TypedInputNotes;
