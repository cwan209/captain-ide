//! Agent adapters (TECH_DESIGN §8.1). Claude Code, the Codex CLI, and Gemini
//! through the Antigravity CLI, as a worker so far.
//! Adapters only translate; the daemon's supervisor owns processes.

pub mod claude_code;
pub mod codex;
pub mod gemini;
pub mod marks;
pub mod no_tests;
pub mod pick;
pub mod role_prompt;
pub mod text;
pub mod types;

pub use claude_code::ClaudeCode;
pub use codex::Codex;
pub use gemini::Gemini;
pub use types::*;
