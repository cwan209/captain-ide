//! Agent adapters (TECH_DESIGN §8.1), ported from packages/adapters. v1 has one: Claude Code.
//! Adapters only translate; the daemon's supervisor owns processes.

pub mod claude_code;
pub mod text;
pub mod types;

pub use claude_code::ClaudeCode;
pub use types::*;
