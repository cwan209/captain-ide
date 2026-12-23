//! Headless UI test of the 评测 tab: real clicks through GPUI's test platform against canned
//! daemon answers, checked by the calls the tab makes.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

use captain_desktop::store::{
    Store,
    model::{Ask, Data, Node},
    picks,
};
use captain_desktop::views::asks::held;
use captain_desktop::views::trial::page::TrialPage;
use gpui_kit::{
    AppContext as _, Context, Entity, TestAppContext, WindowHandle, base::Root, px, size,
    test::TestWindowExt as _,
};
use serde_json::{Value, json};

type Log = Entity<Store>;

fn answer(method: &str, state: &str) -> Value {
    match method {
        "trial.presets" => json!({"defaultPreset": "quick", "dailyBudgetUsd": 10.0,
            "agentMaxBudgetUsd": 3.0, "spentTodayUsd": 1.0, "remainingUsd": 9.0,
            "presets": {"quick": {"variants": ["haiku", "sonnet"], "verifier": "commands", "budgetUsd": 1.0}}}),
        "trial.list" => json!({"items": [{"id": "tr_1", "state": state}]}),
        "trial.show" => json!({"trial": "tr_1", "task": "t_1", "state": state, "budgetUsd": 1.0,
            "spentUsd": 0.3, "verifier": "commands", "variants": [
              {"variant": 1, "model": "haiku", "outcome": "finished", "costUsd": 0.1,
               "verify": {"verdict": "pass", "passed": 3, "total": 3}},
              {"variant": 2, "model": "sonnet", "effort": "medium", "outcome": "finished", "costUsd": 0.2,
               "verify": {"verdict": "partial", "passed": 2, "total": 3, "summary": "misses the empty list"}}]}),
        "trial.start" => {
            json!({"estimate": {"totalUsd": 0.4, "samples": 5}, "trial": {"id": "tr_2"}})
        }
        "trial.pick" => json!({"branch": "captain/t_1"}),
        "trial.diff" | "code.diff" => {
            json!({"files": [{"path": "a.py", "status": "modified", "additions": 1, "deletions": 1}],
            "patch": "diff --git a/a.py b/a.py\n--- a/a.py\n+++ b/a.py\n@@ -1 +1 @@\n-x = 1\n+x = 2\n"})
        }
        _ => json!({}),
    }
}

/// The same trial on a task that has its own work, shown as #0.
fn on_done_task(method: &str) -> Value {
    let mut v = answer(method, "done");
    if method == "trial.show" {
        v["baseline"] = json!({"branch": "captain/t_1", "sha": "0123456789ab",
            "diff": {"files": 2, "insertions": 10, "deletions": 1},
            "verdict": {"verdict": "pass", "passed": 3, "total": 3}});
    }
    v
}

fn open(
    cx: &mut TestAppContext,
    state: &'static str,
) -> (WindowHandle<Root>, Entity<TrialPage>, Log) {
    open_with(cx, move |method| answer(method, state))
}

fn open_with(
    cx: &mut TestAppContext,
    reply: impl Fn(&str) -> Value + 'static,
) -> (WindowHandle<Root>, Entity<TrialPage>, Log) {
    cx.update(gpui_kit::init);
    let store = cx.new(|_| {
        let mut s = Store::fake(Data::default());
        s.answer_with(move |method, _| Ok(reply(method)));
        s
    });
    let mut page = None;
    let st = store.clone();
    let window = cx.open_window(
        size(px(1200.), px(700.)),
        |window, cx: &mut Context<Root>| {
            let view = cx.new(|cx| TrialPage::new(st, window, cx));
            page = Some(view.clone());
            Root::new(view, window, cx)
        },
    );
    let page = page.expect("built");
    cx.update(|cx| page.update(cx, |p, cx| p.open("t_1", true, "改 CSS", cx)));
    cx.run_until_parked();
    (window, page, store)
}

type Call = (String, Value, bool, bool);

fn calls(cx: &mut TestAppContext, log: &Log) -> Vec<Call> {
    cx.update(|cx| {
        log.read(cx)
            .fake_calls()
            .into_iter()
            .map(|c| (c.method, c.params, c.confirmed, c.dry_run))
            .collect()
    })
}

fn methods(cx: &mut TestAppContext, log: &Log) -> Vec<String> {
    calls(cx, log).into_iter().map(|c| c.0).collect()
}

#[gpui_kit::test]
fn shows_variants_with_the_suggestion(cx: &mut TestAppContext) {
    let (handle, _, log) = open(cx, "done");
    assert_eq!(
        methods(cx, &log),
        ["trial.presets", "trial.list", "trial.show", "ask.list"]
    );
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let row = window.find("variant-1").label().map(str::to_owned);
        assert_eq!(row.as_deref(), Some("#1 haiku 通过 3/3 花费 $0.10 用时 —"));
        assert!(window.find("variant-2").visible());
        // The cheapest pass is suggested up top.
        assert_eq!(
            window.find("trial-banner").label(),
            Some("☆ 建议选 #1 haiku")
        );
    })
    .unwrap();
}

/// The finished eval is itself an ask on the task, which must not take the way past it away.
#[gpui_kit::test]
fn a_task_that_waits_for_a_pick_can_start_without_one(cx: &mut TestAppContext) {
    let (handle, _, log) = open(cx, "done");
    cx.update(|cx| {
        log.update(cx, |s, cx| {
            let node = Node {
                id: "t_1".into(),
                display_state: "ready".into(),
                ..Node::default()
            };
            let row = picks::Row {
                id: "tr_1".into(),
                task_id: "t_1".into(),
                ..picks::Row::default()
            };
            let d = Data {
                nodes: vec![node],
                picks: vec![picks::ask(row)],
                ..Data::default()
            };
            assert_eq!(d.asks().count(), 1);
            s.set_data(d, cx);
        });
    });
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("trial-none").visible());
    })
    .unwrap();
}

/// Exploratory P24: every pick was refused there, yet the buttons and the suggestion stayed.
#[gpui_kit::test]
fn a_task_with_its_own_work_offers_no_pick(cx: &mut TestAppContext) {
    let (handle, _, _) = open_with(cx, on_done_task);
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("variant-1").visible());
        for id in ["pick-1", "pick-2", "trial-none"] {
            assert!(window.try_find(id).is_none(), "{id}");
        }
        // The task's own work comes first as #0.
        assert_eq!(
            window.find("variant-0").label(),
            Some("#0 原来的 通过 3/3 ")
        );
    })
    .unwrap();
}

/// One tick is enough: the variant is set beside the work the task already has.
#[gpui_kit::test]
fn ticking_a_variant_sets_it_beside_the_original(cx: &mut TestAppContext) {
    let (handle, _, log) = open_with(cx, on_done_task);
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("diff-2", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let [left, right] = ["compare-0", "compare-2"].map(|id| window.find(id).bounds());
        assert_eq!(left.origin.y, right.origin.y, "side by side");
        assert!(left.right() < right.origin.x);
        window.click("compare-between", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("compare-both").visible());
        assert!(window.try_find("compare-2").is_none());
    })
    .unwrap();
    let reads: Vec<_> = calls(cx, &log)
        .into_iter()
        .filter(|c| matches!(c.0.as_str(), "code.diff" | "trial.diff"))
        .map(|c| (c.0, c.1))
        .collect();
    assert_eq!(
        reads,
        [
            ("code.diff".to_owned(), json!({"taskId": "t_1"})),
            ("trial.diff".to_owned(), json!({"trialId": "tr_1", "a": 2})),
            (
                "trial.diff".to_owned(),
                json!({"trialId": "tr_1", "a": 2, "original": true})
            ),
        ]
    );
}

fn starts(cx: &mut TestAppContext, log: &Log) -> Vec<Call> {
    let all = calls(cx, log).into_iter();
    all.filter(|c| c.0 == "trial.start").collect()
}

fn click(handle: WindowHandle<Root>, id: &'static str, cx: &mut TestAppContext) {
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(id, cx);
    })
    .unwrap();
    cx.run_until_parked();
}

/// The button of a task without evals says the budget, so one press estimates and starts.
#[gpui_kit::test]
fn a_task_without_evals_starts_one_in_one_press(cx: &mut TestAppContext) {
    let (handle, _, log) = open_with(cx, |method| match method {
        "trial.list" => json!({"items": []}),
        _ => answer(method, "done"),
    });
    click(handle, "trial-eval", cx);
    let sent = starts(cx, &log);
    let kinds: Vec<_> = sent.iter().map(|c| (c.2, c.3)).collect();
    assert_eq!(kinds, [(false, true), (true, false)], "estimate, then go");
    assert_eq!(sent[1].1, json!({"taskId": "t_1", "preset": "quick"}));
}

/// Models typed by hand carry no figure of ours: their estimate waits for a go.
#[gpui_kit::test]
fn typed_models_show_their_estimate_first(cx: &mut TestAppContext) {
    let (handle, _, log) = open(cx, "done");
    for (id, text) in [
        ("trial-custom", ""),
        ("eval-models", "opus:high"),
        ("eval-budget", "2"),
    ] {
        click(handle, id, cx);
        if !text.is_empty() {
            cx.update_window(handle.into(), |_, window, cx| window.input(text, cx))
                .unwrap();
        }
    }
    click(handle, "custom-estimate", cx);
    assert_eq!(starts(cx, &log).len(), 1);
    click(handle, "trial-start", cx);
    let sent = starts(cx, &log);
    assert_eq!(
        sent[1].1,
        json!({"taskId": "t_1", "variants": ["opus:high"], "budgetUsd": 2.0})
    );
    assert!(sent[1].2 && !sent[1].3);
}

fn picks(cx: &mut TestAppContext, log: &Log) -> Vec<Call> {
    let all = calls(cx, log).into_iter();
    all.filter(|c| c.0 == "trial.pick").collect()
}

#[gpui_kit::test]
fn one_press_picks_at_once(cx: &mut TestAppContext) {
    let (handle, page, log) = open(cx, "done");
    click(handle, "pick-1", cx);
    let sent = picks(cx, &log);
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].1,
        json!({"trialId": "tr_1", "variant": 1, "reason": "验收全过里最便宜的"})
    );
    assert!(sent[0].2);
    cx.update(|cx| assert_eq!(page.read(cx).state().busy, None));
}

#[gpui_kit::test]
fn a_running_eval_stops_in_one_press(cx: &mut TestAppContext) {
    let (handle, _, log) = open(cx, "running");
    click(handle, "trial-stop", cx);
    let stops = |cx: &mut TestAppContext| {
        let sent = methods(cx, &log).into_iter();
        sent.filter(|m| m == "trial.stop").count()
    };
    assert_eq!(stops(cx), 1);
}

#[gpui_kit::test]
fn a_task_event_reads_the_list_again(cx: &mut TestAppContext) {
    let (_, _, store) = open(cx, "running");
    let lists = |cx: &mut TestAppContext| {
        calls(cx, &store)
            .iter()
            .filter(|c| c.0 == "trial.list")
            .count()
    };
    assert_eq!(lists(cx), 1);
    cx.update(|cx| {
        store.update(cx, |s, cx| {
            let mut d = s.data().clone();
            d.bumps.insert("task".into(), 1);
            s.set_data(d, cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(lists(cx), 2);
}

/// The race: a version at work has a clock and nothing to compare or pick yet.
#[gpui_kit::test]
fn a_running_version_ticks_and_offers_no_choice(cx: &mut TestAppContext) {
    let (handle, _, log) = open_with(cx, |method| match method {
        "trial.list" => json!({"items": [{"id": "tr_1", "state": "running"}]}),
        "trial.show" => {
            json!({"trial": "tr_1", "task": "t_1", "state": "running", "budgetUsd": 1.0,
            "spentUsd": 0.1, "verifier": "commands", "variants": [
              {"variant": 1, "model": "haiku", "run": "r_1", "outcome": "running", "turns": 4},
              {"variant": 2, "model": "sonnet", "run": "r_2", "outcome": "asked"}]})
        }
        "run.list" => json!({"items": [{"id": "r_1", "startedAt": "2026-12-20T00:00:00Z"},
            {"id": "r_2", "startedAt": "2026-12-20T00:00:00Z"}]}),
        _ => answer(method, "running"),
    });
    assert!(methods(cx, &log).contains(&"run.list".to_owned()));
    let said = |cx: &mut TestAppContext| {
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            for id in ["diff-1", "pick-1", "trial-none"] {
                assert!(window.try_find(id).is_none(), "{id}");
            }
            assert!(window.find("answer-2").visible());
            window.find("variant-1").label().map(str::to_owned)
        })
        .unwrap()
        .unwrap_or_default()
    };
    let first = said(cx);
    assert!(first.starts_with("#1 haiku 在做，第 4 轮"), "{first}");
    // The label's clock is the real one.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    assert_ne!(said(cx), first);

    // Its worker asks and waits inside the turn: the daemon still says `running`.
    let ask = Ask {
        id: "a_1".into(),
        task_id: Some("t_1".into()),
        run_id: Some("r_1".into()),
        kind: "question".into(),
        state: "open".into(),
        route_to: "user".into(),
        ..Ask::default()
    };
    cx.update(|cx| {
        log.update(cx, |s, cx| {
            let mut d = s.data().clone();
            d.loose_asks.push(ask);
            s.set_data(d, cx);
        });
    });
    cx.run_until_parked();
    let asks = said(cx);
    assert!(asks.starts_with("#1 haiku 在等你回答"), "{asks}");
    cx.update_window(handle.into(), |_, window, _| {
        assert!(window.find("answer-1").visible());
    })
    .unwrap();
    // The button points at that very question.
    click(handle, "answer-1", cx);
    let wanted = cx.update(|cx| held::answers(cx).read(cx).wanted.clone());
    assert_eq!(wanted, "a_1");
}

/// Mac mini 12/23: a stopped eval's version with no changes became the task's work.
#[gpui_kit::test]
fn a_version_without_changes_has_no_pick(cx: &mut TestAppContext) {
    let (handle, _, _) = open_with(cx, |method| {
        let mut v = answer(method, "stopped");
        if method == "trial.show" {
            v["variants"][0]["diff"] = json!({"files": 0});
            v["variants"][1]["diff"] = json!({"files": 1, "insertions": 3});
        }
        v
    });
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("pick-1").is_none());
        assert!(window.find("pick-2").visible());
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_variant_diff_opens_in_the_diff_view(cx: &mut TestAppContext) {
    let (handle, page, log) = open(cx, "done");
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("diff-1", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(methods(cx, &log).contains(&"trial.diff".to_owned()));
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("compare-1").visible());
        window.click("diff-close", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(cx.update(|cx| page.read(cx).state().compare.ticks().is_empty()));
}

/// A refusal comes after the press is long gone: the strip says it on any page.
#[gpui_kit::test]
fn a_refused_pick_can_be_pressed_again(cx: &mut TestAppContext) {
    use captain_protocol::{CaptainError, ErrorCode};
    let (handle, _, store) = open(cx, "done");
    cx.update(|cx| {
        store.update(cx, |s, _| {
            s.answer_with(|method, _| match method {
                "trial.pick" => Err(CaptainError::new(ErrorCode::DaemonUnavailable, "gone")),
                _ => Ok(answer(method, "done")),
            });
        });
    });
    for _ in 0..2 {
        click(handle, "pick-1", cx);
    }
    assert_eq!(picks(cx, &store).len(), 2);
}

/// Exploratory P22: two evals of one task, a pick made on one while the tab moves to the other.
/// Each goes to the eval it was made on.
#[gpui_kit::test]
fn a_pick_stays_with_its_eval_when_the_tab_moves(cx: &mut TestAppContext) {
    let (handle, page, log) = open(cx, "done");
    cx.update(|cx| {
        log.update(cx, |s, _| {
            s.answer_with(|method, params| {
                Ok(match method {
                    "trial.list" => json!({"items": [{"id": "tr_1", "state": "done"},
                        {"id": "tr_2", "state": "done"}]}),
                    "trial.show" => {
                        let mut v = answer(method, "done");
                        v["trial"] = params["trialId"].clone();
                        v
                    }
                    _ => answer(method, "done"),
                })
            });
        });
        page.update(cx, |p, cx| p.open("t_1", true, "改 CSS", cx));
    });
    cx.run_until_parked();
    click(handle, "pick-1", cx);
    click(handle, "trial-prev", cx);
    click(handle, "pick-2", cx);
    let sent = |cx: &mut TestAppContext| -> Vec<_> {
        let all = picks(cx, &log).into_iter();
        all.map(|c| (c.1["trialId"].clone(), c.1["variant"].clone()))
            .collect()
    };
    assert_eq!(
        sent(cx),
        [(json!("tr_2"), json!(1)), (json!("tr_1"), json!(2))]
    );
}

/// Switching the language builds the page again; the half-written form went with it (12/22).
#[gpui_kit::test]
fn a_half_written_form_survives_the_page_being_built_again(cx: &mut TestAppContext) {
    let (handle, _, log) = open(cx, "done");
    let again = |cx: &mut TestAppContext| {
        let st = log.clone();
        let page = handle
            .update(cx, |root, window, cx| {
                let view = cx.new(|cx| TrialPage::new(st, window, cx));
                *root = Root::new(view.clone(), window, cx);
                view
            })
            .unwrap();
        cx.update(|cx| page.update(cx, |p, cx| p.open("t_1", true, "改 CSS", cx)));
        cx.run_until_parked();
    };
    click(handle, "trial-custom", cx);
    for (id, text) in [("eval-models", "opus:high"), ("eval-budget", "2")] {
        click(handle, id, cx);
        cx.update_window(handle.into(), |_, window, cx| window.input(text, cx))
            .unwrap();
        cx.run_until_parked();
    }
    again(cx);
    click(handle, "custom-estimate", cx);
    let sent = starts(cx, &log);
    assert_eq!(
        sent[0].1,
        json!({"taskId": "t_1", "variants": ["opus:high"], "budgetUsd": 2.0})
    );
    again(cx);
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("custom-estimate").is_none(), "sent already");
    })
    .unwrap();
}
