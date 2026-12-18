//! decode → method lookup → phase gate → params → permission → handler → result check (§4.6).
//! Everything a handler returns is checked against the method's result schema, so a bug can't leak
//! fields (a run token, a pid) the protocol does not declare.

use std::sync::Arc;

use captain_protocol::{Api, CaptainError, ErrorBody, ErrorCode, Role};
use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;

use crate::caller::Caller;
use crate::domain::{Call, CallOptions, Registry};
use crate::permissions::authorize;
use crate::runtime::{Phase, Runtime};

/// While starting, hooks must still land (spool order) and clients may ask how far along we are.
const SERVED_WHILE_STARTING: [&str; 2] = ["system.status", "run.signal"];

/// Only core commands can preview a write; run.* methods act on processes.
fn has_dry_run(method: &str) -> bool {
    ["task.", "ask.", "source.", "watch."]
        .iter()
        .any(|p| method.starts_with(p))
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
            return Err(CaptainError::new(
                ErrorCode::DaemonUnavailable,
                "daemon is in safe mode after repeated crashes: it starts no runs",
            )
            .with_hint("read its log in ~/.captain/logs, then `capi daemon restart`"));
        }
        let params = if params.is_null() {
            Value::Object(Map::new())
        } else {
            params
        };
        if let Some(spec) = spec {
            api.check_params(method, &params)?;
            authorize(caller, method, spec, &params, self.rt.scope().as_ref())?;
            if opts.dry_run && spec.mutates && !has_dry_run(method) {
                return Err(CaptainError::new(
                    ErrorCode::Validation,
                    format!("{method} has no dry run"),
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
        let result = (entry.handler)(params, call).await?;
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
