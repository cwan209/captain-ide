//! decode → method lookup → phase gate → params → permission → handler → result check (§4.6).
//! Everything a handler returns is checked against the method's result schema, so a bug can't leak
//! fields (a run token, a pid) the protocol does not declare.

use std::sync::Arc;

use captain_protocol::{Api, CaptainError, ErrorBody, ErrorCode, Role};
use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;

use crate::caller::Caller;
use crate::config::DaemonConfig;
use crate::domain::{Call, CallOptions, Registry};
use crate::permissions::authorize;
use crate::runtime::{Phase, Runtime};

/// While starting, hooks must still land (spool order) and clients may ask how far along we are.
const SERVED_WHILE_STARTING: [&str; 2] = ["system.status", "run.signal"];

/// Only core commands can preview a write; run.* methods act on processes.
/// What a trial variant's run may still change: its own signals, a question, its verdict.
const TRIAL_RUN_WRITES: [&str; 3] = ["run.signal", "ask.create", "verdict.record"];

/// A trial variant works only in its own worktree (§21.2): setting its task's state, logging to
/// it or starting runs would act on the real task, which the variants only compete for.
fn refuse_trial_writes(caller: &Caller, method: &str, mutates: bool) -> Result<(), CaptainError> {
    let Some(trial) = caller.run.as_ref().and_then(|r| r.trial_id.as_deref()) else {
        return Ok(());
    };
    if !mutates || TRIAL_RUN_WRITES.contains(&method) {
        return Ok(());
    }
    Err(CaptainError::new(
        ErrorCode::Forbidden,
        format!("{method}: this run is a variant of trial {trial} and may not change its task"),
    )
    .with_hint("do the work in this directory, commit it, and end your turn"))
}

/// What a session answering about a finished task may still call: its own signals, and the answer
/// to a question the person asked in a comment thread.
const FOLLOW_UP_WRITES: [&str; 3] = ["run.signal", "run.heartbeat", "comment.reply"];

/// A follow-up only answers (`runs/service/follow_up.rs`): the task stays as the person left it.
fn refuse_follow_up_writes(
    rt: &Runtime,
    caller: &Caller,
    method: &str,
    mutates: bool,
) -> Result<(), CaptainError> {
    let answering = |id: &str| rt.run_control().is_follow_up(id);
    if !mutates
        || FOLLOW_UP_WRITES.contains(&method)
        || !caller.run.as_ref().is_some_and(|r| answering(&r.id))
    {
        return Ok(());
    }
    Err(CaptainError::new(
        ErrorCode::Forbidden,
        format!("{method}: this session only answers questions about a finished task"),
    )
    .with_hint("answer in the terminal; the person reopens the task if they want it changed"))
}

#[derive(Debug, Clone)]
pub struct Dispatcher {
    rt: Arc<Runtime>,
    registry: Arc<Registry>,
}

impl Dispatcher {
    #[must_use]
    pub fn new(rt: Arc<Runtime>, registry: Arc<Registry>) -> Self {
        Self { rt, registry }
    }

    #[must_use]
    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    pub async fn dispatch(
        &self,
        caller: &Caller,
        method: &str,
        params: Value,
        opts: CallOptions,
        cancel: CancellationToken,
    ) -> Result<Value, ErrorBody> {
        match self.run(caller, method, params, opts, cancel).await {
            Ok(v) => Ok(v),
            Err(e) => {
                if e.code() == ErrorCode::Internal {
                    tracing::error!(method, error = %e, "handler failed");
                }
                Err(*e.body)
            }
        }
    }

    async fn run(
        &self,
        caller: &Caller,
        method: &str,
        params: Value,
        opts: CallOptions,
        cancel: CancellationToken,
    ) -> Result<Value, CaptainError> {
        let api = Api::get()?;
        let spec = api.method(method).ok();
        let entry = self.registry.get(method);
        let test_only = entry.is_some_and(|e| e.test_only) && self.rt.config.test;
        if spec.is_none() && !test_only {
            return Err(
                CaptainError::new(ErrorCode::Usage, format!("unknown method {method}"))
                    .with_hint("capi schema lists the methods"),
            );
        }
        let phase = self.rt.phase();
        if phase == Phase::Starting && !SERVED_WHILE_STARTING.contains(&method) {
            return Err(
                CaptainError::new(ErrorCode::DaemonUnavailable, "daemon is starting")
                    .with_hint("retry in a few seconds"),
            );
        }
        if phase == Phase::SafeMode && method == "run.start" {
            return Err(safe_mode(&self.rt.config));
        }
        let mut params = if params.is_null() {
            Value::Object(Map::new())
        } else {
            params
        };
        if let Some(spec) = spec {
            // As zod did in TS: what the method does not declare is dropped, so the permission
            // check and the handler read the same call.
            strip_unknown(&spec.params, &spec.params, &mut params);
            drop_nul(&mut params);
            api.check_params(method, &params)?;
            authorize(caller, method, spec, &params, self.rt.scope().as_ref())?;
            refuse_trial_writes(caller, method, spec.mutates)?;
            refuse_follow_up_writes(&self.rt, caller, method, spec.mutates)?;
            if opts.dry_run && spec.mutates && !captain_protocol::api::has_dry_run(method) {
                return Err(CaptainError::new(
                    ErrorCode::Validation,
                    format!("{method} has no dry run"),
                ));
            }
            if opts.idempotency_key.is_some()
                && spec.mutates
                && !captain_protocol::api::takes_idempotency_key(method)
            {
                return Err(CaptainError::new(
                    ErrorCode::Validation,
                    format!("{method} takes no idempotency key: a repeat does it again"),
                ));
            }
            if spec.destructive && !opts.confirmed && !opts.dry_run && caller.kind == Role::User {
                return Err(CaptainError::new(
                    ErrorCode::ConfirmRequired,
                    format!("{method} needs confirmation"),
                )
                .with_hint("pass --yes"));
            }
        } else if caller.kind != Role::User {
            return Err(CaptainError::new(
                ErrorCode::Forbidden,
                format!("{method} is for the user only"),
            ));
        }
        let Some(entry) = entry else {
            // The protocol is frozen, so the browser version's methods are still in it.
            if method.starts_with("web.") {
                return Err(CaptainError::new(
                    ErrorCode::NotFound,
                    "the browser version was removed",
                )
                .with_hint("use the desktop app, or `capi`"));
            }
            return Err(CaptainError::new(
                ErrorCode::Internal,
                format!("{method} is not implemented yet"),
            ));
        };
        let call = Call {
            caller: caller.clone(),
            opts,
            cancel,
            rt: Arc::clone(&self.rt),
        };
        let mut result = (entry.handler)(params, call).await?;
        if let Some(spec) = spec {
            // zod strips keys a result schema does not list; clients never saw them in TS.
            strip_unknown(&spec.result, &spec.result, &mut result);
        }
        if spec.is_some()
            && let Err(e) = api.check_result(method, &result)
        {
            tracing::error!(method, issues = ?e.body.data, "handler result does not match its schema");
            return Err(CaptainError::new(
                ErrorCode::Internal,
                format!("{method} produced an invalid result"),
            ));
        }
        Ok(result)
    }
}

/// Takes NUL characters out of a call's words. One pasted into a brief or a message is invisible,
/// yet no program takes it as an argument: the task's agent, or Captain, could never start again.
fn drop_nul(value: &mut Value) {
    match value {
        Value::String(s) if s.contains('\0') => s.retain(|c| c != '\0'),
        Value::Array(items) => items.iter_mut().for_each(drop_nul),
        Value::Object(map) => map.values_mut().for_each(drop_nul),
        _ => {}
    }
}

/// Drop object keys the schema does not list, as zod's default `strip` does when TS parses a call's
/// params or a handler's result. Follows `properties`, `additionalProperties` schemas, `items`, local `$ref`s
/// and, for unions, the first branch the value fits (type, required keys, `const` discriminators).
pub(crate) fn strip_unknown(root: &Value, schema: &Value, value: &mut Value) {
    let schema = resolve(root, schema);
    if let Some(branches) = schema
        .get("anyOf")
        .or_else(|| schema.get("oneOf"))
        .and_then(Value::as_array)
    {
        if let Some(b) = branches.iter().find(|b| fits(root, b, value)) {
            strip_unknown(root, b, value);
        }
        return;
    }
    match value {
        Value::Object(map) => {
            let props = schema.get("properties").and_then(Value::as_object);
            let extra = schema.get("additionalProperties");
            let keep_extra = matches!(extra, Some(Value::Bool(true)))
                || matches!(extra, Some(Value::Object(_)))
                || (extra.is_none() && props.is_none());
            if let Some(props) = props
                && !keep_extra
            {
                map.retain(|k, _| props.contains_key(k));
            }
            for (k, v) in map.iter_mut() {
                if let Some(s) = props.and_then(|p| p.get(k)) {
                    strip_unknown(root, s, v);
                } else if let Some(s @ Value::Object(_)) = extra {
                    strip_unknown(root, s, v);
                }
            }
        }
        Value::Array(items) => {
            if let Some(s) = schema.get("items") {
                for v in items {
                    strip_unknown(root, s, v);
                }
            }
        }
        _ => {}
    }
}

fn resolve<'a>(root: &'a Value, schema: &'a Value) -> &'a Value {
    let mut s = schema;
    for _ in 0..16 {
        let Some(r) = s.get("$ref").and_then(Value::as_str) else {
            return s;
        };
        let Some(target) = r.strip_prefix('#').and_then(|p| root.pointer(p)) else {
            return s;
        };
        s = target;
    }
    s
}

/// Could `value` be this branch? Loose on purpose: picks the branch to strip by, the schema
/// check afterwards is the real test.
fn fits(root: &Value, schema: &Value, value: &Value) -> bool {
    let schema = resolve(root, schema);
    if let Some(c) = schema.get("const") {
        return c == value;
    }
    if let Some(e) = schema.get("enum").and_then(Value::as_array) {
        return e.contains(value);
    }
    if let Some(branches) = schema
        .get("anyOf")
        .or_else(|| schema.get("oneOf"))
        .and_then(Value::as_array)
    {
        return branches.iter().any(|b| fits(root, b, value));
    }
    let type_ok = match schema.get("type").and_then(Value::as_str) {
        None => true,
        Some("object") => value.is_object(),
        Some("array") => value.is_array(),
        Some("string") => value.is_string(),
        Some("number") => value.is_number(),
        Some("integer") => value.is_i64() || value.is_u64(),
        Some("boolean") => value.is_boolean(),
        Some("null") => value.is_null(),
        Some(_) => false,
    };
    if !type_ok {
        return false;
    }
    let Value::Object(map) = value else {
        return true;
    };
    let required_ok = schema
        .get("required")
        .and_then(Value::as_array)
        .is_none_or(|r| {
            r.iter()
                .filter_map(Value::as_str)
                .all(|k| map.contains_key(k))
        });
    let consts_ok = schema
        .get("properties")
        .and_then(Value::as_object)
        .is_none_or(|props| {
            props.iter().all(|(k, p)| {
                let p = resolve(root, p);
                match (p.get("const"), map.get(k)) {
                    (Some(c), Some(v)) => c == v,
                    (Some(_), None) => false,
                    _ => true,
                }
            })
        });
    required_ok && consts_ok
}

/// Why no run starts now, and where this daemon's own log is (`CAPTAIN_HOME` may be anywhere).
#[must_use]
pub fn safe_mode(config: &DaemonConfig) -> CaptainError {
    CaptainError::new(
        ErrorCode::DaemonUnavailable,
        "daemon is in safe mode after repeated crashes: it starts no runs",
    )
    .with_hint(format!(
        "read its log in {}, then `capi daemon restart`",
        config.home.join("logs").display()
    ))
}

#[cfg(test)]
mod strip_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn nul_characters_go_wherever_they_are() {
        let mut v = json!({"text": "a\0b", "list": ["\0", {"x": "ok"}], "n": 1});
        drop_nul(&mut v);
        assert_eq!(v, json!({"text": "ab", "list": ["", {"x": "ok"}], "n": 1}));
    }

    #[test]
    fn strips_like_zod() {
        let schema = json!({
            "type": "object", "additionalProperties": false,
            "properties": {
                "dep": {"type": "object", "additionalProperties": false,
                    "properties": {"a": {"type": "string"}}},
                "list": {"type": "array", "items": {"$ref": "#/$defs/item"}},
                "map": {"type": "object", "propertyNames": {"type": "string"},
                    "additionalProperties": {"type": "object", "additionalProperties": false,
                        "properties": {"x": {"type": "number"}}}},
                "u": {"anyOf": [
                    {"type": "object", "additionalProperties": false, "required": ["kind"],
                        "properties": {"kind": {"const": "a"}, "one": {"type": "number"}}},
                    {"type": "object", "additionalProperties": false, "required": ["kind"],
                        "properties": {"kind": {"const": "b"}, "two": {"type": "number"}}},
                    {"type": "null"}
                ]}
            },
            "$defs": {"item": {"type": "object", "additionalProperties": false,
                "properties": {"id": {"type": "string"}}}}
        });
        let mut v = json!({
            "dep": {"a": "x", "extra": 1},
            "added": true,
            "list": [{"id": "1", "junk": 2}],
            "map": {"k": {"x": 1, "y": 2}},
            "u": {"kind": "b", "one": 1, "two": 2}
        });
        strip_unknown(&schema, &schema, &mut v);
        assert_eq!(
            v,
            json!({
                "dep": {"a": "x"},
                "list": [{"id": "1"}],
                "map": {"k": {"x": 1}},
                "u": {"kind": "b", "two": 2}
            })
        );
        let mut n = json!({"u": null});
        strip_unknown(&schema, &schema, &mut n);
        assert_eq!(n, json!({"u": null}));
    }
}

#[cfg(test)]
mod trial_guard_tests {
    use super::*;
    use crate::caller::CallerRun;

    fn run(trial: Option<&str>) -> Caller {
        Caller::of_run(CallerRun {
            id: "r_1".into(),
            role: Role::Worker,
            task_id: Some("t_1".into()),
            trial_id: trial.map(str::to_owned),
        })
    }

    #[test]
    fn a_trial_run_reads_and_reports_but_never_changes_its_task() {
        let variant = run(Some("tr_1"));
        assert!(refuse_trial_writes(&variant, "task.get", false).is_ok());
        for m in TRIAL_RUN_WRITES {
            assert!(refuse_trial_writes(&variant, m, true).is_ok(), "{m}");
        }
        for m in ["task.update", "task.log", "run.start", "task.verify"] {
            let err = refuse_trial_writes(&variant, m, true).unwrap_err();
            assert_eq!(err.code(), ErrorCode::Forbidden, "{m}");
        }
        assert!(refuse_trial_writes(&run(None), "task.update", true).is_ok());
    }
}
