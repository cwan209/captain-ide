// Test helpers outside #[test] fns are not covered by clippy.toml's allow-*-in-tests.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::many_single_char_names,
    clippy::too_many_lines,
    clippy::format_push_string
)]

//! The browser shell over real TCP: Host, Origin and cookie checks, the login link, static files
//! with their CSP nonce, the WebSocket carrying protocol frames, sign-out closing open sockets,
//! the confirm page granting one destructive call, and routes added with `Registry::http`.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use axum::routing::{get, post};
use captain_daemon::{Daemon, DaemonConfig, Domain, Outcome, Registry, Runtime};
use captain_protocol::frame::{FrameDecoder, encode_frame};
use captain_protocol::{CaptainError, PROTOCOL_VERSION};
use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UnixStream};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::http::HeaderValue;

/// A routes-only domain, as L4b's connectors will add /oauth/callback and /mcp/<name>.
struct Routes;

impl Domain for Routes {
    fn name(&self) -> &'static str {
        "routes"
    }
    fn register(self: Arc<Self>, reg: &mut Registry) -> Result<(), CaptainError> {
        reg.http(
            axum::Router::new()
                .route("/oauth/callback", get(|| async { "callback ok" }))
                .route("/mcp/{name}", post(|| async { "proxied" })),
        );
        Ok(())
    }
}

struct Running {
    _home: tempfile::TempDir,
    rt: Arc<Runtime>,
    task: tokio::task::JoinHandle<Result<Outcome, CaptainError>>,
}

async fn start() -> Running {
    let dir = tempfile::tempdir().unwrap();
    let ui = dir.path().join("ui");
    std::fs::create_dir_all(ui.join("assets")).unwrap();
    std::fs::write(
        ui.join("index.html"),
        "<meta name=\"csp-nonce\" content=\"__CAPTAIN_CSP_NONCE__\"><p>__CAPTAIN_BUILD_HASH__</p>",
    )
    .unwrap();
    std::fs::write(ui.join("assets/app.js"), "console.log(1)").unwrap();
    std::fs::write(dir.path().join("secret.txt"), "secret").unwrap();
    let cfg = DaemonConfig::from_vars(
        [
            (
                "CAPTAIN_HOME",
                dir.path().join("home").display().to_string(),
            ),
            ("CAPTAIN_TEST", "1".into()),
            ("CAPTAIN_WEB_PORT", "0".into()),
            ("CAPTAIN_BUILD_HASH", "b123".into()),
            ("CAPTAIN_UI_DIR", ui.display().to_string()),
        ]
        .map(|(k, v)| (k.to_owned(), v)),
        Path::new("/"),
    )
    .unwrap();
    let rt = Runtime::new(cfg, captain_daemon::clock::Clock::system()).unwrap();
    let mut daemon = Daemon::new(Arc::clone(&rt));
    daemon.add(Arc::new(Routes));
    let task = tokio::spawn(daemon.serve());
    for _ in 0..3000 {
        if rt.phase() == captain_daemon::Phase::Ready {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(rt.web_port().is_some(), "web server listening");
    Running {
        _home: dir,
        rt,
        task,
    }
}

impl Running {
    fn port(&self) -> u16 {
        self.rt.web_port().unwrap()
    }

    fn confirm_port(&self) -> u16 {
        self.rt.web_ports().unwrap().confirm_port.unwrap()
    }

    /// One call over the Unix socket as the user.
    async fn call(&self, method: &str, params: Value) -> Value {
        let mut sock = UnixStream::connect(&self.rt.config.socket_path)
            .await
            .unwrap();
        let key = std::fs::read_to_string(&self.rt.config.user_key_path).unwrap();
        let mut frames = vec![
            json!({"t": "hello", "protocol": PROTOCOL_VERSION, "buildHash": "t",
                "client": {"kind": "cli", "version": "0"}, "mode": "control",
                "credential": {"kind": "user", "key": key.trim()}}),
            json!({"t": "req", "id": 1, "method": method, "params": params}),
        ];
        for f in frames.drain(..) {
            sock.write_all(&encode_frame(&f).unwrap()).await.unwrap();
        }
        let mut dec = FrameDecoder::default();
        let mut buf = [0u8; 8192];
        loop {
            while let Some(m) = dec.next_message().unwrap() {
                if m["t"] == "res" {
                    return m;
                }
            }
            let n = sock.read(&mut buf).await.unwrap();
            assert!(n > 0, "socket closed");
            dec.feed(&buf[..n]);
        }
    }

    /// Signs in; returns the cookie (`name=value`) and the WebSocket token from the redirect.
    async fn login(&self) -> (String, String) {
        let res = self.call("web.login", json!({})).await;
        let url = res["result"]["url"].as_str().unwrap().to_owned();
        let path = url.split_once(&format!(":{}", self.port())).unwrap().1;
        let r = http(self.port(), "GET", path, &[]).await;
        assert_eq!(r.status, 303, "{}", r.raw);
        let token = r
            .header("location")
            .unwrap()
            .strip_prefix("/#captain-ws-token=")
            .unwrap()
            .to_owned();
        assert!(token.len() >= 40, "{token}");
        let set = r.header("set-cookie").unwrap().to_owned();
        assert!(set.contains("HttpOnly; SameSite=Strict; Path=/"), "{set}");
        let cookie = set.split(';').next().unwrap().to_owned();
        assert!(
            !cookie.contains(&token),
            "the cookie does not carry the token"
        );
        // The code works once.
        assert_eq!(http(self.port(), "GET", path, &[]).await.status, 401);
        (cookie, token)
    }

    async fn login_cookie(&self) -> String {
        self.login().await.0
    }

    async fn stop(self) {
        self.rt.shutdown.cancel();
        assert_eq!(self.task.await.unwrap().unwrap(), Outcome::Stopped);
    }
}

struct Http {
    status: u16,
    raw: String,
    body: String,
}

impl Http {
    fn header(&self, name: &str) -> Option<&str> {
        self.raw.lines().skip(1).find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case(name).then(|| v.trim())
        })
    }
}

async fn http_host(
    port: u16,
    host: &str,
    method: &str,
    path: &str,
    extra: &[(&str, &str)],
) -> Http {
    let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n");
    for (k, v) in extra {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    s.write_all(req.as_bytes()).await.unwrap();
    let mut out = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), s.read_to_end(&mut out))
        .await
        .unwrap()
        .unwrap();
    let raw = String::from_utf8_lossy(&out).into_owned();
    let status = raw.split(' ').nth(1).unwrap().parse().unwrap();
    let body = raw
        .split_once("\r\n\r\n")
        .map(|x| x.1.to_owned())
        .unwrap_or_default();
    Http { status, raw, body }
}

async fn http(port: u16, method: &str, path: &str, extra: &[(&str, &str)]) -> Http {
    http_host(port, &format!("127.0.0.1:{port}"), method, path, extra).await
}

#[tokio::test]
async fn static_ui_needs_a_login_link() {
    let d = start().await;
    let p = d.port();
    assert_eq!(
        http_host(p, "evil.example:80", "GET", "/", &[])
            .await
            .status,
        421
    );
    assert_eq!(http(p, "GET", "/", &[]).await.status, 401);
    assert_eq!(http(p, "GET", "/auth?code=nope", &[]).await.status, 401);
    let cookie = d.login_cookie().await;
    let c = [("Cookie", cookie.as_str())];
    // The cookie is named after the port; another daemon's cookie does not count.
    let other = cookie.replacen(&format!("_{p}="), "_1=", 1);
    assert_eq!(http(p, "GET", "/", &[("Cookie", &other)]).await.status, 401);

    let page = http(p, "GET", "/", &c).await;
    assert_eq!(page.status, 200, "{}", page.raw);
    let csp = page.header("content-security-policy").unwrap();
    let nonce = csp
        .split("'nonce-")
        .nth(1)
        .unwrap()
        .split('\'')
        .next()
        .unwrap();
    assert!(
        page.body.contains(&format!("content=\"{nonce}\"")),
        "{}",
        page.body
    );
    assert!(page.body.contains("<p>b123</p>"));
    assert_eq!(page.header("x-content-type-options"), Some("nosniff"));
    assert_eq!(page.header("cache-control"), Some("no-store"));
    assert!(page.header("access-control-allow-origin").is_none());

    let js = http(p, "GET", "/assets/app.js", &c).await;
    assert_eq!(js.status, 200);
    assert_eq!(
        js.header("content-type"),
        Some("text/javascript; charset=utf-8")
    );
    // Client-side routes get the app; missing files with an extension do not.
    assert!(
        http(p, "GET", "/connectors", &c)
            .await
            .body
            .contains("csp-nonce")
    );
    // A task path goes to the app's task route (#349).
    let task = http(p, "GET", "/tasks/t_1234", &c).await;
    assert_eq!(task.status, 303);
    assert_eq!(task.header("location"), Some("/#/task/t_1234"));
    assert_eq!(http(p, "GET", "/missing.js", &c).await.status, 404);
    // Nothing outside the UI directory.
    assert_eq!(http(p, "GET", "/..%2fsecret.txt", &c).await.status, 404);
    assert_eq!(http(p, "GET", "/%2e%2e/secret.txt", &c).await.status, 404);
    assert_eq!(http(p, "POST", "/", &c).await.status, 405);
    d.stop().await;
}

#[tokio::test]
async fn domain_routes_sit_behind_the_host_check() {
    let d = start().await;
    let p = d.port();
    let r = http(p, "GET", "/oauth/callback?state=x", &[]).await;
    assert_eq!((r.status, r.body.as_str()), (200, "callback ok"));
    assert_eq!(
        http_host(p, "evil.example", "GET", "/oauth/callback", &[])
            .await
            .status,
        421
    );
    assert_eq!(
        http(p, "POST", "/mcp/jira", &[("Content-Length", "0")])
            .await
            .status,
        200
    );
    let from_page = http(
        p,
        "POST",
        "/mcp/jira",
        &[("Content-Length", "0"), ("Origin", "http://evil.example")],
    )
    .await;
    assert_eq!(from_page.status, 403);
    d.stop().await;
}

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>;

/// A WebSocket as the UI opens it: `captain.v1` plus the token, when there is one.
async fn ws(
    port: u16,
    origin: Option<&str>,
    cookie: Option<&str>,
    token: Option<&str>,
) -> Result<Ws, u16> {
    let protocols = token.map(|t| format!("captain.v1, captain-token.{t}"));
    ws_with(port, origin, cookie, protocols.as_deref()).await
}

/// `protocols`: the Sec-WebSocket-Protocol header as sent.
async fn ws_with(
    port: u16,
    origin: Option<&str>,
    cookie: Option<&str>,
    protocols: Option<&str>,
) -> Result<Ws, u16> {
    let mut req = format!("ws://127.0.0.1:{port}/ws")
        .into_client_request()
        .unwrap();
    if let Some(o) = origin {
        req.headers_mut()
            .insert("origin", HeaderValue::from_str(o).unwrap());
    }
    if let Some(c) = cookie {
        req.headers_mut()
            .insert("cookie", HeaderValue::from_str(c).unwrap());
    }
    if let Some(p) = protocols {
        req.headers_mut()
            .insert("sec-websocket-protocol", HeaderValue::from_str(p).unwrap());
    }
    match tokio_tungstenite::connect_async(req).await {
        Ok((s, res)) => {
            // Only captain.v1 is echoed; the token never comes back.
            assert_eq!(
                res.headers()
                    .get("sec-websocket-protocol")
                    .and_then(|v| v.to_str().ok()),
                Some("captain.v1")
            );
            Ok(s)
        }
        Err(tokio_tungstenite::tungstenite::Error::Http(r)) => Err(r.status().as_u16()),
        Err(e) => panic!("{e}"),
    }
}

async fn ws_send(s: &mut Ws, frame: &Value) {
    s.send(Message::Binary(encode_frame(frame).unwrap().into()))
        .await
        .unwrap();
}

/// The next protocol frame; one WebSocket message carries exactly one frame.
async fn ws_recv(s: &mut Ws) -> Result<Value, Option<u16>> {
    loop {
        let m = tokio::time::timeout(Duration::from_secs(5), s.next())
            .await
            .unwrap();
        match m {
            Some(Ok(Message::Binary(b))) => {
                let mut dec = FrameDecoder::default();
                dec.feed(&b);
                let f = dec.next_message().unwrap().unwrap();
                assert!(dec.next_message().unwrap().is_none());
                return Ok(f);
            }
            Some(Ok(Message::Close(c))) => return Err(c.map(|c| u16::from(c.code))),
            Some(Ok(_)) => {}
            Some(Err(_)) | None => return Err(None),
        }
    }
}

async fn ws_hello(s: &mut Ws) {
    // The cookie authenticates; the hello's credential is ignored.
    ws_send(
        s,
        &json!({"t": "hello", "protocol": PROTOCOL_VERSION, "buildHash": "t",
        "client": {"kind": "browser", "version": "0"}, "mode": "control"}),
    )
    .await;
    assert_eq!(ws_recv(s).await.unwrap()["t"], "welcome");
}

async fn ws_call(s: &mut Ws, id: u64, method: &str, params: Value, opts: Value) -> Value {
    ws_send(
        s,
        &json!({"t": "req", "id": id, "method": method, "params": params, "opts": opts}),
    )
    .await;
    loop {
        let f = ws_recv(s).await.unwrap();
        if f["t"] == "res" && f["id"] == id {
            return f;
        }
    }
}

#[tokio::test]
async fn websocket_checks_origin_and_cookie_and_signs_out() {
    let d = start().await;
    let p = d.port();
    let own = format!("http://127.0.0.1:{p}");
    let (cookie, token) = d.login().await;
    let (c, t) = (Some(cookie.as_str()), Some(token.as_str()));
    assert_eq!(ws(p, None, c, t).await.err(), Some(403));
    assert_eq!(
        ws(p, Some("http://evil.example"), c, t).await.err(),
        Some(403)
    );
    assert_eq!(
        ws(p, Some(&format!("http://localhost:{p}")), c, t)
            .await
            .err(),
        Some(403)
    );
    assert_eq!(ws(p, Some(&own), None, t).await.err(), Some(401));

    let mut s = ws(p, Some(&own), c, t).await.unwrap();
    ws_hello(&mut s).await;
    let who = ws_call(&mut s, 1, "system.whoami", json!({}), json!({})).await;
    assert_eq!(who["result"]["kind"], "user", "{who}");

    // Text frames are not part of the protocol.
    let mut tx = ws(p, Some(&own), c, t).await.unwrap();
    tx.send(Message::Text("{}".into())).await.unwrap();
    assert_eq!(ws_recv(&mut tx).await.err(), Some(Some(1003)));

    let out = d.call("web.logout", json!({})).await;
    assert_eq!(out["result"]["revoked"], 1);
    assert_eq!(ws_recv(&mut s).await.err(), Some(Some(4401)));
    assert_eq!(ws(p, Some(&own), c, t).await.err(), Some(401));
    d.stop().await;
}

/// The cookie reaches every server on 127.0.0.1 the browser visits (cookies ignore ports), so
/// one that a task runs can replay it with any Origin it likes. Without the token, which only the
/// daemon's own origin ever saw, that opens nothing.
#[tokio::test]
async fn websocket_needs_the_sessions_own_token_not_just_the_cookie() {
    let d = start().await;
    let p = d.port();
    let own = format!("http://127.0.0.1:{p}");
    let (cookie, token) = d.login().await;
    let (other_cookie, other_token) = d.login().await;
    let c = Some(cookie.as_str());

    // Valid cookie, no token at all.
    assert_eq!(ws(p, Some(&own), c, None).await.err(), Some(401));
    assert_eq!(
        ws_with(p, Some(&own), c, Some("captain.v1")).await.err(),
        Some(401)
    );
    // The token without captain.v1, or twice.
    assert_eq!(
        ws_with(p, Some(&own), c, Some(&format!("captain-token.{token}")))
            .await
            .err(),
        Some(401)
    );
    assert_eq!(
        ws_with(
            p,
            Some(&own),
            c,
            Some(&format!(
                "captain.v1, captain-token.{token}, captain-token.{other_token}"
            ))
        )
        .await
        .err(),
        Some(401)
    );
    // Wrong token; the cookie's own value as the token.
    assert_eq!(ws(p, Some(&own), c, Some("wrong")).await.err(), Some(401));
    let session = cookie.split_once('=').unwrap().1;
    assert_eq!(ws(p, Some(&own), c, Some(session)).await.err(), Some(401));
    // Another session's token.
    assert_eq!(
        ws(p, Some(&own), c, Some(&other_token)).await.err(),
        Some(401)
    );
    assert_eq!(
        ws(p, Some(&own), Some(&other_cookie), Some(&token))
            .await
            .err(),
        Some(401)
    );
    // The page served with the cookie does not carry the token.
    let page = http(p, "GET", "/", &[("Cookie", cookie.as_str())]).await;
    assert_eq!(page.status, 200);
    assert!(!page.raw.contains(&token));

    // Cookie and its own token.
    let mut s = ws(p, Some(&own), c, Some(&token)).await.unwrap();
    ws_hello(&mut s).await;
    let mut o = ws(p, Some(&own), Some(&other_cookie), Some(&other_token))
        .await
        .unwrap();
    ws_hello(&mut o).await;
    d.stop().await;
}

#[tokio::test]
async fn confirm_page_grants_exactly_one_call() {
    let d = start().await;
    let p = d.port();
    let cp = d.confirm_port();
    assert_ne!(p, cp);
    let own = format!("http://127.0.0.1:{p}");
    let (cookie, token) = d.login().await;
    let mut s = ws(p, Some(&own), Some(&cookie), Some(&token))
        .await
        .unwrap();
    ws_hello(&mut s).await;

    let params = json!({"id": "t_0123abcd", "force": true});
    let confirmed = json!({"confirmed": true});
    // `confirmed` from the page alone is not trusted.
    let r = ws_call(&mut s, 1, "task.delete", params.clone(), confirmed.clone()).await;
    assert_eq!(r["error"]["code"], "confirm_required", "{r}");

    let started = ws_call(
        &mut s,
        2,
        "web.confirmStart",
        json!({
        "method": "task.delete", "params": params, "title": "Delete <b>t</b>",
        "body": "all of it", "action": "Delete"}),
        json!({}),
    )
    .await;
    let url = started["result"]["url"].as_str().unwrap().to_owned();
    let id = started["result"]["id"].as_str().unwrap().to_owned();
    assert_eq!(url, format!("http://127.0.0.1:{cp}/confirm/{id}"));
    let path = format!("/confirm/{id}");
    let c = [("Cookie", cookie.as_str())];

    assert_eq!(http(cp, "GET", &path, &[]).await.status, 401);
    assert_eq!(
        http_host(cp, &format!("127.0.0.1:{p}"), "GET", &path, &c)
            .await
            .status,
        421
    );
    let page = http(cp, "GET", &path, &c).await;
    assert_eq!(page.status, 200);
    assert!(
        page.body.contains("Delete &lt;b&gt;t&lt;/b&gt;"),
        "page text is escaped"
    );
    assert!(page.body.contains("t_0123abcd"));
    assert_eq!(page.header("x-frame-options"), Some("DENY"));
    assert!(
        page.header("content-security-policy")
            .unwrap()
            .starts_with("default-src 'none'")
    );
    let token = page
        .body
        .split("name=\"token\" value=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap()
        .to_owned();

    let own_cp = format!("http://127.0.0.1:{cp}");
    let form = format!("token={token}&decision=yes");
    let post = |origin: String, body: String| {
        let cookie = cookie.clone();
        let path = path.clone();
        let len = body.len().to_string();
        async move {
            let mut s = TcpStream::connect(("127.0.0.1", cp)).await.unwrap();
            let req = format!(
                "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{cp}\r\nConnection: close\r\nCookie: {cookie}\r\nOrigin: {origin}\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {len}\r\n\r\n{body}"
            );
            s.write_all(req.as_bytes()).await.unwrap();
            let mut out = Vec::new();
            s.read_to_end(&mut out).await.unwrap();
            String::from_utf8_lossy(&out)
                .split(' ')
                .nth(1)
                .unwrap()
                .parse::<u16>()
                .unwrap()
        }
    };
    // The app's own origin is a different origin.
    assert_eq!(post(own.clone(), form.clone()).await, 403);
    assert_eq!(
        post(own_cp.clone(), "token=wrong&decision=yes".to_owned()).await,
        410
    );
    assert_eq!(post(own_cp.clone(), form.clone()).await, 200);
    assert_eq!(
        post(own_cp.clone(), form.clone()).await,
        410,
        "answered once"
    );

    let st = ws_call(&mut s, 3, "web.confirmStatus", json!({"id": id}), json!({})).await;
    assert_eq!(st["result"]["state"], "confirmed");
    // Other params are not covered.
    let other = ws_call(
        &mut s,
        4,
        "task.delete",
        json!({"id": "t_0123abce"}),
        confirmed.clone(),
    )
    .await;
    assert_eq!(other["error"]["code"], "confirm_required");
    // The granted call gets past confirmation (no tasks domain here, so it stops at the handler).
    let granted = ws_call(
        &mut s,
        5,
        "task.delete",
        json!({"force": true, "id": "t_0123abcd"}),
        confirmed.clone(),
    )
    .await;
    assert!(
        granted["error"]["message"]
            .as_str()
            .unwrap()
            .contains("not implemented"),
        "{granted}"
    );
    let again = ws_call(&mut s, 6, "task.delete", params, confirmed).await;
    assert_eq!(
        again["error"]["code"], "confirm_required",
        "one yes, one call"
    );
    d.stop().await;
}
