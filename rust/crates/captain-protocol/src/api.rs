//! The method table and wire schemas, read from the frozen snapshot of this protocol version.

use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;

use jsonschema::Validator;
use serde::Deserialize;
use serde_json::Value;

use crate::error::{CaptainError, ErrorCode};
use crate::version::PROTOCOL_VERSION;

/// The snapshot `pnpm protocol:api` wrote for [`PROTOCOL_VERSION`]. Never edited by hand.
pub const SNAPSHOT_JSON: &str = include_str!("../../../../packages/protocol/api/1.18.0.json");

/// Who is calling (TECH_DESIGN §10.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    User,
    Captain,
    Leader,
    Worker,
    Verifier,
    External,
}

/// How far a role reaches for one method. A role missing from a method's table is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Perm {
    Any,
    Subtree,
    OwnTask,
    OwnRun,
    RoutedToMe,
    Token,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CliSpec {
    /// `None`: the command is the method name split on `.` (see [`Api::cli_path`]).
    pub path: Option<Vec<String>>,
    pub positional: Vec<String>,
    pub file_args: Vec<String>,
    pub aliases: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MethodSpec {
    pub mutates: bool,
    pub destructive: bool,
    pub perm: BTreeMap<Role, Perm>,
    pub cli: CliSpec,
    pub params: Value,
    pub result: Value,
}

#[derive(Debug, Clone, Deserialize)]
pub struct EventSpec {
    pub types: Vec<String>,
    #[serde(flatten)]
    pub rest: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Frames {
    pub client: Value,
    pub server: Value,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    version: String,
    methods: BTreeMap<String, MethodSpec>,
    events: EventSpec,
    frames: Frames,
    errors: BTreeMap<String, i32>,
    terminal_frames: BTreeMap<String, u8>,
    id_prefixes: BTreeMap<String, String>,
}

/// The parsed snapshot plus compiled validators. Get it with [`Api::get`].
#[derive(Debug)]
pub struct Api {
    snapshot: Snapshot,
    validators: HashMap<String, (Validator, Validator)>,
    client_frame: Validator,
    server_frame: Validator,
}

static API: OnceLock<Result<Api, String>> = OnceLock::new();

impl Api {
    /// The process-wide table. Fails only if the embedded snapshot is broken, which the tests of
    /// this crate rule out, so callers may treat an error as a bug (`internal`).
    pub fn get() -> Result<&'static Self, CaptainError> {
        API.get_or_init(Self::load)
            .as_ref()
            .map_err(|e| CaptainError::new(ErrorCode::Internal, e.clone()))
    }

    fn load() -> Result<Self, String> {
        let snapshot: Snapshot =
            serde_json::from_str(SNAPSHOT_JSON).map_err(|e| format!("protocol snapshot: {e}"))?;
        if snapshot.version != PROTOCOL_VERSION {
            return Err(format!(
                "snapshot is {} but PROTOCOL_VERSION is {PROTOCOL_VERSION}",
                snapshot.version
            ));
        }
        let compile = |what: &str, schema: &Value| {
            jsonschema::validator_for(schema).map_err(|e| format!("schema of {what}: {e}"))
        };
        let mut validators = HashMap::with_capacity(snapshot.methods.len());
        for (name, m) in &snapshot.methods {
            let params = compile(&format!("{name} params"), &m.params)?;
            let result = compile(&format!("{name} result"), &m.result)?;
            validators.insert(name.clone(), (params, result));
        }
        let client_frame = compile("client frame", &snapshot.frames.client)?;
        let server_frame = compile("server frame", &snapshot.frames.server)?;
        Ok(Self {
            snapshot,
            validators,
            client_frame,
            server_frame,
        })
    }

    #[must_use]
    pub fn version(&self) -> &str {
        &self.snapshot.version
    }

    pub fn methods(&self) -> impl Iterator<Item = (&str, &MethodSpec)> {
        self.snapshot.methods.iter().map(|(k, v)| (k.as_str(), v))
    }

    pub fn method(&self, name: &str) -> Result<&MethodSpec, CaptainError> {
        self.snapshot
            .methods
            .get(name)
            .ok_or_else(|| CaptainError::new(ErrorCode::NotFound, format!("unknown method {name}")))
    }

    /// The `capi` words that call `method`.
    pub fn cli_path(&self, method: &str) -> Result<Vec<String>, CaptainError> {
        let m = self.method(method)?;
        Ok(m.cli
            .path
            .clone()
            .unwrap_or_else(|| method.split('.').map(str::to_owned).collect()))
    }

    #[must_use]
    pub fn event_types(&self) -> &[String] {
        &self.snapshot.events.types
    }

    #[must_use]
    pub fn error_exit_codes(&self) -> &BTreeMap<String, i32> {
        &self.snapshot.errors
    }

    #[must_use]
    pub fn terminal_frame_codes(&self) -> &BTreeMap<String, u8> {
        &self.snapshot.terminal_frames
    }

    #[must_use]
    pub fn id_prefixes(&self) -> &BTreeMap<String, String> {
        &self.snapshot.id_prefixes
    }

    /// Check a call's params against the method's schema. `validation` lists the failing fields.
    pub fn check_params(&self, method: &str, params: &Value) -> Result<(), CaptainError> {
        let (v, _) = self.validator(method)?;
        check(v, params, &format!("{method} params"))
    }

    /// Check a result before it goes on the wire: a mismatch is the daemon's bug, so `internal`.
    pub fn check_result(&self, method: &str, result: &Value) -> Result<(), CaptainError> {
        let (_, v) = self.validator(method)?;
        check(v, result, &format!("{method} result")).map_err(|e| {
            CaptainError::new(ErrorCode::Internal, e.body.message)
                .with_data(e.body.data.unwrap_or_default())
        })
    }

    pub fn check_client_frame(&self, frame: &Value) -> Result<(), CaptainError> {
        check(&self.client_frame, frame, "client frame")
    }

    pub fn check_server_frame(&self, frame: &Value) -> Result<(), CaptainError> {
        check(&self.server_frame, frame, "server frame")
    }

    fn validator(&self, method: &str) -> Result<&(Validator, Validator), CaptainError> {
        self.validators.get(method).ok_or_else(|| {
            CaptainError::new(ErrorCode::NotFound, format!("unknown method {method}"))
        })
    }
}

fn check(v: &Validator, instance: &Value, what: &str) -> Result<(), CaptainError> {
    let errors: Vec<Value> = v
        .iter_errors(instance)
        .map(|e| serde_json::json!({ "path": e.instance_path().to_string(), "message": e.to_string() }))
        .collect();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(
            CaptainError::new(ErrorCode::Validation, format!("invalid {what}"))
                .with_data(Value::Array(errors)),
        )
    }
}
