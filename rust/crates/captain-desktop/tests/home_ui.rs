//! Headless tests of Home (line H): Captain, and the Needs-you cards on its right; the tasks are
//! only in the sidebar. Real frame, fake store.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use gpui_kit::TestAppContext;
use gpui_kit::test::{TestEventExt as _, TestWindowExt as _};

#[gpui_kit::test]
fn home_shows_the_cards_and_no_second_task_list(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    app.window(cx, |w, _| {
        assert_eq!(w.find("ask-a_1").label(), Some("要你允许 · 加重试"));
        assert!(w.try_find("tray").is_some());
        // The tasks are the sidebar's: Home listed them a second time.
        assert!(w.try_find("task-t_root").is_some());
        assert!(w.try_find("home-tasks").is_none());
        assert!(w.try_find("home-task-t_root").is_none());
    });
}

#[gpui_kit::test]
fn with_nothing_waiting_captain_gets_the_width(cx: &mut TestAppContext) {
    let mut d = support::sample();
    d.loose_asks.clear();
    d.ask_trees.clear();
    let app = support::open(cx, d);
    app.window(cx, |w, _| {
        assert!(w.try_find("tray").is_none());
        assert!(w.try_find("captain-input").is_some());
    });
}

#[gpui_kit::test]
fn captain_panel_titles_its_state_beside_the_cards(cx: &mut TestAppContext) {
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
    let mut busy = data.clone();
    let app = support::open(cx, data);
    app.window(cx, |w, _| {
        assert_eq!(
            w.find("captain-title").label(),
            Some("Quoll opus · 上下文 12%"),
            "idle says nothing"
        );
        // Captain is in the middle; the cards are in the column to its right.
        let captain = w.find("captain-input").bounds();
        let tasks = w.find("tray").bounds();
        assert!(captain.right() <= tasks.left(), "{captain:?} vs {tasks:?}");
        assert!(captain.size.width > tasks.size.width);
    });
    if let Some(c) = busy.captain.as_mut() {
        c.pending_turns = 1;
    }
    app.set_data(cx, busy);
    app.window(cx, |w, _| {
        assert_eq!(
            w.find("captain-title").label(),
            Some("Quoll ◐ 在忙 opus · 上下文 12%")
        );
    });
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
        item("user", "assistant_text", "我是 **Quoll**。"),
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
            Some("Quoll：我是 **Quoll**。")
        );
        assert!(w.try_find("captain-msg-2").is_none());
        assert!(w.try_find("captain-thinking").is_none());
    });
    // Captain works on an answer: an empty Captain bubble below the newest message, on
    // Captain's side, gone when its turn is done.
    captain_status(cx, &app.store, "working");
    cx.run_until_parked();
    app.window(cx, |w, _| {
        assert_eq!(w.find("captain-thinking").label(), Some("Quoll 在想"));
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
        body: "Claude has not been trusted in the workspace /w/repos, so Quoll cannot start. Answer `trust` to trust this folder for Claude, or open `claude` there once and choose \"Yes, I trust this folder\".".into(),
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
        assert!(title.starts_with("Quoll ⚠ 等你信任工作区"), "{title}");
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
        assert!(long > short * 6., "long {long:?} short {short:?}");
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
        assert_eq!(w.find("captain-msg-1").label(), Some("Quoll：在，刚看完。"));
        // Every message says when; another day than today names the day.
        for id in ["captain-time-0", "captain-time-1"] {
            let stamp = w.find(id).label().unwrap_or_default().to_owned();
            assert!(stamp.contains(':'), "{id}: {stamp}");
        }
    });
}

/// Clicks a bubble's text; the notice line after it, if any.
fn click_message(
    cx: &mut TestAppContext,
    app: &support::TestApp,
    id: &'static str,
) -> Option<String> {
    let cmd = gpui_kit::Modifiers {
        platform: true,
        ..Default::default()
    };
    app.window(cx, |w, cx| {
        let b = w.find(id).bounds();
        // The first line of the text, whatever stands under the bubble.
        let at = gpui_kit::point(b.left() + gpui_kit::px(40.), b.top() + gpui_kit::px(18.));
        w.change_modifiers(cmd, cx);
        w.pointer_move(at, None, cx);
        w.pointer_down(at, gpui_kit::MouseButton::Left, cx);
        w.pointer_up(at, gpui_kit::MouseButton::Left, cx);
    });
    app.window(cx, |w, _| {
        w.try_find("captain-notice")
            .and_then(|n| n.label().map(str::to_owned))
    })
}

#[gpui_kit::test]
fn a_path_in_a_captain_message_opens_beside_it_or_in_the_editor(cx: &mut TestAppContext) {
    use captain_desktop::store::model::Run;
    use captain_desktop::ui::open_path::OpenWith;
    use captain_desktop::ui::tone::Tone;
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("src/foo.rs"), "x").unwrap();
    std::fs::write(dir.path().join("src/logo.icns"), [0, 1]).unwrap();
    let mut data = support::sample();
    let run = Run {
        id: "r_cap".into(),
        role: "captain".into(),
        cwd: dir.path().to_string_lossy().into_owned(),
        ..Run::default()
    };
    data.runs.insert(run.id.clone(), run);
    let app = support::open(cx, data);
    let item = |turn: &str, body: &str| {
        serde_json::json!({"id": turn, "runId": "r_cap", "turnId": turn, "origin": "user",
            "kind": "assistant_text", "body": body, "ok": null, "createdAt": "2026-12-22T00:00:00Z"})
    };
    let page = serde_json::json!({"nextCursor": null, "items": [
        item("t1", "`src/logo.icns` is not text"),
        item("t2", "src/gone.rs is not there now"),
        item("t3", "https://a.b/c is the pull request"),
        item("t4", "[run this now](vscode://x) for a look"),
        item("t6", "`src/foo.rs:81` has the bug"),
        item("t5", "[the file that went away](src/gone.rs)"),
    ]});
    cx.update(|cx| {
        cx.set_global(OpenWith(std::sync::Arc::new(|f| {
            let name = f.file.file_name().unwrap().to_string_lossy();
            (format!("opened {name} {:?}", f.line), Tone::Muted)
        })));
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
    let mut click = |id| click_message(cx, &app, id);
    assert_eq!(
        click("captain-msg-0").as_deref(),
        Some("opened logo.icns None")
    );
    // Named in passing and nowhere to be found: not a link, so the old notice stays.
    assert_eq!(
        click("captain-msg-1").as_deref(),
        Some("opened logo.icns None")
    );
    assert_eq!(
        click("captain-msg-5").as_deref(),
        Some("找不到文件 src/gone.rs")
    );
    let refused = click("captain-msg-3");
    assert!(refused.unwrap().contains("vscode://x"));
    assert_eq!(cx.opened_url(), None);
    click_message(cx, &app, "captain-msg-2");
    assert_eq!(cx.opened_url().as_deref(), Some("https://a.b/c"));
    click_message(cx, &app, "captain-msg-4");
    app.window(cx, |w, _| {
        assert_eq!(w.find("beside-name").label(), Some("foo.rs"));
        assert!(w.try_find("reader-source").is_some() && w.try_find("reader-view").is_none());
    });
}

#[gpui_kit::test]
fn the_switch_key_shows_the_terminal_and_back(cx: &mut TestAppContext) {
    use captain_desktop::app::routes::Route;
    use captain_desktop::app::shell::KEYS;
    let app = support::open(cx, support::sample());
    let mode = |cx: &mut TestAppContext| {
        app.window(cx, |w, _| w.find("captain-mode").label().map(str::to_owned))
    };
    assert_eq!(mode(cx).as_deref(), Some("Quoll 终端"));
    app.window(cx, |w, cx| w.press(KEYS[4], cx));
    assert_eq!(mode(cx).as_deref(), Some("对话"));
    // Back in the chat the keys go to the input box: typing and Enter sends.
    app.window(cx, |w, cx| w.press(KEYS[4], cx));
    assert_eq!(mode(cx).as_deref(), Some("Quoll 终端"));
    app.window(cx, |w, cx| w.input("你好", cx));
    app.window(cx, |w, cx| w.press("enter", cx));
    let calls = app.calls(cx);
    let sent = calls.iter().rfind(|c| c.method == "captain.send");
    assert_eq!(sent.expect("a send").params["text"], "你好");
    // From another page: Home, on the terminal; also when the panel already was on it.
    for _ in 0..2 {
        app.go(cx, Route::Settings);
        app.window(cx, |w, cx| w.press(KEYS[4], cx));
        assert_eq!(app.route(cx), Route::Home);
        assert_eq!(mode(cx).as_deref(), Some("对话"));
    }
}

#[gpui_kit::test]
fn the_switch_key_builds_home_on_the_terminal(cx: &mut TestAppContext) {
    use captain_desktop::app::routes::Route;
    use captain_desktop::app::shell::KEYS;
    let app = support::open(cx, support::sample());
    // Enough other pages that the frame dropped Home's view.
    for i in 0..9 {
        let slug = Some(format!("p{i}"));
        app.go(cx, Route::Wiki { slug });
        app.go(
            cx,
            Route::Task {
                id: format!("t_{i}"),
                tab: captain_desktop::app::routes::TaskTab::default(),
            },
        );
    }
    app.window(cx, |w, cx| w.press(KEYS[4], cx));
    assert_eq!(app.route(cx), Route::Home);
    app.window(cx, |w, _| {
        assert_eq!(w.find("captain-mode").label(), Some("对话"));
    });
}

/// Tasks, pull requests and tickets a message names are links; a task opens its page here, also
/// one the app learned of after the message.
#[gpui_kit::test]
fn a_name_in_a_captain_message_opens_what_it_names(cx: &mut TestAppContext) {
    use captain_desktop::app::routes::Route;
    use captain_desktop::store::model::Node;
    let app = support::open(cx, support::sample());
    let item = |turn: &str, body: &str| {
        serde_json::json!({"id": turn, "runId": "r_cap", "turnId": turn, "origin": "user",
            "kind": "assistant_text", "body": body, "ok": null, "createdAt": "2026-12-22T00:00:00Z"})
    };
    let page = serde_json::json!({"nextCursor": null, "items": [
        item("t1", "Add dark mode is done"),
        item("t2", "[Dark mode](captain://task/t_0000abcd) is done, look"),
        item("t3", "acme/site#12 is ready for review"),
        item("t4", "[Gone task](captain://task/t_0000dead) is done, look"),
        item("t5", "Start it with:\n`npm run dev`"),
    ]});
    let set = |cx: &mut TestAppContext,
               change: &dyn Fn(&mut captain_desktop::store::model::Data)| {
        cx.update(|cx| {
            app.store.update(cx, |s, cx| {
                let mut d = s.data().clone();
                change(&mut d);
                s.set_data(d, cx);
            });
        });
        cx.run_until_parked();
    };
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(move |m, _| {
                Ok(match m {
                    "captain.history" => page.clone(),
                    "artifact.list" => serde_json::json!({"items": [{"kind": "pr",
                        "ref": "https://github.com/acme/site/pull/12"}]}),
                    _ => serde_json::json!({}),
                })
            });
        });
    });
    set(cx, &|d| {
        d.bumps.insert("captain".into(), 1);
    });
    let id = "t_01a2908e379f70300000abcd";
    set(cx, &|d| {
        d.nodes.push(Node {
            id: id.into(),
            title: "Add dark mode".into(),
            ..Node::default()
        });
    });
    // The command stood alone on its line: it has a ▶.
    app.window(cx, |w, _| {
        assert_eq!(w.find("run-block-17").label(), Some("npm run dev"));
    });
    for message in ["captain-msg-0", "captain-msg-1"] {
        app.go(cx, Route::Home);
        assert_eq!(click_message(cx, &app, message), None);
        assert_eq!(app.route(cx), Route::task(id), "{message}");
    }
    app.go(cx, Route::Home);
    assert_eq!(
        click_message(cx, &app, "captain-msg-3").as_deref(),
        Some("找不到任务 t_0000dead")
    );
    click_message(cx, &app, "captain-msg-2");
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://github.com/acme/site/pull/12")
    );
}

/// Mac mini 12/22: at 900 px the chat beside the cards was a strip a few words wide. The cards
/// wait for the person to ask for them there.
#[gpui_kit::test]
fn a_narrow_window_leaves_the_width_to_the_chat(cx: &mut TestAppContext) {
    let app = support::open_wide(cx, support::sample(), 900.);
    let chat = |cx: &mut TestAppContext| {
        app.window(cx, |w, _| {
            assert!(w.find("captain-input").bounds().bottom() <= gpui_kit::px(820.));
            w.find("captain-title").bounds()
        })
    };
    let alone = chat(cx);
    assert!(alone.size.width >= gpui_kit::px(500.), "{alone:?}");
    app.window(cx, |w, _| assert!(w.try_find("tray").is_none()));
    app.window(cx, |w, cx| w.click("needs-you", cx));
    app.window(cx, |w, _| assert!(w.try_find("tray").is_some()));
    assert_eq!(chat(cx), alone, "the tray lies over the page");
}

/// Escape in the chat's box went to the open card: its box was emptied, the keyboard moved to it, and
/// the next number typed answered the card for good.
#[gpui_kit::test]
fn escape_in_the_chat_leaves_the_card_and_the_keyboard_alone(cx: &mut TestAppContext) {
    let mut d = support::sample();
    d.loose_asks[0].kind = "question".into();
    d.loose_asks[0].body = "发出去吗？".into();
    d.loose_asks[0].options = vec!["发".into(), "先不发".into()];
    let app = support::open(cx, d);
    app.window(cx, |w, cx| {
        w.click("ask-a_1-input", cx);
        w.input("等我看看", cx);
        w.click("captain-input", cx);
        w.press("escape", cx);
        w.input("1", cx);
        w.press("1", cx);
    });
    support::wait(cx, 600);
    let calls = app.calls(cx);
    assert!(calls.iter().all(|c| !c.method.starts_with("ask.")));
    app.window(cx, |w, cx| w.press("enter", cx));
    support::wait(cx, 600);
    let calls = app.calls(cx);
    let said = calls.iter().find(|c| c.method == "captain.send").unwrap();
    assert!(said.params["text"].as_str().unwrap().starts_with('1'));
    app.window(cx, |w, cx| {
        w.click("ask-a_1-input", cx);
        w.press("enter", cx);
    });
    support::wait(cx, 600);
    let calls = app.calls(cx);
    let answer = calls.iter().find(|c| c.method == "ask.answer").unwrap();
    assert_eq!(answer.params["text"], "等我看看");
}
