//! No key approves the plan while the person types or has words they did not send.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use gpui_kit::component::input::TextareaState;
use gpui_kit::test::{TestEventExt as _, TestInput, TestWindowExt as _};
use gpui_kit::{
    App, AppContext as _, Bounds, ElementInputHandler, Entity, Focusable as _, TestAppContext,
    Window, WindowHandle, base::Root,
};

use super::data::{Comment, Field, Thread};
use super::page::PlanPage;
use super::page_tests::{calls, open, plan};
use super::popover::Pop;
use crate::store::Store;
use crate::store::model::{Ask, Data, Node};

const SEND: &str = if cfg!(target_os = "macos") {
    "cmd-enter"
} else {
    "ctrl-enter"
};

struct Page {
    handle: WindowHandle<Root>,
    view: Entity<PlanPage>,
    store: Entity<Store>,
}

impl Page {
    fn new(cx: &mut TestAppContext) -> Self {
        let (handle, view, store) = open(cx);
        Self {
            handle,
            view,
            store,
        }
    }

    fn window(&self, cx: &mut TestAppContext, f: impl FnOnce(&mut Window, &mut App)) {
        cx.update_window(self.handle.into(), |_, window, cx| {
            window.render_frame(cx);
            f(window, cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn press(&self, cx: &mut TestAppContext, key: &str) {
        self.window(cx, |w, cx| w.press(key, cx));
    }

    /// Clicks the page's plain text, so no box has the keyboard.
    fn leave_box(&self, cx: &mut TestAppContext) {
        self.window(cx, |w, cx| {
            let focus = self.view.read(cx).focus_handle();
            w.focus(&focus, cx);
        });
    }

    fn approved(&self, cx: &mut TestAppContext) -> usize {
        calls(cx, &self.store, "plan.approve").len()
    }

    fn notice(&self, cx: &mut TestAppContext) -> String {
        let mut said = String::new();
        self.window(cx, |w, _| {
            said = w
                .try_find("plan-notice")
                .and_then(|n| n.label().map(str::to_owned))
                .unwrap_or_default();
        });
        said
    }

    fn open_comment(&self, cx: &mut TestAppContext) {
        self.window(cx, |w, cx| {
            self.view.update(cx, |p, cx| {
                let md = &p.data.doc.as_ref().unwrap().markdown;
                let at = md.find("重试三次").unwrap();
                p.open_new(at..at + "重试三次".len(), None, w, cx);
            });
        });
        assert!(cx.update(|cx| matches!(self.view.read(cx).pop, Some(Pop::New(_)))));
    }
}

/// Types `text` into `input` the way an input method shows letters it has not turned into words.
fn compose(input: &Entity<TextareaState>, text: &str, window: &mut Window, cx: &mut App) {
    assert!(input.read(cx).focus_handle(cx).is_focused(window));
    let handler = ElementInputHandler::new(Bounds::default(), input.clone());
    let end = text.encode_utf16().count();
    TestInput::new(handler, window).compose_text(None, text, Some(end..end), cx);
}

/// What the input method does when the person picks the words.
fn commit(input: &Entity<TextareaState>, text: &str, window: &mut Window, cx: &mut App) {
    let handler = ElementInputHandler::new(Bounds::default(), input.clone());
    TestInput::new(handler, window).commit_text(text, cx);
}

#[gpui_kit::test]
fn cmd_enter_sends_the_request_for_changes(cx: &mut TestAppContext) {
    let p = Page::new(cx);
    p.window(cx, |w, cx| w.click("plan-send-back", cx));
    p.window(cx, |w, cx| w.input("先别做，换成 pytest", cx));
    p.press(cx, SEND);
    let answer = calls(cx, &p.store, "ask.answer");
    assert_eq!(answer.len(), 1);
    assert_eq!(answer[0].params["text"], "先别做，换成 pytest");
    // Pressed twice: the plan just sent back is not approved by the second.
    p.press(cx, SEND);
    assert_eq!(p.approved(cx), 0);
}

#[gpui_kit::test]
fn cmd_enter_sends_the_comment(cx: &mut TestAppContext) {
    let p = Page::new(cx);
    p.open_comment(cx);
    p.window(cx, |w, cx| w.input("先别开始，我有意见", cx));
    p.press(cx, SEND);
    let add = calls(cx, &p.store, "comment.add");
    assert_eq!(add.len(), 1);
    assert_eq!(add[0].params["body"], "先别开始，我有意见");
    // The same press, still held down.
    p.window(cx, |w, cx| w.key_down(SEND, true, cx));
    assert_eq!(p.approved(cx), 0);
    // Pressed again before the page read the comment back, and after: nobody answered it yet.
    p.press(cx, SEND);
    assert!(p.notice(cx).contains("还没有回复"), "{}", p.notice(cx));
    let show = |cx: &mut TestAppContext, comments: &[(&str, &str)], state: &str| {
        let mut data = plan();
        data.threads = vec![thread(comments, state)];
        cx.update(|cx| p.view.update(cx, |v, cx| v.show(data, cx)));
        cx.run_until_parked();
    };
    let mine = ("user", "先别开始，我有意见");
    show(cx, &[mine], "open");
    p.press(cx, SEND);
    assert_eq!(p.approved(cx), 0);
    show(cx, &[mine, ("captain", "改好了")], "open");
    p.press(cx, SEND);
    assert_eq!(p.approved(cx), 1, "answered: the key approves again");
    show(cx, &[mine], "resolved");
    p.press(cx, SEND);
    assert_eq!(p.approved(cx), 2, "settled by the person: so does this");
}

fn thread(comments: &[(&str, &str)], state: &str) -> Thread {
    Thread {
        id: "c_0001".into(),
        task_id: "t_0001".into(),
        field: Field::PlanProse,
        quote: "重试三次".into(),
        anchor: None,
        label: None,
        state: state.into(),
        comments: comments
            .iter()
            .map(|(author, body)| Comment {
                author: (*author).into(),
                body: (*body).into(),
                ..Comment::default()
            })
            .collect(),
    }
}

#[gpui_kit::test]
fn cmd_enter_in_an_empty_box_approves_nothing(cx: &mut TestAppContext) {
    let p = Page::new(cx);
    p.window(cx, |w, cx| w.click("plan-send-back", cx));
    p.press(cx, SEND);
    assert_eq!(p.approved(cx), 0);
    assert!(p.notice(cx).contains("要写一句为什么"));
}

#[gpui_kit::test]
fn cmd_enter_while_composing_neither_sends_nor_approves(cx: &mut TestAppContext) {
    let p = Page::new(cx);
    p.window(cx, |w, cx| w.click("plan-send-back", cx));
    let draft = cx.update(|cx| p.view.read(cx).draft.clone());
    p.window(cx, |w, cx| compose(&draft, "xianbie", w, cx));
    p.press(cx, SEND);
    assert!(calls(cx, &p.store, "ask.answer").is_empty());
    p.window(cx, |w, cx| commit(&draft, "先别做", w, cx));
    p.press(cx, SEND);
    let answer = calls(cx, &p.store, "ask.answer");
    assert_eq!(answer.len(), 1);
    assert_eq!(answer[0].params["text"], "先别做");

    let p = Page::new(cx);
    p.open_comment(cx);
    let input = cx.update(|cx| p.view.read(cx).pop_input.clone());
    p.window(cx, |w, cx| compose(&input, "xianbie", w, cx));
    p.press(cx, SEND);
    assert!(calls(cx, &p.store, "comment.add").is_empty());
    // Composing counts as unsent text too.
    p.leave_box(cx);
    p.press(cx, SEND);
    assert_eq!(p.approved(cx), 0);
}

#[gpui_kit::test]
fn unsent_text_holds_back_every_key_and_says_why(cx: &mut TestAppContext) {
    let p = Page::new(cx);
    p.window(cx, |w, cx| w.click("plan-send-back", cx));
    p.window(cx, |w, cx| w.input("先别做", cx));
    p.leave_box(cx);
    p.press(cx, SEND);
    assert_eq!(p.approved(cx), 0);
    assert!(p.notice(cx).contains("没有批准"), "{}", p.notice(cx));
    // Opening a comment hides the box; its words still count.
    p.open_comment(cx);
    p.leave_box(cx);
    p.press(cx, SEND);
    assert_eq!(p.approved(cx), 0);
    assert!(p.notice(cx).contains("要求修改"), "{}", p.notice(cx));
    // Cancel drops the words, and the key approves again.
    p.window(cx, |w, cx| w.click("plan-send-back", cx));
    p.window(cx, |w, cx| w.click("plan-cancel", cx));
    p.press(cx, SEND);
    assert_eq!(p.approved(cx), 1);
}

#[gpui_kit::test]
fn enter_on_the_approve_button_waits_for_unsent_text(cx: &mut TestAppContext) {
    let p = Page::new(cx);
    p.window(cx, |w, cx| w.click("plan-send-back", cx));
    p.window(cx, |w, cx| w.input("先别做", cx));
    let mut reached = false;
    for _ in 0..40 {
        p.window(cx, |w, cx| {
            w.focus_next(cx);
            w.render_frame(cx);
            reached = w.find("plan-approve").focused() == Some(true);
        });
        if reached {
            break;
        }
    }
    assert!(reached, "Tab reaches the approve button");
    p.press(cx, "enter");
    p.press(cx, "space");
    assert_eq!(p.approved(cx), 0);
    assert!(p.notice(cx).contains("没有批准"), "{}", p.notice(cx));
    // The mouse waits too since the 12/22 design; before, a click approved over the words.
    p.window(cx, |w, cx| w.click("plan-approve", cx));
    assert_eq!(p.approved(cx), 0);
}

#[gpui_kit::test]
fn cmd_enter_in_the_task_table_only_edits_it(cx: &mut TestAppContext) {
    let p = Page::new(cx);
    p.window(cx, |w, cx| w.click("table-add", cx));
    p.window(cx, |w, cx| w.input("写文档", cx));
    p.leave_box(cx);
    p.press(cx, SEND);
    assert!(p.notice(cx).contains("任务表"), "{}", p.notice(cx));
    p.window(cx, |w, cx| w.click("table-add", cx));
    p.press(cx, SEND);
    assert_eq!(calls(cx, &p.store, "task.create").len(), 1);
    assert_eq!(p.approved(cx), 0);
}

#[gpui_kit::test]
fn cmd_enter_in_a_questions_answer_only_answers(cx: &mut TestAppContext) {
    let p = Page::new(cx);
    let data = Data {
        nodes: vec![Node {
            id: "t_0001".into(),
            ..Node::default()
        }],
        loose_asks: vec![Ask {
            id: "a_0002".into(),
            task_id: Some("t_0001".into()),
            kind: "question".into(),
            body: "One PR or four?".into(),
            state: "open".into(),
            ..Ask::default()
        }],
        ..Data::default()
    };
    cx.update(|cx| p.store.update(cx, |s, cx| s.set_data(data, cx)));
    cx.run_until_parked();
    cx.update(|cx| p.view.update(cx, |p, cx| p.show(plan(), cx)));
    p.window(cx, |w, cx| w.click("ask-a_0002-input", cx));
    p.window(cx, |w, cx| w.input("四个", cx));
    p.leave_box(cx);
    p.press(cx, SEND);
    assert_eq!(p.approved(cx), 0);
    assert!(p.notice(cx).contains("回答还没发出"), "{}", p.notice(cx));
    p.window(cx, |w, cx| w.click("ask-a_0002-input", cx));
    p.press(cx, SEND);
    let answer = calls(cx, &p.store, "ask.answer");
    assert_eq!(answer.len(), 1);
    assert_eq!(answer[0].params["text"], "四个");
    assert_eq!(p.approved(cx), 0);
}

#[gpui_kit::test]
fn a_double_click_approves_once(cx: &mut TestAppContext) {
    let p = Page::new(cx);
    p.window(cx, |w, cx| w.double_click("plan-approve", cx));
    assert_eq!(p.approved(cx), 1);
}

/// The plan was approved elsewhere while the box for 要求修改 was open.
#[gpui_kit::test]
fn an_answered_plan_closes_the_empty_box_and_says_why_words_stay(cx: &mut TestAppContext) {
    let p = Page::new(cx);
    let answered = |p: &Page, cx: &mut TestAppContext| {
        cx.update(|cx| {
            p.view.update(cx, |v, cx| {
                let mut d = v.data.clone();
                d.reviews.clear();
                v.show(d, cx);
            });
        });
        cx.run_until_parked();
    };
    p.window(cx, |w, cx| w.click("plan-send-back", cx));
    answered(&p, cx);
    p.window(cx, |w, _| assert!(w.try_find("plan-draft").is_none()));

    let p = Page::new(cx);
    p.window(cx, |w, cx| w.click("plan-send-back", cx));
    p.window(cx, |w, cx| w.input("先补测试", cx));
    answered(&p, cx);
    p.window(cx, |w, cx| w.click("plan-submit", cx));
    assert!(p.notice(cx).starts_with("没发出"), "{}", p.notice(cx));
    assert!(calls(cx, &p.store, "ask.answer").is_empty());
}

/// With the daemon gone, the words were lost (12/22): they leave a box once they went through.
#[gpui_kit::test]
fn words_that_were_not_sent_stay_in_the_box(cx: &mut TestAppContext) {
    use captain_protocol::{CaptainError, ErrorCode};
    let answer = |p: &Page, cx: &mut TestAppContext, up: bool| {
        cx.update(|cx| {
            p.store.update(cx, |s, _| {
                s.answer_with(move |_, _| {
                    if up {
                        Ok(serde_json::json!({}))
                    } else {
                        Err(CaptainError::new(ErrorCode::DaemonUnavailable, "gone"))
                    }
                });
            });
        });
    };
    let p = Page::new(cx);
    answer(&p, cx, false);
    p.open_comment(cx);
    p.window(cx, |w, cx| w.input("五次吧", cx));
    p.press(cx, "enter");
    let boxed = |cx: &mut TestAppContext| {
        cx.update(|cx| p.view.read(cx).pop_input.read(cx).value().to_string())
    };
    assert_eq!(boxed(cx), "五次吧");
    assert!(!p.notice(cx).is_empty(), "and the page says why");
    answer(&p, cx, true);
    p.press(cx, "enter");
    assert_eq!(calls(cx, &p.store, "comment.add").len(), 2);
    assert_eq!(boxed(cx), "");
    assert!(cx.update(|cx| p.view.read(cx).pop.is_none()));

    let p = Page::new(cx);
    answer(&p, cx, false);
    p.window(cx, |w, cx| w.click("plan-send-back", cx));
    p.window(cx, |w, cx| w.input("先别做", cx));
    p.press(cx, SEND);
    let left = cx.update(|cx| p.view.read(cx).draft.read(cx).value().to_string());
    assert_eq!(left, "先别做");
    p.press(cx, SEND);
    assert_eq!(calls(cx, &p.store, "ask.answer").len(), 2, "sent again");
    assert_eq!(p.approved(cx), 0);
}

/// The page built again (a language switch) gives the words back, and they still hold approval.
#[gpui_kit::test]
fn unsent_words_survive_the_page_being_built_again(cx: &mut TestAppContext) {
    let p = Page::new(cx);
    p.open_comment(cx);
    p.window(cx, |w, cx| w.input("五次吧", cx));
    p.window(cx, |w, cx| w.click("table-add", cx));
    p.window(cx, |w, cx| w.input("写文档", cx));
    let view = p
        .handle
        .update(cx, |root, window, cx| {
            let view = cx.new(|cx| PlanPage::new("t_0001", window, cx));
            *root = Root::new(view.clone(), window, cx);
            view
        })
        .unwrap();
    let p = Page { view, ..p };
    cx.run_until_parked();
    cx.update(|cx| p.view.update(cx, |v, cx| v.show(plan(), cx)));
    cx.run_until_parked();
    p.leave_box(cx);
    p.press(cx, SEND);
    assert_eq!(p.approved(cx), 0);
    assert!(p.notice(cx).contains("评论框"), "{}", p.notice(cx));
    p.window(cx, |w, _| {
        assert_eq!(w.find("table-add").value(), Some("写文档"));
    });
    p.open_comment(cx);
    p.press(cx, "enter");
    let add = calls(cx, &p.store, "comment.add");
    assert_eq!(add[0].params["body"], "五次吧");
}

/// A comment written on several lines arrives on several lines (12/22).
#[gpui_kit::test]
fn a_comment_keeps_its_lines(cx: &mut TestAppContext) {
    let p = Page::new(cx);
    p.open_comment(cx);
    p.window(cx, |w, cx| w.input("- 五次", cx));
    p.press(cx, "shift-enter");
    p.window(cx, |w, cx| w.input("- 写日志", cx));
    assert!(calls(cx, &p.store, "comment.add").is_empty());
    p.press(cx, SEND);
    let add = calls(cx, &p.store, "comment.add");
    assert_eq!(add[0].params["body"], "- 五次\n- 写日志");
    assert_eq!(p.approved(cx), 0);
}

/// Luke 12/23: no time to take it back.
#[gpui_kit::test]
fn an_approval_goes_out_at_once_and_only_once(cx: &mut TestAppContext) {
    let p = Page::new(cx);
    p.window(cx, |w, cx| {
        w.click("plan-approve", cx);
        w.click("plan-approve", cx);
    });
    assert_eq!(p.approved(cx), 1);
}

#[gpui_kit::test]
fn the_mouse_does_not_approve_over_a_half_written_comment(cx: &mut TestAppContext) {
    let p = Page::new(cx);
    p.open_comment(cx);
    p.window(cx, |w, cx| w.input("五次吧", cx));
    p.window(cx, |w, cx| w.click("plan-approve", cx));
    assert_eq!(p.approved(cx), 0);
}

#[gpui_kit::test]
fn what_was_wrong_with_one_box_does_not_show_in_the_next(cx: &mut TestAppContext) {
    let p = Page::new(cx);
    p.open_comment(cx);
    p.window(cx, |w, cx| w.input("五次吧", cx));
    p.window(cx, |w, cx| w.click("plan-approve", cx));
    assert!(p.notice(cx).contains("没有批准"), "{}", p.notice(cx));
    p.window(cx, |w, cx| p.view.update(cx, |v, cx| v.close_pop(w, cx)));
    assert_eq!(p.notice(cx), "");
    p.window(cx, |w, cx| w.click("table-talk-t_0002", cx));
    assert_eq!(p.notice(cx), "");
}

/// The cell took the keyboard with it when Enter or Esc closed it, and no key approved then.
#[gpui_kit::test]
fn a_cell_closed_by_a_key_leaves_the_keyboard_to_the_page(cx: &mut TestAppContext) {
    for key in ["enter", "escape"] {
        let p = Page::new(cx);
        p.window(cx, |w, cx| w.click("table-title-t_0002", cx));
        p.window(cx, |w, cx| w.input("新名字", cx));
        p.press(cx, key);
        assert_eq!(p.approved(cx), 0);
        p.press(cx, SEND);
        assert_eq!(p.approved(cx), 1, "after {key}");
    }
}

/// The page closes when its tree is archived elsewhere, and says what was not saved.
#[gpui_kit::test]
fn words_in_an_open_cell_are_known_to_whoever_closes_the_page(cx: &mut TestAppContext) {
    let p = Page::new(cx);
    let words = |p: &Page, cx: &mut TestAppContext| {
        let view = p.view.clone();
        cx.update(|cx| view.read(cx).unsent_words(cx))
    };
    p.window(cx, |w, cx| w.click("table-title-t_0002", cx));
    assert_eq!(words(&p, cx), None, "opened, nothing written");
    p.window(cx, |w, cx| w.input("新名字", cx));
    assert!(words(&p, cx).is_some_and(|w| w.contains("新名字")));
}
