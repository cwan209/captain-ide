//! The connectors' two routes on the loopback web port: `/oauth/callback` (the browser's return
//! from a sign-in) and `/mcp/<name>` (agents' MCP traffic, with the real token swapped in).

use std::collections::HashMap;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::{Path, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};
use captain_protocol::reads::mcp_reads;
use futures_util::TryStreamExt;
use serde_json::{Value, json};

use super::shown::shown;
use super::{Connectors, valid_name};

/// Request headers passed to the MCP server; everything else (cookies, Host…) stays here.
const FORWARD_REQUEST: [&str; 5] = [
    "content-type",
    "accept",
    "mcp-session-id",
    "mcp-protocol-version",
    "last-event-id",
];
const FORWARD_RESPONSE: [&str; 3] = ["content-type", "mcp-session-id", "cache-control"];

const MAX_BODY: usize = 4 * 1024 * 1024;

/// JSON-RPC error code for a message the proxy refused (implementation-defined server range).
const NOT_ALLOWED: i64 = -32001;

/// Client methods that reach the server as they are. Fail closed: anything not named here (and
/// not `tools/call`, which is checked by tool name) is refused, including methods a later MCP
/// version adds. `resources/read` is a read like any other (Luke 12/22). Left out on purpose:
/// `resources/subscribe`, `prompts/get` and `completion/complete` run server-side logic as the
/// person, and `autoApprove` (tool names only) has no way to approve them.
const PASS_METHODS: [&str; 8] = [
    "initialize",
    "ping",
    "tools/list",
    "resources/list",
    "resources/read",
    "resources/templates/list",
    "prompts/list",
    "logging/setLevel",
];

/// Every notification a client may send (MCP 2025-11-25 and earlier; later versions send fewer). By
/// whole name: a prefix would let through names a server could read as another method.
const PASS_NOTIFICATIONS: [&str; 5] = [
    "notifications/initialized",
    "notifications/cancelled",
    "notifications/progress",
    "notifications/roots/list_changed",
    "notifications/tasks/status",
];

/// Why one JSON-RPC message may not reach the server, or `None` when it may.
fn refusal(msg: &Value, approved: &[String]) -> Option<String> {
    let Some(obj) = msg.as_object() else {
        return Some("not a JSON-RPC message".into());
    };
    let Some(method) = obj.get("method") else {
        // An answer to the server's own request (sampling, elicitation, roots).
        return if obj.contains_key("id")
            && (obj.contains_key("result") || obj.contains_key("error"))
        {
            None
        } else {
            Some("not a JSON-RPC message".into())
        };
    };
    let Some(method) = method.as_str() else {
        return Some("method must be a string".into());
    };
    if method == "tools/call" {
        let params = obj.get("params");
        let tool = params.and_then(|p| p.get("name")).and_then(Value::as_str);
        let args = params.and_then(|p| p.get("arguments"));
        // Byte-equal, as Claude's --allowedTools sees the name: no case folding or trimming.
        return match tool {
            Some(t) if approved.iter().any(|a| a == t) || mcp_reads(t, args) => None,
            Some(t) => Some(format!(
                "tool {t} is not approved for this connector; only lookups and its autoApprove tools run"
            )),
            None => Some("tools/call without a tool name".into()),
        };
    }
    if PASS_METHODS.contains(&method) || PASS_NOTIFICATIONS.contains(&method) {
        return None;
    }
    Some(format!(
        "{method} is not allowed through Quoll's connector proxy"
    ))
}

fn rpc_error(id: &Value, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": NOT_ALLOWED, "message": message },
    })
}

/// The body to send upstream, or the answer that refuses it. The parsed message is sent again
/// as serialized here, not the agent's bytes, so the server cannot read anything (a duplicate
/// key, say) other than what was checked.
fn screen(body: &[u8], approved: &[String]) -> Result<Vec<u8>, Refused> {
    let Ok(v) = serde_json::from_slice::<Value>(body) else {
        return Err(Refused::bad("not JSON"));
    };
    let answer = match &v {
        Value::Array(batch) if batch.is_empty() => {
            return Err(Refused::bad("empty batch"));
        }
        Value::Array(batch) => {
            let reasons: Vec<Option<String>> = batch.iter().map(|m| refusal(m, approved)).collect();
            let Some(first) = reasons.iter().flatten().next() else {
                return serde_json::to_vec(&v).map_err(|_| Refused::bad("not JSON"));
            };
            // One refused message refuses the whole batch: none of it reaches the server.
            let errors: Vec<Value> = batch
                .iter()
                .zip(&reasons)
                .filter_map(|(m, r)| {
                    let id = m.get("id")?;
                    let why = r
                        .clone()
                        .unwrap_or_else(|| format!("batch refused: {first}"));
                    Some(rpc_error(id, &why))
                })
                .collect();
            let answer = if errors.is_empty() {
                rpc_error(&Value::Null, first)
            } else {
                Value::Array(errors)
            };
            (answer, first.clone())
        }
        one => match refusal(one, approved) {
            None => {
                return serde_json::to_vec(&v).map_err(|_| Refused::bad("not JSON"));
            }
            Some(why) => (rpc_error(one.get("id").unwrap_or(&Value::Null), &why), why),
        },
    };
    let (answer, why) = answer;
    Err(Refused {
        response: (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/json")],
            answer.to_string(),
        )
            .into_response(),
        why,
    })
}

/// A message the proxy keeps from the server: the answer for the agent, and why, for the log.
/// `why` names the method or tool, never the params, which can hold the person's data.
struct Refused {
    response: Response,
    why: String,
}

impl Refused {
    fn bad(why: &'static str) -> Self {
        Self {
            response: text(StatusCode::BAD_REQUEST, why),
            why: why.to_owned(),
        }
    }
}

/// The connectors' routes, for the daemon's web server to merge.
pub fn router(c: &Arc<Connectors>) -> Router {
    Router::new()
        .route("/oauth/callback", get(callback))
        .route("/mcp/{name}", any(proxy))
        .with_state(Arc::clone(c))
}

fn text(status: StatusCode, body: impl Into<String>) -> Response {
    let mut body = body.into();
    body.push('\n');
    (
        status,
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        body,
    )
        .into_response()
}

async fn callback(
    State(c): State<Arc<Connectors>>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let me = Arc::clone(&c);
    let Ok(r) = c.to_the_end(async move { me.callback(&q).await }).await else {
        return text(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The sign-in broke off. Start again in Quoll.",
        );
    };
    text(
        StatusCode::from_u16(r.status).unwrap_or(StatusCode::BAD_REQUEST),
        r.text,
    )
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .filter(|t| !t.is_empty())
}

async fn proxy(
    State(c): State<Arc<Connectors>>,
    Path(name): Path<String>,
    req: Request,
) -> Response {
    if !valid_name(&name) {
        return text(StatusCode::NOT_FOUND, "not found");
    }
    // No browser has business here: a page could otherwise drive an agent's connector.
    if req.headers().contains_key(header::ORIGIN) {
        return text(StatusCode::FORBIDDEN, "forbidden");
    }
    let Some(role) = bearer(req.headers()).and_then(|t| (c.run_role)(t)) else {
        return text(StatusCode::UNAUTHORIZED, "unknown run");
    };
    let Some(stored) = c
        .read_all()
        .into_iter()
        .find(|x| x.name == name && x.roles.iter().any(|r| r.is(role)))
    else {
        return text(StatusCode::FORBIDDEN, "not for this role");
    };

    let (parts, body) = req.into_parts();
    let Ok(body) = axum::body::to_bytes(body, MAX_BODY).await else {
        return text(StatusCode::PAYLOAD_TOO_LARGE, "request too large");
    };
    // The agent holds its run token and can reach this port without Claude in between, so
    // Claude's --allowedTools is not the gate: unapproved tools are refused here (Luke 12/15:
    // denied outright, never asked), unless the call only reads (Luke 12/22).
    let body = if body.is_empty() {
        body
    } else {
        match screen(&body, &stored.auto_approve) {
            Ok(b) => axum::body::Bytes::from(b),
            Err(refused) => {
                tracing::warn!(
                    connector = name,
                    role = ?role,
                    why = refused.why,
                    "connector proxy refused a message"
                );
                return refused.response;
            }
        }
    };
    // To the URL the token was issued for (checked against connectors.json by `access`).
    let send = |token: &str, url: &str| {
        let mut r = c.http.request(parts.method.clone(), url).bearer_auth(token);
        for h in FORWARD_REQUEST {
            if let Some(v) = parts.headers.get(h) {
                r = r.header(h, v.clone());
            }
        }
        if !body.is_empty() {
            r = r.body(body.clone());
        }
        r.send()
    };
    let upstream = async {
        let (token, url) = c.access(&name, None).await?;
        let first = send(&token, &url)
            .await
            .map_err(|e| shown(&e.to_string()))?;
        if first.status() != reqwest::StatusCode::UNAUTHORIZED {
            return Ok(first);
        }
        // A token revoked or expired early: refresh once and retry.
        let (token, url) = c.access(&name, Some(&token)).await?;
        send(&token, &url).await.map_err(|e| shown(&e.to_string()))
    }
    .await;
    let upstream = match upstream {
        Ok(u) => u,
        Err(e) => {
            tracing::warn!(connector = name, error = e, "connector proxy failed");
            return text(StatusCode::BAD_GATEWAY, format!("connector {name}: {e}"));
        }
    };
    // The server took a call: whatever stopped it before (e.g. a setting turned on since) is gone.
    if upstream.status().is_success() && stored.last_error.is_some() {
        c.works(&name);
    }
    let status =
        StatusCode::from_u16(upstream.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let mut headers = HeaderMap::new();
    for h in FORWARD_RESPONSE {
        if let Some(v) = upstream.headers().get(h)
            && let Ok(v) = HeaderValue::from_bytes(v.as_bytes())
        {
            headers.insert(h, v);
        }
    }
    // Streamed: MCP answers with server-sent events that may stay open. A remote that drops the
    // stream (ECONNRESET) ends this response early and costs only this call.
    let stream = upstream.bytes_stream().inspect_err(move |e| {
        tracing::warn!(connector = name, error = %e, "connector stream ended early");
    });
    (status, headers, Body::from_stream(stream)).into_response()
}
