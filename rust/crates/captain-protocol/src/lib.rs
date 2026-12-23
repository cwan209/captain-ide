//! Captain wire protocol v1 (docs/PROTOCOL.md), shared by the Rust daemon, `capi` and the mux.
//!
//! The frozen TypeScript snapshot `packages/protocol/api/<version>.json` is the contract: this crate
//! embeds it, validates params and results against its JSON Schemas, and its tests fail if a
//! constant here drifts from it. Typed param/result structs are added by the crates that own each
//! method; they must round-trip through the snapshot's schema (see `api::Api::check_params`).

pub mod api;
pub mod ask_reason;
pub mod error;
pub mod frame;
pub mod id;
pub mod network_env;
pub mod reads;
pub mod terminal;
pub mod version;

pub use api::{Api, MethodSpec, Perm, Role};
pub use ask_reason::AskReason;
pub use error::{CaptainError, ErrorBody, ErrorCode};
pub use id::{Id, IdKind};
pub use version::{PROTOCOL_VERSION, is_compatible_protocol};
