//! Headless tests of the terminal pane's ⌘F bar, ⌘-click links, OSC 52, status line and ended-run
//! replay: real key and pointer events through GPUI's test platform, output fed by the test
//! (`Source::fed`) so no reader thread makes the scheduler nondeterministic.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
// Helpers outside #[test] fns are not test code to clippy; this whole file is.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use captain_client::TermEvent;
use captain_desktop::term::pane::{Connect, TermPane};
use captain_desktop::term::source::Source;
use captain_desktop::ui::open_path::OpenWith;
use captain_desktop::ui::tone::Tone;
use gpui_kit::{
    AppContext as _, Context, Entity, InputEvent as _, Modifiers, ModifiersChangedEvent,
    MouseButton, TestAppContext, WindowHandle,
    base::Root,
    component::Theme,
    point, px, size,
    test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _},
};

fn open(cx: &mut TestAppContext, output: &str) -> (WindowHandle<Root>, Entity<TermPane>) {
    cx.update(gpui_kit::init);
    let mut pane = None;
    let window = cx.open_window(
        size(px(800.), px(400.)),
        |window, cx: &mut Context<Root>| {
            let connect: Connect = Box::new(|_, _| Ok(Source::fed()));
            let view = cx.new(|cx| TermPane::new("test".into(), connect, cx));
            let handle = view.read(cx).focus_handle().clone();
            window.focus(&handle, cx);
            pane = Some(view.clone());
            Root::new(view, window, cx)
        },
    );
    let pane = pane.expect("the window ran its builder");
    cx.update_window(window.into(), |_, w, cx| w.render_frame(cx))
        .unwrap();
    let bytes = output.replace('\n', "\r\n").into_bytes();
    pane.update(cx, |p, cx| p.feed(TermEvent::Output(bytes), cx));
    cx.run_until_parked();
    (window, pane)
}

#[gpui_kit::test]
fn cmd_f_finds_scrolls_back_and_esc_closes(cx: &mut TestAppContext) {
    let out: String = std::iter::once("needle-one\n".to_owned())
        .chain((0..200).map(|i| format!("line {i}\n")))
        .collect();
    let (win, pane) = open(cx, &out);
    cx.update_window(win.into(), |_, w, cx| {
        w.press("cmd-f", cx);
        assert!(w.find("term-find").visible());
        w.input("needle", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let sh = pane.read(cx).shared.borrow();
        assert_eq!(sh.search.query(), "needle");
        assert!(sh.search.current.is_some(), "jumped to the match");
        assert!(sh.screen.display_offset() > 0, "scrolled back to it");
    });
    cx.update_window(win.into(), |_, w, cx| w.input("-zzz", cx))
        .unwrap();
    cx.run_until_parked();
    cx.update_window(win.into(), |_, w, cx| {
        w.render_frame(cx);
        assert!(w.find("term-find-missing").visible());
        w.press("escape", cx);
        assert!(w.try_find("term-find").is_none(), "closed");
    })
    .unwrap();
    cx.update(|cx| assert_eq!(pane.read(cx).shared.borrow().search.query(), ""));
}

#[gpui_kit::test]
fn cmd_click_opens_web_links_only(cx: &mut TestAppContext) {
    let (win, pane) = open(
        cx,
        "\x1b]8;;https://example.com/x\x1b\\WEB\x1b]8;;\x1b\\ \
         \x1b]8;;vscode://file/bin/sh\x1b\\FILE\x1b]8;;\x1b\\ end\n",
    );
    let cell = cx.update(|cx| pane.read(cx).shared.borrow().cell);
    let at = |col: f32| point(cell.width * (col + 0.5), cell.height * 0.5);
    let cmd = Modifiers {
        platform: true,
        ..Modifiers::default()
    };
    cx.update_window(win.into(), |_, w, cx| {
        w.change_modifiers(cmd, cx);
        w.pointer_down(at(5.0), MouseButton::Left, cx);
        w.pointer_up(at(5.0), MouseButton::Left, cx);
    })
    .unwrap();
    assert_eq!(cx.opened_url(), None, "no other scheme opens");
    cx.update_window(win.into(), |_, w, cx| {
        w.pointer_move(at(1.0), None, cx);
    })
    .unwrap();
    cx.update(|cx| assert!(pane.read(cx).shared.borrow().link.is_some(), "underlined"));
    cx.update_window(win.into(), |_, w, cx| {
        w.pointer_down(at(1.0), MouseButton::Left, cx);
    })
    .unwrap();
    assert_eq!(cx.opened_url().as_deref(), Some("https://example.com/x"));
}

/// The app's frame as far as this matters: something else to focus, and the terminal beside it.
struct Beside {
    other: gpui_kit::FocusHandle,
    pane: Entity<TermPane>,
}

impl gpui_kit::Render for Beside {
    fn render(
        &mut self,
        _: &mut gpui_kit::Window,
        _: &mut Context<Self>,
    ) -> impl gpui_kit::IntoElement {
        use gpui_kit::prelude::*;
        captain_desktop::term::pane::tell_cmd(gpui_kit::div().id("frame"))
            .size_full()
            .child(gpui_kit::div().id("other").track_focus(&self.other))
            .child(self.pane.clone())
    }
}

#[gpui_kit::test]
fn cmd_underlines_the_link_under_a_resting_pointer_with_the_focus_elsewhere(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_kit::init);
    let mut pane = None;
    let win = cx.open_window(
        size(px(800.), px(400.)),
        |window, cx: &mut Context<Root>| {
            let connect: Connect = Box::new(|_, _| Ok(Source::fed()));
            let term = cx.new(|cx| TermPane::new("test".into(), connect, cx));
            pane = Some(term.clone());
            let other = cx.focus_handle();
            window.focus(&other, cx);
            Root::new(cx.new(|_| Beside { other, pane: term }), window, cx)
        },
    );
    let pane = pane.unwrap();
    cx.update_window(win.into(), |_, w, cx| w.render_frame(cx))
        .unwrap();
    let out = b"https://a.b/c\r\n".to_vec();
    pane.update(cx, |p, cx| p.feed(TermEvent::Output(out), cx));
    cx.run_until_parked();
    let mut with = |platform: bool| {
        cx.update_window(win.into(), |_, w, cx| {
            let (at, cell) = {
                let sh = pane.read(cx).shared.borrow();
                (sh.origin, sh.cell)
            };
            w.pointer_move(at + point(cell.width * 3.5, cell.height * 0.5), None, cx);
            // Not `change_modifiers`: it draws a frame itself, and the redraw is what is tested.
            let ev = ModifiersChangedEvent {
                modifiers: Modifiers {
                    platform,
                    ..Modifiers::default()
                },
                capslock: w.capslock(),
            };
            w.dispatch_event(ev.to_platform_input(), cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update(|cx| pane.read(cx).shared.borrow().link.is_some())
    };
    assert!(!with(false));
    assert!(with(true), "⌘ down");
    assert!(!with(false), "⌘ up");
}

#[gpui_kit::test]
fn cmd_click_opens_a_plain_path_in_the_editor_while_the_program_has_the_mouse(
    cx: &mut TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("src/foo.rs"), "x").unwrap();
    cx.update(|cx| {
        cx.set_global(OpenWith(std::sync::Arc::new(|f| {
            let name = f.file.file_name().unwrap().to_string_lossy();
            (format!("opened {name} {:?}", f.line), Tone::Muted)
        })));
    });
    // Mouse reporting on (1000 + SGR), as Claude Code's full-screen UI has it.
    let out = "\x1b[?1000h\x1b[?1006hUpdate(src/foo.rs:81) src/gone.rs https://a.b/c\n";
    let (win, pane) = open(cx, out);
    let root = dir.path().to_owned();
    cx.update_window(win.into(), |_, w, cx| {
        let handle = pane.read(cx).focus_handle().clone();
        w.focus(&handle, cx);
        pane.update(cx, |p, _| p.set_roots(move |_| vec![root.clone()]));
    })
    .unwrap();
    let cell = cx.update(|cx| pane.read(cx).shared.borrow().cell);
    let at = |col: f32| point(cell.width * (col + 0.5), cell.height * 0.5);
    let cmd = Modifiers {
        platform: true,
        ..Modifiers::default()
    };
    let mut click = |col: f32| {
        cx.update_window(win.into(), |_, w, cx| {
            w.change_modifiers(cmd, cx);
            w.pointer_down(at(col), MouseButton::Left, cx);
            w.pointer_up(at(col), MouseButton::Left, cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(win.into(), |_, w, cx| {
            w.render_frame(cx);
            w.try_find("term-notice")
                .and_then(|n| n.label().map(str::to_owned))
        })
        .unwrap()
    };
    assert_eq!(click(10.0).as_deref(), Some("opened foo.rs Some(81)"));
    assert_eq!(click(25.0).as_deref(), Some("找不到文件 src/gone.rs"));
    click(40.0);
    assert_eq!(cx.opened_url().as_deref(), Some("https://a.b/c"));
}

#[gpui_kit::test]
fn osc52_writes_the_clipboard_of_the_focused_pane_only(cx: &mut TestAppContext) {
    // "复制" in base64.
    let (win, pane) = open(cx, "\x1b]52;c;5aSN5Yi2\x07done\n");
    let text = cx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(text.as_deref(), Some("复制"));

    cx.update_window(win.into(), |_, w, cx| {
        w.blur(cx);
        w.render_frame(cx);
    })
    .unwrap();
    // "x" in base64: a pane the person is not in leaves the clipboard alone.
    let bytes = b"\x1b]52;c;eA==\x07".to_vec();
    pane.update(cx, |p, cx| p.feed(TermEvent::Output(bytes), cx));
    cx.run_until_parked();
    let text = cx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(text.as_deref(), Some("复制"));
}

/// Clicks the open menu's item by its accessible label.
fn pick(cx: &mut TestAppContext, win: WindowHandle<Root>, label: &str) {
    cx.update_window(win.into(), |_, w, cx| {
        w.render_frame(cx);
        let at = w.find_by_label(label).bounds().center();
        w.pointer_down(at, MouseButton::Left, cx);
        w.pointer_up(at, MouseButton::Left, cx);
    })
    .unwrap();
    cx.run_until_parked();
}

fn right_click(cx: &mut TestAppContext, win: WindowHandle<Root>) {
    cx.update_window(win.into(), |_, w, cx| w.right_click("term-pane", cx))
        .unwrap();
    cx.run_until_parked();
}

#[gpui_kit::test]
fn right_click_copies_the_selection_pastes_and_finds(cx: &mut TestAppContext) {
    let (win, pane) = open(cx, "hello world\n");
    let cell = cx.update(|cx| pane.read(cx).shared.borrow().cell);
    let at = |col: f32| point(cell.width * (col + 0.5), cell.height * 0.5);
    cx.update_window(win.into(), |_, w, cx| {
        w.pointer_down(at(0.0), MouseButton::Left, cx);
        w.pointer_move(at(4.0), Some(MouseButton::Left), cx);
        w.pointer_up(at(4.0), MouseButton::Left, cx);
    })
    .unwrap();
    right_click(cx, win);
    pick(cx, win, "复制  ⌘C");
    let text = cx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(text.as_deref(), Some("hello"));

    right_click(cx, win);
    pick(cx, win, "粘贴  ⌘V");
    cx.update(|cx| {
        let sh = pane.read(cx).shared.borrow();
        assert!(sh.perf.key_at.is_some(), "the paste went to the program");
        assert!(
            sh.screen.selection_text().is_none(),
            "typing clears the selection"
        );
    });

    right_click(cx, win);
    pick(cx, win, "查找  ⌘F");
    cx.update_window(win.into(), |_, w, _| assert!(w.find("term-find").visible()))
        .unwrap();
}

#[gpui_kit::test]
fn the_status_shows_on_the_pane_until_the_screen_is_live_again(cx: &mut TestAppContext) {
    let (win, pane) = open(cx, "hello\n");
    cx.update_window(win.into(), |_, w, _| {
        assert!(w.try_find("term-status").is_none(), "nothing to say");
    })
    .unwrap();
    pane.update(cx, |p, cx| {
        p.feed(TermEvent::Error("captaind 断开了，正在重连…".into()), cx);
    });
    cx.run_until_parked();
    cx.update_window(win.into(), |_, w, cx| {
        w.render_frame(cx);
        assert!(w.find("term-status").visible());
        assert!(w.find_by_label("captaind 断开了，正在重连…").visible());
    })
    .unwrap();
    pane.update(cx, |p, cx| {
        p.feed(
            TermEvent::Snapshot {
                data: b"back".to_vec(),
                cols: 80,
                rows: 24,
            },
            cx,
        );
    });
    cx.run_until_parked();
    cx.update_window(win.into(), |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("term-status").is_none(), "live again");
    })
    .unwrap();
}

#[gpui_kit::test]
fn an_ended_run_shows_its_last_screen_and_exit_code(cx: &mut TestAppContext) {
    use captain_desktop::views::task::replay;
    let (win, pane) = open(cx, "");
    let keyframe = (b"\x1b[2J\x1b[Hall tests passed".to_vec(), 80, 24);
    let evs = replay::events(Some(keyframe), b"\r\nbye".to_vec(), "exited", Some(3));
    let note = replay::end_line("exited", false, replay::After::Start);
    pane.update(cx, |p, cx| p.feed_ended(evs, &note, cx));
    cx.run_until_parked();
    cx.update_window(win.into(), |_, w, cx| {
        w.render_frame(cx);
        assert!(w.find_by_label("已结束 · 退出码 3").visible());
    })
    .unwrap();
    cx.update(|cx| {
        let sh = pane.read(cx).shared.borrow();
        let text = sh.screen.text(24);
        assert!(text.contains("all tests passed"), "{text}");
        // Right under the last words: at the bottom of the pane it scrolled them out of sight.
        assert!(text.contains("bye\n── 运行已结束"), "{text}");
        assert_eq!(sh.screen.probe().lines[0], "all tests passed");
    });
}

/// A full screen can't wrap: an ended one was cut for good by a narrow pane (Mac mini 12/22).
#[gpui_kit::test]
fn an_ended_full_screen_shrinks_its_text_instead_of_losing_columns(cx: &mut TestAppContext) {
    use captain_desktop::views::task::replay;
    let (win, pane) = open(cx, "");
    let line = format!("start{}end", "-".repeat(132));
    let screen = format!("\x1b[?1049h\x1b[2J\x1b[5;1H{line}").into_bytes();
    let cell = |cx: &mut TestAppContext| {
        cx.update_window(win.into(), |_, w, cx| w.render_frame(cx))
            .unwrap();
        cx.update(|cx| f32::from(pane.read(cx).shared.borrow().cell.height))
    };
    let usual = cell(cx);
    // In one update, as the task page does: no layout falls between the screen and its end.
    pane.update(cx, |p, cx| {
        let evs = replay::events(Some((screen, 140, 20)), Vec::new(), "exited", Some(0));
        p.feed_ended(
            evs,
            &replay::end_line("exited", false, replay::After::Box),
            cx,
        );
    });
    cx.run_until_parked();
    assert!(cell(cx) < usual, "the text did not shrink");
    cx.update(|cx| {
        let sh = pane.read(cx).shared.borrow();
        assert!(sh.screen.size().0 >= 140);
        assert!(sh.screen.text(24).contains(&line), "{}", sh.screen.text(24));
    });
}

/// Text a full-screen program scrolled away is not in the terminal: ⌘F says it can't look there.
#[gpui_kit::test]
fn cmd_f_on_a_full_screen_says_what_it_searches(cx: &mut TestAppContext) {
    let (win, pane) = open(cx, "shell output\n");
    let reach = |cx: &mut TestAppContext| {
        cx.update_window(win.into(), |_, w, cx| {
            w.render_frame(cx);
            assert!(w.find("term-find").visible());
            let note = w.try_find("term-find-reach");
            note.and_then(|n| n.label().map(str::to_owned))
        })
        .unwrap()
    };
    cx.update_window(win.into(), |_, w, cx| w.press("cmd-f", cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(reach(cx), None, "the scrollback is searched too");
    pane.update(cx, |p, cx| {
        p.feed(TermEvent::Output(b"\x1b[?1049hanswer".to_vec()), cx);
    });
    cx.run_until_parked();
    assert_eq!(reach(cx).as_deref(), Some("只搜眼前这一屏"));
}

/// The sizes a pane's connect was called with.
type Asked = std::rc::Rc<std::cell::RefCell<Vec<(u16, u16)>>>;

/// A pane whose connect records the size it was asked to attach at.
fn open_sized(
    cx: &mut TestAppContext,
    height: f32,
) -> (WindowHandle<Root>, Entity<TermPane>, Asked) {
    cx.update(gpui_kit::init);
    let asked: Asked = std::rc::Rc::default();
    let seen = std::rc::Rc::clone(&asked);
    let mut pane = None;
    let window = cx.open_window(
        size(px(800.), px(height)),
        |window, cx: &mut Context<Root>| {
            let connect: Connect = Box::new(move |c, r| {
                seen.borrow_mut().push((c, r));
                Ok(Source::fed())
            });
            let view = cx.new(|cx| TermPane::new("quiet".into(), connect, cx));
            pane = Some(view.clone());
            Root::new(view, window, cx)
        },
    );
    let pane = pane.expect("the window ran its builder");
    cx.update_window(window.into(), |_, w, cx| w.render_frame(cx))
        .unwrap();
    cx.run_until_parked();
    (window, pane, asked)
}

#[gpui_kit::test]
fn a_sliver_of_a_pane_does_not_attach_or_shrink_the_run(cx: &mut TestAppContext) {
    let (_win, pane, asked) = open_sized(cx, 20.);
    assert!(asked.borrow().is_empty(), "one row is a layout in progress");
    cx.update(|cx| assert!(pane.read(cx).shared.borrow().source.is_none()));
}

#[gpui_kit::test]
fn attaching_to_a_quiet_run_shows_its_screen_on_the_first_frame(cx: &mut TestAppContext) {
    let (win, pane, asked) = open_sized(cx, 400.);
    let (cols, rows) = *asked.borrow().first().expect("attached at the real size");
    assert!(rows >= 10, "attached at {cols}x{rows}");
    // A run that went quiet: the attach snapshot is all it will send.
    pane.update(cx, |p, cx| {
        p.feed(
            TermEvent::Snapshot {
                data: b"\x1b[2J\x1b[Hdone, waiting for you\r\n> ".to_vec(),
                cols,
                rows,
            },
            cx,
        );
    });
    cx.update_window(win.into(), |_, w, cx| w.render_frame(cx))
        .unwrap();
    cx.update(|cx| {
        let sh = pane.read(cx).shared.borrow();
        assert_eq!(sh.screen.size(), (cols, rows));
        assert!(
            sh.screen
                .text(rows.into())
                .contains("done, waiting for you")
        );
    });
}

#[gpui_kit::test]
fn the_diag_label_says_what_reached_the_pane(cx: &mut TestAppContext) {
    let (win, pane) = open(cx, "hi\n");
    pane.update(cx, |p, cx| {
        p.feed(
            TermEvent::Snapshot {
                data: b"screen".to_vec(),
                cols: 80,
                rows: 24,
            },
            cx,
        );
    });
    cx.run_until_parked();
    cx.update_window(win.into(), |_, w, cx| {
        w.render_frame(cx);
        let label = w.find("term-diag").label().unwrap_or("").to_owned();
        assert!(label.contains("snapshots 1 (last 6 B)"), "{label}");
        assert!(label.contains("source yes"), "{label}");
        assert!(label.contains("status -"), "{label}");
    })
    .unwrap();
}

/// A pane opened while the daemon is down cannot attach; it gets another try in place.
#[gpui_kit::test]
fn a_pane_that_could_not_connect_connects_again(cx: &mut TestAppContext) {
    let (win, pane) = open(cx, "");
    cx.update(|cx| assert!(!pane.read(cx).missed(), "connected"));
    let try_with = |connect: Connect, cx: &mut TestAppContext| {
        pane.update(cx, |p, cx| {
            p.shared.borrow_mut().source = None;
            p.connect_again(connect, cx);
        });
        cx.update_window(win.into(), |_, w, cx| w.render_frame(cx))
            .unwrap();
        cx.update(|cx| {
            let p = pane.read(cx);
            (p.missed(), p.shared.borrow().status.clone())
        })
    };
    let down = try_with(Box::new(|_, _| Err("down".into())), cx);
    assert_eq!(down, (true, Some("down".into())));
    let back = try_with(Box::new(|_, _| Ok(Source::fed())), cx);
    assert_eq!(back, (false, None));
}

/// Larger text (⌘+) fits fewer cells in the same pane, and the program is told.
#[gpui_kit::test]
fn a_larger_text_size_fits_fewer_cells(cx: &mut TestAppContext) {
    let (win, pane) = open(cx, "hello\n");
    let grid = |cx: &mut TestAppContext| {
        cx.run_until_parked();
        cx.update_window(win.into(), |_, w, cx| {
            w.render_frame(cx);
            pane.read(cx).shared.borrow().screen.size()
        })
        .unwrap()
    };
    let normal = grid(cx);
    cx.update(|cx| Theme::update(cx, |t| t.font_size = px(20.)));
    let larger = grid(cx);
    assert!(
        larger.0 < normal.0 && larger.1 < normal.1,
        "{normal:?} → {larger:?}"
    );
    cx.update(|cx| Theme::update(cx, |t| t.font_size = px(16.)));
    assert_eq!(grid(cx), normal);
}

/// A shell of the app's has no daemon behind it that answers what programs ask their terminal.
#[gpui_kit::test]
fn a_program_on_the_apps_own_pty_gets_its_questions_answered(cx: &mut TestAppContext) {
    let (_win, pane) = open(cx, "ab");
    let typed = std::sync::Arc::default();
    let (source, _output) = Source::fed_recording(std::sync::Arc::clone(&typed));
    pane.update(cx, |p, cx| {
        p.shared.borrow_mut().source = Some(source);
        p.feed(
            TermEvent::Output(b"\x1b[6n\x1b]11;?\x07\x1b[c".to_vec()),
            cx,
        );
    });
    cx.run_until_parked();
    let got = String::from_utf8(typed.lock().unwrap().clone()).unwrap();
    assert!(got.starts_with("\x1b[1;3R\x1b]11;rgb:"), "{got:?}");
    assert!(got.contains("\x1b[?6"), "what it is: {got:?}");
}
