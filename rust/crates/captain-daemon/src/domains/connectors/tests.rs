//! Connectors against a real fake remote on loopback.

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

mod proxy;
mod remote;
mod sign_in;

use proxy::{proxy_port, through};
use remote::{Remote, fake_remote, form, j, serve};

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
