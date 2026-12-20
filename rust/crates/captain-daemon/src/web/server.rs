//! The browser shell's server (TECH_DESIGN §9.4, §22.6), ported from
//! packages/daemon/src/server/web/server.ts: the built UI as static files and one WebSocket that
//! carries exactly the socket protocol's frames. Loopback only. Any web page can make the browser
//! send requests here, so every request is checked:
//! - Host must name this server (DNS rebinding);
//! - the WebSocket handshake's Origin must be this server's own origin (cross-site WebSocket);
//! - a session cookie from a one-time login link is required for everything but /auth;
//! - the WebSocket also needs the session's WebSocket token (subprotocol `captain-token.<token>`).
//!   Cookies ignore ports, so any server on 127.0.0.1 that the browser visits receives the cookie;
//!   the token reaches only this origin, in the login redirect's fragment, and lives in its storage.
//!
//! No CORS headers are ever sent, and GET changes no state except redeeming a login code. Routes
//! that domains add ([`crate::Registry::http`]) sit behind the same Host check, and a request
//! with an Origin header never reaches `/mcp/*` (no browser has business there).

use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU16, Ordering};

use axum::Router;
use axum::body::Body;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt as _, StreamExt as _};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use crate::caller::Caller;
use crate::dispatch::Dispatcher;
use crate::runtime::Runtime;
use crate::server::{ChunkReader, ConnectionOptions, FrameWriter, serve_transport};
use crate::web::auth::{WebAuth, random_token};
use crate::web::confirm::WebConfirm;
use crate::web::{confirm_page, mcp_route};

/// Frames are small; a terminal snapshot is the largest thing a client legitimately sends.
const MAX_WS_MESSAGE: usize = 16 * 1024 * 1024;
const SESSION_MAX_AGE_S: u64 = 30 * 24 * 3600;
/// Close code the UI reads as "signed out" (TS: 4401).
const CLOSE_SIGNED_OUT: u16 = 4401;
const CLOSE_UNSUPPORTED: u16 = 1003;
const CLOSE_NORMAL: u16 = 1000;
/// The one subprotocol the server speaks; the UI offers it beside its token.
pub(crate) const WS_PROTOCOL: &str = "captain.v1";
/// Prefix of the subprotocol that carries the session's WebSocket token.
pub(crate) const WS_TOKEN_PREFIX: &str = "captain-token.";
/// Fragment key of the login redirect; packages/ui/src/transport/websocket.ts reads it.
pub(crate) const WS_TOKEN_FRAGMENT: &str = "captain-ws-token";
pub(crate) const CSP_NONCE_PLACEHOLDER: &str = "__CAPTAIN_CSP_NONCE__";

pub(crate) const BASE_HEADERS: [(&str, &str); 5] = [
    ("x-content-type-options", "nosniff"),
    ("referrer-policy", "no-referrer"),
    ("cache-control", "no-store"),
    ("cross-origin-opener-policy", "same-origin"),
    ("cross-origin-resource-policy", "same-origin"),
];

/// Everything the browser shell needs.
#[derive(Clone)]
pub struct WebDeps {
    pub rt: Arc<Runtime>,
    pub dispatcher: Dispatcher,
    pub auth: Arc<WebAuth>,
    pub confirm: Arc<WebConfirm>,
    /// Built UI (vite output with index.html). Missing: a page says how to build it.
    pub ui_dir: PathBuf,
    /// Routes domains added with [`crate::Registry::http`].
    pub extra: Router,
}

impl std::fmt::Debug for WebDeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebDeps")
            .field("ui_dir", &self.ui_dir)
            .finish_non_exhaustive()
    }
}

/// The ports actually bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WebPorts {
    pub port: u16,
    /// The confirm page's port; `None` when it could not bind (destructive browser calls are
    /// then refused).
    pub confirm_port: Option<u16>,
}

#[derive(Clone)]
struct AppState {
    deps: WebDeps,
    port: u16,
}

#[must_use]
pub fn cookie_name(port: u16) -> String {
    // Cookies ignore ports: the real and the dev daemon on one machine would overwrite each other.
    format!("captain_session_{port}")
}

pub(crate) fn read_cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|part| {
            let (k, v) = part.split_once('=')?;
            (k.trim() == name).then(|| v.trim())
        })
}

/// Host header values that name this server. Anything else is a rebinding attempt or a mistake.
pub(crate) fn host_allowed(headers: &HeaderMap, port: u16) -> Option<String> {
    let host = headers.get(header::HOST)?.to_str().ok()?;
    (host == format!("127.0.0.1:{port}") || host == format!("localhost:{port}"))
        .then(|| host.to_owned())
}

/// The token offered as `captain-token.<token>` beside `captain.v1`. `None` unless the client
/// offers both and exactly one token.
pub(crate) fn ws_token(headers: &HeaderMap) -> Option<&str> {
    let offered: Vec<&str> = headers
        .get_all(header::SEC_WEBSOCKET_PROTOCOL)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .collect();
    if !offered.contains(&WS_PROTOCOL) {
        return None;
    }
    let mut tokens = offered
        .iter()
        .filter_map(|p| p.strip_prefix(WS_TOKEN_PREFIX));
    match (tokens.next(), tokens.next()) {
        (Some(t), None) => Some(t),
        _ => None,
    }
}

pub(crate) fn origin(headers: &HeaderMap) -> Option<&str> {
    headers.get(header::ORIGIN).and_then(|v| v.to_str().ok())
}

/// The one Content-Security-Policy for the app (packages/protocol/src/csp.ts).
#[must_use]
pub fn content_security_policy(nonce: &str) -> String {
    [
        "default-src 'none'",
        "script-src 'self'",
        &format!("style-src 'self' 'nonce-{nonce}'"),
        "img-src 'self' data:",
        "font-src 'self' data:",
        "connect-src 'self'",
        "worker-src 'self'",
        "object-src 'none'",
        "base-uri 'none'",
        "form-action 'none'",
        "frame-ancestors 'none'",
        "frame-src 'none'",
    ]
    .join("; ")
}

pub(crate) fn with_base(mut res: Response) -> Response {
    let h = res.headers_mut();
    for (k, v) in BASE_HEADERS {
        h.insert(k, HeaderValue::from_static(v));
    }
    res
}

pub(crate) fn text(status: StatusCode, body: &str) -> Response {
    let mut res = (status, body.to_owned()).into_response();
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    with_base(res)
}

fn content_type(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "woff2" => "font/woff2",
        "wasm" => "application/wasm",
        "ttf" => "font/ttf",
        _ => "application/octet-stream",
    }
}

/// `decodeURIComponent`; `None` for malformed escapes or bytes that are not UTF-8.
fn percent_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        if b == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Binds both servers on loopback and serves until `rt.shutdown`. A port that is taken costs the
/// browser version, not the daemon; the caller logs the error.
pub async fn start_web(deps: WebDeps, port: u16) -> std::io::Result<WebPorts> {
    // Loopback only, by construction: there is no setting for the address (§22.6).
    let requested = port;
    let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, requested))).await?;
    let port = listener.local_addr()?.port();
    let shutdown = deps.rt.shutdown.clone();

    // The next port: a second origin the app's page cannot script (§22.6).
    let confirm_port = match TcpListener::bind(SocketAddr::from((
        Ipv4Addr::LOCALHOST,
        // Asked for any port (tests): any port for the confirm page too, not bound + 1, which
        // another process may hold.
        if requested == 0 {
            0
        } else {
            requested.saturating_add(1)
        },
    )))
    .await
    {
        Ok(l) => {
            let confirm_port = l.local_addr()?.port();
            let app = confirm_page::router(
                Arc::clone(&deps.confirm),
                Arc::clone(&deps.auth),
                port,
                confirm_port,
            );
            spawn_server(l, app, shutdown.clone());
            Some(confirm_port)
        }
        Err(e) => {
            tracing::warn!(error = %e, "confirm page not started: destructive actions in the browser are refused");
            None
        }
    };

    let state = AppState {
        deps: deps.clone(),
        port,
    };
    let app = Router::new()
        .route("/auth", get(auth))
        .route("/ws", get(ws))
        .fallback(static_file)
        .with_state(state.clone())
        .merge(deps.extra)
        .merge(mcp_route::router(
            Arc::clone(&deps.rt),
            deps.dispatcher.clone(),
        ))
        .layer(middleware::from_fn_with_state(state, guard));
    spawn_server(listener, app, shutdown);
    Ok(WebPorts { port, confirm_port })
}

fn spawn_server(listener: TcpListener, app: Router, shutdown: CancellationToken) {
    tokio::spawn(async move {
        if let Err(e) = axum::serve(listener, app)
            .with_graceful_shutdown(shutdown.cancelled_owned())
            .await
        {
            tracing::warn!(error = %e, "web server stopped");
        }
    });
}

/// Host check for every route; no Origin on the agents' connector proxy.
async fn guard(State(st): State<AppState>, req: Request, next: Next) -> Response {
    if host_allowed(req.headers(), st.port).is_none() {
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

#[derive(serde::Deserialize)]
struct AuthQuery {
    code: Option<String>,
}

async fn auth(State(st): State<AppState>, Query(q): Query<AuthQuery>) -> Response {
    let Some((session, ws_token)) = st.deps.auth.redeem(q.code.as_deref().unwrap_or("")) else {
        return text(
            StatusCode::UNAUTHORIZED,
            "This login link is used or expired. Run `capi open` again.\n",
        );
    };
    // Redirect drops the code from the address bar and history. The fragment is never sent to a
    // server and the page removes it at once, keeping the token in this origin's storage only.
    let cookie = format!(
        "{}={session}; HttpOnly; SameSite=Strict; Path=/; Max-Age={SESSION_MAX_AGE_S}",
        cookie_name(st.port)
    );
    let mut res = with_base(StatusCode::SEE_OTHER.into_response());
    if let Ok(v) = HeaderValue::from_str(&format!("/#{WS_TOKEN_FRAGMENT}={ws_token}")) {
        res.headers_mut().insert(header::LOCATION, v);
    }
    if let Ok(v) = HeaderValue::from_str(&cookie) {
        res.headers_mut().insert(header::SET_COOKIE, v);
    }
    res
}

async fn static_file(State(st): State<AppState>, method: Method, req: Request) -> Response {
    if method != Method::GET && method != Method::HEAD {
        let mut res = text(StatusCode::METHOD_NOT_ALLOWED, "method not allowed\n");
        res.headers_mut()
            .insert(header::ALLOW, HeaderValue::from_static("GET"));
        return res;
    }
    let signed_in = st
        .deps
        .auth
        .verify(read_cookie(req.headers(), &cookie_name(st.port)));
    if !signed_in {
        return text(
            StatusCode::UNAUTHORIZED,
            "Not signed in. Run `capi open` in a terminal to get a login link.\n",
        );
    }
    serve_file(&st, req.uri().path()).await
}

/// The built UI's directory. With no `CAPTAIN_UI_DIR` the default is looked up again while it is
/// missing, so a `build:web` after the daemon started is served without a restart (#349).
async fn ui_root(st: &AppState) -> Option<PathBuf> {
    if let Ok(root) = tokio::fs::canonicalize(&st.deps.ui_dir).await {
        return Some(root);
    }
    if st.deps.rt.config.var("CAPTAIN_UI_DIR").is_some() {
        return None;
    }
    let found = tokio::task::spawn_blocking(crate::config::default_ui_dir)
        .await
        .ok()?;
    tokio::fs::canonicalize(found).await.ok()
}

/// The browser's task page is a hash route (`#/task/<id>`); a typed or pasted `/task/<id>` or
/// `/tasks/<id>` would otherwise land on the home page (#349).
fn task_route(url_path: &str) -> Option<String> {
    let rest = url_path
        .strip_prefix("/tasks/")
        .or_else(|| url_path.strip_prefix("/task/"))?
        .trim_end_matches('/');
    let ok = !rest.is_empty()
        && rest.len() <= 40
        && rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    ok.then(|| format!("/#/task/{rest}"))
}

async fn serve_file(st: &AppState, url_path: &str) -> Response {
    if let Some(to) = task_route(url_path) {
        let mut res = with_base(StatusCode::SEE_OTHER.into_response());
        if let Ok(v) = HeaderValue::from_str(&to) {
            res.headers_mut().insert(header::LOCATION, v);
        }
        return res;
    }
    let Some(root) = ui_root(st).await else {
        return text(
            StatusCode::SERVICE_UNAVAILABLE,
            "The browser UI is not built. Run: pnpm --filter @captain/ui build:web\n",
        );
    };
    let not_found = || text(StatusCode::NOT_FOUND, "not found\n");
    let rel = if url_path == "/" {
        "index.html".to_owned()
    } else {
        match percent_decode(url_path.get(1..).unwrap_or("")) {
            Some(r) => r,
            None => return not_found(),
        }
    };
    let file = match tokio::fs::canonicalize(root.join(&rel)).await {
        Ok(f) => f,
        // Unknown paths are client-side routes: hand them the app.
        Err(_) if Path::new(&rel).extension().is_none() => root.join("index.html"),
        Err(_) => return not_found(),
    };
    if file != root && !file.starts_with(&root) {
        return not_found();
    }
    let Ok(body) = tokio::fs::read(&file).await else {
        return not_found();
    };
    let nonce = random_token(18);
    let is_html = file.extension().is_some_and(|e| e == "html");
    let body = if is_html {
        String::from_utf8_lossy(&body)
            .replace(CSP_NONCE_PLACEHOLDER, &nonce)
            .replace("__CAPTAIN_BUILD_HASH__", &st.deps.rt.config.build_hash)
            .into_bytes()
    } else {
        body
    };
    let mut res = with_base(Response::new(Body::from(body)));
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(content_type(&file)),
    );
    if let Ok(v) = HeaderValue::from_str(&content_security_policy(&nonce)) {
        h.insert(header::CONTENT_SECURITY_POLICY, v);
    }
    res
}

async fn ws(
    State(st): State<AppState>,
    headers: HeaderMap,
    upgrade: Result<WebSocketUpgrade, axum::extract::ws::rejection::WebSocketUpgradeRejection>,
) -> Response {
    let Some(host) = host_allowed(&headers, st.port) else {
        return text(StatusCode::MISDIRECTED_REQUEST, "wrong host\n");
    };
    // Browsers always send Origin on a WebSocket handshake; its absence means a non-browser
    // client, which has no business here (agents and capi use the Unix socket).
    if origin(&headers) != Some(format!("http://{host}").as_str()) {
        return text(StatusCode::FORBIDDEN, "forbidden\n");
    }
    // The cookie alone is not enough: another server on this host may have received it.
    if !st.deps.auth.verify_ws(
        read_cookie(&headers, &cookie_name(st.port)),
        ws_token(&headers),
    ) {
        return text(StatusCode::UNAUTHORIZED, "not signed in\n");
    }
    let upgrade = match upgrade {
        Ok(u) => u,
        Err(e) => return e.into_response(),
    };
    let deps = st.deps.clone();
    upgrade
        // Echo only captain.v1: the token is never reflected back.
        .protocols([WS_PROTOCOL])
        .max_message_size(MAX_WS_MESSAGE)
        .on_upgrade(move |socket| serve_ws(socket, deps))
}

async fn serve_ws(socket: WebSocket, deps: WebDeps) {
    let (sink, stream) = socket.split();
    let close_code = Arc::new(AtomicU16::new(CLOSE_NORMAL));
    let reader = WsReader {
        stream,
        revoked: deps.auth.revoked(),
        close_code: Arc::clone(&close_code),
    };
    let writer = WsWriter { sink, close_code };
    let confirm = Arc::clone(&deps.confirm);
    let opts = ConnectionOptions {
        preauthenticated: Some(Caller::user()),
        confirm_grant: Some(Arc::new(move |method, params| {
            confirm.consume(method, params)
        })),
    };
    serve_transport(reader, writer, deps.rt, deps.dispatcher, opts).await;
}

struct WsReader {
    stream: SplitStream<WebSocket>,
    revoked: CancellationToken,
    close_code: Arc<AtomicU16>,
}

impl ChunkReader for WsReader {
    async fn read_chunk(&mut self) -> Option<Vec<u8>> {
        loop {
            let msg = tokio::select! {
                m = self.stream.next() => m,
                () = self.revoked.cancelled() => {
                    self.close_code.store(CLOSE_SIGNED_OUT, Ordering::SeqCst);
                    return None;
                }
            };
            match msg {
                Some(Ok(Message::Binary(b))) => return Some(b.to_vec()),
                // Text frames are not part of the protocol.
                Some(Ok(Message::Text(_))) => {
                    self.close_code.store(CLOSE_UNSUPPORTED, Ordering::SeqCst);
                    return None;
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                Some(Ok(Message::Close(_)) | Err(_)) | None => return None,
            }
        }
    }
}

struct WsWriter {
    sink: SplitSink<WebSocket, Message>,
    close_code: Arc<AtomicU16>,
}

impl FrameWriter for WsWriter {
    async fn write_frame(&mut self, bytes: Vec<u8>) -> bool {
        self.sink.send(Message::Binary(bytes.into())).await.is_ok()
    }

    async fn close(mut self) {
        let code = self.close_code.load(Ordering::SeqCst);
        let reason = if code == CLOSE_SIGNED_OUT {
            "signed out"
        } else {
            ""
        };
        let _ = self
            .sink
            .send(Message::Close(Some(CloseFrame {
                code,
                reason: reason.into(),
            })))
            .await;
        let _ = self.sink.close().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_paths_go_to_the_task_route() {
        assert_eq!(
            task_route("/tasks/t_01a28e58").as_deref(),
            Some("/#/task/t_01a28e58")
        );
        assert_eq!(
            task_route("/task/t_01a28e58/").as_deref(),
            Some("/#/task/t_01a28e58")
        );
        assert_eq!(task_route("/tasks/"), None);
        assert_eq!(task_route("/tasks/a/b"), None);
        assert_eq!(task_route("/tasks/%0d%0a"), None);
        assert_eq!(task_route("/assets/x.js"), None);
    }

    #[test]
    fn percent_decode_matches_decode_uri_component() {
        assert_eq!(percent_decode("a%20b/%E2%9C%93").as_deref(), Some("a b/✓"));
        assert_eq!(percent_decode("%zz"), None);
        assert_eq!(percent_decode("%2"), None);
        assert_eq!(percent_decode("%ff"), None);
    }

    #[test]
    fn cookie_and_host() {
        let mut h = HeaderMap::new();
        h.insert(header::HOST, HeaderValue::from_static("localhost:4797"));
        h.insert(
            header::COOKIE,
            HeaderValue::from_static("a=1; captain_session_4797=tok ; b=2"),
        );
        assert_eq!(read_cookie(&h, "captain_session_4797"), Some("tok"));
        assert_eq!(read_cookie(&h, "captain_session_4798"), None);
        assert_eq!(host_allowed(&h, 4797).as_deref(), Some("localhost:4797"));
        assert_eq!(host_allowed(&h, 4798), None);
    }

    #[test]
    fn ws_token_needs_the_protocol_and_one_token() {
        let with = |v: &'static str| {
            let mut h = HeaderMap::new();
            h.insert(header::SEC_WEBSOCKET_PROTOCOL, HeaderValue::from_static(v));
            h
        };
        assert_eq!(
            ws_token(&with("captain.v1, captain-token.abc")),
            Some("abc")
        );
        assert_eq!(ws_token(&with("captain-token.abc")), None);
        assert_eq!(ws_token(&with("captain.v1")), None);
        assert_eq!(
            ws_token(&with("captain.v1, captain-token.a, captain-token.b")),
            None
        );
        assert_eq!(ws_token(&HeaderMap::new()), None);
    }
}
