//! Headless tests of the artifacts page.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::routes::Route;
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;
use serde_json::{Value, json};

const W1: &str = "w_00000000000000000000000000000001";

fn art(n: u8, task: &str, kind: &str, r: &str, title: &str) -> Value {
    json!({"id": format!("af_{n:032x}"), "taskId": task, "kind": kind, "ref": r, "title": title,
        "state": "final", "createdBy": "captain", "createdAt": "2026-12-20T00:00:00Z"})
}

#[gpui_kit::test]
fn grouped_by_type_named_by_task_and_a_wiki_row_opens_the_page(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(|method, _| {
                Ok(match method {
                    "artifact.list" => json!({"items": [
                        art(1, "t_a", "pr", "https://github.com/o/r/pull/7", "加重试"),
                        art(2, "t_b", "wiki", W1, "测试约定"),
                    ]}),
                    _ => json!({}),
                })
            });
        });
    });
    app.go(cx, Route::Artifacts);
    app.window(cx, |w, _| {
        assert_eq!(w.find("artifact-Pull request-0").label(), Some("加重试"));
        assert_eq!(w.find("artifact-Wiki-0").label(), Some("测试约定"));
    });
    app.window(cx, |w, cx| w.click("artifact-Wiki-0", cx));
    assert_eq!(
        app.route(cx),
        Route::Wiki {
            slug: Some(W1.into())
        }
    );
    let calls = app.calls(cx);
    assert_eq!(calls[0].method, "artifact.list");
}
