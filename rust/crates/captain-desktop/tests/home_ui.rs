//! Headless tests of Home (line H): Captain in the middle, the Needs-you cards and one row per main
//! task on the right;
//! a click selects a row, a double click opens its page. Real frame, fake store.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::routes::Route;
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;

#[gpui_kit::test]
fn home_shows_the_cards_and_rows_open_on_double_click(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    app.window(cx, |w, _| {
        assert_eq!(w.find("ask-a_1").label(), Some("要你允许 · 加重试"));
        // Only main tasks are rows.
        assert!(w.try_find("home-task-t_a").is_none());
        assert_eq!(
            w.find("home-task-t_root").label(),
            Some("重写登录流程 · 进行中")
        );
    });
    app.window(cx, |w, cx| w.click("home-task-t_root", cx));
    assert_eq!(app.route(cx), Route::Home);
    app.window(cx, |w, cx| w.double_click("home-task-t_root", cx));
    assert_eq!(app.route(cx), Route::task("t_root"));
    app.go(cx, Route::Home);
    app.window(cx, |w, cx| w.click("home-tree-t_root", cx));
    assert_eq!(
        app.route(cx),
        Route::Tree {
            id: "t_root".into()
        }
    );
}

#[gpui_kit::test]
fn an_empty_home_says_what_to_do(cx: &mut TestAppContext) {
    let mut d = support::sample();
    d.nodes.clear();
    d.loose_asks.clear();
    let app = support::open(cx, d);
    app.window(cx, |w, _| {
        assert!(w.try_find("asks-empty").is_some());
        assert!(w.try_find("home-tasks").is_some());
    });
}

#[gpui_kit::test]
fn captain_panel_titles_its_state_and_widens_to_the_page(cx: &mut TestAppContext) {
    use captain_desktop::store::model::{Captain, CaptainRun, Run};
    let mut data = support::sample();
    data.captain = Some(Captain {
        mode: "terminal".into(),
        run: Some(CaptainRun {
            state: "idle".into(),
            model: "opus".into(),
            ctx_pct: Some(12.0),
            ..CaptainRun::default()
        }),
        ..Captain::default()
    });
    data.runs.insert(
        "r_cap".into(),
        Run {
            id: "r_cap".into(),
            role: "captain".into(),
            ..Run::default()
        },
    );
    let app = support::open(cx, data);
    app.window(cx, |w, _| {
        assert_eq!(
            w.find("captain-title").label(),
            Some("Captain ○ 空闲 opus · ctx 12%")
        );
        // Captain is in the middle; the cards and tasks are in the column to its right.
        let captain = w.find("captain-input").bounds();
        let tasks = w.find("home-tasks").bounds();
        assert!(captain.right() <= tasks.left(), "{captain:?} vs {tasks:?}");
        assert!(captain.size.width > tasks.size.width);
    });
    app.window(cx, |w, cx| w.click("captain-wide", cx));
    app.window(cx, |w, _| assert!(w.try_find("home-tasks").is_none()));
    app.window(cx, |w, cx| w.click("captain-wide", cx));
    app.window(cx, |w, _| assert!(w.try_find("home-tasks").is_some()));
}

#[gpui_kit::test]
fn a_task_row_right_click_opens_the_sidebars_task_menu(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    let at = app.window(cx, |w, _| w.find("home-task-t_root").bounds().origin);
    app.window(cx, |w, cx| w.right_click("home-task-t_root", cx));
    app.window(cx, |w, cx| support::click_label(w, "标为卡住", cx));
    let calls = app.calls(cx);
    let last = calls.last().expect("a call");
    assert_eq!(last.method, "task.update");
    assert_eq!(last.params["id"], "t_root");
    app.window(cx, |w, _| assert!(w.try_find("home-notice").is_some()));
    // The browser opens from Home; it used to only go to the task page.
    app.window(cx, |w, cx| w.right_click("home-task-t_root", cx));
    app.window(cx, |w, cx| support::click_label(w, "打开浏览器", cx));
    assert_eq!(app.route(cx), Route::Home);
    support::assert_browser_opened(&app, "home-notice", "t_root", cx);
    // The notice sits beside the heading: the rows don't jump down when it comes.
    app.window(cx, |w, _| {
        assert_eq!(w.find("home-task-t_root").bounds().origin, at);
    });
    // It goes after a while: left up until Home was left, it read as the task's state.
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(7));
    cx.run_until_parked();
    app.window(cx, |w, _| assert!(w.try_find("home-notice").is_none()));
    // A form opens right here (#670: it only went to the task page, which looked like nothing).
    app.window(cx, |w, cx| w.right_click("home-task-t_root", cx));
    app.window(cx, |w, cx| support::click_label(w, "加子任务…", cx));
    assert_eq!(app.route(cx), Route::Home);
    app.window(cx, |w, cx| {
        w.click("form-title", cx);
        w.input("写文档", cx);
        w.click("form-ok", cx);
    });
    let calls = app.calls(cx);
    let last = calls.last().expect("a call");
    assert_eq!(last.method, "task.create");
    assert_eq!(last.params["parentId"], "t_root");
}

#[gpui_kit::test]
fn captain_panel_shows_the_conversation_and_the_terminal_on_request(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    let item = |origin: &str, kind: &str, body: &str| {
        serde_json::json!({"id": "m_1", "runId": "r_1", "turnId": "t", "origin": origin,
            "kind": kind, "body": body, "ok": null, "createdAt": "2026-12-20T00:00:00Z"})
    };
    let page = serde_json::json!({"nextCursor": null, "items": [
        item("user", "user_text", "你好"),
        item("user", "assistant_text", "我是 **Captain**。"),
        item("agent", "user_text", "Another Claude session sent a message: … permission laundering."),
    ]});
    cx.update(|cx| {
        app.store.update(cx, |s, cx| {
            s.answer_with(move |m, _| {
                Ok(if m == "captain.history" {
                    page.clone()
                } else {
                    serde_json::json!({})
                })
            });
            // Captain's events moved: the panel reads the conversation again.
            let mut d = s.data().clone();
            d.bumps.insert("captain".into(), 1);
            s.set_data(d, cx);
        });
    });
    cx.run_until_parked();
    app.window(cx, |w, _| {
        assert_eq!(w.find("captain-msg-0").label(), Some("你：你好"));
        assert_eq!(
            w.find("captain-msg-1").label(),
            Some("Captain：我是 **Captain**。")
        );
        assert!(w.try_find("captain-msg-2").is_none());
        assert!(w.try_find("captain-thinking").is_none());
    });
    // Captain works on an answer: an empty Captain bubble below the newest message, on
    // Captain's side, gone when its turn is done.
    captain_status(cx, &app.store, "working");
    cx.run_until_parked();
    app.window(cx, |w, _| {
        assert_eq!(w.find("captain-thinking").label(), Some("Captain 在想"));
        let mark = w.find("captain-thinking").bounds();
        let newest = w.find("captain-msg-1").bounds();
        assert!(mark.origin.y >= newest.origin.y + newest.size.height);
    });
    captain_status(cx, &app.store, "done");
    cx.run_until_parked();
    app.window(cx, |w, _| assert!(w.try_find("captain-thinking").is_none()));
    // Enter: the person's words show at once on the right, Captain's empty bubble under them.
    app.window(cx, |w, cx| w.click("captain-input", cx));
    app.window(cx, |w, cx| w.input("再说一句", cx));
    app.window(cx, |w, cx| w.press("enter", cx));
    cx.run_until_parked();
    app.window(cx, |w, _| {
        assert_eq!(w.find("captain-msg-2").label(), Some("你：再说一句"));
        let mine = w.find("captain-msg-2").bounds();
        let mark = w.find("captain-thinking").bounds();
        assert!(!mine.contains(&mark.center()));
        assert!(mark.origin.y >= mine.origin.y + mine.size.height);
    });
    app.window(cx, |w, cx| w.click("captain-mode", cx));
    app.window(cx, |w, _| assert!(w.try_find("captain-chat").is_none()));
    app.window(cx, |w, cx| w.click("captain-mode", cx));
    app.window(cx, |w, _| assert!(w.try_find("captain-chat").is_some()));
}

#[gpui_kit::test]
fn captain_held_at_the_trust_check_shows_the_card_in_its_panel(cx: &mut TestAppContext) {
    use captain_desktop::store::model::{Ask, Captain, CaptainRun, Run};
    let mut data = support::sample();
    data.captain = Some(Captain {
        mode: "terminal".into(),
        run: Some(CaptainRun {
            state: "queued".into(),
            ..CaptainRun::default()
        }),
        pending_turns: 1,
        ..Captain::default()
    });
    data.runs.insert(
        "r_cap".into(),
        Run {
            id: "r_cap".into(),
            role: "captain".into(),
            ..Run::default()
        },
    );
    data.loose_asks.push(Ask {
        id: "a_trust".into(),
        kind: "stuck".into(),
        body: "Claude has not been trusted in the workspace /w/repos, so Captain cannot start. Answer `trust` to trust this folder for Claude, or open `claude` there once and choose \"Yes, I trust this folder\".".into(),
        state: "open".into(),
        route_to: "user".into(),
        ..Ask::default()
    });
    let app = support::open(cx, data);
    app.window(cx, |w, _| {
        let title = w
            .find("captain-title")
            .label()
            .unwrap_or_default()
            .to_owned();
        assert!(title.starts_with("Captain ⚠ 等你信任工作区"), "{title}");
        let card = w
            .find("captain-trust")
            .label()
            .unwrap_or_default()
            .to_owned();
        assert!(card.contains("/w/repos"), "{card}");
    });
    app.window(cx, |w, cx| w.click("captain-trust-yes", cx));
    let calls = app.calls(cx);
    let answer = calls.iter().find(|c| c.method == "ask.answer").unwrap();
    assert_eq!(answer.params["id"], "a_trust");
    assert_eq!(answer.params["text"], "trust");
}

/// Captain's run as it reports its own status (OSC 7501).
fn captain_status(
    cx: &mut TestAppContext,
    store: &gpui_kit::Entity<captain_desktop::store::Store>,
    status: &str,
) {
    cx.update(|cx| {
        store.update(cx, |st, cx| {
            let mut d = st.data().clone();
            d.runs.insert(
                "r_cap".into(),
                captain_desktop::store::model::Run {
                    id: "r_cap".into(),
                    role: "captain".into(),
                    state: "running".into(),
                    agent_status: Some(status.into()),
                    ..Default::default()
                },
            );
            st.set_data(d, cx);
        });
    });
}

#[gpui_kit::test]
fn a_long_captain_message_gets_its_whole_height(cx: &mut TestAppContext) {
    // #816: the bubble took the height of fewer, wider lines and cut the reply mid-line.
    let app = support::open(cx, support::sample());
    let long = "The check is done. **All fine, two small notes.** Nothing was pushed.\n\n\
        Two items:\n\n\
        1. `src/alpha/beta_test.go:81`: the case named \"top only\" never checks that `Low` \
        stays at 200ms, so a change that wrote over `Low` would still pass.\n\
        2. `src/alpha/gamma.go:54`: no test covers the new delay call in `ListEveryThing`, \
        the path the load tool takes, so a wrong check would move its numbers silently.\n\n\
        That is all for now; the full notes are in the task's report.";
    let item = |body: &str| {
        serde_json::json!({"id": "m_1", "runId": "r_1", "turnId": "t", "origin": "user",
            "kind": "assistant_text", "body": body, "ok": null,
            "createdAt": "2026-12-20T00:00:00Z"})
    };
    let page = serde_json::json!({"nextCursor": null, "items": [item(long), item("Noted.")]});
    cx.update(|cx| {
        app.store.update(cx, |s, cx| {
            s.answer_with(move |m, _| {
                Ok(if m == "captain.history" {
                    page.clone()
                } else {
                    serde_json::json!({})
                })
            });
            let mut d = s.data().clone();
            d.bumps.insert("captain".into(), 1);
            s.set_data(d, cx);
        });
    });
    cx.run_until_parked();
    app.window(cx, |w, _| {
        // The bubbles alone, without the time under each.
        let height = |i: usize| {
            w.find(format!("captain-msg-{i}")).bounds().size.height
                - w.find(format!("captain-time-{i}")).bounds().size.height
        };
        let (long, short) = (height(0), height(1));
        // About 12 lines at this width; clipped it was about half that (196 px vs 376 px).
        assert!(long > short * 7., "long {long:?} short {short:?}");
    });
}

#[gpui_kit::test]
fn captain_news_during_a_history_read_is_read_again(cx: &mut TestAppContext) {
    // #844: two reads in flight could land out of order and hide Captain's newest reply.
    let app = support::open(cx, support::sample());
    let item = |kind: &str, body: &str| {
        serde_json::json!({"id": "m_1", "runId": "r_1", "turnId": "t", "origin": "user",
            "kind": kind, "body": body, "ok": null, "createdAt": "2026-12-20T00:00:00Z"})
    };
    let before = serde_json::json!({"nextCursor": null, "items": [item("user_text", "在吗")]});
    let after = serde_json::json!({"nextCursor": null, "items": [
        item("user_text", "在吗"),
        item("assistant_text", "在，刚看完。"),
    ]});
    let mut reads = 0;
    let history = |cx: &mut TestAppContext| {
        app.calls(cx)
            .iter()
            .filter(|c| c.method == "captain.history")
            .count()
    };
    cx.update(|cx| {
        app.store.update(cx, |s, cx| {
            s.answer_with(move |m, _| {
                if m != "captain.history" {
                    return Ok(serde_json::json!({}));
                }
                reads += 1;
                Ok(if reads == 1 {
                    before.clone()
                } else {
                    after.clone()
                })
            });
            let mut d = s.data().clone();
            d.bumps.insert("captain".into(), 1);
            s.set_data(d, cx);
        });
    });
    // More news before the first read has landed.
    cx.update(|cx| {
        app.store.update(cx, |s, cx| {
            let mut d = s.data().clone();
            d.bumps.insert("captain".into(), 2);
            s.set_data(d, cx);
        });
    });
    assert_eq!(history(cx), 1, "one read at a time");
    cx.run_until_parked();
    assert_eq!(history(cx), 2, "the news during the read is read again");
    app.window(cx, |w, _| {
        assert_eq!(
            w.find("captain-msg-1").label(),
            Some("Captain：在，刚看完。")
        );
        // Every message says when; another day than today names the day.
        for id in ["captain-time-0", "captain-time-1"] {
            let stamp = w.find(id).label().unwrap_or_default().to_owned();
            assert!(stamp.contains(':'), "{id}: {stamp}");
        }
    });
}
