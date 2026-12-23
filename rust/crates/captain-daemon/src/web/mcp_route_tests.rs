use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt as _;

use super::*;
use crate::testkit::{Harness, create};
use crate::tokens::NewToken;

fn token(h: &Harness, writes: bool, scope: Option<&str>) -> String {
    h.rt.tokens
        .create(NewToken {
            label: "test".into(),
            scope: scope.map(str::to_owned),
            writes,
            ttl_ms: 3_600_000,
        })
        .1
}

async fn post(
    h: &Harness,
    bearer: Option<&str>,
    headers: &[(&str, &str)],
    body: &Value,
) -> (StatusCode, Value) {
    post_raw(h, bearer, headers, body.to_string()).await
}

async fn post_raw(
    h: &Harness,
    bearer: Option<&str>,
    headers: &[(&str, &str)],
    body: String,
) -> (StatusCode, Value) {
    let mut req = Request::post(MCP_PATH).header("content-type", "application/json");
    if let Some(b) = bearer {
        req = req.header("authorization", format!("Bearer {b}"));
    }
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let res = router(Arc::clone(&h.rt), h.dispatcher.clone())
        .oneshot(req.body(Body::from(body)).unwrap())
        .await
        .unwrap();
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    let v = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, v)
}

fn legacy(id: u64, method: &str, params: &Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
}

fn tool_names(v: &Value) -> Vec<String> {
    v["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn no_or_a_wrong_token_is_401() {
    let h = Harness::new(false).await;
    let msg = legacy(1, "tools/list", &json!({}));
    assert_eq!(post(&h, None, &[], &msg).await.0, StatusCode::UNAUTHORIZED);
    let fake = format!("tk_{}.nope", "0".repeat(32));
    assert_eq!(
        post(&h, Some(&fake), &[], &msg).await.0,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn a_body_that_is_not_json_is_a_parse_error() {
    let h = Harness::new(false).await;
    let b = token(&h, false, None);
    let (s, e) = post_raw(&h, Some(&b), &[], "{nope".into()).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert_eq!(e["error"]["code"], -32700);
    assert_eq!(e["id"], Value::Null);
}

#[tokio::test]
async fn a_read_only_token_sees_and_calls_reads_only() {
    let h = Harness::new(false).await;
    let t = create(&h.store, json!({"title": "visible from outside"}));
    let b = token(&h, false, None);
    let (s, init) = post(
        &h,
        Some(&b),
        &[],
        &legacy(1, "initialize", &json!({"protocolVersion": "2025-06-18"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");

    let (_, list) = post(&h, Some(&b), &[], &legacy(2, "tools/list", &json!({}))).await;
    let names = tool_names(&list);
    assert!(names.contains(&"task_get".to_owned()));
    assert!(!names.contains(&"task_create".to_owned()));

    let call = legacy(
        3,
        "tools/call",
        &json!({"name": "task_get", "arguments": {"id": t.id}}),
    );
    let (_, got) = post(&h, Some(&b), &[], &call).await;
    assert_eq!(got["result"]["isError"], false, "{got}");
    assert_eq!(
        got["result"]["structuredContent"]["task"]["title"],
        "visible from outside"
    );
}

#[tokio::test]
async fn a_scoped_write_token_is_refused_outside_its_subtree() {
    let h = Harness::new(true).await;
    let mine = create(&h.store, json!({"title": "mine"}));
    let other = create(&h.store, json!({"title": "other"}));
    let b = token(&h, true, Some(&mine.id));
    let log = |id: &str| {
        legacy(
            4,
            "tools/call",
            &json!({"name": "task_log", "arguments": {"id": id, "kind": "note", "text": "hi"}}),
        )
    };
    let (_, ok) = post(&h, Some(&b), &[], &log(&mine.id)).await;
    assert_eq!(ok["result"]["isError"], false, "{ok}");
    let (_, no) = post(&h, Some(&b), &[], &log(&other.id)).await;
    assert_eq!(no["result"]["isError"], true);
    let text = no["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("outside this token's scope"), "{text}");
}

#[tokio::test]
async fn modern_requests_must_mirror_their_headers() {
    let h = Harness::new(false).await;
    let b = token(&h, false, None);
    let msg = json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {
        "name": "task_tree", "arguments": {},
        "_meta": {"io.modelcontextprotocol/protocolVersion": MODERN_VERSION}}});
    let (s, e) = post(&h, Some(&b), &[], &msg).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert_eq!(e["error"]["code"], -32020);
    let headers = [
        ("mcp-protocol-version", MODERN_VERSION),
        ("mcp-method", "tools/call"),
        ("mcp-name", "=?base64?dGFza190cmVl?="),
    ];
    let (s, ok) = post(&h, Some(&b), &headers, &msg).await;
    assert_eq!(s, StatusCode::OK, "{ok}");
    assert_eq!(ok["result"]["resultType"], "complete");
    assert_eq!(ok["result"]["isError"], false, "{ok}");
    let wrong = [
        ("mcp-protocol-version", MODERN_VERSION),
        ("mcp-method", "tools/call"),
        ("mcp-name", "task_get"),
    ];
    assert_eq!(
        post(&h, Some(&b), &wrong, &msg).await.0,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn notifications_get_202_and_get_is_405() {
    let h = Harness::new(false).await;
    let b = token(&h, false, None);
    let note = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
    assert_eq!(post(&h, Some(&b), &[], &note).await.0, StatusCode::ACCEPTED);
    let res = router(Arc::clone(&h.rt), h.dispatcher.clone())
        .oneshot(Request::get(MCP_PATH).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::METHOD_NOT_ALLOWED);
}
