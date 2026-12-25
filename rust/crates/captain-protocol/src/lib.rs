//! Captain wire protocol v1 (docs/PROTOCOL.md), shared by the Rust daemon, `capi` and the mux.
//!
//! The frozen TypeScript snapshot `packages/protocol/api/<version>.json` is the contract: this crate
//! embeds it, validates params and results against its JSON Schemas, and its tests fail if a
//! constant here drifts from it. Typed param/result structs are added by the crates that own each
//! method; they must round-trip through the snapshot's schema (see `api::Api::check_params`).

pub mod agent_log;
pub mod api;
pub mod ask_reason;
pub mod brief;
pub mod error;
pub mod frame;
pub mod gemini_call;
pub mod go_on;
pub mod id;
pub mod network_env;
pub mod product;
pub mod reads;
pub mod terminal;
pub mod version;

pub use api::{Api, MethodSpec, Perm, Role};
pub use ask_reason::AskReason;
pub use brief::for_the_person;
pub use error::{CaptainError, ErrorBody, ErrorCode};
pub use go_on::only_go_on;
pub use id::{Id, IdKind};
pub use product::renamed;
pub use version::{PROTOCOL_VERSION, is_compatible_protocol};

/// Added by `capi hook` to a hook's payload: the Claude process that ran the hook. Not Claude's own
/// field, and only between `capi` and the daemon.
pub const HOOK_CLAUDE_PID: &str = "captain_claude_pid";
