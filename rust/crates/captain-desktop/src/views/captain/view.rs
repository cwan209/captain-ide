//! The Captain panel: Captain's real terminal (its pty takes typing directly, no take-over), an
//! input box under it for whole messages (Chinese always works there) and a title with its state,
//! model, context and spend. Home shows it on the right; "放大" gives it the whole page.

use captain_client::{CallOptions, ClientOptions, Env};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Entity, SharedString, Subscription, TestSupportExt as _, Window, div};
use serde_json::json;

use super::title::{State, empty_text, title};
use crate::app::nav;
use crate::store::Store;
use crate::store::model::Data;
use crate::term::pane::{Connect, TermPane};
use crate::term::source::Source;
use crate::ui::tone::Tone;
use crate::views::failed;

#[allow(missing_debug_implementations)] // holds entities
pub struct CaptainPanel {
    store: Entity<Store>,
    /// Captain's live run and its terminal, rebuilt when Captain restarts as a new run.
    pane: Option<(String, Entity<TermPane>)>,
    input: Entity<InputState>,
    pub wide: bool,
    notice: Option<(String, bool)>,
    _subs: Vec<Subscription>,
}

/// Captain's live run, if it has one.
#[must_use]
pub fn captain_run(d: &Data) -> Option<String> {
    d.runs
        .values()
        .find(|r| r.role == "captain" && r.ended_at.is_none())
        .map(|r| r.id.clone())
}

impl CaptainPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = nav::store(cx);
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("在这里输入，发给 Captain（中文也行）：回车发送")
        });
        let subs = vec![
            cx.observe(&store, |this, _, cx| {
                this.sync_pane(cx);
                cx.notify();
            }),
            cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = ev {
                    this.send(window, cx);
                }
            }),
        ];
        let mut this = Self {
            store,
            pane: None,
            input,
            wide: false,
            notice: None,
            _subs: subs,
        };
        this.sync_pane(cx);
        this
    }

    fn sync_pane(&mut self, cx: &mut Context<Self>) {
        let run = captain_run(self.store.read(cx).data());
        if self.pane.as_ref().map(|(r, _)| r) == run.as_ref() {
            return;
        }
        // No daemon behind a fake store (tests): no terminal to attach.
        if !self.store.read(cx).is_live() {
            return;
        }
        self.pane = run.map(|run| {
            let id = run.clone();
            let opts = ClientOptions::from_env(&Env::from_process()).map_err(|e| e.body.message);
            let connect: Connect = Box::new(move |cols, rows| {
                opts.and_then(|o| Source::attach_direct(&o, &id, cols, rows))
            });
            let pane = cx.new(|cx| TermPane::new("Captain".into(), connect, cx));
            (run, pane)
        });
    }

    /// The input box's message, whole, into Captain's terminal as the person's own words.
    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().trim().to_owned();
        if text.is_empty() {
            return;
        }
        // A live Captain gets the words in its terminal; with none, captain.send starts one.
        let (method, params) = match captain_run(self.store.read(cx).data()) {
            Some(run) => ("run.send", json!({"id": run, "text": text})),
            None => ("captain.send", json!({"text": text})),
        };
        self.input.update(cx, |s, cx| s.set_value("", window, cx));
        let task = self
            .store
            .read(cx)
            .call(method, &params, &CallOptions::default(), cx);
        cx.spawn(async move |this, cx| {
            let reply = task.await;
            let _ = this.update(cx, |this, cx| {
                this.notice = reply.err().map(|e| (failed("发给 Captain", &e), true));
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for CaptainPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = title(self.store.read(cx).data().captain.as_ref());
        let state = match t.state {
            State::Busy => "◐ 在忙",
            State::Idle => "○ 空闲",
            State::Off => "· 未启动",
        };
        let heading = format!("Captain {state}");
        let empty = empty_text(self.store.read(cx).data());
        let body = self.pane.as_ref().map_or_else(
            || {
                div()
                    .id("captain-none")
                    .test_support()
                    .aria_label(SharedString::from(empty.clone()))
                    .flex_1()
                    .p_3()
                    .text_sm()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(empty)
                    .into_any_element()
            },
            |(_, pane)| {
                div()
                    .flex_1()
                    .min_h_0()
                    .child(pane.clone())
                    .into_any_element()
            },
        );
        let notice = self.notice.clone().map(|(text, _)| {
            div()
                .id("captain-notice")
                .test_support()
                .aria_label(SharedString::from(text.clone()))
                .text_sm()
                .text_color(Tone::Caution.hsla(cx))
                .child(text)
        });
        v_flex()
            .id("captain-panel")
            .size_full()
            .bg(Tone::Surface.hsla(cx))
            .child(
                h_flex()
                    .id("captain-title")
                    .test_support()
                    .aria_label(SharedString::from(format!("{heading} {}", t.detail)))
                    .px_3()
                    .py_2()
                    .gap_2()
                    .border_b_1()
                    .border_color(Tone::Border.hsla(cx))
                    .child(div().child(heading))
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .text_sm()
                            .text_color(Tone::Muted.hsla(cx))
                            .child(t.detail),
                    )
                    .child(
                        Button::new("captain-wide")
                            .ghost()
                            .label(if self.wide { "缩小" } else { "放大" })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.wide = !this.wide;
                                cx.notify();
                            })),
                    ),
            )
            .child(body)
            .children(notice)
            .child(
                div()
                    .id("captain-input")
                    .test_support()
                    .aria_label("跟 Captain 说")
                    .p_2()
                    .child(Input::new(&self.input)),
            )
    }
}
