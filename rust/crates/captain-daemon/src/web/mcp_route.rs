//! `POST /captain/mcp` on the loopback web port: Captain's MCP server over Streamable HTTP for
//! outside AI clients (`crate::mcp`). Every request needs `Authorization: Bearer <token>` from
//! `capi token create`; the token is the caller (`token:<id>`), so the daemon's permission matrix
//! decides what it may do. The web guard already checks Host and refuses any Origin here: a web
//! page must never drive this endpoint.

use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use captain_protocol::{CaptainError, ErrorCode};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::caller::Caller;
use crate::dispatch::Dispatcher;
use crate::domain::CallOptions;
use crate::mcp::{self, MODERN_VERSION, PARSE_ERROR, Reply, Session};
use crate::runtime::Runtime;

pub const MCP_PATH: &str = "/captain/mcp";

const HEADER_MISMATCH: i64 = -32020;

#[derive(Clone)]
struct McpState {
    rt: Arc<Runtime>,
    dispatcher: Dispatcher,
}

pub fn router(rt: Arc<Runtime>, dispatcher: Dispatcher) -> Router {
    Router::new()
        .route(MCP_PATH, post(handle).get(not_allowed).delete(not_allowed))
        .with_state(McpState { rt, dispatcher })
}

/// No standalone stream (removed in 2026-07-28) and no sessions to end.
async fn not_allowed() -> Response {
    let mut res = (StatusCode::METHOD_NOT_ALLOWED, "POST only\n").into_response();
    res.headers_mut()
        .insert(header::ALLOW, HeaderValue::from_static("POST"));
    res
}

fn json_response(status: u16, body: &Value) -> Response {
    let status = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
    let mut res = (status, body.to_string()).into_response();
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    res
}

fn unauthorized() -> Response {
    let mut res = (
        StatusCode::UNAUTHORIZED,
        "Quoll's MCP endpoint needs Authorization: Bearer <token>. The person issues one with \
         `capi token create <label>` (add --writes --scope <task> to allow changes).\n",
    )
        .into_response();
    res.headers_mut().insert(
        header::WWW_AUTHENTICATE,
        HeaderValue::from_static("Bearer realm=\"captain\""),
    );
    res
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .map(str::trim)
}

fn header_value<'h>(headers: &'h HeaderMap, name: &str) -> Option<&'h str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

/// `=?base64?…?=` (2026-07-28 "Value Encoding") or the plain value.
fn decoded(value: &str) -> Option<String> {
    match value
        .strip_prefix("=?base64?")
        .and_then(|v| v.strip_suffix("?="))
    {
        Some(b64) => String::from_utf8(STANDARD.decode(b64).ok()?).ok(),
        None => Some(value.to_owned()),
    }
}

/// A modern request's mirrored headers must match its body; legacy requests carry none.
pub(crate) fn header_mismatch(headers: &HeaderMap, msg: &Value) -> Option<String> {
    let version = msg
        .pointer("/params/_meta/io.modelcontextprotocol~1protocolVersion")
        .and_then(Value::as_str)?;
    if version != MODERN_VERSION {
        // Answered as an unsupported version by the handler.
        return None;
    }
    let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
    if header_value(headers, "mcp-protocol-version") != Some(version) {
        return Some("MCP-Protocol-Version header missing or not the body's version".into());
    }
    if header_value(headers, "mcp-method") != Some(method) {
        return Some("Mcp-Method header missing or not the body's method".into());
    }
    if method == "tools/call" {
        let name = msg.pointer("/params/name").and_then(Value::as_str);
        let given = header_value(headers, "mcp-name").and_then(decoded);
        if given.as_deref() != name {
            return Some("Mcp-Name header missing or not the body's tool name".into());
        }
    }
    None
}

async fn handle(State(st): State<McpState>, headers: HeaderMap, body: Bytes) -> Response {
    let Some(grant) = bearer(&headers).and_then(|b| st.rt.tokens.verify_bearer(b)) else {
        return unauthorized();
    };
    let Ok(msg) = serde_json::from_slice::<Value>(&body) else {
        return json_response(
            400,
            &json!({"jsonrpc": "2.0", "id": null, "error": {"code": PARSE_ERROR, "message": "parse error"}}),
        );
    };
    if let Some(why) = header_mismatch(&headers, &msg) {
        let id = msg.get("id").cloned().unwrap_or(Value::Null);
        return json_response(
            400,
            &json!({"jsonrpc": "2.0", "id": id, "error": {"code": HEADER_MISMATCH, "message": why}}),
        );
    }
    let session = Session {
        writes: grant.writes,
        server_version: st.rt.config.build_hash.clone(),
    };
    let caller = Caller::of_token(grant);
    let reply = mcp::handle(msg, &session, |method, params| {
        let dispatcher = st.dispatcher.clone();
        let method = method.to_owned();
        // Its own task: when the client hangs up, this request is dropped wherever it stands, and a
        // run that was being started stayed queued for good (exploratory test, 12/25).
        let done = tokio::spawn(async move {
            let (opts, never) = (CallOptions::default(), CancellationToken::new());
            dispatcher
                .dispatch(&caller, &method, params, opts, never)
                .await
        });
        async move {
            done.await.unwrap_or_else(|e| {
                tracing::error!(error = %e, "an MCP call broke off");
                Err(*CaptainError::new(ErrorCode::Internal, "the call broke off").body)
            })
        }
    })
    .await;
    match reply {
        Reply::Accepted => StatusCode::ACCEPTED.into_response(),
        Reply::Response { status, body } => json_response(status, &body),
    }
}

#[cfg(test)]
#[path = "mcp_route_tests.rs"]
mod tests;
