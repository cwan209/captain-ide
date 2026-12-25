//! Headless tests of the person's own terminal on Home. Real frame, fake store: no program runs,
//! the test feeds the panes.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_client::TermEvent;
use captain_desktop::app::routes::Route;
use captain_desktop::term::pane::TermPane;
use captain_desktop::views::home::shell;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{Entity, TestAppContext};
use support::TestApp;

fn press(app: &TestApp, cx: &mut TestAppContext, key: &str) {
    app.window(cx, |w, cx| w.press(key, cx));
}

fn open(cx: &mut TestAppContext) -> bool {
    cx.update(|cx| shell::dock(cx).read(cx).is_open())
}

fn panes(cx: &mut TestAppContext) -> Vec<Entity<TermPane>> {
    cx.update(|cx| shell::dock(cx).read(cx).panes(cx))
}

fn has_keys(app: &TestApp, cx: &mut TestAppContext, pane: &Entity<TermPane>) -> bool {
    app.window(cx, |w, cx| pane.read(cx).focus_handle().is_focused(w))
}

/// Types `exit` and lets the shell end.
fn exit(cx: &mut TestAppContext, pane: &Entity<TermPane>) {
    cx.update(|cx| {
        pane.update(cx, |p, cx| {
            p.shared.borrow_mut().typed = true;
            p.feed(
                TermEvent::Ended {
                    state: "exited".into(),
                    exit_code: Some(0),
                },
                cx,
            );
        });
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn the_key_opens_and_closes_it_and_the_shell_stays(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    app.window(cx, |w, _| {
        assert_eq!(w.find("home-shell-bar").label(), Some("终端"));
    });
    assert!(
        panes(cx).is_empty(),
        "nothing starts before it is asked for"
    );
    press(&app, cx, shell::KEY);
    let first = panes(cx).remove(0);
    assert!(open(cx) && has_keys(&app, cx, &first));
    // The key works from inside the terminal too.
    press(&app, cx, shell::KEY);
    assert!(!open(cx));
    app.window(cx, |w, _| {
        assert_eq!(w.find("home-shell-bar").label(), Some("终端 · 1 个还开着"));
        assert!(w.try_find("term-pane").is_none());
    });
    app.window(cx, |w, cx| w.click("home-shell-toggle", cx));
    assert!(open(cx));
    assert_eq!(panes(cx), vec![first.clone()]);
    app.window(cx, |w, cx| w.click("home-shell-bar", cx));
    assert!(!open(cx), "one click on the bar is one toggle");
}

#[gpui_kit::test]
fn after_closing_letters_go_to_captains_box_not_to_a_card(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    press(&app, cx, shell::KEY);
    press(&app, cx, shell::KEY);
    press(&app, cx, "y");
    press(&app, cx, "y");
    assert!(app.calls(cx).iter().all(|c| c.method != "ask.decide"));
}

#[gpui_kit::test]
fn from_another_page_it_goes_home_and_opens(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    app.go(cx, Route::Settings);
    press(&app, cx, shell::KEY);
    assert_eq!(app.route(cx), Route::Home);
    let first = panes(cx).remove(0);
    assert!(has_keys(&app, cx, &first), "the cards do not take the keys");
    // Going away and coming back keeps the shell.
    app.go(cx, Route::Settings);
    app.go(cx, Route::Home);
    assert!(open(cx));
    assert_eq!(panes(cx), vec![first]);
}

#[gpui_kit::test]
fn exit_takes_its_pane_away_and_the_last_closes_the_dock(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    press(&app, cx, shell::KEY);
    app.window(cx, |w, cx| w.click("home-shell-split", cx));
    let two = panes(cx);
    assert_eq!(two.len(), 2);
    exit(cx, &two[1]);
    assert_eq!(panes(cx), vec![two[0].clone()]);
    assert!(open(cx) && has_keys(&app, cx, &two[0]));
    exit(cx, &two[0]);
    assert!(!open(cx) && panes(cx).is_empty());
    press(&app, cx, shell::KEY);
    assert_eq!(panes(cx).len(), 1, "a new shell");
}

#[gpui_kit::test]
fn a_shell_that_failed_to_start_leaves_its_words_and_is_replaced(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    press(&app, cx, shell::KEY);
    let first = panes(cx).remove(0);
    cx.update(|cx| {
        first.update(cx, |p, cx| {
            p.feed(
                TermEvent::Ended {
                    state: "exited".into(),
                    exit_code: Some(1),
                },
                cx,
            );
        });
    });
    cx.run_until_parked();
    assert!(open(cx));
    app.window(cx, |w, _| {
        assert_eq!(w.find("term-status").label(), Some("已结束 · 退出码 1"));
    });
    press(&app, cx, shell::KEY);
    press(&app, cx, shell::KEY);
    assert_ne!(panes(cx), vec![first]);
}

#[gpui_kit::test]
fn cmd_w_on_the_last_shell_hides_it(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    press(&app, cx, shell::KEY);
    let first = panes(cx).remove(0);
    press(&app, cx, "cmd-d");
    assert_eq!(panes(cx).len(), 2);
    press(&app, cx, "cmd-w");
    assert_eq!(panes(cx), vec![first.clone()]);
    press(&app, cx, "cmd-w");
    assert!(!open(cx));
    assert_eq!(panes(cx), vec![first], "what runs there goes on");
    assert_eq!(cx.update(|cx| cx.windows().len()), 1);
    // The keyboard is in the chat again, and there it is the window's.
    press(&app, cx, "cmd-w");
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| cx.windows().len()), 0);
}

#[gpui_kit::test]
fn dragging_the_edge_resizes_it_within_the_window(cx: &mut TestAppContext) {
    use gpui_kit::{point, px};
    let app = support::open(cx, support::sample());
    press(&app, cx, shell::KEY);
    let height = |cx: &mut TestAppContext| {
        app.window(cx, |w, _| {
            f32::from(w.find("home-shell").bounds().size.height)
        })
    };
    let before = height(cx);
    let drag = |cx: &mut TestAppContext, by: f32| {
        let at = app.window(cx, |w, _| w.find("home-shell-edge").bounds().center());
        app.window(cx, |w, cx| w.drag(at, point(at.x, at.y + px(by)), cx));
    };
    drag(cx, -100.);
    assert!((height(cx) - before - 100.).abs() < 2.);
    drag(cx, -700.);
    let most = height(cx);
    assert!(most > 450., "{most}");
    // A window made smaller afterwards: the box to write to Captain was under the terminal.
    for (w, h) in [(1400., 820.), (1400., 600.), (1000., 600.)] {
        cx.simulate_window_resize(app.handle.into(), gpui_kit::size(px(w), px(h)));
        app.window(cx, |win, _| {
            let input = win.find("captain-input").bounds();
            let dock = win.find("home-shell").bounds();
            assert!(input.size.height > px(20.), "{w}x{h}: {input:?}");
            assert!(input.bottom() <= dock.top(), "{w}x{h}: {input:?} {dock:?}");
        });
    }
}

/// Counts instead of quitting, so the test sees what would have happened.
static LEFT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[gpui_kit::test]
fn quitting_asks_once_while_a_program_runs(cx: &mut TestAppContext) {
    use captain_desktop::term::source::Source;
    use captain_desktop::views::home::quit;
    use std::sync::atomic::Ordering::SeqCst;

    let app = support::open(cx, support::sample());
    let quit = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            quit::ask_first(
                |_| {
                    LEFT.fetch_add(1, SeqCst);
                },
                cx,
            );
        });
        cx.run_until_parked();
    };
    press(&app, cx, shell::KEY);
    quit(cx);
    assert_eq!(LEFT.load(SeqCst), 1, "a shell at its prompt asks nothing");

    // A real program: `set -m` gives it the terminal, as an interactive shell does.
    let argv = ["/bin/sh", "-c", "set -m; sleep 30; :"].map(str::to_owned);
    let (source, _output) = Source::shell(&argv, None, 80, 24).unwrap();
    let started = std::time::Instant::now();
    while !source.runs_something() {
        assert!(started.elapsed().as_secs() < 10);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let pane = panes(cx).remove(0);
    cx.update(|cx| pane.read(cx).shared.borrow_mut().source = Some(source));
    // Hidden, it still runs.
    press(&app, cx, shell::KEY);
    quit(cx);
    quit(cx);
    assert_eq!(LEFT.load(SeqCst), 1, "it waits for the answer");
    app.window(cx, |w, cx| w.click("cancel", cx));
    app.window(cx, |w, _| {
        assert!(w.try_find("ok").is_none(), "one question, not two");
    });
    assert_eq!(LEFT.load(SeqCst), 1);
    quit(cx);
    app.window(cx, |w, cx| w.click("ok", cx));
    assert_eq!(LEFT.load(SeqCst), 2);
}

/// A terminal left open at the last quit starts before the daemon has said where Captain works.
#[gpui_kit::test]
fn a_shell_starts_in_captains_folder_also_before_the_daemon_answers(cx: &mut TestAppContext) {
    let run = |role: &str, cwd: &str| captain_desktop::store::model::Run {
        id: role.into(),
        role: role.into(),
        state: "running".into(),
        cwd: cwd.into(),
        ..Default::default()
    };
    let mut data = support::sample();
    data.runs.clear();
    let nothing_yet = data.clone();
    for r in [run("worker", "/a/worktree"), run("captain", "/w")] {
        data.runs.insert(r.id.clone(), r);
    }
    let app = support::open(cx, data);
    let folder =
        |cx: &mut TestAppContext| cx.update(|cx| shell::dock(cx).update(cx, |d, cx| d.folder(cx)));
    assert_eq!(folder(cx), Some("/w".into()));
    app.set_data(cx, nothing_yet);
    assert_eq!(folder(cx), Some("/w".into()), "the one it had last");
}

/// Typed on after hiding the dock for a moment, the words went to the first shell (12/23).
#[gpui_kit::test]
fn opened_again_the_shell_last_typed_in_has_the_keys(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    press(&app, cx, shell::KEY);
    app.window(cx, |w, cx| w.click("home-shell-split", cx));
    let two = panes(cx);
    assert!(has_keys(&app, cx, &two[1]));
    press(&app, cx, shell::KEY);
    press(&app, cx, shell::KEY);
    assert!(has_keys(&app, cx, &two[1]));
    // Gone since: the one that is left.
    press(&app, cx, shell::KEY);
    exit(cx, &two[1]);
    press(&app, cx, shell::KEY);
    assert!(has_keys(&app, cx, &two[0]));
}
