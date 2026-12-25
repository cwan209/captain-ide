//! Headless tests of the check on a task's 工作区 tab: what its verifier does, read-only (Luke
//! 12/24: "verifier session is not visible?").
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use captain_desktop::app::routes::Route;
use captain_desktop::store::model::{Data, Run};
use captain_desktop::views::check::watch::Watch;
use captain_desktop::views::status::Status;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, TestAppContext};
use serde_json::{Value, json};

fn run(id: &str, role: &str, ended: bool) -> Run {
    Run {
        id: id.into(),
        task_id: Some("t_a".into()),
        role: role.into(),
        model: "haiku".into(),
        state: if ended { "exited" } else { "working" }.into(),
        created_at: Some(format!("2026-12-24T06:0{}:00Z", id.len())),
        ended_at: ended.then(|| "2026-12-24T06:09:00Z".into()),
        ..Run::default()
    }
}

/// `t_a` was worked on by `r_1`, and checked by `checks`.
fn data(checks: &[Run]) -> Data {
    let mut d = support::sample();
    for r in [run("r_1", "worker", true)].iter().chain(checks) {
        d.runs.insert(r.id.clone(), r.clone());
    }
    if let Some(n) = d.nodes.iter_mut().find(|n| n.id == "t_a") {
        n.current_run_id = Some("r_1".into());
        n.acceptance = "1. It builds\n2. Tests pass".into();
    }
    d
}

type LogOf = Rc<RefCell<String>>;

/// Opens `t_a` with `log` as what every verifier wrote so far.
fn open(cx: &mut TestAppContext, d: Data, log: &LogOf) -> support::TestApp {
    let app = support::open(cx, d);
    let log = Rc::clone(log);
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(move |method, params| {
                Ok(match method {
                    "run.log" => piece(&log.borrow(), params),
                    "verdict.list" => json!({"items": [
                        {"id": "v_2", "stage": "verifier", "result": "fail", "passed": 1, "total": 2,
                         "summary": "- [fail] Tests pass: one fails", "verifierRunId": "r_old",
                         "createdAt": "2026-12-24T06:08:00Z"},
                        {"id": "v_1", "stage": "commands", "result": "pass",
                         "summary": "verify commands passed: make lint",
                         "createdAt": "2026-12-24T06:02:00Z"}]}),
                    _ => json!({}),
                })
            });
        });
    });
    app.go(cx, Route::task("t_a"));
    app.window(cx, |_, _| ());
    app
}

fn piece(log: &str, params: &Value) -> Value {
    let from = usize::try_from(params["offset"].as_u64().unwrap()).unwrap();
    json!({"data": STANDARD.encode(&log[from..]), "offset": from, "nextOffset": log.len(),
        "size": log.len(), "eof": true})
}

fn call(id: &str, command: &str, why: &str) -> String {
    let input = json!({"command": command, "description": why});
    let v = json!({"type": "assistant", "message": {"content": [
        {"type": "tool_use", "id": id, "name": "Bash", "input": input}]}});
    format!("{v}\n")
}

fn result(id: &str, out: &str) -> String {
    let v = json!({"type": "user", "message": {"content": [
        {"type": "tool_result", "tool_use_id": id, "content": out}]}});
    format!("{v}\n")
}

fn reads(app: &support::TestApp, cx: &mut TestAppContext) -> usize {
    let calls = app.calls(cx);
    calls
        .iter()
        .filter(|c| c.method == "run.log" && c.params["id"] == "r_new")
        .count()
}

#[gpui_kit::test]
fn a_check_going_on_is_followed_without_a_place_to_write(cx: &mut TestAppContext) {
    let log: LogOf = Rc::new(RefCell::new(call("a", "make", "[1] Build it")));
    let app = open(cx, data(&[run("r_new", "verifier", false)]), &log);
    app.window(cx, |w, _| {
        assert_eq!(w.find("front-check").selected(), Some(true));
        assert_eq!(w.find("check-head").label(), Some("haiku · 验收中"));
        assert_eq!(
            w.find("check-progress").label(),
            Some("验到第 1 条，共 2 条：It builds")
        );
        assert_eq!(w.find(("check-step", 0usize)).label(), Some("Build it"));
        assert!(w.try_find("check-commands").is_some());
        assert!(w.try_find("term-pane").is_none() && w.try_find("term-input").is_none());
    });
    log.borrow_mut().push_str(&result("a", "ok"));
    log.borrow_mut()
        .push_str(&call("b", "make test", "[2] Run the tests"));
    support::wait(cx, 1100);
    app.window(cx, |w, _| {
        assert_eq!(
            w.find("check-progress").label(),
            Some("验到第 2 条，共 2 条：Tests pass")
        );
        assert_eq!(
            w.find(("check-step", 1usize)).label(),
            Some("Run the tests")
        );
    });
}

#[gpui_kit::test]
fn nothing_is_read_for_a_check_that_is_not_on_screen(cx: &mut TestAppContext) {
    let log: LogOf = Rc::default();
    let app = open(cx, data(&[run("r_new", "verifier", false)]), &log);
    assert!(reads(&app, cx) > 0);
    app.window(cx, |w, cx| w.click("front-agent", cx));
    app.window(cx, |w, _| assert!(w.try_find("term-pane").is_some()));
    let before = reads(&app, cx);
    support::wait(cx, 3000);
    assert_eq!(reads(&app, cx), before);
    app.window(cx, |w, cx| w.click("front-check", cx));
    support::wait(cx, 1100);
    let now = reads(&app, cx);
    assert!(now > before);
    app.go(cx, Route::Home);
    support::wait(cx, 3000);
    assert_eq!(reads(&app, cx), now);
}

#[gpui_kit::test]
fn an_earlier_check_can_be_looked_back_at(cx: &mut TestAppContext) {
    let log: LogOf = Rc::new(RefCell::new(
        call("a", "make", "Build it") + &result("a", "ok"),
    ));
    let checks = [
        run("r_old", "verifier", true),
        run("r_newer", "verifier", true),
    ];
    let app = open(cx, data(&checks), &log);
    // Over: the page opens with the agent's terminal, as ever.
    app.window(cx, |w, _| assert!(w.try_find("term-pane").is_some()));
    app.window(cx, |w, cx| w.click("front-check", cx));
    app.window(cx, |w, _| {
        assert_eq!(w.find("check-head").label(), Some("haiku · 没有结论"));
        assert!(w.try_find("check-verdict").is_none());
    });
    app.window(cx, |w, cx| w.click(("check-pick", 1usize), cx));
    app.window(cx, |w, _| {
        assert_eq!(w.find(("check-pick", 1usize)).selected(), Some(true));
        assert!(w.try_find("check-verdict").is_some());
        assert_eq!(w.find(("check-step", 0usize)).label(), Some("Build it"));
    });
}

/// A check that begins takes the terminal away from nobody.
#[gpui_kit::test]
fn a_check_that_starts_does_not_cover_the_terminal(cx: &mut TestAppContext) {
    let app = open(cx, data(&[]), &Rc::default());
    app.window(cx, |w, _| assert!(w.try_find("work-front").is_none()));
    app.set_data(cx, data(&[run("r_new", "verifier", false)]));
    app.window(cx, |w, _| {
        assert!(w.try_find("term-pane").is_some());
        assert_eq!(w.find("front-check").selected(), Some(false));
    });
    app.go(cx, Route::Home);
    app.go(cx, Route::task("t_a"));
    app.window(cx, |w, _| assert!(w.try_find("check-view").is_some()));
}

/// Before the verifier: which of the repository's checks runs, since when, and what it prints.
#[gpui_kit::test]
fn the_check_commands_are_followed_before_the_verifier_starts(cx: &mut TestAppContext) {
    let mut d = data(&[]);
    if let Some(n) = d.nodes.iter_mut().find(|n| n.id == "t_a") {
        n.intent = "verify".into();
    }
    let app = support::open(cx, d.clone());
    let said = Rc::new(RefCell::new("compiling"));
    let now = Rc::clone(&said);
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(move |method, params| {
                let kept = params.get("runId").is_some();
                Ok(match method {
                    "verdict.checks" => json!({"commands": [
                        {"command": "make lint", "state": "passed", "output": "fine",
                         "startedAt": "2026-12-24T06:00:00Z", "endedAt": "2026-12-24T06:00:45Z"},
                        {"command": "make test", "output": *now.borrow(),
                         "state": if kept { "passed" } else { "running" },
                         "startedAt": "2026-12-24T06:00:45Z",
                         "endedAt": kept.then_some("2026-12-24T06:02:05Z")}]}),
                    "run.log" => piece("", params),
                    _ => json!({"items": []}),
                })
            });
        });
    });
    app.go(cx, Route::task("t_a"));
    app.window(cx, |w, _| {
        assert_eq!(w.find("check-head").label(), Some("检查命令 · 运行中"));
        assert_eq!(
            w.find(("check-command", 0usize)).label(),
            Some("make lint · 45 秒")
        );
        assert!(w.try_find("term-input").is_none());
    });
    let looks = |cx: &mut TestAppContext| {
        let calls = app.calls(cx);
        calls
            .iter()
            .filter(|c| c.method == "verdict.checks")
            .count()
    };
    let before = looks(cx);
    *said.borrow_mut() = "linking";
    support::wait(cx, 2100);
    assert!(looks(cx) > before);

    // The verifier starts: its log follows, with the commands above it, read once.
    d.runs
        .insert("r_new".into(), run("r_new", "verifier", false));
    app.set_data(cx, d);
    support::wait(cx, 1100);
    app.window(cx, |w, _| {
        assert_eq!(w.find("check-head").label(), Some("haiku · 验收中"));
        assert_eq!(
            w.find(("check-command", 1usize)).label(),
            Some("make test · 1 分 20 秒")
        );
    });
    let once = looks(cx);
    support::wait(cx, 3000);
    assert_eq!(looks(cx), once);
}

/// The line under a task's title: how long its check has run, and on what.
#[gpui_kit::test]
fn the_status_says_how_long_the_check_has_run_and_what_it_is_at(cx: &mut TestAppContext) {
    let mut d = data(&[]);
    if let Some(n) = d.nodes.iter_mut().find(|n| n.id == "t_a") {
        n.intent = "verify".into();
    }
    let ago = |s| (jiff::Timestamp::now() - jiff::SignedDuration::from_secs(s)).to_string();
    let mut verifier = run("r_new", "verifier", false);
    verifier.created_at = Some(ago(400));
    let mut line: Value = serde_json::from_str(&call("a", "make e2e", "[2] Run it all")).unwrap();
    line["timestamp"] = json!(ago(130));
    let log = format!("{line}\n");
    let app = support::open(cx, d.clone());
    let commands = json!({"commands": [
        {"command": "make lint", "state": "passed", "output": "", "startedAt": ago(1300),
         "endedAt": ago(1000)},
        {"command": "make test", "state": "running", "output": "", "startedAt": ago(1000),
         "endedAt": null}]});
    let watch = cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(move |method, params| {
                Ok(match method {
                    "verdict.checks" => commands.clone(),
                    "run.log" => piece(&log, params),
                    _ => json!({}),
                })
            });
        });
        cx.new(|cx| Watch::new(app.store.clone(), cx))
    });
    let at = |cx: &mut TestAppContext| {
        cx.run_until_parked();
        cx.update(|cx| {
            let now = app.store.read(cx).data().checking.get("t_a").cloned();
            now.map(|c| (c.minutes, c.at))
        })
    };
    assert_eq!(at(cx), Some((21, Some(("make test".into(), 16)))));
    d.runs.insert("r_new".into(), verifier);
    app.set_data(cx, d.clone());
    support::wait(cx, 6100);
    assert_eq!(at(cx), Some((21, Some(("Run it all".into(), 2)))));
    if let Some(n) = d.nodes.iter_mut().find(|n| n.id == "t_a") {
        n.intent = "done".into();
    }
    app.set_data(cx, d);
    support::wait(cx, 3100);
    assert_eq!(at(cx), None);
    drop(watch);
}

/// The person has a failed check run again: the task stays "to do" and no agent is at work.
#[gpui_kit::test]
fn a_failed_check_that_runs_again_says_so(cx: &mut TestAppContext) {
    let mut d = data(&[]);
    if let Some(n) = d.nodes.iter_mut().find(|n| n.id == "t_a") {
        n.intent = "todo".into();
        n.display_state = "failed".into();
        n.verdict = serde_json::from_value(json!({"stage": "commands", "result": "fail"})).unwrap();
    }
    // Its card went when the check began again.
    d.ask_trees.clear();
    d.loose_asks.clear();
    let app = support::open(cx, d);
    let state = Rc::new(Cell::new("failed"));
    let now = Rc::clone(&state);
    let watch =
        cx.update(|cx| {
            app.store.update(cx, |s, _| {
                s.answer_with(move |_, _| {
                Ok(json!({"commands": [{"command": "make test", "state": now.get(), "output": "",
                    "startedAt": "2026-12-24T06:00:00Z", "endedAt": null}]}))
            });
            });
            cx.new(|cx| Watch::new(app.store.clone(), cx))
        });
    let status = |cx: &mut TestAppContext| {
        support::wait(cx, 3100);
        cx.update(|cx| {
            let d = app.store.read(cx).data();
            Status::of(d, d.node("t_a").unwrap())
        })
    };
    assert_ne!(status(cx), Status::Verifying);
    app.go(cx, Route::task("t_a"));
    app.window(cx, |w, cx| w.click("front-check", cx));
    let head = |cx: &mut TestAppContext| {
        app.window(cx, |w, _| {
            let head = w.try_find("check-head");
            head.and_then(|h| h.label().map(str::to_owned))
        })
    };
    let running = Some("检查命令 · 运行中".to_owned());
    assert_ne!(head(cx), running);
    state.set("running");
    assert_eq!(status(cx), Status::Verifying);
    assert_eq!(head(cx), running);
    state.set("failed");
    assert_ne!(status(cx), Status::Verifying);
    assert_ne!(head(cx), running);
    drop(watch);
}

/// The verdict comes after the last command, and its turn is cut short, which is no error.
#[gpui_kit::test]
fn the_verdict_comes_into_view_and_no_error_is_told(cx: &mut TestAppContext) {
    let steps: String = (0..60)
        .map(|i| call(&format!("c{i}"), "make", "[1] Build it"))
        .collect();
    let log: LogOf = Rc::new(RefCell::new(steps));
    let mut d = data(&[run("r_old", "verifier", false)]);
    let app = open(cx, d.clone(), &log);
    let judged = Rc::new(Cell::new(false));
    let (logs, now) = (Rc::clone(&log), Rc::clone(&judged));
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(move |method, params| {
                Ok(match method {
                    "run.log" => piece(&logs.borrow(), params),
                    "verdict.list" if now.get() => json!({"items": [
                        {"id": "v_1", "stage": "verifier", "result": "pass", "passed": 2,
                         "total": 2, "summary": "- [pass] one\n- [pass] two",
                         "verifierRunId": "r_old", "createdAt": "2026-12-24T06:08:00Z"}]}),
                    "verdict.list" => json!({"items": []}),
                    _ => json!({}),
                })
            });
        });
    });
    app.go(cx, Route::Home);
    app.go(cx, Route::task("t_a"));
    support::wait(cx, 1100);
    let scroll = |cx: &mut TestAppContext, y: f32| {
        app.window(cx, |w, cx| {
            let by = gpui_kit::point(gpui_kit::px(0.), gpui_kit::px(y));
            w.scroll("check-view", gpui_kit::ScrollDelta::Pixels(by), cx);
        });
    };
    let last = |cx: &mut TestAppContext| {
        app.window(cx, |w, _| w.find(("check-step", 59usize)).bounds().bottom())
    };
    // One who scrolled up, however little, is left there as more comes.
    let end = last(cx);
    scroll(cx, 5.);
    let there = last(cx);
    assert!(there > end);
    log.borrow_mut().push_str(&call("z", "make", "[1] Again"));
    support::wait(cx, 2100);
    app.window(cx, |w, _| {
        assert!(w.try_find(("check-step", 60usize)).is_some());
    });
    assert_eq!(last(cx), there);
    scroll(cx, -900.);

    let mut cut = json!({"type": "result", "is_error": true, "subtype": "error_during_execution"})
        .to_string();
    cut.push('\n');
    log.borrow_mut().push_str(&cut);
    judged.set(true);
    d.runs
        .insert("r_old".into(), run("r_old", "verifier", true));
    app.set_data(cx, d);
    support::wait(cx, 2100);
    app.window(cx, |_, _| ());
    app.window(cx, |w, _| {
        let page = w.find("check-view").bounds();
        let verdict = w.find("check-verdict").bounds();
        assert!(verdict.bottom() <= page.bottom(), "{verdict:?} in {page:?}");
        assert!(w.try_find("check-line").is_none());
    });
}

/// The rows of a round whose `make test` failed, where the daemon still has a round in which it
/// printed `kept`.
fn failed_round(cx: &mut TestAppContext, kept: &str) -> Vec<String> {
    let printed = "ok\n".repeat(30);
    let told = format!("`make test` failed:\n{printed}AssertionError\n(exit code 2)");
    let kept = format!("{printed}{kept}");
    let mut d = data(&[]);
    if let Some(n) = d.nodes.iter_mut().find(|n| n.id == "t_a") {
        let v = json!({"stage": "commands", "result": "fail"});
        n.verdict = serde_json::from_value(v).ok();
    }
    let app = support::open(cx, d);
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(move |method, params| {
                Ok(match method {
                    "verdict.list" => json!({"items": [
                        {"id": "v_1", "stage": "commands", "result": "fail", "runId": "r_1",
                         "summary": told, "createdAt": "2026-12-24T06:08:00Z"}]}),
                    "verdict.checks" if params["runId"] == "r_1" => json!({"commands": [
                        {"command": "make lint", "state": "passed", "output": "fine",
                         "startedAt": "2026-12-24T06:00:00Z", "endedAt": "2026-12-24T06:00:45Z"},
                        {"command": "make test", "state": "failed", "output": kept,
                         "startedAt": "2026-12-24T06:00:45Z", "endedAt": "2026-12-24T06:02:05Z"},
                        {"command": "make e2e", "state": "waiting", "output": ""}]}),
                    _ => json!({}),
                })
            });
        });
    });
    app.go(cx, Route::task("t_a"));
    app.window(cx, |w, cx| w.click("front-check", cx));
    app.window(cx, |_, _| ());
    let rows: Vec<String> = app.window(cx, |w, _| {
        assert_eq!(w.find("check-head").label(), Some("检查命令 · 没过"));
        assert!(w.try_find("check-not-begun").is_some());
        let rows = (0..3usize).filter_map(|i| w.try_find(("check-command", i)));
        rows.filter_map(|r| r.label().map(str::to_owned)).collect()
    });
    // A click shows all of its output, and the next one folds it again.
    let last = rows.iter().position(|r| r.contains("没过")).unwrap();
    let height = |cx: &mut TestAppContext| {
        app.window(cx, |_, _| ());
        app.window(cx, |w, _| {
            w.find(("check-command", last)).bounds().size.height
        })
    };
    let folded = height(cx);
    app.window(cx, |w, cx| w.click(("check-command", last), cx));
    assert!(height(cx) > folded * 2.);
    app.window(cx, |w, cx| w.click(("check-command", last), cx));
    assert_eq!(height(cx), folded);
    rows
}

#[gpui_kit::test]
fn a_failed_round_shows_each_command_and_how_it_ended(cx: &mut TestAppContext) {
    assert_eq!(
        failed_round(cx, "AssertionError\n(exit code 2)"),
        [
            "make lint · 45 秒",
            "make test · 没过 · 退出码 2 · 1 分 20 秒",
            "make e2e · 没有跑"
        ]
    );
}

#[gpui_kit::test]
fn the_commands_of_a_later_round_are_not_shown_as_this_ones(cx: &mut TestAppContext) {
    assert_eq!(
        failed_round(cx, "SyntaxError\n(exit code 2)"),
        ["make test · 没过 · 退出码 2"]
    );
}

/// What the verifier says after handing in its verdict is that verdict again, broken off.
#[gpui_kit::test]
fn the_verdict_is_told_once_and_ends_the_progress(cx: &mut TestAppContext) {
    let say = |text: &str| {
        let v = json!({"type": "assistant", "message": {"content": [
            {"type": "text", "text": text}]}});
        format!("{v}\n")
    };
    let verdict = "capi verdict record t_a --result pass --summary all";
    let log: LogOf = Rc::new(RefCell::new(
        call("a", "make", "[1] Build it") + &result("a", "ok") + &call("b", verdict, "[1] Record"),
    ));
    let app = open(cx, data(&[run("r_new", "verifier", false)]), &log);
    app.window(cx, |w, _| assert!(w.try_find("check-progress").is_some()));
    let height = |cx: &mut TestAppContext| {
        app.window(cx, |w, _| {
            assert!(w.try_find("check-progress").is_none());
            w.find("check-body-end").bounds().top()
        })
    };
    log.borrow_mut().push_str(&result("b", "recorded"));
    support::wait(cx, 1100);
    let before = height(cx);
    log.borrow_mut()
        .push_str(&say("[pass] It builds. I did not"));
    support::wait(cx, 1100);
    assert_eq!(height(cx), before);
}

/// Codex checks in its terminal: "this check left no log", the page said (Mac mini 12/25).
#[gpui_kit::test]
fn a_check_in_a_terminal_shows_the_steps_the_daemon_tells(cx: &mut TestAppContext) {
    let app = support::open(cx, data(&[run("r_new", "verifier", true)]));
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(move |method, params| {
                Ok(match method {
                    "run.log" => piece("\u{1b}[2J the picture\r\n", params),
                    "run.steps" => json!({"earlier": 0, "steps": [
                        {"kind": "said", "text": "I run the tests."},
                        {"kind": "ran", "tool": "Bash", "what": "make test", "why": "Run the tests",
                         "ok": true}]}),
                    "verdict.list" => json!({"items": []}),
                    _ => json!({}),
                })
            });
        });
    });
    app.go(cx, Route::task("t_a"));
    app.window(cx, |_, _| ());
    app.window(cx, |w, cx| w.click("front-check", cx));
    app.window(cx, |w, _| {
        assert_eq!(
            w.find(("check-step", 1usize)).label(),
            Some("Run the tests")
        );
    });
    let asked = app
        .calls(cx)
        .iter()
        .filter(|c| c.method == "run.steps")
        .count();
    support::wait(cx, 3000);
    let now = app
        .calls(cx)
        .iter()
        .filter(|c| c.method == "run.steps")
        .count();
    assert_eq!((asked, now), (1, 1), "an ended check is read once");
}
