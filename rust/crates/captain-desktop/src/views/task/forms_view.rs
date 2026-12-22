//! The task menu's dialogs: rerun with a model, add a child, edit a task, and the move /
//! dependency pickers. Each turns into calls ([`super::forms`], [`super::pick`]) that go to
//! `send`; the page runs them through the store. Ids are `form-*` and `pick-*` for the driver.

use std::rc::Rc;

use gpui_kit::component::Disableable as _;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::{WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Entity, SharedString, Subscription, TestSupportExt as _, Window, div,
};

use super::forms::{
    EFFORTS, Edit, MODELS, child, edit_problem, rerun, rerun_default, rerun_title, save,
};
use super::menu::calls::{Call, Pick};
use super::pick::{choices, chosen};
use crate::store::model::{Data, Node};
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::ui::typing::sends;
use crate::{t, tf};

/// Where a dialog's calls go, in order.
pub type Send = Rc<dyn Fn(Vec<Call>, &mut Window, &mut App)>;

fn label(text: &str, cx: &App) -> AnyElement {
    div()
        .text_xs()
        .text_color(Tone::Muted.hsla(cx))
        .child(text.to_owned())
        .into_any_element()
}

/// Sends a form and closes it, or leaves it open when it is not ready to send.
type Submit = Rc<dyn Fn(&mut Window, &mut App)>;

/// Enter in one of the form's one-line boxes is its OK button. The dialog's own Enter only closes,
/// which threw away what was typed; it stays off (`on_ok`), so an Enter meant for something else
/// sends nothing either. The subscriptions live as long as the dialog keeps them.
fn enter_submits(
    boxes: &[&Entity<InputState>],
    submit: &Submit,
    window: &mut Window,
    cx: &mut App,
) -> Vec<Subscription> {
    boxes
        .iter()
        .map(|input| {
            let submit = Rc::clone(submit);
            window.subscribe(*input, cx, move |input, ev: &InputEvent, window, cx| {
                if sends(ev, &input, window, cx) {
                    submit(window, cx);
                }
            })
        })
        .collect()
}

fn footer(ok: &'static str, cx: &App, submit: &Submit) -> AnyElement {
    let submit = Rc::clone(submit);
    h_flex()
        .justify_end()
        .gap_2()
        .child(
            parts::secondary("form-cancel", t!("取消", "Cancel"), cx)
                .on_click(|_, window, cx| window.close_dialog(cx)),
        )
        .child(parts::primary("form-ok", ok).on_click(move |_, window, cx| submit(window, cx)))
        .into_any_element()
}

/// The problem line under a form, while there is one.
fn problem(text: Option<&'static str>, cx: &App) -> Option<AnyElement> {
    text.map(|t| {
        div()
            .id("form-problem")
            .test_support()
            .aria_label(t)
            .text_xs()
            .text_color(Tone::Text.hsla(cx))
            .child(t)
            .into_any_element()
    })
}

fn input(window: &mut Window, cx: &mut App, value: &str, hint: &str) -> Entity<InputState> {
    let (value, hint) = (value.to_owned(), hint.to_owned());
    cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(hint)
            .default_value(value)
    })
}

fn textarea(window: &mut Window, cx: &mut App, value: &str) -> Entity<TextareaState> {
    let value = value.to_owned();
    cx.new(|cx| {
        TextareaState::new(window, cx)
            .auto_grow(3, 10)
            .default_value(value)
    })
}

/// 换模型重跑…: one field, prefilled with the model that ran last.
pub fn open_rerun(d: &Data, n: &Node, send: Send, window: &mut Window, cx: &mut App) {
    let model = input(window, cx, &rerun_default(d, n), "haiku / sonnet / opus");
    let title = rerun_title(d, n);
    let (d, n, typed) = (d.clone(), n.clone(), model.clone());
    let submit: Submit = Rc::new(move |window, cx| {
        let calls = rerun(&d, &n, &typed.read(cx).value());
        if calls.is_empty() {
            return;
        }
        window.close_dialog(cx);
        send(calls, window, cx);
    });
    let enter = enter_submits(&[&model], &submit, window, cx);
    window.open_dialog(cx, move |dialog, _, cx| {
        let _ = &enter;
        let hint = tf!("常用：{}", "Common: {}", MODELS.join(" / "));
        dialog
            .title(title)
            .child(
                v_flex()
                    .gap_1()
                    .child(label(t!("模型", "Model"), cx))
                    .child(Input::new(&model).id("form-model"))
                    .child(label(&hint, cx)),
            )
            .on_ok(|_, _, _| false)
            .footer(footer(t!("重跑", "Rerun"), cx, &submit))
    });
}

/// 加子任务…: the child's title.
pub fn open_child(n: &Node, send: Send, window: &mut Window, cx: &mut App) {
    let title = input(window, cx, "", t!("子任务标题", "Subtask title"));
    let parent = n.clone();
    let heading = tf!("「{}」下加子任务", "Add a subtask under “{}”", n.title);
    let typed = title.clone();
    let submit: Submit = Rc::new(move |window, cx| {
        if let Some(call) = child(&parent, &typed.read(cx).value()) {
            window.close_dialog(cx);
            send(vec![call], window, cx);
        }
    });
    let enter = enter_submits(&[&title], &submit, window, cx);
    window.open_dialog(cx, move |dialog, _, cx| {
        let _ = &enter;
        dialog
            .title(heading.clone())
            .child(Input::new(&title).id("form-title"))
            .on_ok(|_, _, _| false)
            .footer(footer(t!("添加", "Add"), cx, &submit))
    });
}

struct EditFields {
    title: Entity<InputState>,
    brief: Entity<TextareaState>,
    acceptance: Entity<TextareaState>,
    model: Entity<InputState>,
    effort: Entity<InputState>,
}

impl EditFields {
    fn read(&self, cx: &App) -> Edit {
        Edit {
            title: self.title.read(cx).value().to_string(),
            brief: self.brief.read(cx).value().to_string(),
            acceptance: self.acceptance.read(cx).value().to_string(),
            model: self.model.read(cx).value().to_string(),
            effort: self.effort.read(cx).value().to_string(),
        }
    }
}

/// 编辑…: title, brief, acceptance, model and effort in one form; saves only what changed,
/// against the version the form opened on.
pub fn open_edit(n: &Node, send: Send, window: &mut Window, cx: &mut App) {
    let e = Edit::of(n);
    let f = Rc::new(EditFields {
        title: input(window, cx, &e.title, t!("标题", "Title")),
        brief: textarea(window, cx, &e.brief),
        acceptance: textarea(window, cx, &e.acceptance),
        model: input(
            window,
            cx,
            &e.model,
            t!(
                "空 = 默认（配置或上级的）",
                "empty = default (config or parent's)"
            ),
        ),
        effort: input(window, cx, &e.effort, t!("空 = 默认", "empty = default")),
    });
    let (node, opened) = (n.clone(), n.version);
    let efforts = tf!("思考力度：{}", "Effort: {}", EFFORTS.join(" / "));
    let heading = tf!("编辑「{}」", "Edit “{}”", node.title);
    let typed = Rc::clone(&f);
    let submit: Submit = Rc::new(move |window, cx| {
        let e = typed.read(cx);
        if edit_problem(&e).is_some() {
            return;
        }
        window.close_dialog(cx);
        if let Some(call) = save(&node, opened, &e) {
            send(vec![call], window, cx);
        }
    });
    let enter = enter_submits(&[&f.title, &f.model, &f.effort], &submit, window, cx);
    window.open_dialog(cx, move |dialog, _, cx| {
        let _ = &enter;
        let now = f.read(cx);
        dialog
            .title(heading.clone())
            .w(gpui_kit::px(560.))
            .child(
                v_flex()
                    .gap_2()
                    .child(label(t!("标题", "Title"), cx))
                    .child(Input::new(&f.title).id("form-title"))
                    .child(label("brief", cx))
                    .child(div().id("form-brief").child(Textarea::new(&f.brief)))
                    .child(label(
                        t!("完成条件（验收）", "Done when (verification)"),
                        cx,
                    ))
                    .child(
                        div()
                            .id("form-acceptance")
                            .child(Textarea::new(&f.acceptance)),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                v_flex()
                                    .flex_1()
                                    .child(label(t!("模型", "Model"), cx))
                                    .child(Input::new(&f.model).id("form-model")),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .child(label(&efforts, cx))
                                    .child(Input::new(&f.effort).id("form-effort")),
                            ),
                    )
                    .children(problem(edit_problem(&now), cx)),
            )
            .on_ok(|_, _, _| false)
            .footer(footer(t!("保存", "Save"), cx, &submit))
    });
}

/// 移到… / 设依赖…: the tree's tasks; the ones the daemon would refuse are greyed with why.
pub fn open_pick(d: &Data, n: &Node, pick: Pick, send: Send, window: &mut Window, cx: &mut App) {
    let list = choices(d, n, pick);
    let (d, n) = (d.clone(), n.clone());
    let heading = match pick {
        Pick::Move => tf!(
            "把「{}」移到哪个任务下面？",
            "Move “{}” under which task?",
            n.title
        ),
        Pick::Dep => tf!(
            "「{}」要等哪个任务先做完？（再选一次已等的 = 去掉）",
            "Which task must finish before “{}”? (pick one it already waits for to remove it)",
            n.title
        ),
    };
    window.open_dialog(cx, move |dialog, _, cx| {
        let rows: Vec<AnyElement> = list
            .iter()
            .map(|c| {
                let (d, n, send) = (d.clone(), n.clone(), Rc::clone(&send));
                let target = c.id.clone();
                let text = match c.refused {
                    Some(why) => tf!("{}（{why}）", "{} ({why})", c.title),
                    None => c.title.clone(),
                };
                let indent = 12.0 * f32::from(u16::try_from(c.depth).unwrap_or(u16::MAX));
                div()
                    .pl(gpui_kit::px(indent))
                    .child(
                        parts::secondary(SharedString::from(format!("pick-{}", c.id)), text, cx)
                            .disabled(c.refused.is_some())
                            .on_click(move |_, window, cx| {
                                let Some(t) = d.node(&target) else {
                                    return;
                                };
                                let call = chosen(&d, &n, pick, t);
                                window.close_dialog(cx);
                                send(vec![call], window, cx);
                            }),
                    )
                    .into_any_element()
            })
            .collect();
        dialog
            .title(heading.clone())
            .child(v_flex().gap_0p5().children(rows))
            .footer(
                h_flex().justify_end().child(
                    parts::secondary("form-cancel", t!("取消", "Cancel"), cx)
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                ),
            )
    });
}
