//! Calls through the local proxy: whose token goes out, which tools run, what comes back.

use super::*;

pub(super) async fn proxy_port(t: &T) -> u16 {
    serve(router(&t.svc)).await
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
pub(super) async fn through(t: &T, port: u16, body: &str) -> (u16, Value, usize) {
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
