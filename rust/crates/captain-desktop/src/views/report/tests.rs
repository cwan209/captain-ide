use serde_json::json;

use super::fmt::{count, dur, epoch_ms, money, offset, pct, tokens};
use super::model::{Kind, Report, local_label, state_name};

#[test]
fn parses_leniently() {
    let r = Report::parse(&json!({
        "rootId": "t_a",
        "tasks": [{"id": "t_b", "title": "子"}, {"id": "t_a", "title": "根",
                   "subtree": {"llmMs": 5, "toolMs": 7, "newField": 1}}],
        "runs": [{"runId": "r_1", "segments": [{"kind": "llm", "ms": 5, "extra": true}]}],
        "hints": []
    }))
    .unwrap_or_default();
    assert_eq!(r.root().map(|t| t.title.as_str()), Some("根"));
    assert_eq!(r.task("t_b").map(|t| t.title.as_str()), Some("子"));
    assert_eq!(r.root().map(|t| t.subtree.agent_ms()), Some(12));
    assert_eq!(r.runs[0].segments[0].ms, 5);
    assert!(Report::parse(&json!("nope")).is_err());
}

#[test]
fn kinds_round_trip_in_legend_order() {
    let names = ["llm", "tool", "subagent", "wait_person", "captain", "idle"];
    let kinds: Vec<_> = names.iter().filter_map(|n| Kind::parse(n)).collect();
    assert_eq!(kinds, Kind::ALL);
    assert_eq!(Kind::parse("someday"), None);
}

#[test]
fn labels_in_the_uis_words() {
    assert_eq!(local_label("waiting for input"), "等输入");
    assert_eq!(local_label("→ Read, Bash"), "调用 Read, Bash");
    assert_eq!(local_label("API error: overloaded"), "API 出错：overloaded");
    assert_eq!(local_label("pnpm test"), "pnpm test");
    assert_eq!(state_name("killed"), "被停止");
    assert_eq!(state_name("new_state"), "new_state");
}

#[test]
fn figures() {
    assert_eq!(dur(400), "0.4s");
    assert_eq!(dur(12_000), "12s");
    assert_eq!(dur(185_000), "3m05s");
    assert_eq!(dur(3_725_000), "1h02m");
    assert_eq!(count(850), "850");
    assert_eq!(count(12_300), "12.3k");
    assert_eq!(count(1_200_000), "1.2M");
    assert_eq!(money(0.001, true), "~<$0.01");
    assert_eq!(money(0.0, true), "$0");
    assert_eq!(money(0.4, false), "$0.40");
    assert_eq!(pct(1, 3), 33);
    assert_eq!(pct(1, 0), 0);
    let t = super::model::Tokens {
        input: 1000,
        output: 2000,
        cache_read: 0,
        cache_write: 0,
    };
    assert_eq!(tokens(&t), "1.0k→2.0k");
    assert_eq!(tokens(&super::model::Tokens::default()), "");
    assert_eq!(offset(65_000), "+01:05");
    assert_eq!(offset(3_725_000), "+1:02:05");
    assert_eq!(epoch_ms("1970-01-01T00:00:01.5Z"), Some(1500));
    assert_eq!(
        epoch_ms("2026-12-19T07:44:00.000Z")
            .map(|a| a - epoch_ms("2026-12-19T07:40:00Z").unwrap_or(0)),
        Some(240_000)
    );
    assert_eq!(epoch_ms("bad"), None);
}
