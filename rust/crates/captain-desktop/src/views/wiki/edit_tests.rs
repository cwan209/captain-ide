use captain_protocol::{CaptainError, ErrorCode};
use serde_json::{Value, json};

use super::edit::{Draft, Saved};
use super::model::shown;
use crate::views::Call;

const W2: &str = "w_00000000000000000000000000000002";

fn page(id: &str, title: &str, state: &str, updated: &str) -> Value {
    json!({"id": id, "slug": title, "title": title, "kind": "decision", "state": state,
        "supersededBy": if state == "superseded" { json!(W2) } else { Value::Null },
        "supersededReason": if state == "superseded" { json!("改用 SQLite") } else { Value::Null },
        "author": "run:r_00000000000000000000000000000001", "labels": [],
        "createdAt": "2026-12-19T00:00:00Z", "updatedAt": updated, "version": 3})
}

fn draft() -> Draft {
    let mut p = page(W2, "新决定", "current", "2026-12-19T09:00:00Z");
    p["body"] = json!("旧的一句");
    Draft::of(&shown(json!({"page": p})).unwrap_or_default().page)
}

#[test]
fn saving_sends_the_version_it_started_from() {
    let mut d = draft();
    assert_eq!(d.save_call(), None, "nothing changed, nothing to save");
    d.text = "新的一句".into();
    assert_eq!(
        d.save_call(),
        Some(Call::new(
            "wiki.edit",
            json!({"id": W2, "expectVersion": 3, "body": "新的一句"})
        ))
    );
    let mut saved = page(W2, "新决定", "current", "2026-12-20T09:00:00Z");
    saved["version"] = json!(4);
    saved["body"] = json!("新的一句");
    assert_eq!(d.on_save(Ok(json!({"page": saved}))), Saved::Ok);
    assert_eq!((d.version, d.dirty()), (4, false));
}

#[test]
fn a_crossed_save_keeps_the_text_and_rebases_on_the_newer_page() {
    let mut d = draft();
    d.text = "我的改动".into();
    let conflict = CaptainError::new(ErrorCode::Conflict, "version 3 != 5");
    assert_eq!(d.on_save(Err(conflict)), Saved::Conflict);
    assert_eq!(d.text, "我的改动");
    let mut newer = page(W2, "新决定", "current", "2026-12-20T09:00:00Z");
    newer["version"] = json!(5);
    newer["body"] = json!("别人的改动");
    d.rebase(&shown(json!({"page": newer})).unwrap_or_default().page);
    assert_eq!((d.version, d.base(), d.dirty()), (5, "别人的改动", true));
    let refused = CaptainError::new(ErrorCode::Forbidden, "agent 不能改你写的页");
    assert_eq!(
        d.on_save(Err(refused)),
        Saved::Refused("agent 不能改你写的页".into())
    );
}
