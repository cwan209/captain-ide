//! `token.create`, `token.list`, `token.revoke` (protocol 1.25.0). The person only (`USER_ONLY`).

use std::sync::Arc;

use captain_protocol::{CaptainError, ErrorCode};
use serde::{Deserialize, Serialize};

use super::{ExternalToken, NewToken};
use crate::domain::{Call, Domain, Registry};
use crate::domains::system::Empty;

const DEFAULT_TTL_HOURS: i64 = 24;
const HOUR_MS: i64 = 3_600_000;

/// The domain; the store itself is on the runtime, where hello and the MCP endpoint check tokens.
#[derive(Debug, Default)]
pub struct Tokens;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Create {
    label: String,
    #[serde(default)]
    writes: bool,
    scope: Option<String>,
    #[serde(default)]
    all_tasks: bool,
    ttl_hours: Option<i64>,
}

#[derive(Debug, Serialize)]
struct Created {
    token: ExternalToken,
    bearer: String,
}

#[derive(Debug, Serialize)]
struct Listed {
    items: Vec<ExternalToken>,
}

#[derive(Debug, Deserialize)]
struct Revoke {
    id: String,
}

#[derive(Debug, Serialize)]
struct Revoked {
    revoked: bool,
}

fn invalid(message: &str, hint: &str) -> CaptainError {
    CaptainError::new(ErrorCode::Validation, message).with_hint(hint)
}

fn create(p: Create, call: &Call) -> Result<Created, CaptainError> {
    let scope = match (&p.scope, p.writes, p.all_tasks) {
        (Some(_), _, true) => {
            return Err(invalid(
                "--scope and --all-tasks exclude each other",
                "give one",
            ));
        }
        (Some(_), false, _) => {
            return Err(invalid(
                "--scope limits writes, and this token has none",
                "add --writes, or leave --scope out for a read-only token",
            ));
        }
        (None, true, false) => {
            return Err(invalid(
                "a token with --writes needs --scope <task>",
                "or --all-tasks to allow writes to every task, top-level ones included",
            ));
        }
        (Some(task), true, false) => Some(call.rt.scope().task(task)?.id),
        (None, _, _) => None,
    };
    let ttl_hours = p.ttl_hours.unwrap_or(DEFAULT_TTL_HOURS);
    let (token, bearer) = call.rt.tokens.create(NewToken {
        label: p.label,
        scope,
        writes: p.writes,
        ttl_ms: ttl_hours.saturating_mul(HOUR_MS),
    });
    Ok(Created { token, bearer })
}

impl Domain for Tokens {
    fn name(&self) -> &'static str {
        "tokens"
    }

    fn register(self: Arc<Self>, reg: &mut Registry) -> Result<(), CaptainError> {
        reg.sync("token.create", create)?;
        reg.sync("token.list", |_: Empty, call: &Call| {
            Ok(Listed {
                items: call.rt.tokens.list(),
            })
        })?;
        reg.sync("token.revoke", |p: Revoke, call: &Call| {
            let Some(id) = call.rt.tokens.resolve(&p.id) else {
                return Err(CaptainError::new(
                    ErrorCode::NotFound,
                    format!("no single live token matches {}", p.id),
                )
                .with_hint("capi token list"));
            };
            Ok(Revoked {
                revoked: call.rt.tokens.revoke(&id),
            })
        })
    }
}
