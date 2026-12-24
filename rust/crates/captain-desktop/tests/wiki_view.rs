//! Headless tests of the wiki page: list, search, open a page, follow its links.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::routes::Route;
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;
use serde_json::{Value, json};

const W1: &str = "w_00000000000000000000000000000001";
const W2: &str = "w_00000000000000000000000000000002";

fn page(id: &str, title: &str, state: &str) -> Value {
    json!({"id": id, "slug": title, "title": title, "kind": "decision", "state": state,
        "supersededBy": if state == "superseded" { json!(W2) } else { Value::Null },
        "supersededReason": if state == "superseded" { json!("改用 SQLite") } else { Value::Null },
        "author": "user", "labels": [], "createdAt": "2026-12-19T00:00:00Z",
        "updatedAt": "2026-12-19T00:00:00Z", "version": 1, "body": "# 正文\n用 **SQLite**"})
}

#[allow(clippy::unnecessary_wraps)] // the store's answer signature
fn answer(method: &str, params: &Value) -> Result<Value, captain_protocol::CaptainError> {
    Ok(match method {
        "wiki.list" => {
            json!({"items": [page(W1, "旧决定", "superseded"), page(W2, "新决定", "current")]})
        }
        "wiki.search" => {
            json!({"items": [{"page": page(W2, "新决定", "current"), "snippet": "用 SQLite"}]})
        }
        "wiki.show" => {
            let id = params["id"].as_str().unwrap_or_default();
            // wiki.show takes an id or a slug (here the title).
            let p = if id == W1 || id == "旧决定" {
                page(W1, "旧决定", "superseded")
            } else {
                page(W2, "新决定", "current")
            };
            json!({"page": p, "links": [{"direction": "out", "role": "source", "kind": "task",
                "id": "t_a", "title": "加重试", "state": "running", "deleted": false}]})
        }
        _ => json!({}),
    })
}

fn open(cx: &mut TestAppContext, slug: Option<&str>) -> support::TestApp {
    let app = support::open(cx, support::sample());
    cx.update(|cx| app.store.update(cx, |s, _| s.answer_with(answer)));
    app.go(
        cx,
        Route::Wiki {
            slug: slug.map(Into::into),
        },
    );
    app
}

#[gpui_kit::test]
fn list_shows_current_pages_first_and_a_click_opens_the_page(cx: &mut TestAppContext) {
    let app = open(cx, None);
    app.window(cx, |w, _| {
        assert_eq!(w.find(("wiki-row", 0usize)).label(), Some("新决定"));
        assert_eq!(w.find(("wiki-row", 1usize)).label(), Some("旧决定"));
    });
    app.window(cx, |w, cx| w.click(("wiki-row", 1usize), cx));
    // By slug, so the breadcrumb reads as words, not an id.
    assert_eq!(
        app.route(cx),
        Route::Wiki {
            slug: Some("旧决定".into())
        }
    );
    app.window(cx, |w, _| assert!(w.try_find("wiki-superseded").is_some()));
    // The banner leads to the page that replaced it.
    app.window(cx, |w, cx| w.click("wiki-superseded-by", cx));
    assert_eq!(
        app.route(cx),
        Route::Wiki {
            slug: Some(W2.into())
        }
    );
}

#[gpui_kit::test]
fn a_link_to_a_task_opens_the_task(cx: &mut TestAppContext) {
    let app = open(cx, Some(W2));
    app.window(cx, |w, _| {
        assert_eq!(w.find("wiki-link-任务-0").label(), Some("加重试"));
        assert!(w.try_find("wiki-superseded").is_none());
    });
    app.window(cx, |w, cx| w.click("wiki-link-任务-0", cx));
    assert_eq!(app.route(cx), Route::task("t_a"));
}

#[gpui_kit::test]
fn enter_in_the_search_box_searches(cx: &mut TestAppContext) {
    let app = open(cx, None);
    app.window(cx, |w, cx| {
        w.click("library-search", cx);
        w.input("数据库", cx);
        w.press("enter", cx);
    });
    let calls = app.calls(cx);
    let search = calls
        .iter()
        .find(|c| c.method == "wiki.search")
        .expect("searched");
    assert_eq!(search.params, json!({"query": "数据库"}));
    app.window(cx, |w, _| {
        assert_eq!(w.find(("wiki-row", 0usize)).label(), Some("新决定"));
    });
}

/// Searching needs no Enter, waits for a pause, and outlives the click on a hit: each page is a
/// view of its own.
#[gpui_kit::test]
fn typing_searches_and_a_hit_keeps_the_words(cx: &mut TestAppContext) {
    let app = open(cx, Some(W1));
    let searches = |cx: &mut TestAppContext| {
        let calls = app.calls(cx).into_iter();
        calls.filter(|c| c.method == "wiki.search").count()
    };
    app.window(cx, |w, cx| {
        w.click("library-search", cx);
        w.input("SQ", cx);
        w.input("Lite", cx);
    });
    assert_eq!(searches(cx), 0, "still typing");
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(300));
    cx.run_until_parked();
    assert_eq!(searches(cx), 1);
    app.window(cx, |w, _| {
        assert!(w.try_find(("wiki-row", 1usize)).is_none(), "one hit");
    });
    app.window(cx, |w, cx| w.click(("wiki-row", 0usize), cx));
    app.window(cx, |w, _| {
        assert_eq!(w.find("article-title").label(), Some("新决定"));
        assert!(w.try_find(("wiki-row", 1usize)).is_none(), "still the hits");
    });
    let calls = app.calls(cx);
    let last = calls.iter().rfind(|c| c.method == "wiki.search").unwrap();
    assert_eq!(last.params, json!({"query": "SQLite"}));
}

/// The sidebar leads to the shelf, not to a page: it opens on the newest, and back leaves it.
#[gpui_kit::test]
fn the_shelf_opens_on_its_newest_page(cx: &mut TestAppContext) {
    let app = open(cx, None);
    let first = Route::Wiki {
        slug: Some("新决定".into()),
    };
    assert_eq!(app.route(cx), first);
    app.window(cx, |w, _| {
        assert_eq!(w.find("article-title").label(), Some("新决定"));
    });
    cx.update(|cx| {
        let nav = captain_desktop::app::nav::navigator(cx);
        nav.update(cx, captain_desktop::app::nav::Nav::back);
    });
    cx.run_until_parked();
    assert_eq!(app.route(cx), Route::Home);
}

fn edit_answer(
    conflict: bool,
) -> impl FnMut(&str, &Value) -> Result<Value, captain_protocol::CaptainError> {
    move |method, params| {
        if method == "wiki.edit" && conflict {
            return Err(captain_protocol::CaptainError::new(
                captain_protocol::ErrorCode::Conflict,
                "version 1 != 2",
            ));
        }
        let mut out = answer(method, params)?;
        if method == "wiki.edit" {
            out["page"] = page(W2, "新决定", "current");
            out["page"]["version"] = json!(SAVED);
            out["page"]["body"] = params["body"].clone();
        }
        Ok(out)
    }
}

/// The version a save makes in these tests.
const SAVED: u64 = 7;

fn open_editing(cx: &mut TestAppContext, conflict: bool) -> support::TestApp {
    let app = open(cx, Some(W2));
    cx.update(|cx| {
        app.store
            .update(cx, |s, _| s.answer_with(edit_answer(conflict)));
    });
    app.window(cx, |w, cx| w.click("wiki-edit", cx));
    app.window(cx, |w, cx| w.input("再加一句。", cx));
    app.window(cx, |w, cx| w.click("wiki-save", cx));
    app
}

#[gpui_kit::test]
fn saving_an_edit_sends_the_version_it_started_from(cx: &mut TestAppContext) {
    let app = open_editing(cx, false);
    let calls = app.calls(cx);
    let edit = calls
        .iter()
        .find(|c| c.method == "wiki.edit")
        .expect("saved");
    assert_eq!(edit.params["expectVersion"], json!(1));
    assert!(edit.params["body"].as_str().unwrap().contains("再加一句。"));
    app.window(cx, |w, _| {
        assert_eq!(w.find("strip").label(), Some("已保存"));
        assert!(w.try_find("wiki-save").is_none());
    });
    // 撤销 puts the old text back, on top of the version the save made.
    app.window(cx, |w, cx| w.click("strip-undo", cx));
    let undo = app.calls(cx).into_iter().rfind(|c| c.method == "wiki.edit");
    let undo = undo.unwrap().params;
    assert!(!undo["body"].as_str().unwrap().contains("再加一句。"));
    assert_eq!(undo["expectVersion"], json!(SAVED));
}

/// The editor closed on them, under a "Saved" (exploratory test 12/23).
#[gpui_kit::test]
fn words_typed_while_the_save_is_under_way_stay_in_the_editor(cx: &mut TestAppContext) {
    let app = open(cx, Some(W2));
    cx.update(|cx| {
        app.store
            .update(cx, |s, _| s.answer_with(edit_answer(false)));
    });
    app.window(cx, |w, cx| w.click("wiki-edit", cx));
    // The answer is read only after this block.
    app.window(cx, |w, cx| {
        w.input("一", cx);
        w.click("wiki-save", cx);
        w.click("wiki-editor", cx);
        w.input("二", cx);
    });
    app.window(cx, |w, _| assert!(w.try_find("wiki-save").is_some()));
    app.window(cx, |w, cx| w.click("wiki-save", cx));
    let saved: Vec<String> = (app.calls(cx).iter())
        .filter(|c| c.method == "wiki.edit")
        .map(|c| c.params["body"].to_string())
        .collect();
    assert_eq!(saved.len(), 2, "{saved:?}");
    assert!(
        !saved[0].contains('二') && saved[1].contains('二'),
        "{saved:?}"
    );
    app.window(cx, |w, _| assert!(w.try_find("wiki-save").is_none()));
}

#[gpui_kit::test]
fn cmd_enter_saves_and_enter_does_not(cx: &mut TestAppContext) {
    let app = open(cx, Some(W2));
    let saves = |cx: &mut TestAppContext| {
        let calls = app.calls(cx);
        calls.iter().filter(|c| c.method == "wiki.edit").count()
    };
    app.window(cx, |w, cx| w.click("wiki-edit", cx));
    app.window(cx, |w, cx| w.input("再加一句。", cx));
    app.window(cx, |w, cx| w.press("enter", cx));
    assert_eq!(saves(cx), 0);
    let mac = cfg!(target_os = "macos");
    app.window(cx, |w, cx| {
        w.press(if mac { "cmd-enter" } else { "ctrl-enter" }, cx);
    });
    assert_eq!(saves(cx), 1);
}

#[gpui_kit::test]
fn undoing_a_save_over_a_newer_edit_changes_nothing_and_says_so(cx: &mut TestAppContext) {
    let app = open_editing(cx, false);
    // Someone saves the page before 撤销 is pressed.
    cx.update(|cx| {
        app.store
            .update(cx, |s, _| s.answer_with(edit_answer(true)));
    });
    app.window(cx, |w, cx| w.click("strip-undo", cx));
    app.window(cx, |w, _| {
        assert_eq!(
            w.find("strip-words").label(),
            Some("没有撤销：别人又改过「新决定」")
        );
    });
}

#[gpui_kit::test]
fn a_crossed_save_keeps_the_text_and_says_so(cx: &mut TestAppContext) {
    let app = open_editing(cx, true);
    app.window(cx, |w, _| {
        assert!(
            w.find("wiki-notice")
                .label()
                .unwrap()
                .starts_with("别人刚改过这页")
        );
        assert!(w.try_find("wiki-save").is_some(), "still editing");
        assert!(
            w.try_find("wiki-theirs").is_some(),
            "their version is shown"
        );
    });
}

/// The page edited elsewhere (wiki events reach no subscription): `version` 1 until `bump`.
fn versioned(
    v: std::rc::Rc<std::cell::Cell<u64>>,
) -> impl FnMut(&str, &Value) -> Result<Value, captain_protocol::CaptainError> {
    move |method, params| {
        let mut out = answer(method, params)?;
        if method == "wiki.show" {
            out["page"]["version"] = json!(v.get());
        }
        Ok(out)
    }
}

#[gpui_kit::test]
fn a_page_shown_again_or_opened_for_editing_is_read_again(cx: &mut TestAppContext) {
    let app = open(cx, Some(W2));
    let v = std::rc::Rc::new(std::cell::Cell::new(1));
    let answers = versioned(v.clone());
    cx.update(|cx| app.store.update(cx, |s, _| s.answer_with(answers)));
    let shows = |app: &support::TestApp, cx: &mut TestAppContext| {
        app.calls(cx)
            .iter()
            .filter(|c| c.method == "wiki.show")
            .count()
    };
    let before = shows(&app, cx);
    app.go(cx, Route::Home);
    app.go(
        cx,
        Route::Wiki {
            slug: Some(W2.into()),
        },
    );
    assert_eq!(shows(&app, cx), before + 1, "shown again → read again");
    // Someone saves version 2 while the page is open: editing starts from it, not from 1.
    v.set(2);
    app.window(cx, |w, cx| w.click("wiki-edit", cx));
    app.window(cx, |w, cx| w.input("再加一句。", cx));
    app.window(cx, |w, cx| w.click("wiki-save", cx));
    let calls = app.calls(cx);
    let edit = calls
        .iter()
        .find(|c| c.method == "wiki.edit")
        .expect("saved");
    assert_eq!(edit.params["expectVersion"], json!(2));
}

#[gpui_kit::test]
fn after_a_conflict_coming_back_or_cancelling_reads_the_page_again(cx: &mut TestAppContext) {
    let app = open_editing(cx, true);
    let shows = |app: &support::TestApp, cx: &mut TestAppContext| {
        app.calls(cx)
            .iter()
            .filter(|c| c.method == "wiki.show")
            .count()
    };
    // Still editing after the crossed save: coming back refreshes their version.
    let before = shows(&app, cx);
    app.go(cx, Route::Home);
    app.go(
        cx,
        Route::Wiki {
            slug: Some(W2.into()),
        },
    );
    assert_eq!(shows(&app, cx), before + 1);
    app.window(cx, |w, _| assert!(w.try_find("wiki-theirs").is_some()));
    // Cancelling shows the page as it is now, not as it was when editing began.
    app.window(cx, |w, cx| w.click("wiki-cancel", cx));
    assert_eq!(shows(&app, cx), before + 2);
    app.window(cx, |w, _| assert!(w.try_find("wiki-theirs").is_none()));
}

#[gpui_kit::test]
fn the_breadcrumb_names_the_page_by_its_title(cx: &mut TestAppContext) {
    // Opened by id (as the task page's links do): the crumb says the title, not the id.
    let app = open(cx, Some(W2));
    app.window(cx, |w, _| {
        assert_eq!(w.find("crumb-1").label(), Some("资料"));
        assert_eq!(w.find("crumb-3").label(), Some("新决定"));
    });
}

/// A task links to a page by its id, the list by its slug: opened from a task, a half-edited page
/// showed no edit once its row in the list was clicked (12/23).
#[gpui_kit::test]
fn an_unsaved_edit_is_there_under_both_names_of_its_page(cx: &mut TestAppContext) {
    let app = open(cx, Some(W2));
    app.window(cx, |w, cx| w.click("wiki-edit", cx));
    app.window(cx, |w, cx| w.input("再加一句。", cx));
    app.window(cx, |w, cx| w.click(("wiki-row", 0usize), cx));
    assert_ne!(
        app.route(cx),
        Route::Wiki {
            slug: Some(W2.into())
        }
    );
    app.window(cx, |w, _| assert!(w.try_find("wiki-save").is_some()));
    // Cancelled there, it is gone under the first name too.
    app.window(cx, |w, cx| w.click("wiki-cancel", cx));
    app.go(
        cx,
        Route::Wiki {
            slug: Some(W1.into()),
        },
    );
    app.go(
        cx,
        Route::Wiki {
            slug: Some(W2.into()),
        },
    );
    app.window(cx, |w, _| assert!(w.try_find("wiki-save").is_none()));
}

/// Switching the language builds the page again; a half-edited page went with the old one (12/22).
#[gpui_kit::test]
fn an_unsaved_edit_survives_the_page_being_built_again(cx: &mut TestAppContext) {
    let again = |cx: &mut TestAppContext| {
        cx.update(|cx| cx.set_global(captain_desktop::ui::language::Switched));
        cx.run_until_parked();
    };
    let app = open(cx, Some(W2));
    app.window(cx, |w, cx| w.click("wiki-edit", cx));
    app.window(cx, |w, cx| w.input("再加一句。", cx));
    again(cx);
    // Someone saved meanwhile: the first save must still be refused, not replace theirs.
    cx.update(|cx| {
        app.store
            .update(cx, |s, _| s.answer_with(edit_answer(true)));
    });
    app.window(cx, |w, cx| w.click("wiki-save", cx));
    let edit = app.calls(cx).into_iter().rfind(|c| c.method == "wiki.edit");
    let edit = edit.expect("still editing").params;
    assert_eq!(edit["expectVersion"], json!(1));
    assert!(edit["body"].as_str().unwrap().contains("再加一句。"));
    // Built again after that: their version and the warning are still there.
    again(cx);
    app.window(cx, |w, _| {
        let notice = w.find("wiki-notice").label().unwrap_or("").to_owned();
        assert!(notice.starts_with("别人刚改过这页"), "{notice}");
        assert!(w.try_find("wiki-theirs").is_some());
    });
    // A cancelled edit does not come back.
    app.window(cx, |w, cx| w.click("wiki-cancel", cx));
    again(cx);
    app.window(cx, |w, _| assert!(w.try_find("wiki-save").is_none()));
}

/// Quitting threw a half-edited page away without a question (exploratory test 12/23).
#[gpui_kit::test]
fn an_unsaved_edit_survives_a_restart(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let start = |cx: &mut TestAppContext| {
        // Reads what the last run left on disk and forgets what is in memory.
        cx.update(|cx| captain_desktop::ui::draft::install(home.path(), cx));
        cx.update(|cx| cx.set_global(captain_desktop::ui::language::Switched));
        cx.run_until_parked();
    };
    start(cx);
    let app = open(cx, Some(W2));
    app.window(cx, |w, cx| w.click("wiki-edit", cx));
    app.window(cx, |w, cx| w.input("再加一句。", cx));
    start(cx);
    cx.update(|cx| {
        app.store
            .update(cx, |s, _| s.answer_with(edit_answer(false)));
    });
    app.window(cx, |w, cx| w.click("wiki-save", cx));
    let edit = app.calls(cx).into_iter().rfind(|c| c.method == "wiki.edit");
    let edit = edit.expect("still editing").params;
    assert_eq!(edit["expectVersion"], json!(1));
    assert!(edit["body"].as_str().unwrap().contains("再加一句。"));
    // Saved: nothing comes back the next time.
    start(cx);
    app.window(cx, |w, _| assert!(w.try_find("wiki-save").is_none()));
}

#[gpui_kit::test]
fn a_page_made_or_changed_elsewhere_shows_up_while_reading(cx: &mut TestAppContext) {
    let app = open(cx, Some(W2));
    let look = |cx: &mut TestAppContext| {
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(4));
        cx.run_until_parked();
    };
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(|method, params| {
                let mut out = answer(method, params)?;
                match method {
                    "wiki.list" => {
                        let mut new = page("w_3", "刚写的", "current");
                        new["updatedAt"] = json!("2026-12-22T00:00:00Z");
                        out["items"].as_array_mut().unwrap().push(new);
                    }
                    "wiki.show" => out["page"]["title"] = json!("改过的标题"),
                    _ => {}
                }
                Ok(out)
            });
        });
    });
    look(cx);
    app.window(cx, |w, _| {
        assert_eq!(w.find(("wiki-row", 0usize)).label(), Some("刚写的"));
        assert_eq!(w.find("article-title").label(), Some("改过的标题"));
    });
    // Out of sight, or while editing, nothing is asked of the open page.
    let shows = |cx: &mut TestAppContext| {
        let calls = app.calls(cx);
        calls.iter().filter(|c| c.method == "wiki.show").count()
    };
    app.window(cx, |w, cx| w.click("wiki-edit", cx));
    let before = shows(cx);
    look(cx);
    assert_eq!(shows(cx), before);
    app.go(cx, Route::Home);
    let all = app.calls(cx).len();
    look(cx);
    let after = app.calls(cx);
    assert!(after[all..].iter().all(|c| !c.method.starts_with("wiki.")));
}
