//! The fake remote: an MCP server and its authorization server on loopback, with quirks.

use super::*;

#[derive(Debug, Clone)]
pub(super) struct Seen {
    pub(super) path: String,
    pub(super) method: String,
    pub(super) auth: Option<String>,
    pub(super) body: String,
}

#[derive(Debug, Default)]
pub(super) struct Remote {
    pub(super) base: Mutex<String>,
    pub(super) calls: Mutex<Vec<Seen>>,
    pub(super) issued: AtomicU32,
    pub(super) valid: Mutex<String>,
    pub(super) refuse_initialize: AtomicBool,
    pub(super) drop_stream: AtomicBool,
    /// A misbehaving authorization server: "http-token", "redirect-token" or "huge-register";
    /// for refreshes only: "ended", "down", "slow" or "slow-ended"; for sign-ins only: "slow-code".
    pub(super) oauth_quirk: Mutex<String>,
}

impl Remote {
    pub(super) fn base(&self) -> String {
        self.base.lock().unwrap().clone()
    }
    pub(super) fn mcp(&self) -> String {
        format!("{}/v2/mcp", self.base())
    }
    pub(super) fn calls(&self, path: &str) -> Vec<Seen> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.path == path)
            .cloned()
            .collect()
    }
    pub(super) fn refreshes(&self) -> usize {
        self.calls("/as/token")
            .iter()
            .filter(|c| {
                form(&c.body).get("grant_type").map(String::as_str) == Some("refresh_token")
            })
            .count()
    }
}

pub(super) fn form(body: &str) -> HashMap<String, String> {
    url::form_urlencoded::parse(body.as_bytes())
        .into_owned()
        .collect()
}

pub(super) fn mcp_route(r: &Remote, auth: Option<&str>, body: &str, base: &str) -> Response {
    let valid = r.valid.lock().unwrap().clone();
    if valid.is_empty() || auth != Some(format!("Bearer {valid}").as_str()) {
        return (
            StatusCode::UNAUTHORIZED,
            [(
                "www-authenticate",
                format!(
                    r#"Bearer resource_metadata="{base}/.well-known/oauth-protected-resource/v2/mcp""#
                ),
            )],
            "",
        )
            .into_response();
    }
    if r.refuse_initialize.load(Ordering::SeqCst) && body.contains("initialize") {
        return (StatusCode::BAD_REQUEST, "App is not enabled for MCP").into_response();
    }
    if r.drop_stream.load(Ordering::SeqCst) {
        // What a remote resetting an idle SSE connection looks like from here.
        let s = futures_util::stream::unfold(0, |i| async move {
            match i {
                0 => Some((Ok(Bytes::from_static(b"event: message\ndata: {}\n\n")), 1)),
                1 => {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    Some((Err(std::io::Error::other("read ECONNRESET")), 2))
                }
                _ => None,
            }
        });
        return (
            [("content-type", "text/event-stream")],
            Body::from_stream(s),
        )
            .into_response();
    }
    (
        [
            ("content-type", "application/json"),
            ("mcp-session-id", "sess-1"),
            ("set-cookie", "secret=1"),
        ],
        r#"{"jsonrpc":"2.0","id":1,"result":{}}"#,
    )
        .into_response()
}

pub(super) async fn remote_handler(State(r): State<Arc<Remote>>, req: Request) -> Response {
    let path = req.uri().path().to_owned();
    let method = req.method().to_string();
    let auth = req
        .headers()
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let body = axum::body::to_bytes(req.into_body(), 1 << 20)
        .await
        .unwrap();
    let body = String::from_utf8_lossy(&body).into_owned();
    r.calls.lock().unwrap().push(Seen {
        path: path.clone(),
        method,
        auth: auth.clone(),
        body: body.clone(),
    });
    let base = r.base();
    let as_ = format!("{base}/as");
    let quirk = r.oauth_quirk.lock().unwrap().clone();
    match path.as_str() {
        "/v2/mcp" => mcp_route(&r, auth.as_deref(), &body, &base),
        "/.well-known/oauth-protected-resource/v2/mcp" => {
            j(json!({ "authorization_servers": [as_] })).into_response()
        }
        "/.well-known/oauth-authorization-server/as" => j(json!({
            "issuer": as_,
            "authorization_endpoint": format!("{as_}/authorize"),
            "token_endpoint": if quirk == "http-token" {
                "http://auth.example.com/token".to_owned()
            } else {
                format!("{as_}/token")
            },
            "registration_endpoint": format!("{as_}/register"),
        }))
        .into_response(),
        "/as/register" if quirk == "huge-register" => {
            j(json!({ "client_id": "cid-1", "pad": "x".repeat(2 << 20) })).into_response()
        }
        "/as/register" => j(json!({ "client_id": "cid-1" })).into_response(),
        "/as/token" if quirk == "redirect-token" => (
            StatusCode::TEMPORARY_REDIRECT,
            [("location", format!("{base}/elsewhere/token"))],
        )
            .into_response(),
        "/as/token" if body.contains("grant_type=refresh_token") && !quirk.is_empty() => {
            sign_in::refresh_answer(&quirk).await
        }
        "/as/token" => {
            if quirk == "slow-code" {
                tokio::time::sleep(Duration::from_millis(400)).await;
            }
            let n = r.issued.fetch_add(1, Ordering::SeqCst) + 1;
            *r.valid.lock().unwrap() = format!("at-{n}");
            j(json!({
                "access_token": format!("at-{n}"),
                "token_type": "Bearer",
                "expires_in": 3600,
                "refresh_token": format!("rt-{n}"),
            }))
            .into_response()
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

pub(super) async fn serve(router: Router) -> u16 {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(l, router).await });
    port
}

pub(super) async fn fake_remote() -> Arc<Remote> {
    let remote = Arc::new(Remote::default());
    let rport = serve(
        Router::new()
            .fallback(remote_handler)
            .with_state(Arc::clone(&remote)),
    )
    .await;
    *remote.base.lock().unwrap() = format!("http://127.0.0.1:{rport}");
    remote
}

pub(super) fn j(v: Value) -> j_::Json {
    j_::Json(v)
}

pub(super) mod j_ {
    use axum::response::{IntoResponse, Response};

    pub struct Json(pub serde_json::Value);

    impl IntoResponse for Json {
        fn into_response(self) -> Response {
            ([("content-type", "application/json")], self.0.to_string()).into_response()
        }
    }
}
