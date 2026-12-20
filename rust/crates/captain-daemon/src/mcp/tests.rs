use std::sync::{Arc, Mutex};

use captain_protocol::{ErrorBody, ErrorCode};
use serde_json::{Value, json};

use super::*;

fn session(writes: bool) -> Session {
    Session {
        writes,
        server_version: "test".into(),
    }
}

type Calls = Arc<Mutex<Vec<(String, Value)>>>;

async fn run(msg: Value, writes: bool, answer: Result<Value, ErrorBody>) -> (Reply, Calls) {
    let calls: Calls = Arc::default();
    let seen = Arc::clone(&calls);
    let reply = handle(msg, &session(writes), |m, p| async move {
        seen.lock().unwrap().push((m.to_owned(), p));
        answer
    })
    .await;
    (reply, calls)
}

fn body(reply: &Reply) -> &Value {
    match reply {
        Reply::Response { body, .. } => body,
        Reply::Accepted => panic!("expected a response"),
    }
}

fn status(reply: &Reply) -> u16 {
    match reply {
        Reply::Response { status, .. } => *status,
        Reply::Accepted => 202,
    }
}

fn modern_meta() -> Value {
    json!({"io.modelcontextprotocol/protocolVersion": MODERN_VERSION})
}

fn tool_names(writes: bool) -> Vec<String> {
    tools::list(writes)
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn the_summaries_file_parses() {
    let parsed: serde_json::Value = serde_json::from_str(tools::META_JSON_FOR_TESTS).unwrap();
    assert!(parsed["methods"]["task.tree"]["summary"].is_string());
}

#[test]
fn reads_are_listed_writes_only_with_a_token() {
    let reads = tool_names(false);
    for t in [
        "task_tree",
        "task_get",
        "ask_list",
        "run_screen",
        "wiki_search",
        "plan_get",
    ] {
        assert!(reads.contains(&t.to_owned()), "{t} missing");
    }
    for t in ["task_create", "run_start", "task_update"] {
        assert!(!reads.contains(&t.to_owned()), "{t} listed without a token");
    }
    let writes = tool_names(true);
    for t in [
        "task_create",
        "run_start",
        "run_send",
        "task_update",
        "ask_create",
    ] {
        assert!(writes.contains(&t.to_owned()), "{t} missing with a token");
    }
}

#[test]
fn person_only_methods_never_become_tools() {
    let all = tool_names(true);
    for t in [
        "plan_approve",
        "ask_decide",
        "ask_answer",
        "task_verify",
        "task_delete",
        "run_takeover",
        "captain_send",
        "connector_add",
        "browser_input",
        "events_wait",
    ] {
        assert!(!all.contains(&t.to_owned()), "{t} must not be a tool");
    }
}

#[test]
fn tools_are_sorted_and_carry_object_schemas_and_hints() {
    let list = tools::list(true);
    let names: Vec<_> = list.iter().map(|t| t["name"].as_str().unwrap()).collect();
    let mut sorted = names.clone();
    sorted.sort_unstable();
    assert_eq!(names, sorted);
    for t in &list {
        assert_eq!(t["inputSchema"]["type"], "object", "{}", t["name"]);
        assert!(
            !t["description"].as_str().unwrap().is_empty(),
            "{}",
            t["name"]
        );
        let name = t["name"].as_str().unwrap();
        assert!(name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
    }
    let get = list.iter().find(|t| t["name"] == "task_get").unwrap();
    assert_eq!(get["annotations"]["readOnlyHint"], true);
    let create = list.iter().find(|t| t["name"] == "task_create").unwrap();
    assert_eq!(create["annotations"]["readOnlyHint"], false);
}

#[tokio::test]
async fn legacy_initialize_echoes_a_known_version_else_offers_the_newest_legacy() {
    let msg = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "c", "version": "1"}}});
    let (reply, _) = run(msg, false, Ok(json!({}))).await;
    let r = &body(&reply)["result"];
    assert_eq!(r["protocolVersion"], "2025-06-18");
    assert!(r["capabilities"]["tools"].is_object());
    assert_eq!(r["serverInfo"]["name"], "captain");
    assert!(r.get("resultType").is_none());

    let msg = json!({"jsonrpc": "2.0", "id": 2, "method": "initialize",
        "params": {"protocolVersion": "2099-01-01"}});
    let (reply, _) = run(msg, false, Ok(json!({}))).await;
    assert_eq!(
        body(&reply)["result"]["protocolVersion"],
        LEGACY_VERSIONS[0]
    );
}

#[tokio::test]
async fn notifications_are_accepted_without_a_body() {
    let msg = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
    let (reply, calls) = run(msg, false, Ok(json!({}))).await;
    assert_eq!(reply, Reply::Accepted);
    assert!(calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn modern_discover_lists_versions_and_marks_the_result() {
    let msg = json!({"jsonrpc": "2.0", "id": "d", "method": "server/discover",
        "params": {"_meta": modern_meta()}});
    let (reply, _) = run(msg, false, Ok(json!({}))).await;
    let r = &body(&reply)["result"];
    assert_eq!(r["supportedVersions"][0], MODERN_VERSION);
    assert_eq!(r["resultType"], "complete");
    assert_eq!(r["cacheScope"], "private");
    assert_eq!(
        r["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        "captain"
    );
}

#[tokio::test]
async fn an_unknown_modern_version_is_refused_with_the_supported_list() {
    let msg = json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list",
        "params": {"_meta": {"io.modelcontextprotocol/protocolVersion": "1900-01-01"}}});
    let (reply, _) = run(msg, false, Ok(json!({}))).await;
    assert_eq!(status(&reply), 400);
    let e = &body(&reply)["error"];
    assert_eq!(e["code"], -32022);
    assert_eq!(e["data"]["requested"], "1900-01-01");
    assert_eq!(e["data"]["supported"][0], MODERN_VERSION);
}

#[tokio::test]
async fn initialize_is_not_a_modern_method() {
    let msg = json!({"jsonrpc": "2.0", "id": 4, "method": "initialize",
        "params": {"_meta": modern_meta()}});
    let (reply, _) = run(msg, false, Ok(json!({}))).await;
    assert_eq!(status(&reply), 404);
    assert_eq!(body(&reply)["error"]["code"], -32601);
}

#[tokio::test]
async fn a_tool_call_runs_the_method_and_returns_text_and_structure() {
    let msg = json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call",
        "params": {"name": "task_get", "arguments": {"id": "t_1234"}}});
    let (reply, calls) = run(msg, false, Ok(json!({"task": {"title": "x"}}))).await;
    assert_eq!(
        calls.lock().unwrap().as_slice(),
        &[("task.get".to_owned(), json!({"id": "t_1234"}))]
    );
    let r = &body(&reply)["result"];
    assert_eq!(r["isError"], false);
    assert_eq!(r["structuredContent"]["task"]["title"], "x");
    assert!(
        r["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("\"title\": \"x\"")
    );
}

#[tokio::test]
async fn a_refusal_is_a_tool_error_the_model_can_read() {
    let msg = json!({"jsonrpc": "2.0", "id": 6, "method": "tools/call",
        "params": {"name": "task_create", "arguments": {"title": "t"},
                   "_meta": modern_meta()}});
    let refusal = ErrorBody {
        code: ErrorCode::Forbidden,
        message: "outside your token's scope".into(),
        hint: Some("ask Luke for a token on that task".into()),
        data: None,
    };
    let (reply, _) = run(msg, true, Err(refusal)).await;
    assert_eq!(status(&reply), 200);
    let r = &body(&reply)["result"];
    assert_eq!(r["isError"], true);
    assert_eq!(r["resultType"], "complete");
    let text = r["content"][0]["text"].as_str().unwrap();
    assert!(text.starts_with("forbidden: outside"), "{text}");
    assert!(text.contains("hint: ask Luke"));
}

#[tokio::test]
async fn a_write_tool_is_unknown_without_a_token_and_never_reaches_the_daemon() {
    let msg = json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call",
        "params": {"name": "run_start", "arguments": {}}});
    let (reply, calls) = run(msg, false, Ok(json!({}))).await;
    assert_eq!(body(&reply)["error"]["code"], -32602);
    assert!(calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn garbage_gets_json_rpc_errors() {
    let reply = handle_bytes(b"{nope", &session(false), |_, _| async { Ok(json!({})) }).await;
    assert_eq!(body(&reply)["error"]["code"], -32700);
    let (reply, _) = run(json!([{"jsonrpc": "2.0"}]), false, Ok(json!({}))).await;
    assert_eq!(body(&reply)["error"]["code"], -32600);
    let msg = json!({"jsonrpc": "2.0", "id": 8, "method": "tools/call",
        "params": {"name": "task_get", "arguments": "id"}});
    let (reply, _) = run(msg, false, Ok(json!({}))).await;
    assert_eq!(body(&reply)["error"]["code"], -32602);
}
