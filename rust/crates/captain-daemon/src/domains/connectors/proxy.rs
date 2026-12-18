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
use futures_util::TryStreamExt;

use super::Connectors;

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
    let r = c.callback(&q).await;
    text(
        StatusCode::from_u16(r.status).unwrap_or(StatusCode::BAD_REQUEST),
        r.text,
    )
}

fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    name.len() <= 32
        && chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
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
    let send = |token: &str| {
        let mut r = c
            .remote
            .http
            .request(parts.method.clone(), &stored.url)
            .bearer_auth(token);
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
        let token = c.access_token(&name, None).await?;
        let first = send(&token).await.map_err(|e| e.to_string())?;
        if first.status() != reqwest::StatusCode::UNAUTHORIZED {
            return Ok(first);
        }
        // A token revoked or expired early: refresh once and retry.
        let token = c.access_token(&name, Some(&token)).await?;
        send(&token).await.map_err(|e| e.to_string())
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
        c.set_error(&name, None);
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
