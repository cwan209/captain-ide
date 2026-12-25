//! Headless tests of the Needs-you cards (line H): every button answers with the daemon's own
//! method, a plan card goes to the plan, and an empty list says so. Cards alone, fake store.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::nav;
use captain_desktop::app::routes::{Route, TaskTab};
use captain_desktop::store::model::{Ask, Data, Run};
use captain_desktop::store::{FakeCall, Store};
use captain_desktop::views::asks::view::Cards;
use gpui_kit::test::{TestEventExt as _, TestWindowExt as _};
use gpui_kit::{
    AppContext as _, Context, Entity, TestAppContext, Window, WindowHandle, base::Root, px, size,
};
use serde_json::json;

struct Open {
    handle: WindowHandle<Root>,
    store: Entity<Store>,
}

fn open(cx: &mut TestAppContext, data: Data) -> Open {
    open_on(cx, data, None)
}

/// The cards of task `under`, as on its page.
fn open_on(cx: &mut TestAppContext, data: Data, under: Option<&str>) -> Open {
    let under = under.map(str::to_owned);
    cx.update(gpui_kit::init);
    let shell = cx.update(|cx| nav::install(|_| Store::fake(data), cx));
    let handle = cx.open_window(
        size(px(900.), px(700.)),
        |window, cx: &mut Context<Root>| {
            let view = cx.new(|cx| Cards::new(under, cx));
            Root::new(view, window, cx)
        },
    );
    cx.run_until_parked();
    Open {
        handle,
        store: shell.store,
    }
}

impl Open {
    fn window<R>(
        &self,
        cx: &mut TestAppContext,
        f: impl FnOnce(&mut Window, &mut gpui_kit::App) -> R,
    ) -> R {
        let out = cx
            .update_window(self.handle.into(), |_, window, cx| {
                window.render_frame(cx);
                f(window, cx)
            })
            .expect("window open");
        cx.run_until_parked();
        out
    }

    fn calls(&self, cx: &mut TestAppContext) -> Vec<FakeCall> {
        cx.update(|cx| self.store.read(cx).fake_calls())
    }

    /// The calls once what was pressed has settled.
    fn sent(&self, cx: &mut TestAppContext) -> Vec<FakeCall> {
        support::wait(cx, 600);
        self.calls(cx)
    }
}

#[gpui_kit::test]
fn a_permission_is_allowed_at_once(cx: &mut TestAppContext) {
    let app = open(cx, support::sample());
    app.window(cx, |w, _| {
        assert_eq!(w.find("ask-a_1").label(), Some("要你允许 · 加重试"));
    });
    app.window(cx, |w, cx| w.click("ask-a_1-0", cx));
    assert_eq!(app.calls(cx).len(), 1, "it goes out at once");
    let calls = app.sent(cx);
    assert_eq!(calls.len(), 1);
    assert_eq!(
        (calls[0].method.as_str(), &calls[0].params),
        ("ask.decide", &json!({"id": "a_1", "decision": "allow"}))
    );
    // The daemon still has it open long after: it was not settled, so it is back.
    app.window(cx, |w, _| assert!(w.try_find("ask-a_1").is_none()));
    support::wait(cx, 5000);
    app.window(cx, |w, _| assert!(w.try_find("ask-a_1").is_some()));
}

#[gpui_kit::test]
fn a_permission_is_denied_with_a_reason(cx: &mut TestAppContext) {
    let app = open(cx, support::sample());
    // Deny opens an input under the card; Enter sends the reason.
    app.window(cx, |w, cx| w.click("ask-a_1-1", cx));
    app.window(cx, |w, cx| w.input("别动生产库", cx));
    app.window(cx, |w, cx| w.press("enter", cx));
    let calls = app.sent(cx);
    assert_eq!(
        calls.last().map(|c| c.params.clone()),
        Some(json!({"id": "a_1", "decision": "deny", "message": "别动生产库"}))
    );
}

#[gpui_kit::test]
fn a_plan_card_goes_to_the_plan_and_no_card_says_so(cx: &mut TestAppContext) {
    let mut data = support::sample();
    data.loose_asks = vec![Ask {
        id: "a_2".into(),
        task_id: Some("t_root".into()),
        kind: "plan_review".into(),
        body: "Plan draft \"重写登录流程\" waits for your review.".into(),
        state: "open".into(),
        ..Ask::default()
    }];
    let app = open(cx, data);
    app.window(cx, |w, cx| w.click("ask-a_2-0", cx));
    let route = cx.update(|cx| nav::navigator(cx).read(cx).current().clone());
    assert_eq!(
        route,
        Route::Task {
            id: "t_root".into(),
            tab: TaskTab::Plan
        }
    );
    let mut d = support::sample();
    d.loose_asks.clear();
    cx.update(|cx| app.store.update(cx, |s, cx| s.set_data(d, cx)));
    cx.run_until_parked();
    app.window(cx, |w, _| assert!(w.try_find("asks-empty").is_some()));
}

/// "Merge these PRs?" over bare addresses did not say what goes in (real Claude, 12/25).
#[gpui_kit::test]
fn a_card_about_prs_names_them(cx: &mut TestAppContext) {
    let mut data = support::sample();
    data.loose_asks.clear();
    let app = open(cx, data.clone());
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(|m, _| {
                let pr = |n: u32, title: &str| {
                    json!({"taskId": "t_root", "ref": format!("https://github.com/o/r/pull/{n}"),
                        "title": title, "createdAt": "2026-12-25"})
                };
                Ok(match m {
                    "artifact.list" => json!({"items": [pr(1, "Kits"), pr(2, "Hours")]}),
                    _ => json!({}),
                })
            });
        });
    });
    data.loose_asks = vec![Ask {
        id: "a_2".into(),
        kind: "question".into(),
        author: "captain".into(),
        body: "合并这 2 个 PR 吗？\nhttps://github.com/o/r/pull/1 、https://github.com/o/r/pull/2"
            .into(),
        state: "open".into(),
        ..Ask::default()
    }];
    cx.update(|cx| app.store.update(cx, |s, cx| s.set_data(data, cx)));
    // The answer comes after the card is first drawn.
    app.window(cx, |_, _| ());
    app.window(cx, |w, _| {
        let notes = w.find("ask-a_2-notes");
        let said = notes.label().unwrap();
        assert!(
            said.contains("#1 Kits") && said.contains("#2 Hours"),
            "{said}"
        );
    });
    let read = app.calls(cx);
    let read = read.iter().filter(|c| c.method == "artifact.list").count();
    assert_eq!(read, 1);
}

/// `sample` with a second permission, `a_9`.
fn two() -> Data {
    let mut data = support::sample();
    let mut second = data.loose_asks[0].clone();
    second.id = "a_9".into();
    data.loose_asks.push(second);
    data
}

#[gpui_kit::test]
fn one_card_is_open_and_a_number_answers_it(cx: &mut TestAppContext) {
    let app = open(cx, two());
    let open = |cx: &mut TestAppContext| {
        // A card opens in height.
        support::wait(cx, 400);
        app.window(cx, |w, _| {
            ["a_1", "a_9"].map(|id| w.try_find(format!("ask-{id}-0")).is_some())
        })
    };
    assert_eq!(open(cx), [true, false]);
    // A click on a card opens it in place of the other, and gives the cards the keys.
    app.window(cx, |w, cx| w.click("ask-a_9-head", cx));
    assert_eq!(open(cx), [false, true]);
    app.window(cx, |w, cx| w.press("]", cx));
    assert_eq!(open(cx), [true, false]);
    app.window(cx, |w, cx| w.press("]", cx));
    app.window(cx, |w, cx| w.press("1", cx));
    assert_eq!(open(cx), [true, false], "the next one opens");
    let calls = app.sent(cx);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].params, json!({"id": "a_9", "decision": "allow"}));
    // Closed by hand: a number has nothing in sight to answer.
    app.window(cx, |w, cx| w.click("ask-a_1-head", cx));
    assert_eq!(open(cx), [false, false]);
    app.window(cx, |w, cx| w.press("1", cx));
    assert_eq!(app.sent(cx).len(), 1);
}

#[gpui_kit::test]
fn a_sentence_typed_at_the_cards_answers_nothing(cx: &mut TestAppContext) {
    let app = open(cx, support::sample());
    // The cards have the keys.
    app.window(cx, |w, cx| w.click("ask-a_1-head", cx));
    for key in [
        "y", "e", "s", "space", "n", "o", "t", "space", "y", "e", "t",
    ] {
        app.window(cx, |w, cx| w.press(key, cx));
    }
    assert!(app.sent(cx).is_empty());
    app.window(cx, |w, _| assert!(w.try_find("ask-a_1-input").is_none()));
    // Nor does a number in it: "yet 12" (walk-through 12/23, typed on Home before its box had the
    // keyboard).
    for key in ["space", "1", "2"] {
        support::wait(cx, 300);
        app.window(cx, |w, cx| w.press(key, cx));
    }
    assert!(app.sent(cx).is_empty());
    // By itself again, it answers.
    support::wait(cx, 2100);
    app.window(cx, |w, cx| w.press("1", cx));
    assert_eq!(app.sent(cx).len(), 1);
}

/// The next card moves to where the last one was pressed: a quick second press is not for it.
#[gpui_kit::test]
fn a_second_press_right_away_does_not_answer_the_next_card(cx: &mut TestAppContext) {
    let app = open(cx, two());
    app.window(cx, |w, cx| w.click("ask-a_1-head", cx));
    app.window(cx, |w, cx| w.press("1", cx));
    support::wait(cx, 400);
    app.window(cx, |w, cx| w.press("1", cx));
    app.window(cx, |w, cx| w.click("ask-a_9-0", cx));
    assert_eq!(app.sent(cx).len(), 1);
    app.window(cx, |w, cx| w.press("1", cx));
    assert_eq!(app.sent(cx).len(), 2);
}

/// Answered in a terminal while the pointer was on its button: the click said 删掉 to the next
/// question, which nobody had read.
#[gpui_kit::test]
fn a_press_meant_for_a_card_that_just_went_does_not_answer_the_next(cx: &mut TestAppContext) {
    let app = open(cx, two());
    cx.update(|cx| {
        app.store.update(cx, |s, cx| {
            let mut data = s.data().clone();
            data.loose_asks.retain(|a| a.id != "a_1");
            s.set_data(data, cx);
        });
    });
    support::wait(cx, 600);
    app.window(cx, |w, cx| w.click("ask-a_9-0", cx));
    assert!(app.sent(cx).is_empty());
    app.window(cx, |w, cx| w.click("ask-a_9-0", cx));
    assert_eq!(app.sent(cx).len(), 1);
}

/// Half an answer under the card: a number beside the box is meant for it.
#[gpui_kit::test]
fn a_number_answers_nothing_while_words_are_half_written(cx: &mut TestAppContext) {
    let app = open(cx, support::sample());
    app.window(cx, |w, cx| w.click("ask-a_1-1", cx));
    app.window(cx, |w, cx| w.input("别", cx));
    app.window(cx, |w, cx| w.press("1", cx));
    // The keys are the cards' again, the words are still there.
    app.window(cx, |w, cx| w.click("ask-a_1-head", cx));
    app.window(cx, |w, cx| w.click("ask-a_1-head", cx));
    app.window(cx, |w, cx| w.press("1", cx));
    assert!(app.sent(cx).is_empty());
    app.window(cx, |w, _| assert!(w.try_find("ask-a_1-input").is_some()));
}

#[gpui_kit::test]
fn a_double_click_answers_once(cx: &mut TestAppContext) {
    let app = open(cx, support::sample());
    app.window(cx, |w, cx| w.double_click("ask-a_1-0", cx));
    assert_eq!(app.sent(cx).len(), 1);
}

#[gpui_kit::test]
fn a_multiple_choice_question_shows_its_text_and_opens_the_terminal(cx: &mut TestAppContext) {
    let mut data = support::sample();
    data.loose_asks = vec![Ask {
        id: "a_q".into(),
        task_id: Some("t_root".into()),
        run_id: Some("r_q".into()),
        kind: "permission".into(),
        body: "AskUserQuestion\n\n{\"questions\": [{\"question\": \"用哪个数据库？\", \"options\": [{\"label\": \"PostgreSQL\"}]}]}".into(),
        state: "open".into(),
        ..Ask::default()
    }];
    data.runs.insert(
        "r_q".into(),
        Run {
            id: "r_q".into(),
            agent_status: Some("blocked".into()),
            agent_status_kind: Some("question".into()),
            ..Run::default()
        },
    );
    let app = open(cx, data);
    app.window(cx, |w, _| {
        assert_eq!(
            w.find("ask-a_q").label(),
            Some("问题，去终端回答 · 重写登录流程")
        );
        let body = w
            .find("ask-a_q-body")
            .label()
            .unwrap_or_default()
            .to_owned();
        assert!(body.starts_with("用哪个数据库？"), "{body}");
        assert!(!body.contains('{'), "{body}");
    });
    app.window(cx, |w, cx| w.click("ask-a_q-0", cx));
    let calls = app.calls(cx);
    assert_eq!(
        (calls[0].method.as_str(), &calls[0].params),
        ("run.takeover", &json!({"id": "r_q", "on": true}))
    );
    let route = cx.update(|cx| nav::navigator(cx).read(cx).current().clone());
    assert_eq!(route, Route::task("t_root"));
}

#[gpui_kit::test]
fn stopping_a_worker_that_did_not_hand_over_is_confirmed_and_closes_the_card(
    cx: &mut TestAppContext,
) {
    let mut data = support::sample();
    data.loose_asks = vec![Ask {
        id: "a_h".into(),
        task_id: Some("t_a".into()),
        run_id: Some("r_w".into()),
        kind: "stuck".into(),
        body: "Worker r_w on \"加重试\" (t_a) ended its turn twice without handing the task over or asking anything. Its last words:\n做完了\nDecide: stop it.".into(),
        state: "open".into(),
        ..Ask::default()
    }];
    let app = open(cx, data);
    app.window(cx, |w, _| {
        assert_eq!(w.find("ask-a_h").label(), Some("agent 停下来了 · 加重试"));
    });
    app.window(cx, |w, cx| support::click_label(w, "停止", cx));
    let calls = app.sent(cx);
    assert_eq!(
        (
            calls[0].method.as_str(),
            &calls[0].params,
            calls[0].confirmed
        ),
        ("run.stop", &json!({"id": "r_w"}), true)
    );
    assert_eq!(
        (calls[1].method.as_str(), &calls[1].params),
        ("ask.dismiss", &json!({"id": "a_h"}))
    );
}

/// The box said "write your own answer": nothing told who reads the words (Mac mini 12/23).
#[gpui_kit::test]
fn the_box_on_a_card_nobody_runs_says_that_captain_reads_it(cx: &mut TestAppContext) {
    let mut data = support::sample();
    data.loose_asks = vec![Ask {
        id: "a_s".into(),
        task_id: Some("t_a".into()),
        kind: "stuck".into(),
        body: "Quoll could not start \"加重试\": no such model. Fix it and change the task (or start it by hand); Quoll tries again only then, or after a daemon restart.".into(),
        state: "open".into(),
        ..Ask::default()
    }];
    let app = open(cx, data);
    app.window(cx, |_, _| ());
    app.window(cx, |w, _| {
        assert_eq!(w.find("ask-a_s-send").label(), Some("告诉 Quoll"));
        assert_eq!(w.find("ask-a_s-input").label(), Some("告诉 Quoll…"));
    });
}

/// Luke 12/22: "Long and not formatted". The title is whole, the evidence waits for a click.
#[gpui_kit::test]
fn a_failed_check_reads_line_by_line_and_unfolds(cx: &mut TestAppContext) {
    let mut data = support::sample();
    data.loose_asks = vec![Ask {
        id: "a_v".into(),
        task_id: Some("t_a".into()),
        kind: "verify_fail".into(),
        body: "Verification of \"加重试\" partial (1/2):\n重试没有上限。\n- [pass] 失败会重试\n- [fail] 最多三次：一直重试\nDetails: retry.rs 里没有计数".into(),
        options: vec!["Accept as is".into()],
        state: "open".into(),
        ..Ask::default()
    }];
    let app = open(cx, data);
    app.window(cx, |w, _| {
        assert_eq!(w.find("ask-a_v-title").label(), Some("加重试"));
        assert_eq!(
            w.find("ask-a_v-check-0").label(),
            Some("没过: 最多三次：一直重试")
        );
        assert_eq!(w.find("ask-a_v-check-1").label(), Some("通过: 失败会重试"));
        assert!(w.try_find("ask-a_v-details").is_none());
    });
    app.window(cx, |w, cx| w.click("ask-a_v-more", cx));
    app.window(cx, |w, _| {
        assert_eq!(
            w.find("ask-a_v-details").label(),
            Some("重试没有上限。\n\nretry.rs 里没有计数")
        );
        // Under the buttons, so opening it moved none of them out of a narrow window.
        let (button, evidence) = (
            w.find("ask-a_v-0").bounds(),
            w.find("ask-a_v-details").bounds(),
        );
        assert!(button.bottom() <= evidence.top(), "{button:?} {evidence:?}");
    });
    app.window(cx, |w, cx| w.click("ask-a_v-1", cx));
    let calls = app.sent(cx);
    assert_eq!(
        (calls[0].method.as_str(), &calls[0].params),
        ("ask.answer", &json!({"id": "a_v", "text": "Accept as is"}))
    );
}

/// A number held down repeats by itself: it must not go on to the next card.
#[gpui_kit::test]
fn a_held_key_is_one_press(cx: &mut TestAppContext) {
    let app = open(cx, two());
    app.window(cx, |w, cx| w.click("ask-a_9-head", cx));
    app.window(cx, |w, cx| w.click("ask-a_1-head", cx));
    app.window(cx, |w, cx| w.key_down("1", false, cx));
    for _ in 0..3 {
        support::wait(cx, 1000);
        app.window(cx, |w, cx| w.key_down("1", true, cx));
    }
    assert_eq!(app.sent(cx).len(), 1);
}

/// Seen in the real app 12/22: the command could not be copied, and once the person had cleared
/// the way there was nothing to press.
#[gpui_kit::test]
fn work_that_did_not_land_is_copied_or_tried_again(cx: &mut TestAppContext) {
    let mut data = support::sample();
    data.loose_asks = vec![Ask {
        id: "a_l".into(),
        task_id: Some("t_root".into()),
        kind: "event".into(),
        body: "Task t_root \"重写登录流程\" passed verification. There is no PR host, so Quoll merges finished work into main itself, but /w has uncommitted changes, which Quoll never touches. Nothing is lost: the work is on the branch captain/t_root. New tasks start without it until it is in main. Commit or stash your changes, then run: git -C /w merge --no-edit captain/t_root".into(),
        state: "open".into(),
        ..Ask::default()
    }];
    let app = open(cx, data);
    app.window(cx, |w, cx| w.click("ask-a_l-1", cx));
    let copied = cx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(
        copied.as_deref(),
        Some("git -C /w merge --no-edit captain/t_root")
    );
    assert!(app.calls(cx).is_empty());
    app.window(cx, |w, cx| w.click("ask-a_l-0", cx));
    let calls = app.sent(cx);
    assert_eq!(
        (calls[0].method.as_str(), &calls[0].params),
        ("ask.answer", &json!({"id": "a_l", "text": "Try again"}))
    );
}

/// With the daemon gone the reason was lost: the box stays until it went through (12/22).
#[gpui_kit::test]
fn a_reason_that_was_not_sent_stays_in_its_box(cx: &mut TestAppContext) {
    use captain_protocol::{CaptainError, ErrorCode};
    let app = open(cx, support::sample());
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            let mut tries = 0;
            s.answer_with(move |_, _| {
                tries += 1;
                if tries == 1 {
                    Err(CaptainError::new(ErrorCode::DaemonUnavailable, "gone"))
                } else {
                    Ok(json!({}))
                }
            });
        });
    });
    app.window(cx, |w, cx| w.click("ask-a_1-1", cx));
    app.window(cx, |w, cx| w.input("别动生产库", cx));
    app.window(cx, |w, cx| w.press("enter", cx));
    assert_eq!(app.sent(cx).len(), 1);
    // Refused: the card is back with its box open, and the words in it.
    app.window(cx, |_, _| ());
    app.window(cx, |w, _| assert!(w.try_find("ask-a_1-input").is_some()));
    // The button again keeps what is written.
    app.window(cx, |w, cx| w.click("ask-a_1-1", cx));
    app.window(cx, |w, cx| w.press("enter", cx));
    let calls = app.sent(cx);
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1].params["message"], "别动生产库");
    app.window(cx, |w, _| assert!(w.try_find("ask-a_1-input").is_none()));
}

/// A pasted answer lost its line breaks (12/22). ⇧↵ is one too, and sends nothing.
#[gpui_kit::test]
fn an_answer_keeps_its_lines(cx: &mut TestAppContext) {
    let app = open(cx, support::sample());
    app.window(cx, |w, cx| w.click("ask-a_1-1", cx));
    let tall = |cx: &mut TestAppContext| {
        app.window(cx, |w, _| {
            f32::from(w.find("ask-a_1-input").bounds().size.height)
        })
    };
    // As tall as the one-line boxes beside it, until there is more than a line.
    assert!((tall(cx) - 32.).abs() < 0.1, "{}", tall(cx));
    app.window(cx, |w, cx| {
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string("a: 1\n  b: 2".into()));
        w.press("secondary-v", cx);
    });
    assert!(tall(cx) > 50., "{}", tall(cx));
    app.window(cx, |w, cx| w.press("shift-enter", cx));
    assert!(app.calls(cx).is_empty());
    app.window(cx, |w, cx| w.input("c: 3", cx));
    app.window(cx, |w, cx| w.press("enter", cx));
    let sent = app.sent(cx).pop().expect("sent");
    assert_eq!(sent.params["message"], "a: 1\n  b: 2\nc: 3");
}

#[gpui_kit::test]
fn a_long_option_wraps_inside_its_card(cx: &mut TestAppContext) {
    let long = "Move every coupon rule into the new module, keep the old names as aliases for one \
                release, and print a warning whenever somebody still imports them from the old place";
    let mut data = support::sample();
    data.loose_asks = vec![Ask {
        id: "a_4".into(),
        task_id: Some("t_a".into()),
        kind: "question".into(),
        body: "Which way?".into(),
        options: vec!["Leave it".into(), long.into()],
        state: "open".into(),
        ..Ask::default()
    }];
    let app = open(cx, data);
    app.window(cx, |w, _| {
        let card = w.find("ask-a_4").bounds();
        let (short, wrapped) = (w.find("ask-a_4-0").bounds(), w.find("ask-a_4-1").bounds());
        assert_eq!(w.find("ask-a_4-1").label(), Some(long));
        assert!(wrapped.right() <= card.right(), "{wrapped:?} in {card:?}");
        assert!(wrapped.size.height > short.size.height, "{wrapped:?}");
    });
    app.window(cx, |w, cx| w.click("ask-a_4-1", cx));
    let calls = app.sent(cx);
    assert_eq!(
        calls.last().map(|c| c.params["text"].clone()),
        Some(json!(long))
    );
}

/// The words to be posted stood under the buttons, and the card was agreed to without them in sight
/// (real Claude, 12/25).
#[gpui_kit::test]
fn words_to_be_posted_stand_above_the_buttons(cx: &mut TestAppContext) {
    let mut d = support::sample();
    d.loose_asks[0].kind = "question".into();
    d.loose_asks[0].body =
        "Answer mira on #4 like this?\n\n> It is kept. Shall I add a test?".into();
    d.loose_asks[0].options = vec!["Post it".into(), "Not now".into()];
    let app = open(cx, d);
    app.window(cx, |w, _| {
        let body = w.find("ask-a_1-body");
        let said = body.label().unwrap_or_default();
        assert!(
            said.contains("#4 like this?\n> It is kept. Shall I"),
            "{said}"
        );
        assert!(body.bounds().bottom() <= w.find("ask-a_1-0").bounds().top());
        assert!(w.try_find("ask-a_1-notes").is_none());
    });
}

/// Luke 12/23: a worker wrote its answers into the text; the card cut it inside the first one and
/// had only a box.
#[gpui_kit::test]
fn answers_written_in_a_question_are_its_buttons(cx: &mut TestAppContext) {
    let mut d = support::sample();
    d.loose_asks[0].kind = "question".into();
    d.loose_asks[0].body = format!(
        "{}Which way? (A) Skip the rows, (B) Stop the import. Note: the old file is kept.",
        "Forty rows have no date. ".repeat(20)
    );
    let app = open(cx, d);
    app.window(cx, |w, _| {
        let label = |id: &'static str| w.find(id).label().map(str::to_owned).unwrap_or_default();
        let body = label("ask-a_1-body");
        assert!(body.starts_with("Which way?\nForty rows"), "{body}");
        assert!(body.ends_with('…'), "what it rests on is folded: {body}");
        assert!(w.find("ask-a_1-0").visible() && w.find("ask-a_1-1").visible());
        assert_eq!(label("ask-a_1-notes"), "Note: the old file is kept.");
        assert!(w.try_find("ask-a_1-title").is_some());
    });
    app.window(cx, |w, cx| w.click("ask-a_1-1", cx));
    let calls = app.sent(cx);
    assert_eq!(
        (calls[0].method.as_str(), &calls[0].params),
        (
            "ask.answer",
            &json!({"id": "a_1", "text": "(B) Stop the import"})
        )
    );
}

/// On the page of its own task the name is above already.
#[gpui_kit::test]
fn a_card_on_its_tasks_page_does_not_name_it_again(cx: &mut TestAppContext) {
    let app = open_on(cx, support::sample(), Some("t_a"));
    app.window(cx, |w, _| {
        assert!(w.try_find("ask-a_1-body").is_some());
        assert!(w.try_find("ask-a_1-title").is_none());
    });
}

/// A long command unfolds to its end: its last line was cut off and nothing said so (Mac mini
/// 12/23).
#[gpui_kit::test]
fn a_long_command_unfolds_whole(cx: &mut TestAppContext) {
    let mut data = support::sample();
    let lines: Vec<String> = (0..24).map(|i| format!("echo {i} \\")).collect();
    let mut one = data.loose_asks.remove(0);
    one.body = format!("Bash\n\n{}\n--remove-old-index", lines.join("\n"));
    data.loose_asks = vec![one];
    let app = open(cx, data);
    app.window(cx, |w, cx| w.click("ask-a_1-more", cx));
    app.window(cx, |w, _| {
        let details = w.find("ask-a_1-details");
        assert!(
            details
                .label()
                .unwrap_or_default()
                .ends_with("--remove-old-index")
        );
        assert!(
            details.bounds().size.height > px(300.),
            "{:?}",
            details.bounds()
        );
    });
}

/// Escape threw the answer away, and nothing brought it back.
#[gpui_kit::test]
fn escape_leaves_the_box_and_keeps_the_answer(cx: &mut TestAppContext) {
    let app = open(cx, support::sample());
    app.window(cx, |w, cx| w.click("ask-a_1-1", cx));
    app.window(cx, |w, cx| w.input("别动那个文件", cx));
    app.window(cx, |w, cx| w.press("escape", cx));
    // The keys are the cards' again: with words waiting a number answers nothing.
    app.window(cx, |w, cx| w.press("1", cx));
    assert!(app.sent(cx).is_empty());
    app.window(cx, |w, cx| w.click("ask-a_1-1", cx));
    app.window(cx, |w, cx| w.press("enter", cx));
    assert_eq!(app.sent(cx)[0].params["message"], "别动那个文件");
}
