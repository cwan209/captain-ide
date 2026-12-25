//! The task menu's dialogs: rerun with a model, add a child, edit a task, and the move /
//! dependency pickers. Each turns into calls ([`super::forms`], [`super::pick`]) that go to
//! `send`; the page runs them through the store. Ids are `form-*` and `pick-*` for the driver.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::Disableable as _;
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::input::{
    Input, InputEvent, InputState, SelectAll, Textarea, TextareaState,
};
use gpui_kit::component::{WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Entity, FocusHandle, Focusable as _, KeyDownEvent, SharedString, Subscription,
    TestSupportExt as _, Window, div,
};

use super::form_state::{self, FormSend, FormState, close};
use super::forms::{
    EFFORTS, Edit, MODELS, child, edit_problem, rerun, rerun_default, rerun_title, save,
};
use super::menu::calls::{Call, Pick};
use super::menu::live_run;
use super::pick::{choices, chosen};
use crate::store::Store;
use crate::store::model::{Data, Node};
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::ui::typing::sends;
use crate::{t, tf};

/// Where a pick's calls go, in order.
pub type Send = Rc<dyn Fn(Vec<Call>, &mut Window, &mut App)>;

fn label(text: &str, cx: &App) -> AnyElement {
    div()
        .text_xs()
        .text_color(Tone::Muted.hsla(cx))
        .child(text.to_owned())
        .into_any_element()
}

/// Sends a form, unless it is not ready to send.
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

fn footer(ok: &'static str, state: &Entity<FormState>, cx: &App, submit: &Submit) -> AnyElement {
    let (submit, state) = (Rc::clone(submit), state.clone());
    h_flex()
        .justify_end()
        .gap_2()
        .child(
            parts::secondary("form-cancel", t!("取消", "Cancel"), cx)
                .on_click(move |_, window, cx| close(&state, window, cx)),
        )
        .child(parts::primary("form-ok", ok).on_click(move |_, window, cx| submit(window, cx)))
        .into_any_element()
}

/// The problem line under a form, while there is one.
fn problem(text: Option<&'static str>, cx: &App) -> Option<AnyElement> {
    text.map(|t| line("form-problem", t.into(), Tone::Text, cx))
}

/// Why the last try failed, while the form waits for another.
fn refused(state: &Entity<FormState>, cx: &App) -> Option<AnyElement> {
    let why = state.read(cx).refused.clone()?;
    Some(line("form-refused", why.into(), Tone::Failed, cx))
}

/// Escape was pressed once with something to lose.
fn leaving(state: &Entity<FormState>, typed: Option<&String>, cx: &App) -> Option<AnyElement> {
    let text = t!(
        "还没保存。再按一次 Esc 就丢掉",
        "Not saved yet. Press Esc again to throw it away"
    );
    let asks = state.read(cx).asks(typed);
    asks.then(|| line("form-leaving", text.into(), Tone::Text, cx))
}

fn line(id: &'static str, text: SharedString, tone: Tone, cx: &App) -> AnyElement {
    div()
        .id(id)
        .test_support()
        .aria_label(text.clone())
        .text_xs()
        .text_color(tone.hsla(cx))
        .child(text)
        .into_any_element()
}

/// A form's dialog: Enter outside its boxes does nothing, and a click beside it closes it only
/// while nothing was typed. `typed`: what would be lost.
fn form(dialog: Dialog, typed: Option<String>, state: &Entity<FormState>) -> Dialog {
    let (state, leaves) = (state.clone(), state.clone());
    dialog
        .on_ok(|_, _, _| false)
        .overlay_closable(typed.is_none())
        // Escape and the ✕. 取消 closes at once.
        .on_cancel(move |_, window, cx| {
            window.refresh();
            leaves.update(cx, |s, _| s.may_leave(typed.as_ref()))
        })
        .on_close(move |_, _, cx| state.update(cx, |s, _| s.closed()))
}

/// `n` as the daemon last told it.
fn now(store: &Entity<Store>, n: &Node, cx: &App) -> Node {
    let data = store.read(cx).data();
    data.node(&n.id).unwrap_or(n).clone()
}

fn input(window: &mut Window, cx: &mut App, value: &str, hint: &str) -> Entity<InputState> {
    let (value, hint) = (value.to_owned(), hint.to_owned());
    cx.new(|cx| {
        let end = value.len();
        let mut input = InputState::new(window, cx)
            .placeholder(hint)
            .default_value(value);
        // It starts in front of the words, and what is typed at once went there.
        input.set_selections(vec![(end..end, false)], cx);
        input
    })
}

/// Selects what is in the box once it is on screen, so that typing replaces it: "haiku" typed in
/// front of the last model reran the task with "haikuopus" (found 12/23).
fn type_over(input: &Entity<InputState>, window: &Window) {
    let input = input.downgrade();
    window.on_next_frame(move |window, _| {
        window.on_next_frame(move |window, cx| {
            if let Some(input) = input.upgrade() {
                window.focus(&input.focus_handle(cx), cx);
                window.dispatch_action(Box::new(SelectAll), cx);
            }
        });
    });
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
pub fn open_rerun(
    store: &Entity<Store>,
    n: &Node,
    send: FormSend,
    window: &mut Window,
    cx: &mut App,
) {
    let d = store.read(cx).data();
    let (before, title) = (rerun_default(d, n), rerun_title(d, n));
    let model = input(window, cx, &before, "haiku / sonnet / opus");
    let state = form_state::new(cx);
    let (store, n, typed, waits) = (store.clone(), n.clone(), model.clone(), state.clone());
    let submit: Submit = Rc::new(move |window, cx| {
        // As it is now: a try that failed halfway has already stopped or reopened it.
        let n = now(&store, &n, cx);
        let calls = rerun(store.read(cx).data(), &n, &typed.read(cx).value());
        if !calls.is_empty() {
            form_state::send(&waits, calls, &send, window, cx);
        }
    });
    let enter = enter_submits(&[&model], &submit, window, cx);
    type_over(&model, window);
    window.open_dialog(cx, move |dialog, _, cx| {
        let _ = &enter;
        let hint = tf!("常用：{}", "Common: {}", MODELS.join(" / "));
        let typed = Some(model.read(cx).value().to_string()).filter(|t| *t != before);
        let leaving = leaving(&state, typed.as_ref(), cx);
        form(dialog, typed, &state)
            .title(title)
            .child(
                v_flex()
                    .gap_1()
                    .child(label(t!("模型", "Model"), cx))
                    .child(Input::new(&model).id("form-model"))
                    .child(label(&hint, cx))
                    .children(refused(&state, cx))
                    .children(leaving),
            )
            .footer(footer(t!("重跑", "Rerun"), &state, cx, &submit))
    });
}

/// 加子任务…: the child's title.
pub fn open_child(n: &Node, send: FormSend, window: &mut Window, cx: &mut App) {
    let title = input(window, cx, "", t!("子任务标题", "Subtask title"));
    let parent = n.clone();
    let heading = tf!("「{}」下加子任务", "Add a subtask under “{}”", n.title);
    let state = form_state::new(cx);
    let (typed, waits) = (title.clone(), state.clone());
    let submit: Submit = Rc::new(move |window, cx| {
        if let Some(call) = child(&parent, &typed.read(cx).value()) {
            form_state::send(&waits, vec![call], &send, window, cx);
        }
    });
    let enter = enter_submits(&[&title], &submit, window, cx);
    window.open_dialog(cx, move |dialog, _, cx| {
        let _ = &enter;
        let typed = Some(title.read(cx).value().to_string()).filter(|t| !t.trim().is_empty());
        let leaving = leaving(&state, typed.as_ref(), cx);
        form(dialog, typed, &state)
            .title(heading.clone())
            .child(
                v_flex()
                    .gap_2()
                    .child(Input::new(&title).id("form-title"))
                    .children(refused(&state, cx))
                    .children(leaving),
            )
            .footer(footer(t!("添加", "Add"), &state, cx, &submit))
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
/// against the version the form opened on. If someone else wrote the task since, the form says so
/// and the next save goes over that, in the fields the person changed.
pub fn open_edit(
    store: &Entity<Store>,
    n: &Node,
    send: FormSend,
    window: &mut Window,
    cx: &mut App,
) {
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
    let node = n.clone();
    let against = Rc::new(Cell::new(n.version));
    let state = form_state::new(cx);
    let efforts = tf!("思考力度：{}", "Effort: {}", EFFORTS.join(" / "));
    let heading = tf!("编辑「{}」", "Edit “{}”", node.title);
    let (typed, waits, store) = (Rc::clone(&f), state.clone(), store.clone());
    let (saved, seen) = (node.clone(), Rc::clone(&against));
    let agents = store.clone();
    let submit: Submit = Rc::new(move |window, cx| {
        let e = typed.read(cx);
        if edit_problem(&e).is_some() {
            return;
        }
        let running = {
            let data = agents.read(cx).data();
            data.node(&saved.id)
                .is_some_and(|n| live_run(data, n).is_some())
        };
        match save(&saved, seen.get(), &e, running) {
            Some(call) => form_state::send(&waits, vec![call], &send, window, cx),
            None => close(&waits, window, cx),
        }
    });
    let enter = enter_submits(&[&f.title, &f.model, &f.effort], &submit, window, cx);
    window.open_dialog(cx, move |dialog, _, cx| {
        let _ = &enter;
        let e = f.read(cx);
        let failed = state.read(cx).refused.is_some();
        // Only once the form says so: a first save must not go over changes nobody saw.
        if failed {
            against.set(now(&store, &node, cx).version.max(against.get()));
        }
        let here = store.read(cx).data().node(&node.id).is_some();
        let moved = failed && here && against.get() != node.version;
        let typed = (e != Edit::of(&node)).then(|| e.all());
        let leaving = leaving(&state, typed.as_ref(), cx);
        form(dialog, typed, &state)
            .title(heading.clone())
            .w(gpui_kit::px(560.))
            .child(
                v_flex()
                    .gap_2()
                    .child(label(t!("标题", "Title"), cx))
                    .child(Input::new(&f.title).id("form-title"))
                    .child(label(t!("任务说明", "Brief"), cx))
                    .child(div().id("form-brief").child(Textarea::new(&f.brief)))
                    .child(label(
                        t!("Acceptance Criteria", "Acceptance Criteria"),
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
                    .children(problem(edit_problem(&e), cx))
                    .children(refused(&state, cx))
                    .children(leaving)
                    .children(moved.then(|| {
                        let text = t!(
                            "你写的时候这个任务被改过。再点保存，你改的几栏会盖掉那边的",
                            "The task was changed while you wrote. Save again and the fields you changed replace what is there"
                        );
                        line("form-moved", text.into(), Tone::Text, cx)
                    })),
            )
            .footer(footer(t!("保存", "Save"), &state, cx, &submit))
    });
}

/// Takes the picker's row of that number.
type Choose = Rc<dyn Fn(usize, &mut Window, &mut App)>;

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
            "「{}」要等哪个任务先做完？",
            "Which task must finish before “{}”?",
            n.title
        ),
    };
    // Enter belongs to the dialog, which only closed: the row in focus looked chosen and was not
    // (exploratory test 12/23). So the dialog has to know which row that is.
    let spots: Rc<[FocusHandle]> = list.iter().map(|_| cx.focus_handle()).collect();
    let free: Rc<[FocusHandle]> = list
        .iter()
        .zip(spots.iter())
        .filter(|(c, _)| c.refused.is_none())
        .map(|(_, at)| at.clone())
        .collect();
    let targets: Vec<String> = list.iter().map(|c| c.id.clone()).collect();
    let choose: Choose = Rc::new(move |i, window, cx| {
        if let Some(t) = targets.get(i).and_then(|id| d.node(id)) {
            send(vec![chosen(&d, &n, pick, t)], window, cx);
        }
    });
    window.open_dialog(cx, move |dialog, _, cx| {
        let rows: Vec<AnyElement> = list
            .iter()
            .zip(spots.iter())
            .enumerate()
            .map(|(i, (c, at))| {
                let choose = Rc::clone(&choose);
                let indent = 12.0 * f32::from(u16::try_from(c.depth).unwrap_or(u16::MAX));
                div()
                    .pl(gpui_kit::px(indent))
                    .child(
                        parts::secondary(
                            SharedString::from(format!("pick-{}", c.id)),
                            c.text(),
                            cx,
                        )
                        .track_focus(at)
                        .disabled(c.refused.is_some())
                        .on_click(move |_, window, cx| {
                            window.close_dialog(cx);
                            choose(i, window, cx);
                        }),
                    )
                    .into_any_element()
            })
            .collect();
        let (enter, spots, free) = (Rc::clone(&choose), Rc::clone(&spots), Rc::clone(&free));
        dialog
            // The × lies over the end of a full first line.
            .title(div().pr_6().child(heading.clone()))
            .on_ok(move |_, window, cx| {
                if let Some(i) = spots.iter().position(|at| at.is_focused(window)) {
                    enter(i, window, cx);
                }
                true
            })
            .child(
                v_flex()
                    .gap_0p5()
                    .on_key_down(move |ev, window, cx| step(&free, ev, window, cx))
                    .children(rows),
            )
            .footer(
                h_flex().justify_end().child(
                    parts::secondary("form-cancel", t!("取消", "Cancel"), cx)
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                ),
            )
    });
}

/// ↑ and ↓ go from one row to the next.
fn step(rows: &[FocusHandle], ev: &KeyDownEvent, window: &mut Window, cx: &mut App) {
    let Some(at) = rows.iter().position(|r| r.is_focused(window)) else {
        return;
    };
    let to = match ev.keystroke.key.as_str() {
        "up" => at.checked_sub(1),
        "down" => Some(at + 1),
        _ => return,
    };
    cx.stop_propagation();
    if let Some(row) = to.and_then(|i| rows.get(i)) {
        window.focus(row, cx);
    }
}
