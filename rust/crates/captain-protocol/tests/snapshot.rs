//! The Rust constants must say exactly what the frozen snapshot says.

use captain_protocol::terminal::TerminalFrameType;
use captain_protocol::{Api, ErrorCode, IdKind, PROTOCOL_VERSION};
use serde_json::json;

#[test]
fn snapshot_loads_and_every_schema_compiles() {
    let api = Api::get().unwrap();
    api.compile_all().unwrap();
    assert_eq!(api.version(), PROTOCOL_VERSION);
    assert!(api.methods().count() > 80);
}

#[test]
fn error_codes_match() {
    let api = Api::get().unwrap();
    let ours: Vec<(String, i32)> = ErrorCode::ALL
        .iter()
        .map(|c| (c.as_str().to_owned(), c.exit_code()))
        .collect();
    let theirs: Vec<(String, i32)> = api
        .error_exit_codes()
        .iter()
        .map(|(k, v)| (k.clone(), *v))
        .collect();
    let mut ours_sorted = ours;
    ours_sorted.sort();
    assert_eq!(ours_sorted, theirs);
}

#[test]
fn id_prefixes_match() {
    let api = Api::get().unwrap();
    assert_eq!(api.id_prefixes().len(), IdKind::ALL.len());
    for k in IdKind::ALL {
        assert_eq!(
            api.id_prefixes().get(k.name()).map(String::as_str),
            Some(k.prefix()),
            "{k:?}"
        );
    }
}

#[test]
fn terminal_frame_codes_match() {
    let api = Api::get().unwrap();
    assert_eq!(
        api.terminal_frame_codes().len(),
        TerminalFrameType::ALL.len()
    );
    for t in TerminalFrameType::ALL {
        assert_eq!(
            api.terminal_frame_codes().get(t.name()),
            Some(&(t as u8)),
            "{t:?}"
        );
    }
}

#[test]
fn params_are_checked_against_the_schema() {
    let api = Api::get().unwrap();
    assert!(api.check_params("system.whoami", &json!({})).is_ok());
    let err = api
        .check_params("task.create", &json!({"title": 42}))
        .unwrap_err();
    assert_eq!(err.code(), ErrorCode::Validation);
    assert!(api.check_params("no.such", &json!({})).is_err());
}

#[test]
fn perm_tables_parse() {
    let api = Api::get().unwrap();
    let create = api.method("task.create").unwrap();
    assert!(create.mutates);
    assert_eq!(api.cli_path("task.create").unwrap(), ["task", "new"]);
    assert_eq!(api.cli_path("task.get").unwrap(), ["task", "get"]);
    assert!(create.perm.contains_key(&captain_protocol::Role::Worker));
}

#[allow(clippy::unwrap_used)]
fn issues(method: &str, params: &serde_json::Value) -> Vec<String> {
    let e = Api::get()
        .unwrap()
        .check_params(method, params)
        .unwrap_err();
    e.body
        .data
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["message"].as_str().unwrap().to_owned())
        .collect()
}

// #258: the CLI showed raw regexes and "or 2 other candidates".
#[test]
fn validation_messages_say_the_rule_in_words() {
    let url = issues(
        "connector.add",
        &json!({"name": "d", "url": "http://127.0.0.1:9/mcp"}),
    );
    assert_eq!(
        url,
        [r#""http://127.0.0.1:9/mcp" must be an https:// address (plain http is not accepted)"#]
    );
    let name = issues(
        "connector.add",
        &json!({"name": "bad name!", "url": "https://x.example/mcp"}),
    );
    assert!(name[0].contains("lowercase letter"), "{name:?}");
    let roles = issues(
        "connector.add",
        &json!({"name": "d", "url": "https://x.example/mcp", "roles": ["admin"]}),
    );
    assert_eq!(
        roles,
        [r#""admin" is not one of: captain, leader, worker, verifier"#]
    );
}

// Mac mini 12/23: one decision too many, and the leader got its whole plan back.
#[test]
fn a_long_value_is_not_quoted_back() {
    let one = json!({"choice": "x".repeat(100), "why": "y"});
    let parts = json!({"goal": "g", "decisions": vec![one; 40]});
    let said = issues(
        "plan.setParts",
        &json!({"id": "t_1a2b", "parts": parts, "expectVersion": 0}),
    );
    assert_eq!(said, ["value has more than 10 items"]);
}

#[test]
fn every_param_pattern_has_words() {
    fn walk(v: &serde_json::Value, out: &mut Vec<String>) {
        match v {
            serde_json::Value::Object(m) => {
                if let Some(serde_json::Value::String(p)) = m.get("pattern") {
                    out.push(p.clone());
                }
                m.values().for_each(|x| walk(x, out));
            }
            serde_json::Value::Array(a) => a.iter().for_each(|x| walk(x, out)),
            _ => {}
        }
    }
    let snap: serde_json::Value =
        serde_json::from_str(captain_protocol::api::SNAPSHOT_JSON).unwrap();
    let mut patterns = Vec::new();
    for m in snap["methods"].as_object().unwrap().values() {
        walk(&m["params"], &mut patterns);
    }
    let missing: Vec<&String> = patterns
        .iter()
        .filter(|p| captain_protocol::api::pattern_rule(p).is_none())
        .collect();
    assert!(missing.is_empty(), "patterns without words: {missing:?}");
}

#[test]
fn a_client_lets_fields_through_that_a_newer_daemon_adds() {
    let api = Api::get().unwrap();
    let tree = |dep: serde_json::Value| json!({"nodes": [], "deps": [dep]});
    let (a, b) = (format!("t_{:032x}", 1), format!("t_{:032x}", 2));
    let newer = tree(json!({"blockerId": a, "blockedId": b, "inventedLater": true}));
    assert!(api.check_result("task.tree", &newer).is_err());
    api.check_answer("task.tree", &newer).unwrap();
    // What it does know must still be right.
    let wrong = tree(json!({"blockerId": a, "blockedId": 2}));
    let e = api.check_answer("task.tree", &wrong).unwrap_err();
    assert!(
        e.body
            .message
            .starts_with("invalid task.tree result: deps.0"),
        "{e:?}"
    );
    for (name, _) in api.methods() {
        // Compiles for every method; an empty answer is no answer.
        let _ = api.check_answer(name, &json!(null));
    }
}
