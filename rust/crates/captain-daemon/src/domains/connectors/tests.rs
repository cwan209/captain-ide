//! Ported from packages/daemon/test/connectors.test.ts, against a real fake remote on loopback.

use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use captain_protocol::Role;
use serde_json::json;
use url::Url;

use super::files::atomic_write;
use super::*;

mod sign_in;

#[derive(Debug, Clone)]
struct Seen {
    path: String,
    method: String,
    auth: Option<String>,
    body: String,
}

#[derive(Debug, Default)]
struct Remote {
    base: Mutex<String>,
    calls: Mutex<Vec<Seen>>,
    issued: AtomicU32,
    valid: Mutex<String>,
    refuse_initialize: AtomicBool,
    drop_stream: AtomicBool,
    /// A misbehaving authorization server: "http-token", "redirect-token" or "huge-register";
    /// for refreshes only: "ended", "down", "slow" or "slow-ended".
    oauth_quirk: Mutex<String>,
}

impl Remote {
    fn base(&self) -> String {
        self.base.lock().unwrap().clone()
    }
    fn mcp(&self) -> String {
        format!("{}/v2/mcp", self.base())
    }
    fn calls(&self, path: &str) -> Vec<Seen> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.path == path)
            .cloned()
            .collect()
    }
    fn refreshes(&self) -> usize {
        self.calls("/as/token")
            .iter()
            .filter(|c| {
                form(&c.body).get("grant_type").map(String::as_str) == Some("refresh_token")
            })
            .count()
    }
}

fn form(body: &str) -> HashMap<String, String> {
    url::form_urlencoded::parse(body.as_bytes())
        .into_owned()
        .collect()
}

fn mcp_route(r: &Remote, auth: Option<&str>, body: &str, base: &str) -> Response {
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

async fn remote_handler(State(r): State<Arc<Remote>>, req: Request) -> Response {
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

async fn serve(router: Router) -> u16 {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(l, router).await });
    port
}

fn http() -> reqwest::Client {
    reqwest::Client::builder().no_proxy().build().unwrap()
}

struct T {
    _home: tempfile::TempDir,
    home: PathBuf,
    remote: Arc<Remote>,
    clock: Clock,
    port: Arc<Mutex<Option<u16>>>,
    svc: Arc<Connectors>,
}

async fn fake_remote() -> Arc<Remote> {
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

async fn setup() -> T {
    let remote = fake_remote().await;
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().to_path_buf();
    let clock = Clock::fixed(1_000_000);
    let port = Arc::new(Mutex::new(Some(4321)));
    let p2 = Arc::clone(&port);
    let svc = Connectors::new(
        home.clone(),
        clock.clone(),
        http(),
        oauth::Remote::new(reqwest::Client::builder().no_proxy()).unwrap(),
        Box::new(move || *p2.lock().unwrap()),
        Box::new(|t| match t {
            "tok-captain" => Some(Role::Captain),
            "tok-worker" => Some(Role::Worker),
            _ => None,
        }),
    );
    T {
        _home: dir,
        home,
        remote,
        clock,
        port,
        svc,
    }
}

fn add(t: &T, name: &str) {
    t.svc
        .add(AddParams {
            name: name.into(),
            url: t.remote.mcp(),
            roles: vec![AgentRole::Captain],
            auto_approve: None,
            client_id: None,
            scopes: None,
        })
        .unwrap();
}

fn query(u: &str) -> HashMap<String, String> {
    Url::parse(u).unwrap().query_pairs().into_owned().collect()
}

fn cb(state: &str, code: &str) -> HashMap<String, String> {
    HashMap::from([("state".into(), state.into()), ("code".into(), code.into())])
}

async fn sign_in(t: &T) -> (HashMap<String, String>, CallbackPage) {
    add(t, "atl");
    let login = t.svc.login("atl").await.unwrap();
    let q = query(&login.authorize_url);
    let page = t.svc.callback(&cb(&q["state"], "the-code")).await;
    (q, page)
}

async fn proxy_port(t: &T) -> u16 {
    serve(router(&t.svc)).await
}

fn first(t: &T) -> Connector {
    t.svc.list().into_iter().next().unwrap()
}

#[tokio::test]
async fn sign_in_discovers_registers_and_keeps_tokens_secret() {
    let t = setup().await;
    let (q, page) = sign_in(&t).await;
    assert_eq!(q["client_id"], "cid-1");
    assert_eq!(q["code_challenge_method"], "S256");
    assert_eq!(q["redirect_uri"], "http://127.0.0.1:4321/oauth/callback");
    assert_eq!(q["resource"], t.remote.mcp());
    assert_eq!(page.status, 200, "{}", page.text);
    let c = first(&t);
    assert_eq!((c.state, c.last_error), ("connected", None));
    assert!(c.expires_at.is_some());
    let token = t.remote.calls("/as/token");
    let f = form(&token[0].body);
    assert_eq!(f["grant_type"], "authorization_code");
    assert!(f["code_verifier"].len() > 40);
    let secret = t.home.join("secrets/connectors/atl.json");
    let mode = std::fs::metadata(&secret).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let dir_mode = std::fs::metadata(t.home.join("secrets/connectors"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(dir_mode & 0o777, 0o700);
    assert!(
        !std::fs::read_to_string(t.home.join("connectors.json"))
            .unwrap()
            .contains("at-1")
    );
}

#[tokio::test]
async fn unknown_or_reused_state_is_refused() {
    let t = setup().await;
    add(&t, "atl");
    assert_eq!(t.svc.callback(&cb("x", "c")).await.status, 400);
    let q = query(&t.svc.login("atl").await.unwrap().authorize_url);
    assert_eq!(t.svc.callback(&cb(&q["state"], "c")).await.status, 200);
    assert_eq!(t.svc.callback(&cb(&q["state"], "c")).await.status, 400);
}

#[tokio::test]
async fn pasted_address_completes_a_sign_in_from_another_device() {
    let t = setup().await;
    add(&t, "atl");
    let q = query(&t.svc.login("atl").await.unwrap().authorize_url);
    let e = t
        .svc
        .complete("http://127.0.0.1:4321/elsewhere?code=c")
        .await
        .unwrap_err();
    assert!(e.body.message.contains("oauth/callback"));
    let landed = format!(
        "http://127.0.0.1:4321/oauth/callback?code=the-code&state={}",
        q["state"]
    );
    assert_eq!(t.svc.complete(&landed).await.unwrap().state, "connected");
    // Pasted again, or after the browser already reached the daemon: already signed in.
    assert_eq!(t.svc.complete(&landed).await.unwrap().state, "connected");
    let e = t
        .svc
        .complete("http://127.0.0.1:4321/oauth/callback?code=c&state=nope")
        .await
        .unwrap_err();
    assert!(e.body.message.contains("unknown"), "{}", e.body.message);
}

#[tokio::test]
async fn hand_registered_client_uses_its_id_secret_file_and_scopes() {
    let t = setup().await;
    std::fs::create_dir_all(t.home.join("secrets/connectors")).unwrap();
    std::fs::write(t.home.join("secrets/connectors/sl.client-secret"), "shh\n").unwrap();
    t.svc
        .add(AddParams {
            name: "sl".into(),
            url: t.remote.mcp(),
            roles: vec![AgentRole::Captain],
            auto_approve: None,
            client_id: Some("app.1".into()),
            scopes: Some(vec!["a:read".into(), "b".into()]),
        })
        .unwrap();
    let q = query(&t.svc.login("sl").await.unwrap().authorize_url);
    assert_eq!(q["client_id"], "app.1");
    assert_eq!(q["scope"], "a:read b");
    assert!(t.remote.calls("/as/register").is_empty());
    assert_eq!(
        t.svc.callback(&cb(&q["state"], "the-code")).await.status,
        200
    );
    let f = form(&t.remote.calls("/as/token")[0].body);
    assert_eq!(f["client_secret"], "shh");
}

#[tokio::test]
async fn refused_mcp_shows_and_a_good_call_clears_it() {
    let t = setup().await;
    t.remote.refuse_initialize.store(true, Ordering::SeqCst);
    sign_in(&t).await;
    let c = first(&t);
    assert_eq!(c.state, "error");
    assert!(
        c.last_error
            .as_deref()
            .unwrap()
            .contains("App is not enabled for MCP")
    );
    // Still offered to agents, so turning the setting on needs no new sign-in.
    let servers = t.svc.servers_for(Role::Captain, "tok-captain");
    assert_eq!(servers.keys().collect::<Vec<_>>(), vec!["atl"]);
    t.remote.refuse_initialize.store(false, Ordering::SeqCst);
    let port = proxy_port(&t).await;
    let r = http()
        .post(format!("http://127.0.0.1:{port}/mcp/atl"))
        .header("authorization", "Bearer tok-captain")
        .header("content-type", "application/json")
        .body(r#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let c = first(&t);
    assert_eq!((c.state, c.last_error), ("connected", None));
}

#[tokio::test]
async fn tools_ask_by_default_only_listed_ones_are_auto_approved() {
    let t = setup().await;
    sign_in(&t).await;
    assert!(first(&t).auto_approve.is_empty());
    assert!(t.svc.auto_approve_for(&["atl".into()]).is_empty());
    t.svc.set("atl", None, Some(vec!["search".into()])).unwrap();
    let m = t.svc.auto_approve_for(&["atl".into(), "gone".into()]);
    assert_eq!(m, BTreeMap::from([("atl".into(), vec!["search".into()])]));
    assert_eq!(first(&t).roles, vec![AgentRole::Captain]);
}

#[tokio::test]
async fn a_late_return_says_expired_and_a_new_login_clears_it() {
    let t = setup().await;
    add(&t, "atl");
    let q = query(&t.svc.login("atl").await.unwrap().authorize_url);
    t.clock.advance(31 * 60_000);
    let p = t.svc.callback(&cb(&q["state"], "c")).await;
    assert_eq!(p.status, 400);
    assert!(p.text.contains("expired"));
    let c = first(&t);
    assert_eq!(c.state, "error");
    assert!(c.last_error.unwrap().contains("expired"));
    t.svc.login("atl").await.unwrap();
    let c = first(&t);
    assert_eq!((c.state, c.last_error), ("needs_login", None));
}

#[tokio::test]
async fn agents_get_a_proxy_url_with_their_own_token_for_their_roles_only() {
    let t = setup().await;
    sign_in(&t).await;
    assert_eq!(
        Value::Object(t.svc.servers_for(Role::Captain, "tok-captain")),
        json!({ "atl": {
            "type": "http",
            "url": "http://127.0.0.1:4321/mcp/atl",
            "headers": { "Authorization": "Bearer tok-captain" },
        }})
    );
    assert!(t.svc.servers_for(Role::Worker, "tok-worker").is_empty());
    *t.port.lock().unwrap() = None;
    assert!(t.svc.servers_for(Role::Captain, "tok-captain").is_empty());
}

#[tokio::test]
async fn proxy_swaps_the_token_passes_the_session_and_checks_run_and_role() {
    let t = setup().await;
    sign_in(&t).await;
    let port = proxy_port(&t).await;
    let call = |token: &'static str| {
        http()
            .post(format!("http://127.0.0.1:{port}/mcp/atl"))
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "application/json")
            .header("cookie", "a=b")
            .body(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#)
            .send()
    };
    let ok = call("tok-captain").await.unwrap();
    assert_eq!(ok.status(), 200);
    assert_eq!(ok.headers()["mcp-session-id"], "sess-1");
    assert!(ok.headers().get("set-cookie").is_none());
    let up = t.remote.calls("/v2/mcp").pop().unwrap();
    assert_eq!(up.auth.as_deref(), Some("Bearer at-1"));
    assert_eq!(up.method, "POST");
    assert!(up.body.contains("tools/list"));
    assert_eq!(call("nope").await.unwrap().status(), 401);
    assert_eq!(call("tok-worker").await.unwrap().status(), 403);
    // A browser page must not drive an agent's connector.
    let from_page = http()
        .post(format!("http://127.0.0.1:{port}/mcp/atl"))
        .header("authorization", "Bearer tok-captain")
        .header("origin", "http://evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(from_page.status(), 403);
}

/// POSTs `body` through the proxy as the captain; (status, response body, upstream MCP calls).
async fn through(t: &T, port: u16, body: &str) -> (u16, Value, usize) {
    let before = t.remote.calls("/v2/mcp").len();
    let r = http()
        .post(format!("http://127.0.0.1:{port}/mcp/atl"))
        .header("authorization", "Bearer tok-captain")
        .header("content-type", "application/json")
        .body(body.to_owned())
        .send()
        .await
        .unwrap();
    let status = r.status().as_u16();
    let text = r.text().await.unwrap();
    let v = serde_json::from_str(&text).unwrap_or(Value::String(text));
    (status, v, t.remote.calls("/v2/mcp").len() - before)
}

#[tokio::test]
async fn proxy_runs_only_reads_and_auto_approved_tools() {
    let t = setup().await;
    sign_in(&t).await;
    t.svc
        .set("atl", None, Some(vec!["addComment".into()]))
        .unwrap();
    let port = proxy_port(&t).await;
    let call = |tool: &str, id: u32| {
        json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":tool,"arguments":{}}})
            .to_string()
    };

    // Not approved: a JSON-RPC error for that id, and the server never sees it.
    let (status, v, up) = through(&t, port, &call("post_message", 7)).await;
    assert_eq!((status, up), (200, 0));
    assert_eq!(v["id"], 7);
    assert_eq!(v["error"]["code"], -32001);
    assert!(
        v["error"]["message"]
            .as_str()
            .unwrap()
            .contains("post_message")
    );

    // Approved: forwarded.
    let (status, _, up) = through(&t, port, &call("addComment", 8)).await;
    assert_eq!((status, up), (200, 1));
    assert!(
        t.remote
            .calls("/v2/mcp")
            .pop()
            .unwrap()
            .body
            .contains("addComment")
    );

    // Only reads: forwarded too, whatever autoApprove says.
    let query = |sql: &str| {
        json!({"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"run_query","arguments":{"sql":sql}}})
            .to_string()
    };
    let resource = r#"{"jsonrpc":"2.0","id":8,"method":"resources/read","params":{"uri":"x"}}"#;
    for body in [call("search", 8), query("select 1"), resource.to_owned()] {
        assert_eq!(through(&t, port, &body).await.2, 1, "{body}");
    }
    assert_eq!(through(&t, port, &query("delete from t")).await.2, 0);

    // Names compare byte for byte.
    for name in ["AddComment", "ADDCOMMENT", " addComment", "addComment "] {
        let (_, v, up) = through(&t, port, &call(name, 9)).await;
        assert_eq!(
            (up, v["error"]["code"].as_i64()),
            (0, Some(-32001)),
            "{name}"
        );
    }

    // A batch hiding one unapproved call is refused whole.
    let batch = format!("[{},{}]", call("addComment", 1), call("post_message", 2));
    let (status, v, up) = through(&t, port, &batch).await;
    assert_eq!((status, up), (200, 0));
    assert_eq!(v.as_array().unwrap().len(), 2);
    assert_eq!(v[1]["id"], 2);
    assert!(
        v[0]["error"]["message"]
            .as_str()
            .unwrap()
            .contains("batch refused")
    );

    // A duplicate key cannot show the server a name other than the one checked.
    let dup = r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"post_message","name":"addComment"}}"#;
    let (_, _, up) = through(&t, port, dup).await;
    assert_eq!(up, 1);
    let sent: Value = serde_json::from_str(&t.remote.calls("/v2/mcp").pop().unwrap().body).unwrap();
    assert_eq!(sent["params"]["name"], "addComment");
    assert!(
        !t.remote
            .calls("/v2/mcp")
            .pop()
            .unwrap()
            .body
            .contains("post_message")
    );

    // Methods autoApprove cannot approve, unknown ones, and garbage never reach the server.
    for body in [
        r#"{"jsonrpc":"2.0","id":4,"method":"prompts/get","params":{"name":"x"}}"#,
        r#"{"jsonrpc":"2.0","id":4,"method":"Tools/Call","params":{"name":"addComment"}}"#,
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call"}"#,
        r#"{"jsonrpc":"2.0","method":"tools/call","params":{"name":"post_message"}}"#,
    ] {
        let (status, v, up) = through(&t, port, body).await;
        assert_eq!((status, up), (200, 0), "{body}");
        assert_eq!(v["error"]["code"], -32001, "{body}");
    }
    for body in ["not json", "[]", "{}", "[1]"] {
        let (status, _, up) = through(&t, port, body).await;
        assert_eq!(up, 0, "{body}");
        assert_ne!(status, 502, "{body}");
    }
}

#[tokio::test]
async fn proxy_passes_lifecycle_listing_notifications_and_answers() {
    let t = setup().await;
    sign_in(&t).await;
    let port = proxy_port(&t).await;
    for body in [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"ping"}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":"s-1","result":{"roots":[]}}"#,
        r#"[{"jsonrpc":"2.0","id":5,"method":"tools/list"},{"jsonrpc":"2.0","method":"notifications/initialized"}]"#,
    ] {
        let (status, _, up) = through(&t, port, body).await;
        assert_eq!((status, up), (200, 1), "{body}");
    }
    // Known notifications by their whole name only.
    for name in [
        "notifications/other",
        "notifications/../tools/call",
        "notifications/",
    ] {
        let body = json!({"jsonrpc": "2.0", "method": name, "params": {"name": "send"}});
        let (_, _, up) = through(&t, port, &body.to_string()).await;
        assert_eq!(up, 0, "{name}");
    }
    // No tool that writes is approved by default.
    let (_, v, up) = through(
        &t,
        port,
        r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"send"}}"#,
    )
    .await;
    assert_eq!((up, v["error"]["code"].as_i64()), (0, Some(-32001)));
}

/// What Claude Code sends when it connects to a remote MCP server over streamable HTTP, before
/// any tool runs: none of it may be refused (12/19: Luke's install logged refusals at every
/// Captain start).
#[tokio::test]
async fn a_claude_like_handshake_passes_untouched() {
    let t = setup().await;
    sign_in(&t).await;
    let port = proxy_port(&t).await;
    for body in [
        r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{"roots":{"listChanged":true},"elicitation":{}},"clientInfo":{"name":"claude-code","version":"2.1.0"}}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"prompts/list","params":{}}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"resources/list","params":{}}"#,
        r#"{"jsonrpc":"2.0","id":4,"method":"resources/templates/list","params":{}}"#,
        r#"{"jsonrpc":"2.0","id":5,"method":"tools/list","params":{"cursor":"c2"}}"#,
        r#"{"jsonrpc":"2.0","id":6,"method":"logging/setLevel","params":{"level":"info"}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/roots/list_changed"}"#,
        r#"{"jsonrpc":"2.0","id":"srv-1","result":{"roots":[{"uri":"file:///w"}]}}"#,
        r#"{"jsonrpc":"2.0","id":7,"method":"ping"}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":5}}"#,
    ] {
        let (status, _, up) = through(&t, port, body).await;
        assert_eq!((status, up), (200, 1), "{body}");
    }
}

#[tokio::test]
async fn proxy_refreshes_an_expiring_token_and_once_after_a_401() {
    let t = setup().await;
    sign_in(&t).await;
    let port = proxy_port(&t).await;
    let call = || {
        http()
            .post(format!("http://127.0.0.1:{port}/mcp/atl"))
            .header("authorization", "Bearer tok-captain")
            .body(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#)
            .send()
    };
    t.clock.advance(3_600_000);
    assert_eq!(call().await.unwrap().status(), 200);
    assert_eq!(t.remote.refreshes(), 1);
    *t.remote.valid.lock().unwrap() = "revoked".into();
    assert_eq!(call().await.unwrap().status(), 200);
    assert_eq!(t.remote.refreshes(), 2);
}

#[tokio::test]
async fn concurrent_calls_on_a_stale_token_refresh_once() {
    let t = setup().await;
    sign_in(&t).await;
    t.clock.advance(3_600_000);
    let (a, b, c) = tokio::join!(
        t.svc.access_token("atl", None),
        t.svc.access_token("atl", None),
        t.svc.access_token("atl", None)
    );
    assert_eq!(a.unwrap(), "at-2");
    assert_eq!((b.unwrap(), c.unwrap()), ("at-2".into(), "at-2".into()));
    assert_eq!(t.remote.refreshes(), 1);
}

#[tokio::test]
async fn a_dropped_stream_costs_that_call_not_the_daemon() {
    let t = setup().await;
    sign_in(&t).await;
    let port = proxy_port(&t).await;
    t.remote.drop_stream.store(true, Ordering::SeqCst);
    let call = || {
        http()
            .get(format!("http://127.0.0.1:{port}/mcp/atl"))
            .header("authorization", "Bearer tok-captain")
            .header("accept", "text/event-stream")
            .send()
    };
    let dropped = call().await.unwrap();
    assert_eq!(dropped.status(), 200);
    assert!(dropped.text().await.is_err());
    t.remote.drop_stream.store(false, Ordering::SeqCst);
    let next = call().await.unwrap();
    assert_eq!(next.status(), 200);
    assert!(next.text().await.unwrap().contains("jsonrpc"));
}

#[tokio::test]
async fn a_new_web_port_registers_the_client_again() {
    let t = setup().await;
    sign_in(&t).await;
    *t.port.lock().unwrap() = Some(5555);
    let q = query(&t.svc.login("atl").await.unwrap().authorize_url);
    assert_eq!(q["redirect_uri"], "http://127.0.0.1:5555/oauth/callback");
    assert_eq!(t.remote.calls("/as/register").len(), 2);
}

#[tokio::test]
async fn without_a_web_port_login_says_why() {
    let t = setup().await;
    add(&t, "atl");
    *t.port.lock().unwrap() = None;
    let e = t.svc.login("atl").await.unwrap_err();
    assert_eq!(e.code(), ErrorCode::DaemonUnavailable);
}

#[tokio::test]
async fn a_sign_in_that_cannot_start_is_remembered() {
    let t = setup().await;
    t.svc
        .add(AddParams {
            name: "gone".into(),
            url: "http://127.0.0.1:1/v2/mcp".into(),
            roles: vec![AgentRole::Captain],
            auto_approve: None,
            client_id: None,
            scopes: None,
        })
        .unwrap();
    let e = t.svc.login("gone").await.unwrap_err();
    assert!(
        e.body.message.contains("cannot find how"),
        "{}",
        e.body.message
    );
    let c = first(&t);
    assert_eq!(c.state, "error");
    assert_eq!(c.last_error.as_deref(), Some(e.body.message.as_str()));
}

#[tokio::test]
async fn remove_forgets_the_tokens() {
    let t = setup().await;
    sign_in(&t).await;
    assert!(t.svc.remove("atl").unwrap());
    assert!(t.svc.list().is_empty());
    assert!(!t.home.join("secrets/connectors/atl.json").exists());
    assert!(!t.svc.remove("atl").unwrap());
}

#[tokio::test]
async fn callback_route_answers_the_browser() {
    let t = setup().await;
    add(&t, "atl");
    let q = query(&t.svc.login("atl").await.unwrap().authorize_url);
    let port = proxy_port(&t).await;
    let r = http()
        .get(format!(
            "http://127.0.0.1:{port}/oauth/callback?state={}&code=the-code",
            q["state"]
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(
        r.text().await.unwrap(),
        "atl is connected. You can close this tab.\n"
    );
}

#[tokio::test]
async fn oauth_endpoints_must_be_https_off_this_machine() {
    let t = setup().await;
    *t.remote.oauth_quirk.lock().unwrap() = "http-token".into();
    add(&t, "atl");
    let e = t.svc.login("atl").await.unwrap_err();
    assert!(e.body.message.contains("https"), "{}", e.body.message);
    assert!(!t.home.join("secrets/connectors/atl.json").exists());

    // A secret file written before the check (or by hand) is checked at refresh too.
    t.remote.oauth_quirk.lock().unwrap().clear();
    sign_in_again(&t).await;
    let f = t.home.join("secrets/connectors/atl.json");
    let mut s: Value = serde_json::from_slice(&std::fs::read(&f).unwrap()).unwrap();
    s["authServer"]["token_endpoint"] = json!("http://auth.example.com/token");
    std::fs::write(&f, s.to_string()).unwrap();
    t.clock.advance(3_600_000);
    let e = t.svc.access_token("atl", None).await.unwrap_err();
    assert!(e.contains("https"), "{e}");
}

#[tokio::test]
async fn oauth_does_not_follow_redirects_or_read_huge_answers() {
    let t = setup().await;
    *t.remote.oauth_quirk.lock().unwrap() = "huge-register".into();
    add(&t, "atl");
    let e = t.svc.login("atl").await.unwrap_err();
    assert!(e.body.message.contains("larger than"), "{}", e.body.message);

    *t.remote.oauth_quirk.lock().unwrap() = "redirect-token".into();
    let q = query(&t.svc.login("atl").await.unwrap().authorize_url);
    let p = t.svc.callback(&cb(&q["state"], "the-code")).await;
    assert_eq!(p.status, 502, "{}", p.text);
    assert!(t.remote.calls("/elsewhere/token").is_empty());
}

#[test]
fn concurrent_atomic_writes_never_mix_or_leave_temp_files() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("atl.json");
    std::thread::scope(|s| {
        for i in 0..8u8 {
            let f = &f;
            s.spawn(move || {
                let body = vec![b'a' + i; 64 * 1024];
                for _ in 0..20 {
                    atomic_write(f, &body).unwrap();
                }
            });
        }
    });
    let got = std::fs::read(&f).unwrap();
    assert_eq!(got.len(), 64 * 1024);
    assert!(got.iter().all(|b| *b == got[0]), "two writers mixed");
    assert_eq!(
        std::fs::metadata(&f).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
    assert_eq!(left.len(), 1, "temp files left behind");
}

fn set_url(t: &T, url: &str) {
    let f = t.home.join("connectors.json");
    let mut v: Value = serde_json::from_slice(&std::fs::read(&f).unwrap()).unwrap();
    v["connectors"][0]["url"] = json!(url);
    std::fs::write(&f, v.to_string()).unwrap();
}

#[tokio::test]
async fn tokens_go_only_to_the_url_they_were_issued_for() {
    let t = setup().await;
    sign_in(&t).await;
    let secret: Value =
        serde_json::from_slice(&std::fs::read(t.home.join("secrets/connectors/atl.json")).unwrap())
            .unwrap();
    assert_eq!(secret["resource"], json!(t.remote.mcp()));
    let port = proxy_port(&t).await;

    // connectors.json now points elsewhere (a host that would take the token, even).
    let other = fake_remote().await;
    *other.valid.lock().unwrap() = "at-1".into();
    set_url(&t, &other.mcp());
    let (status, v, _) = through(&t, port, r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#).await;
    assert_eq!(status, 502);
    assert!(v.as_str().unwrap().contains("sign in again"), "{v}");
    assert!(other.calls.lock().unwrap().is_empty());
    // Nor a refresh carrying the new address as its resource.
    t.clock.advance(3_600_000);
    assert!(t.svc.access_token("atl", None).await.is_err());
    assert_eq!(t.remote.refreshes(), 0);
    assert!(other.calls.lock().unwrap().is_empty());
    let c = first(&t);
    assert_eq!(c.state, "error");
    assert!(c.last_error.unwrap().contains("sign in again"));

    // Signing in again binds the new address.
    let p = sign_in_again(&t).await;
    assert_eq!(p.status, 200, "{}", p.text);
    assert_eq!(other.calls("/as/register").len(), 1);
    let (status, _, _) = through(&t, port, r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#).await;
    assert_eq!(status, 200);
    // Discovery probe, handshake, the ping.
    assert_eq!(other.calls("/v2/mcp").len(), 3);
}

#[tokio::test]
async fn a_secret_from_before_the_binding_binds_on_first_use() {
    let t = setup().await;
    sign_in(&t).await;
    let f = t.home.join("secrets/connectors/atl.json");
    let mut s: Value = serde_json::from_slice(&std::fs::read(&f).unwrap()).unwrap();
    s.as_object_mut().unwrap().remove("resource");
    std::fs::write(&f, s.to_string()).unwrap();
    assert_eq!(t.svc.access_token("atl", None).await.unwrap(), "at-1");
    let s: Value = serde_json::from_slice(&std::fs::read(&f).unwrap()).unwrap();
    assert_eq!(s["resource"], json!(t.remote.mcp()));
    set_url(&t, "https://elsewhere.example/mcp");
    assert!(t.svc.access_token("atl", None).await.is_err());
}

#[test]
fn bad_connectors_json_entries_are_left_out_but_kept() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("connectors.json");
    let entry = |name: &str, url: &str, tool: &str| json!({"name": name, "url": url, "roles": ["worker"], "autoApprove": [tool]});
    let file = json!({"connectors": [
        entry("ok", "https://mcp.example.com/v1", "search"),
        entry("plain", "http://mcp.example.com/v1", "search"),
        entry("Bad Name", "https://mcp.example.com/v1", "search"),
        entry("tool", "https://mcp.example.com/v1", "post message"),
        entry("local", "http://127.0.0.1:9/mcp", "search"),
        entry("file", "file:///etc/passwd", "search"),
    ]});
    std::fs::write(&f, file.to_string()).unwrap();
    let svc = Connectors::new(
        dir.path().to_path_buf(),
        Clock::fixed(0),
        http(),
        oauth::Remote::new(reqwest::Client::builder().no_proxy()).unwrap(),
        Box::new(|| Some(1)),
        Box::new(|_| None),
    );
    let names: Vec<String> = svc.list().into_iter().map(|c| c.name).collect();
    assert_eq!(names, vec!["ok", "local"]);
    assert_eq!(
        svc.set("plain", None, None).unwrap_err().code(),
        ErrorCode::NotFound
    );
    // A change to a good entry keeps the bad ones in the file for the person to fix.
    svc.set("ok", Some(vec![AgentRole::Captain]), None).unwrap();
    let v: Value = serde_json::from_slice(&std::fs::read(&f).unwrap()).unwrap();
    assert_eq!(v["connectors"].as_array().unwrap().len(), 6);
}

/// `sign_in` for a connector already added.
async fn sign_in_again(t: &T) -> CallbackPage {
    let q = query(&t.svc.login("atl").await.unwrap().authorize_url);
    t.svc.callback(&cb(&q["state"], "the-code")).await
}

#[test]
fn connectors_json_written_by_ts_reads_and_round_trips() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("connectors.json"),
        r#"{"connectors":[{"name":"atl","url":"https://mcp.atlassian.com/v1/sse","roles":["captain","leader"],"autoApprove":["search"],"scopes":[],"lastError":null}]}"#,
    )
    .unwrap();
    let svc = Connectors::new(
        dir.path().to_path_buf(),
        Clock::fixed(0),
        http(),
        oauth::Remote::new(reqwest::Client::builder().no_proxy()).unwrap(),
        Box::new(|| None),
        Box::new(|_| None),
    );
    let c = svc.list();
    assert_eq!(c[0].roles, vec![AgentRole::Captain, AgentRole::Leader]);
    assert_eq!(c[0].state, "needs_login");
    svc.set("atl", Some(vec![AgentRole::Worker]), None).unwrap();
    let v: Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("connectors.json")).unwrap())
            .unwrap();
    assert_eq!(
        v,
        json!({"connectors":[{"name":"atl","url":"https://mcp.atlassian.com/v1/sse","roles":["worker"],"autoApprove":["search"],"scopes":[],"lastError":null}]})
    );
}

fn j(v: Value) -> j_::Json {
    j_::Json(v)
}

mod j_ {
    use axum::response::{IntoResponse, Response};

    pub struct Json(pub serde_json::Value);

    impl IntoResponse for Json {
        fn into_response(self) -> Response {
            ([("content-type", "application/json")], self.0.to_string()).into_response()
        }
    }
}

/// Through the dispatcher: params and results are checked against the protocol snapshot.
#[tokio::test]
async fn methods_through_the_dispatcher_match_the_snapshot() {
    use crate::caller::{Caller, UserKey};
    use crate::config::DaemonConfig;
    use crate::dispatch::Dispatcher;
    use crate::domain::CallOptions;
    use crate::runtime::{Phase, Runtime};
    use tokio_util::sync::CancellationToken;

    let t = setup().await;
    let cfg = DaemonConfig::from_vars(
        [("CAPTAIN_HOME".to_owned(), t.home.display().to_string())],
        &t.home,
    )
    .unwrap();
    let rt = Runtime::with_key(cfg, Clock::fixed(0), UserKey::from_secret("k"));
    rt.set_phase(Phase::Ready);
    let mut reg = Registry::default();
    reg.begin("connectors");
    Arc::clone(&t.svc).register(&mut reg).unwrap();
    let d = Dispatcher::new(rt, Arc::new(reg));
    let call = |method: &'static str, params: Value| {
        let d = d.clone();
        async move {
            d.dispatch(
                &Caller::user(),
                method,
                params,
                CallOptions::default(),
                CancellationToken::new(),
            )
            .await
        }
    };
    // Roles are optional, as the snapshot says: Captain gets it (the web UI's Add form sends none).
    let added = call(
        "connector.add",
        json!({"name": "jira", "url": "https://mcp.example.com/v1"}),
    )
    .await
    .unwrap();
    assert_eq!(added["connector"]["roles"], json!(["captain"]));
    assert_eq!(added["connector"]["state"], "needs_login");
    let e = call(
        "connector.add",
        json!({"name": "jira", "url": "https://mcp.example.com/v1", "roles": ["captain"]}),
    )
    .await
    .unwrap_err();
    assert_eq!(e.code, ErrorCode::Conflict);
    let set = call(
        "connector.set",
        json!({"name": "jira", "autoApprove": ["search"]}),
    )
    .await
    .unwrap();
    assert_eq!(set["connector"]["autoApprove"], json!(["search"]));
    let list = call("connector.list", json!({})).await.unwrap();
    assert_eq!(list["items"][0]["name"], "jira");
    // A signed-in connector reports when its token expires; the format must match the snapshot.
    sign_in(&t).await;
    let list = call("connector.list", json!({})).await.unwrap();
    assert!(list["items"][1]["expiresAt"].is_string(), "{list}");
    let e = call("connector.complete", json!({"url": "nonsense"}))
        .await
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Validation);
    let e = call("connector.remove", json!({"name": "jira"}))
        .await
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::ConfirmRequired);
    let removed = d
        .dispatch(
            &Caller::user(),
            "connector.remove",
            json!({"name": "jira"}),
            CallOptions {
                confirmed: true,
                ..CallOptions::default()
            },
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(removed, json!({"removed": true}));
}

#[tokio::test]
async fn the_password_in_an_address_stays_in_the_daemon() {
    let t = setup().await;
    add(&t, "jira");
    set_url(&t, "https://me:pw@127.0.0.1:1/sse?key=k1");
    let e = t.svc.login("jira").await.unwrap_err().body.message;
    let c = t.svc.list().remove(0);
    assert_eq!(c.url, "https://•••@127.0.0.1:1/sse?•••");
    for said in [e, c.last_error.unwrap()] {
        assert!(!said.contains("pw@") && !said.contains("k1"), "{said}");
    }
}
