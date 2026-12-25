//! Headless tests of the tray: the cards on any page, and an answer that can be taken back.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use std::cell::Cell;
use std::rc::Rc;

use captain_desktop::app::routes::{Route, TaskTab};
use captain_desktop::store::model::{Ask, Data, Run};
use captain_desktop::store::picks;
use captain_desktop::views::asks::held;
use captain_protocol::{CaptainError, ErrorCode};
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;
use serde_json::json;
use support::{TestApp, open, wait};

fn shows(app: &TestApp, cx: &mut TestAppContext, id: &str) -> bool {
    let id = id.to_owned();
    app.window(cx, |w, _| w.try_find(id).is_some())
}

fn label(app: &TestApp, cx: &mut TestAppContext, id: &str) -> String {
    let id = id.to_owned();
    app.window(cx, |w, _| {
        let found = w.try_find(id);
        found
            .and_then(|e| e.label().map(str::to_owned))
            .unwrap_or_default()
    })
}

/// The daemon refuses every call.
fn refuse(app: &TestApp, cx: &mut TestAppContext, code: ErrorCode, why: &'static str) {
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(move |_, _| Err(CaptainError::new(code, why)));
        });
    });
}

fn answers(app: &TestApp, cx: &mut TestAppContext) -> usize {
    let calls = app.calls(cx);
    calls
        .iter()
        .filter(|c| c.method.starts_with("ask."))
        .count()
}

/// The sample without its cards.
fn quiet() -> Data {
    let mut d = support::sample();
    d.loose_asks.clear();
    d.ask_trees.clear();
    d
}

/// Three questions, each in its own words: one text is drawn once for all cards that have it.
fn questions() -> Data {
    let mut d = quiet();
    d.loose_asks = (0..3)
        .map(|i| Ask {
            id: format!("a_{i}"),
            kind: "question".into(),
            body: format!("第 {i} 个服务用哪个端口？"),
            options: vec!["8080".into(), "9090".into()],
            state: "open".into(),
            ..Ask::default()
        })
        .collect();
    d
}

#[gpui_kit::test]
fn a_card_is_answered_without_leaving_the_page(cx: &mut TestAppContext) {
    let app = open(cx, support::sample());
    app.go(cx, Route::Settings);
    assert!(
        !shows(&app, cx, "tray"),
        "another page starts with its width"
    );
    app.window(cx, |w, cx| w.click("needs-you", cx));
    assert_eq!(app.route(cx), Route::Settings);
    app.window(cx, |w, cx| w.press("1", cx));
    assert_eq!(label(&app, cx, "needs-you"), "没有等你的事");
    assert_eq!(answers(&app, cx), 1);
    assert_eq!(app.route(cx), Route::Settings);
}

#[gpui_kit::test]
fn the_title_bar_and_the_cross_close_it(cx: &mut TestAppContext) {
    let app = open(cx, support::sample());
    assert!(
        shows(&app, cx, "tray"),
        "Home opens it when something waits"
    );
    app.window(cx, |w, cx| w.click("tray-close", cx));
    assert!(!shows(&app, cx, "tray"));
    // Closed by hand: a number answers nothing.
    app.window(cx, |w, cx| w.press("1", cx));
    wait(cx, 3100);
    assert_eq!(answers(&app, cx), 0);
    app.window(cx, |w, cx| w.click("needs-you", cx));
    assert!(shows(&app, cx, "tray"));
    app.window(cx, |w, cx| w.click("needs-you", cx));
    assert!(!shows(&app, cx, "tray"));
}

/// With questions waiting and the tray closed, a permission changed only the number in the bar and
/// its agent stood still (Luke 12/24).
#[gpui_kit::test]
fn a_new_permission_opens_the_closed_tray_at_its_card(cx: &mut TestAppContext) {
    let app = open(cx, questions());
    app.window(cx, |w, cx| w.click("tray-close", cx));
    let ask = |id: &str, kind: &str| Ask {
        id: id.into(),
        kind: kind.into(),
        body: format!("make {id}"),
        state: "open".into(),
        ..Ask::default()
    };
    let mut d = questions();
    d.loose_asks.push(ask("a_q", "question"));
    app.set_data(cx, d.clone());
    assert!(!shows(&app, cx, "tray"), "a question can wait");

    d.loose_asks.push(ask("a_p", "permission"));
    app.set_data(cx, d.clone());
    wait(cx, 600);
    assert!(shows(&app, cx, "ask-a_p-0"), "its buttons are in sight");
    assert!(!shows(&app, cx, "ask-a_0-0"));
    app.window(cx, |w, cx| w.press("1", cx));
    assert_eq!(answers(&app, cx), 0, "nobody turned to it");

    // Closed on that card: it stays closed until the next one.
    app.window(cx, |w, cx| w.click("tray-close", cx));
    d.loose_asks.retain(|a| a.id != "a_q");
    app.set_data(cx, d.clone());
    assert!(!shows(&app, cx, "tray"));
    d.loose_asks.push(ask("a_r", "permission"));
    app.set_data(cx, d);
    wait(cx, 600);
    assert!(shows(&app, cx, "ask-a_r-0"));
}

#[gpui_kit::test]
fn a_task_keeps_it_open_from_tab_to_tab(cx: &mut TestAppContext) {
    let app = open(cx, support::sample());
    let tab = |tab| Route::Task {
        id: "t_b".into(),
        tab,
    };
    app.go(cx, tab(TaskTab::Work));
    assert!(!shows(&app, cx, "tray"));
    app.window(cx, |w, cx| w.click("needs-you", cx));
    app.go(cx, tab(TaskTab::Report));
    assert!(shows(&app, cx, "tray"));
    app.go(cx, Route::Archive);
    assert!(!shows(&app, cx, "tray"));
}

/// Nothing was sent, so nothing that was written is lost.
#[gpui_kit::test]
fn a_failure_brings_the_card_back_with_its_words(cx: &mut TestAppContext) {
    let app = open(cx, support::sample());
    refuse(&app, cx, ErrorCode::DaemonUnavailable, "gone");
    app.window(cx, |w, cx| w.click("ask-a_1-1", cx));
    app.window(cx, |w, cx| w.input("别动生产库", cx));
    app.window(cx, |w, cx| w.press("enter", cx));
    wait(cx, 1000);
    assert_ne!(label(&app, cx, "strip-words"), "");
    assert!(shows(&app, cx, "ask-a_1-input"));
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(|_, _| Ok(serde_json::json!({})));
        });
    });
    app.window(cx, |w, cx| w.click("ask-a_1-1", cx));
    app.window(cx, |w, cx| w.press("enter", cx));
    let calls = app.calls(cx);
    let sent = calls.iter().rfind(|c| c.method == "ask.decide");
    assert_eq!(sent.expect("sent").params["message"], "别动生产库");
    wait(cx, 1000);
    assert!(!shows(&app, cx, "ask-a_1"));
}

/// Two windows on one daemon, or `capi ask answer`: the ask closes just before the answer arrives.
#[gpui_kit::test]
fn an_answer_to_a_card_closed_elsewhere_keeps_its_words(cx: &mut TestAppContext) {
    let app = open(cx, support::sample());
    refuse(&app, cx, ErrorCode::Conflict, "ask a_1 is already answered");
    app.window(cx, |w, cx| w.click("ask-a_1-1", cx));
    app.window(cx, |w, cx| w.input("别动生产库", cx));
    app.window(cx, |w, cx| w.press("enter", cx));
    app.set_data(cx, quiet());
    wait(cx, 1000);
    let said = label(&app, cx, "strip-words");
    assert!(said.contains("你写的没有送出"), "{said}");
    // The words are in the card's place, whole.
    assert!(shows(&app, cx, "ask-a_1-left"));
    app.window(cx, |w, cx| w.click("ask-a_1-left-copy", cx));
    let copied = cx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(copied.as_deref(), Some("别动生产库"));
}

/// The keys are the cards' only when no box and nothing else on the page wants them.
#[gpui_kit::test]
fn a_number_typed_to_captain_answers_nothing(cx: &mut TestAppContext) {
    let app = open(cx, support::sample());
    app.window(cx, |w, cx| w.click("captain-input", cx));
    app.window(cx, |w, cx| w.press("1", cx));
    wait(cx, 3100);
    assert_eq!(answers(&app, cx), 0);
    assert!(shows(&app, cx, "ask-a_1"));
}

/// Real Claude, 12/23: the card asked to accept a report nobody could open from there.
#[gpui_kit::test]
fn a_result_is_looked_at_before_it_is_accepted(cx: &mut TestAppContext) {
    let mut d = support::sample();
    d.ask_trees.clear();
    d.loose_asks = vec![Ask {
        id: "a_v".into(),
        task_id: Some("t_a".into()),
        kind: "verify_fail".into(),
        body: "Verification of \"加重试\" partial (1/2):\n- [pass] 能编译\n- [unchecked] 页面能打开：没有网络".into(),
        options: vec!["Accept as is".into()],
        state: "open".into(),
        ..Ask::default()
    }];
    let app = support::open(cx, d);
    app.window(cx, |w, cx| w.click("ask-a_v-0", cx));
    let there = Route::Task {
        id: "t_a".into(),
        tab: TaskTab::Result,
    };
    assert_eq!(app.route(cx), there);
}

/// Two versions of one eval had the same card, with an internal id in front of the question
/// (Mac mini 12/23), and the eval page could only open the whole list.
#[gpui_kit::test]
fn a_page_points_at_the_card_of_one_version_of_an_eval(cx: &mut TestAppContext) {
    let mut d = support::sample();
    d.ask_trees.clear();
    d.loose_asks.clear();
    for (n, model) in [(1, "haiku"), (2, "sonnet")] {
        let run = format!("r_{n}");
        d.runs.insert(
            run.clone(),
            Run {
                id: run.clone(),
                model: model.into(),
                variant: Some(n),
                ..Run::default()
            },
        );
        d.loose_asks.push(Ask {
            id: format!("a_v{n}"),
            task_id: Some("t_a".into()),
            run_id: Some(run),
            kind: "question".into(),
            body: "[trial tr_4d70406c] 用哪个端口？".into(),
            state: "open".into(),
            ..Ask::default()
        });
    }
    let app = open(cx, d);
    app.go(cx, Route::Settings);
    assert!(!shows(&app, cx, "tray"));
    cx.update(|cx| held::show("a_v2", cx));
    wait(cx, 600);
    assert!(shows(&app, cx, "tray"));
    assert_eq!(app.route(cx), Route::Settings);
    assert_eq!(label(&app, cx, "ask-a_v1-version"), "#1 haiku");
    assert_eq!(label(&app, cx, "ask-a_v2-version"), "#2 sonnet");
    // The second card is the open one, though the first comes before it.
    assert_eq!(label(&app, cx, "ask-a_v2-body"), "用哪个端口？");
    assert!(!shows(&app, cx, "ask-a_v1-body"));
}

/// On Home a number in a sentence answered the open card, and an answer cannot be taken back
/// (walk-through 12/23).
#[gpui_kit::test]
fn what_is_typed_on_home_goes_to_captain_and_answers_no_card(cx: &mut TestAppContext) {
    let app = open(cx, support::sample());
    assert!(shows(&app, cx, "tray"), "opened by itself");
    let press = |cx: &mut TestAppContext, key: &str| {
        app.window(cx, |w, cx| w.press(key, cx));
        wait(cx, 600);
    };
    press(cx, "1");
    assert_eq!(answers(&app, cx), 0);
    // Coming back to Home is no different.
    app.go(cx, Route::Settings);
    app.go(cx, Route::Home);
    press(cx, "1");
    assert_eq!(answers(&app, cx), 0);
    assert_eq!(label(&app, cx, "needs-you"), "等你处理 1");
    // Clicking the open card turns to it: its text, not its heading, which would close it.
    app.window(cx, |w, cx| w.click("ask-a_1-body", cx));
    press(cx, "1");
    assert_eq!(answers(&app, cx), 1);
}

/// Real keys on the Mac mini, 12/23: the text that was clicked had the keyboard and went away with
/// its card, and the next card took no key.
#[gpui_kit::test]
fn the_next_card_takes_keys_after_a_click_on_the_text_of_the_last(cx: &mut TestAppContext) {
    let d = questions();
    let app = open(cx, d);
    app.window(cx, |w, cx| w.click("ask-a_0-body", cx));
    for n in 1..=3 {
        app.window(cx, |w, cx| w.press("1", cx));
        wait(cx, 600);
        assert_eq!(answers(&app, cx), n);
    }
}

/// After a card was answered by keys the words for Captain went nowhere, and going Home, where the
/// app already was, did not help (keys only, 12/23).
#[gpui_kit::test]
fn the_home_key_on_home_gives_the_chat_the_keyboard(cx: &mut TestAppContext) {
    let app = open(cx, questions());
    app.window(cx, |w, cx| w.click("ask-a_0-body", cx));
    app.window(cx, |w, cx| w.press("1", cx));
    wait(cx, 600);
    app.window(cx, |w, cx| {
        w.press(captain_desktop::app::nav::KEYS[0], cx);
    });
    app.window(cx, |w, cx| w.input("继续 1", cx));
    app.window(cx, |w, cx| w.press("enter", cx));
    assert_eq!(answers(&app, cx), 1);
    let calls = app.calls(cx);
    let sent = calls.iter().find(|c| c.method == "captain.send");
    assert_eq!(sent.map(|c| &c.params["text"]), Some(&"继续 1".into()));
}

/// Half an answer written, then an offered one pressed: it said "answered elsewhere" (12/23).
#[gpui_kit::test]
fn words_beside_a_chosen_answer_are_not_blamed_on_someone_else(cx: &mut TestAppContext) {
    let app = open(cx, questions());
    app.window(cx, |w, cx| w.click("ask-a_0-input", cx));
    app.window(cx, |w, cx| w.input("也许", cx));
    app.window(cx, |w, cx| w.click("ask-a_0-0", cx));
    wait(cx, 600);
    assert_eq!(answers(&app, cx), 1);
    let left = label(&app, cx, "ask-a_0-left");
    assert_eq!(left, "你的选择已经送出，写的这段话没有发出去：");
}

/// The mouse on a card's button leaves the keyboard with what is being typed to Captain.
#[gpui_kit::test]
fn a_card_answered_with_the_mouse_leaves_the_keyboard_in_the_chat(cx: &mut TestAppContext) {
    let app = open(cx, questions());
    app.window(cx, |w, cx| w.click("captain-input", cx));
    app.window(cx, |w, cx| w.input("再加", cx));
    app.window(cx, |w, cx| w.click("ask-a_0-0", cx));
    wait(cx, 600);
    assert_eq!(answers(&app, cx), 1);
    app.window(cx, |w, cx| w.press("1", cx));
    app.window(cx, |w, cx| w.input(" 个测试", cx));
    wait(cx, 600);
    assert_eq!(answers(&app, cx), 1);
    app.window(cx, |w, cx| w.press("enter", cx));
    let calls = app.calls(cx);
    let sent = calls.iter().find(|c| c.method == "captain.send");
    assert_eq!(
        sent.map(|c| &c.params["text"]),
        Some(&"再加1 个测试".into())
    );
}

/// Clicking the heading of the card that had opened by itself closed it.
#[gpui_kit::test]
fn a_click_on_the_heading_turns_to_the_card_before_it_closes_it(cx: &mut TestAppContext) {
    let app = open(cx, support::sample());
    app.window(cx, |w, cx| w.click("ask-a_1-head", cx));
    wait(cx, 600);
    assert!(shows(&app, cx, "ask-a_1-body"));
    app.window(cx, |w, cx| w.click("ask-a_1-head", cx));
    wait(cx, 600);
    assert!(!shows(&app, cx, "ask-a_1-body"));
    app.window(cx, |w, cx| w.click("ask-a_1-head", cx));
    app.window(cx, |w, cx| w.press("1", cx));
    assert_eq!(answers(&app, cx), 1);
}

/// The open card was answered elsewhere, or the last one was answered and a new one came: the card
/// that opens in its place is not the one the person turned to.
#[gpui_kit::test]
fn a_card_that_opened_by_itself_waits_to_be_turned_to(cx: &mut TestAppContext) {
    let app = open(cx, quiet());
    app.window(cx, |w, cx| w.click("needs-you", cx));
    app.set_data(cx, support::sample());
    wait(cx, 600);
    app.window(cx, |w, cx| w.press("1", cx));
    assert_eq!(answers(&app, cx), 0);
    // `]` turns to it, and does not go past it.
    app.window(cx, |w, cx| w.press("]", cx));
    app.window(cx, |w, cx| w.press("1", cx));
    assert_eq!(answers(&app, cx), 1);
}

/// A finished eval waited for a pick and nothing said so (walk-through 12/23).
#[gpui_kit::test]
fn an_eval_to_pick_from_waits_with_the_others(cx: &mut TestAppContext) {
    let mut d = quiet();
    let row = picks::Row {
        id: "tr_1".into(),
        task_id: "t_a".into(),
        state: "done".into(),
        ended_at: None,
    };
    d.picks = vec![picks::ask(row)];
    let app = open(cx, d);
    assert_eq!(label(&app, cx, "needs-you"), "等你处理 1");
    app.window(cx, |w, cx| w.click("ask-pick-tr_1-0", cx));
    let to = Route::Task {
        id: "t_a".into(),
        tab: TaskTab::Trial,
    };
    assert_eq!(app.route(cx), to);
}

/// Real Claude, 12/23: "nothing needs you" while finished PRs waited to be read and merged.
#[gpui_kit::test]
fn finished_prs_are_a_quiet_line_under_the_cards(cx: &mut TestAppContext) {
    let mut d = quiet();
    d.nodes[2].display_state = "done".into();
    let app = open(cx, d.clone());
    let pr = |n: u32, title: &str| {
        json!({"taskId": "t_b", "url": format!("https://github.com/o/r/pull/{n}"), "title": title,
            "doing": {"state": "watching"},
            "status": {"state": "OPEN", "draft": true, "checks": "SUCCESS"}})
    };
    let two = Rc::new(Cell::new(false));
    let more = Rc::clone(&two);
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(move |method, _| {
                let mut prs = vec![pr(4, "标出部分付款")];
                prs.extend(more.get().then(|| pr(5, "候补人数上限")));
                Ok(match method {
                    "artifact.list" => json!({"items": [{"taskId": "t_b"}]}),
                    "task.prs" => json!({"items": prs, "failed": []}),
                    _ => json!({}),
                })
            });
        });
    });
    // Said before the tray was ever open; no card, so not "等你处理".
    d.bumps.insert("artifact.updated".into(), 1);
    app.set_data(cx, d.clone());
    cx.run_until_parked();
    assert_eq!(label(&app, cx, "needs-you"), "1 个 PR 等你看");
    assert!(!shows(&app, cx, "tray"));
    app.window(cx, |w, cx| w.click("needs-you", cx));
    cx.run_until_parked();
    let line = label(&app, cx, "prs-to-review");
    assert_eq!(line, "1 个 PR 等你看：标出部分付款");

    two.set(true);
    // One added to a finished task while the tray shows.
    d.bumps.insert("artifact.added".into(), 1);
    app.set_data(cx, d);
    cx.run_until_parked();
    assert_eq!(label(&app, cx, "prs-to-review"), "2 个 PR 等你看 ▾");
    assert_eq!(label(&app, cx, "needs-you"), "2 个 PR 等你看");
    app.window(cx, |w, cx| w.click("prs-to-review", cx));
    app.window(cx, |w, cx| w.click("pr-to-review-1", cx));
    assert_eq!(app.route(cx), Route::task("t_b"));
}

/// "这个 needs you 这边我想要能够跳转到具体的任务那边" (Luke, 12/24): the name of the task on a card.
#[gpui_kit::test]
fn a_cards_title_opens_that_very_task(cx: &mut TestAppContext) {
    let mut d = support::sample();
    d.loose_asks.push(Ask {
        id: "a_2".into(),
        task_id: Some("t_b".into()),
        kind: "question".into(),
        body: "用哪个端口？".into(),
        options: vec!["8080".into(), "9090".into()],
        state: "open".into(),
        ..Ask::default()
    });
    let app = open(cx, d);
    // The second card is closed. Beside the words of its title a click still opens it.
    assert_eq!(app.route(cx), Route::Home);
    app.window(cx, |w, _| {
        let (head, title) = (w.find("ask-a_2-head").bounds(), w.find("ask-a_2-title"));
        assert!(title.bounds().size.width < head.size.width / 2.);
    });
    app.window(cx, |w, cx| w.click("ask-a_2-title", cx));
    assert_eq!(app.route(cx), Route::task("t_b"), "the subtask's own page");
    // The card is there too, open, and nothing was answered on the way.
    assert!(shows(&app, cx, "ask-a_2-0") && !shows(&app, cx, "ask-a_1"));
    assert_eq!(answers(&app, cx), 0);
    // The open card's title leads there as well.
    app.go(cx, Route::Settings);
    app.window(cx, |w, cx| w.click("needs-you", cx));
    app.window(cx, |w, cx| w.click("ask-a_1-title", cx));
    assert_eq!(app.route(cx), Route::task("t_a"));
}
