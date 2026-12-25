//! Agent adapters (TECH_DESIGN §8.1). Claude Code, and the Codex CLI as a worker or a verifier.
//! Adapters only translate; the daemon's supervisor owns processes.

pub mod claude_code;
pub mod codex;
pub mod marks;
pub mod no_tests;
pub mod pick;
pub mod role_prompt;
pub mod text;
pub mod types;

pub use claude_code::ClaudeCode;
pub use codex::Codex;
pub use types::*;
