//! The method table and wire schemas, read from the frozen snapshot of this protocol version.

use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;

use jsonschema::Validator;
use serde::Deserialize;
use serde_json::Value;

use crate::error::{CaptainError, ErrorCode};
use crate::version::PROTOCOL_VERSION;

/// The snapshot `pnpm protocol:api` wrote for [`PROTOCOL_VERSION`]. Never edited by hand.
pub const SNAPSHOT_JSON: &str = include_str!("../../../../packages/protocol/api/1.93.0.json");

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

type Compiled<T> = OnceLock<Result<T, String>>;

/// The parsed snapshot. Get it with [`Api::get`]. Each schema is compiled the first time it is
/// used: compiling all ~190 up front cost every `capi` call (hooks run on each tool call) 30 ms
/// in release and ~200 ms in debug builds; one call needs two or three.
#[derive(Debug)]
pub struct Api {
    snapshot: Snapshot,
    validators: HashMap<String, Compiled<(Validator, Validator)>>,
    /// The results as a client reads them (see [`Api::check_answer`]).
    answers: HashMap<String, Compiled<Validator>>,
    client_frame: Compiled<Validator>,
    server_frame: Compiled<Validator>,
}

fn compile(what: &str, schema: &Value) -> Result<Validator, String> {
    jsonschema::validator_for(schema).map_err(|e| format!("schema of {what}: {e}"))
}

/// `schema` without its bans on fields it does not name.
fn open(schema: &Value) -> Value {
    match schema {
        Value::Object(o) => o
            .iter()
            .filter(|(k, v)| *k != "additionalProperties" || **v != Value::Bool(false))
            .map(|(k, v)| (k.clone(), open(v)))
            .collect::<serde_json::Map<_, _>>()
            .into(),
        Value::Array(a) => a.iter().map(open).collect(),
        other => other.clone(),
    }
}

fn compiled<T>(
    cell: &Compiled<T>,
    f: impl FnOnce() -> Result<T, String>,
) -> Result<&T, CaptainError> {
    cell.get_or_init(f)
        .as_ref()
        .map_err(|e| CaptainError::new(ErrorCode::Internal, e.clone()))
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
        let names = || snapshot.methods.keys().cloned();
        let validators = names().map(|name| (name, OnceLock::new())).collect();
        let answers = names().map(|name| (name, OnceLock::new())).collect();
        Ok(Self {
            snapshot,
            validators,
            answers,
            client_frame: OnceLock::new(),
            server_frame: OnceLock::new(),
        })
    }

    /// Compile every schema now. Tests call it so a broken snapshot fails there, not at run time.
    pub fn compile_all(&self) -> Result<(), CaptainError> {
        for name in self.snapshot.methods.keys() {
            self.validator(name)?;
        }
        self.client_frame()?;
        self.server_frame()?;
        Ok(())
    }

    fn client_frame(&self) -> Result<&Validator, CaptainError> {
        compiled(&self.client_frame, || {
            compile("client frame", &self.snapshot.frames.client)
        })
    }

    fn server_frame(&self) -> Result<&Validator, CaptainError> {
        compiled(&self.server_frame, || {
            compile("server frame", &open(&self.snapshot.frames.server))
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

    /// Check a result a client got. The daemon may be newer than the client: an app that was open
    /// while Captain was updated. A minor version only adds, so a field unknown here is let through;
    /// refusing it, one new field of one task left the whole window "not connected".
    pub fn check_answer(&self, method: &str, result: &Value) -> Result<(), CaptainError> {
        let spec = self.method(method)?;
        let cell = self.answers.get(method).ok_or_else(|| {
            CaptainError::new(ErrorCode::NotFound, format!("unknown method {method}"))
        })?;
        let what = format!("{method} result");
        let v = compiled(cell, || compile(&what, &open(&spec.result)))?;
        check(v, result, &what).map_err(|e| {
            CaptainError::new(ErrorCode::Internal, e.body.message)
                .with_data(e.body.data.unwrap_or_default())
        })
    }

    pub fn check_client_frame(&self, frame: &Value) -> Result<(), CaptainError> {
        check(self.client_frame()?, frame, "client frame")
    }

    /// Read by clients, so open to fields a newer daemon adds, as [`Api::check_answer`] is.
    pub fn check_server_frame(&self, frame: &Value) -> Result<(), CaptainError> {
        check(self.server_frame()?, frame, "server frame")
    }

    fn validator(&self, method: &str) -> Result<&(Validator, Validator), CaptainError> {
        let (cell, spec) = self
            .validators
            .get(method)
            .zip(self.snapshot.methods.get(method))
            .ok_or_else(|| {
                CaptainError::new(ErrorCode::NotFound, format!("unknown method {method}"))
            })?;
        compiled(cell, || {
            Ok((
                compile(&format!("{method} params"), &spec.params)?,
                compile(&format!("{method} result"), &spec.result)?,
            ))
        })
    }
}

fn check(v: &Validator, instance: &Value, what: &str) -> Result<(), CaptainError> {
    let errors: Vec<Value> = v
        .iter_errors(instance)
        .map(|e| serde_json::json!({ "path": e.instance_path().to_string(), "message": issue_message(&e) }))
        .collect();
    let Some(first) = errors.first() else {
        return Ok(());
    };
    // The app shows only the message: "invalid connector.add params" told nobody what to change.
    let text = |k: &str| first.get(k).and_then(Value::as_str).unwrap_or_default();
    let path = text("path").trim_start_matches('/').replace('/', ".");
    let at = if path.is_empty() {
        String::new()
    } else {
        format!("{path}: ")
    };
    let said = format!("invalid {what}: {at}{}", text("message"));
    Err(CaptainError::new(ErrorCode::Validation, said).with_data(Value::Array(errors)))
}

/// What a person reads for one failing field. jsonschema's own text prints the raw regex and cuts
/// enum lists to two ("or 2 other candidates"), which told nobody what to type (#258).
fn issue_message(e: &jsonschema::ValidationError<'_>) -> String {
    use jsonschema::error::ValidationErrorKind as K;
    match e.kind() {
        K::Pattern { pattern } => {
            let rule = pattern_rule(pattern).map_or_else(
                || format!("does not match {pattern}"),
                |r| format!("must be {r}"),
            );
            format!("{} {rule}", e.instance())
        }
        K::Enum { options } => {
            let all: Vec<String> = options
                .as_array()
                .map(|o| o.iter().map(display_option).collect())
                .unwrap_or_default();
            format!("{} is not one of: {}", e.instance(), all.join(", "))
        }
        _ => {
            let all = e.to_string();
            // It quotes the whole value: a plan with one decision too many came back in full, 47 KB
            // of it (Mac mini 12/23).
            if all.chars().count() > MESSAGE_CHARS {
                e.masked().to_string()
            } else {
                all
            }
        }
    }
}

const MESSAGE_CHARS: usize = 300;

fn display_option(v: &Value) -> String {
    v.as_str().map_or_else(|| v.to_string(), str::to_owned)
}

/// The snapshot's patterns in words. Unknown ones fall back to the regex itself.
#[must_use]
pub fn pattern_rule(pattern: &str) -> Option<&'static str> {
    Some(match pattern {
        r"^https:\/\/[^\s/?#]+[^\s]*$" => "an https:// address (plain http is not accepted)",
        r"^([a-z0-9]([a-z0-9-]*[a-z0-9])?\.)+[a-z]([a-z0-9-]*[a-z0-9])$" => {
            "a host in lower case, without https:// or a path, such as www.example.com"
        }
        "^[a-z][a-z0-9-]{0,31}$" => {
            "a lowercase letter, then lowercase letters, digits or -, at most 32 characters"
        }
        "^[a-z][a-z0-9-]{1,39}$" => {
            "a lowercase letter, then lowercase letters, digits or -, 2 to 40 characters"
        }
        "^[a-z]{1,2}_[0-9a-f]{4,32}$" => "an id such as t_1a2b (prefix, _, 4 to 32 hex digits)",
        "^t_[0-9a-f]{32}$" => "a full task id (t_ and 32 hex digits)",
        "^r_[0-9a-f]{32}$" => "a full run id (r_ and 32 hex digits)",
        "^leader:r_[0-9a-f]{32}$" => "leader:<full run id>",
        "^run:r_[0-9a-f]{32}$" => "run:<full run id>",
        "^token:tk_[0-9a-f]{32}$" => "token:<full token id>",
        "^source:s_[0-9a-f]{32}$" => "source:<full source id>",
        "^[A-Za-z0-9_-]{1,64}$" => "letters, digits, _ or -, at most 64 characters",
        "^[A-Za-z0-9._-]{1,200}$" => "letters, digits, ., _ or -, at most 200 characters",
        "^[A-Za-z0-9._-]+(:[A-Za-z0-9._-]+)?(,[A-Za-z0-9._-]+(:[A-Za-z0-9._-]+)?)*$" => {
            "model or model:effort, comma-separated (opus:high,sonnet)"
        }
        "^#[A-Za-z][A-Za-z0-9_-]{0,59}$" => {
            "a page of the mockup such as #home (#, a letter, then letters, digits, _ or -)"
        }
        "^[0-9a-f]{64}$" => "a full SHA-256 (64 hex digits)",
        "^b_[0-9a-f]{4,8}$" => "a browser tab id such as b_1a2b3c4d (b_ and 4 to 8 hex digits)",
        r"^\d{3,4}x\d{3,4}$" => "a width and height such as 390x844",
        r"^e\d{1,6}$" => "an element ref from the snapshot, such as e12",
        r"^[a-z0-9.-]+(:\d{1,5})?$" => "a host name, optionally with :port (example.com:8443)",
        "^[A-Za-z0-9_-][A-Za-z0-9._-]*$" => "letters, digits, ., _ or -, not starting with .",
        "^[A-Za-z0-9:._/-]{1,100}$" => "letters, digits, :, ., _, / or -, at most 100 characters",
        p if p.starts_with("^(?:(?:\\d\\d[2468][048]") => "a UTC time such as 2026-12-19T07:00:00Z",
        _ => return None,
    })
}

/// Whether the daemon can preview `method` with `dryRun`. Only the core writes can (TS
/// `CORE_WRITES`); the CLI reads this so its help and hints stop offering a preview that the
/// daemon refuses (#257).
#[must_use]
pub fn has_dry_run(method: &str) -> bool {
    // These act outside the core: on GitHub, or by running checks.
    if matches!(
        method,
        "task.handOn" | "task.openPr" | "task.mergePr" | "task.readyPr" | "task.verify"
    ) {
        return false;
    }
    // trial.start's dry run is its cost estimate (§21.3). plan.approve and plan.pick are core
    // writes whose daemon side only checks the repository; reviews, the scheduler and runs react
    // to published events, which a dry run never publishes (§10.3).
    matches!(method, "trial.start" | "plan.approve" | "plan.pick")
        || ["task.", "ask.", "source.", "watch."]
            .iter()
            .any(|p| method.starts_with(p))
}

/// Whether a repeat of `method` with the same `idempotencyKey` answers with the first result. The
/// core keeps the keys, so only its writes can. The rest act outside it (agents, git, files,
/// connectors) and did the thing twice, with a key that promised otherwise.
#[must_use]
pub fn takes_idempotency_key(method: &str) -> bool {
    if matches!(
        method,
        "task.handOn"
            | "task.openPr"
            | "task.mergePr"
            | "task.readyPr"
            | "task.verify"
            | "plan.check"
            | "plan.checked"
            | "plan.finding"
            | "source.poll"
    ) {
        return false;
    }
    matches!(method, "trial.pick" | "trial.stop")
        || [
            "task.",
            "ask.",
            "plan.",
            "comment.",
            "wiki.",
            "artifact.",
            "lesson.",
            "source.",
            "watch.",
        ]
        .iter()
        .any(|p| method.starts_with(p))
}
