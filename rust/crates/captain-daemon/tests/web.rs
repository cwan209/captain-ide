// Test helpers outside #[test] fns are not covered by clippy.toml's allow-*-in-tests.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::many_single_char_names,
    clippy::too_many_lines,
    clippy::format_push_string
)]

//! The local HTTP port over real TCP: Host and Origin checks, routes added with `Registry::http`,
//! and what is left where the browser version was.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use axum::routing::{get, post};
use captain_daemon::{Daemon, DaemonConfig, Domain, Outcome, Registry, Runtime};
use captain_protocol::frame::{FrameDecoder, encode_frame};
use captain_protocol::{CaptainError, PROTOCOL_VERSION};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UnixStream};

/// A routes-only domain, as the connectors add /oauth/callback and /mcp/<name>.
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
    let cfg = DaemonConfig::from_vars(
        [
            (
                "CAPTAIN_HOME",
                dir.path().join("home").display().to_string(),
            ),
            ("CAPTAIN_TEST", "1".into()),
            ("CAPTAIN_WEB_PORT", "0".into()),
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

/// The protocol still lists `web.*`, and old bookmarks still point here: both say what happened.
#[tokio::test]
async fn the_browser_version_is_gone() {
    let d = start().await;
    let p = d.port();
    let page = http(p, "GET", "/", &[]).await;
    assert_eq!(page.status, 404, "{}", page.raw);
    assert!(page.body.contains("no browser version"), "{}", page.body);
    assert_eq!(page.header("x-content-type-options"), Some("nosniff"));
    assert!(page.header("access-control-allow-origin").is_none());
    for path in ["/auth?code=x", "/ws"] {
        assert_eq!(http(p, "GET", path, &[]).await.status, 404, "{path}");
    }
    let r = d.call("web.login", json!({})).await;
    assert_eq!(r["error"]["code"], "not_found", "{r}");
    d.stop().await;
}
