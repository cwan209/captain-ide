//! The daemon's local HTTP port: the routes domains add ([`crate::Registry::http`]: the connectors'
//! sign-in redirect and the agents' MCP proxy) and Captain's own MCP endpoint. Loopback only. Any
//! web page can make the browser send requests here, so every request is checked:
//! - Host must name this server (DNS rebinding);
//! - a request with an Origin header never reaches `/mcp/*` or `/captain/mcp` (no browser has
//!   business there).
//!
//! No CORS headers are ever sent. Who may call a route is the route's own check.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;

use axum::Router;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use tokio::net::TcpListener;

use crate::dispatch::Dispatcher;
use crate::runtime::Runtime;
use crate::web::mcp_route;

const BASE_HEADERS: [(&str, &str); 5] = [
    ("x-content-type-options", "nosniff"),
    ("referrer-policy", "no-referrer"),
    ("cache-control", "no-store"),
    ("cross-origin-opener-policy", "same-origin"),
    ("cross-origin-resource-policy", "same-origin"),
];

/// Everything the port serves.
#[derive(Clone)]
pub struct WebDeps {
    pub rt: Arc<Runtime>,
    pub dispatcher: Dispatcher,
    /// Routes domains added with [`crate::Registry::http`].
    pub extra: Router,
}

impl std::fmt::Debug for WebDeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebDeps").finish_non_exhaustive()
    }
}

/// Whether Host names this server. Anything else is a rebinding attempt or a mistake.
fn host_allowed(headers: &HeaderMap, port: u16) -> bool {
    headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .is_some_and(|h| h == format!("127.0.0.1:{port}") || h == format!("localhost:{port}"))
}

fn text(status: StatusCode, body: &'static str) -> Response {
    let mut res = (status, body).into_response();
    let h = res.headers_mut();
    for (k, v) in BASE_HEADERS {
        h.insert(k, HeaderValue::from_static(v));
    }
    res
}

/// Binds the port on loopback and serves until `rt.shutdown`; returns the port actually bound. A
/// port that is taken costs the connectors, not the daemon; the caller tells the person.
pub async fn start_web(deps: WebDeps, port: u16) -> std::io::Result<u16> {
    // Loopback only, by construction: there is no setting for the address (§22.6).
    let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port))).await?;
    let port = listener.local_addr()?.port();
    let shutdown = deps.rt.shutdown.clone();
    let app = Router::new()
        .fallback(not_found)
        .merge(deps.extra)
        .merge(mcp_route::router(deps.rt, deps.dispatcher))
        .layer(middleware::from_fn_with_state(port, guard));
    tokio::spawn(async move {
        if let Err(e) = axum::serve(listener, app)
            .with_graceful_shutdown(shutdown.cancelled_owned())
            .await
        {
            tracing::warn!(error = %e, "web server stopped");
        }
    });
    Ok(port)
}

/// Also what an old bookmark of the browser version gets.
async fn not_found() -> Response {
    text(
        StatusCode::NOT_FOUND,
        "Nothing to see here: Quoll has no browser version any more. Open the desktop app, or use `capi`.\n",
    )
}

/// Host check for every route; no Origin on the MCP routes.
async fn guard(State(port): State<u16>, req: Request, next: Next) -> Response {
    if !host_allowed(req.headers(), port) {
        return text(StatusCode::MISDIRECTED_REQUEST, "wrong host\n");
    }
    let path = req.uri().path();
    if (path.starts_with("/mcp/") || path == mcp_route::MCP_PATH)
        && req.headers().contains_key(header::ORIGIN)
    {
        // A page could otherwise drive an agent's connector.
        return text(StatusCode::FORBIDDEN, "forbidden\n");
    }
    next.run(req).await
}
