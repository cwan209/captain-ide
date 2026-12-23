//! Headless tests of the person's own shells beside a task's agent (⌘D). Fake store: no program
//! runs in them.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_client::TermEvent;
use captain_desktop::app::routes::Route;
use captain_desktop::store::model::{Data, Run};
use captain_desktop::term::pane::TermPane;
use captain_desktop::term::source::Source;
use captain_desktop::views::task::shells;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{Entity, TestAppContext};
use support::TestApp;

fn with_run(id: &str, state: &str) -> Data {
    let mut data = support::sample();
    data.runs.clear();
    let run = Run {
        id: id.into(),
        task_id: Some("t_b".into()),
        role: "worker".into(),
        state: state.into(),
        ended_at: (state == "exited").then(|| "2026-12-23T08:00:00Z".into()),
        ..Run::default()
    };
    data.runs.insert(id.into(), run);
    if let Some(n) = data.nodes.iter_mut().find(|n| n.id == "t_b") {
        n.current_run_id = Some(id.into());
    }
    data
}

/// The panes of the task's area, the agent's first. None once it holds no shell.
fn panes(cx: &mut TestAppContext) -> Vec<Entity<TermPane>> {
    cx.update(|cx| {
        let area = shells::kept("t_b", cx);
        area.map(|a| a.read(cx).panes()).unwrap_or_default()
    })
}

fn open_with_shell(cx: &mut TestAppContext) -> (TestApp, Entity<TermPane>) {
    let app = support::open(cx, with_run("r_1", "running"));
    app.go(cx, Route::task("t_b"));
    app.window(cx, |w, cx| w.press("cmd-d", cx));
    let shell = panes(cx).remove(1);
    (app, shell)
}

/// A command started there was killed when the agent finished, and when a message resumed it.
#[gpui_kit::test]
fn a_shell_outlives_the_agents_run(cx: &mut TestAppContext) {
    let (app, shell) = open_with_shell(cx);
    let mut agent = panes(cx).remove(0);
    for (run, state) in [
        ("r_1", "exited"),
        ("r_2", "queued"),
        ("r_2", "running"),
        ("r_3", "running"),
    ] {
        app.set_data(cx, with_run(run, state));
        let now = panes(cx);
        assert_eq!(now.len(), 2, "{run} {state}");
        assert!(now[1] == shell, "{run} {state}");
        if state != "queued" {
            assert!(now[0] != agent, "{run} {state}: the agent's own is new");
            agent = now[0].clone();
        }
    }
    app.window(cx, |w, cx| {
        assert!(shell.read(cx).focus_handle().is_focused(w));
    });
}

/// The frame lets go of the page itself after eight others.
#[gpui_kit::test]
fn a_shell_is_still_there_after_many_other_pages(cx: &mut TestAppContext) {
    let mut data = with_run("r_1", "running");
    for i in 0..9 {
        data.nodes
            .push(support::node(&format!("t_{i}"), None, "别的事", "todo"));
    }
    let app = support::open(cx, data);
    app.go(cx, Route::task("t_b"));
    app.window(cx, |w, cx| w.press("cmd-d", cx));
    let shell = panes(cx).remove(1);
    for i in 0..9 {
        app.go(cx, Route::task(format!("t_{i}")));
    }
    app.go(cx, Route::task("t_b"));
    assert_eq!(panes(cx)[1], shell);
    app.window(cx, |w, _| {
        assert_eq!(w.find_all("term-pane").len(), 2);
    });
}

#[gpui_kit::test]
fn the_agents_terminal_comes_back_after_it_was_closed(cx: &mut TestAppContext) {
    let (app, shell) = open_with_shell(cx);
    let agent = panes(cx).remove(0);
    app.window(cx, |w, cx| {
        let keys = agent.read(cx).focus_handle().clone();
        w.focus(&keys, cx);
    });
    app.window(cx, |w, cx| w.press("cmd-w", cx));
    assert_eq!(panes(cx), std::slice::from_ref(&shell));
    app.set_data(cx, with_run("r_2", "running"));
    let now = panes(cx);
    assert_eq!(now.len(), 2);
    assert!(now[1] == shell, "the agent's is on the left again");
}

#[gpui_kit::test]
fn nothing_is_kept_of_a_shell_that_is_over_or_a_task_that_is_gone(cx: &mut TestAppContext) {
    let (app, shell) = open_with_shell(cx);
    shell.update(cx, |p, cx| {
        p.feed(
            TermEvent::Ended {
                state: "exited".into(),
                exit_code: Some(0),
            },
            cx,
        );
    });
    assert!(panes(cx).is_empty());
    app.window(cx, |w, cx| w.press("cmd-d", cx));
    assert_eq!(panes(cx).len(), 3, "a new one counts again");
    let mut data = with_run("r_1", "running");
    data.nodes.retain(|n| n.id != "t_b");
    app.set_data(cx, data);
    assert!(panes(cx).is_empty());
}

/// Quitting said nothing of these and ended what ran there.
#[gpui_kit::test]
fn a_program_beside_an_agent_counts_for_the_quit_question(cx: &mut TestAppContext) {
    let (app, shell) = open_with_shell(cx);
    assert_eq!(cx.update(shells::running), 0, "a shell at its prompt");
    let argv = ["/bin/sh", "-c", "set -m; sleep 30; :"].map(str::to_owned);
    let (source, _output) = Source::shell(&argv, None, 80, 24).unwrap();
    let started = std::time::Instant::now();
    while !source.runs_something() {
        assert!(started.elapsed().as_secs() < 10);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    cx.update(|cx| shell.read(cx).shared.borrow_mut().source = Some(source));
    app.go(cx, Route::Home);
    assert_eq!(cx.update(shells::running), 1);
}
