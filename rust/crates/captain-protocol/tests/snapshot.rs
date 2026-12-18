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
