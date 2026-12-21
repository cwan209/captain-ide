//! The Captain panel: the conversation with Captain (#601) or, one click away, its real terminal
//! (its pty takes typing directly, no take-over); an input box under it for whole messages
//! (Chinese always works there) and a title with its state, model, context and spend. Home shows
//! it on the right; t!("放大", "Enlarge") gives it the whole page.

use captain_client::{CallOptions, ClientOptions, Env};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::text::TextViewState;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Entity, ScrollHandle, SharedString, Subscription, TestSupportExt as _, Window,
    base::MarkdownExtensions, base::text::TextView, div,
};
use serde_json::json;

use super::chat::{self, Line, Who};
use super::title::{State, empty_text, title};
use super::trust;
use crate::app::nav;
use crate::store::Store;
use crate::store::model::Data;
use crate::term::pane::{Connect, TermPane};
use crate::term::source::Source;
use crate::ui::tone::Tone;
use crate::views::failed;
use crate::{t, tf};

#[allow(missing_debug_implementations)] // holds entities
pub struct CaptainPanel {
    store: Entity<Store>,
    /// Captain's live run and its terminal, rebuilt when Captain restarts as a new run.
    pane: Option<(String, Entity<TermPane>)>,
    input: Entity<InputState>,
    pub wide: bool,
    /// The real terminal instead of the conversation.
    terminal: bool,
    /// The conversation, each line with its Markdown laid out.
    chat: Vec<(Line, Entity<TextViewState>)>,
    /// The store's count of Captain events the conversation was last read at.
    chat_at: Option<u64>,
    scroll: ScrollHandle,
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
            InputState::new(window, cx).placeholder(t!(
                "在这里输入，发给 Captain（中文也行）：回车发送",
                "Type here to send to Captain; Enter sends"
            ))
        });
        let subs = vec![
            cx.observe(&store, |this, _, cx| {
                this.sync_pane(cx);
                this.sync_chat(cx);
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
            terminal: false,
            chat: Vec::new(),
            chat_at: None,
            scroll: ScrollHandle::new(),
            notice: None,
            _subs: subs,
        };
        this.sync_pane(cx);
        this.sync_chat(cx);
        this
    }

    /// Reads the conversation again when Captain's events moved since the last read.
    fn sync_chat(&mut self, cx: &mut Context<Self>) {
        let at = self
            .store
            .read(cx)
            .data()
            .bumps
            .get("captain")
            .copied()
            .unwrap_or(0);
        // A fake store (tests, driver scripts) is read only once Captain has news: other pages'
        // tests count the calls their page makes.
        if self.chat_at == Some(at) || (at == 0 && !self.store.read(cx).is_live()) {
            return;
        }
        self.chat_at = Some(at);
        let params = json!({"limit": 100});
        let task =
            self.store
                .read(cx)
                .call("captain.history", &params, &CallOptions::default(), cx);
        cx.spawn(async move |this, cx| {
            // A failed read keeps the last conversation: the terminal view has it all anyway.
            let Ok(page) = task.await else { return };
            let _ = this.update(cx, |this, cx| {
                this.chat = chat::lines(&page)
                    .into_iter()
                    .map(|l| {
                        let md = cx.new(|cx| TextViewState::markdown(&l.text, cx));
                        (l, md)
                    })
                    .collect();
                this.scroll.scroll_to_bottom();
                cx.notify();
            });
        })
        .detach();
    }

    fn chat_view(&self, empty: String, cx: &Context<Self>) -> AnyElement {
        if self.chat.is_empty() {
            let text = if self.pane.is_some() {
                t!("还没有对话。在下面说一句话；Captain 的全部输出在「终端」里。", "No conversation yet. Say something below; all of Captain's output is under “Terminal”.").to_owned()
            } else {
                empty
            };
            return div()
                .id("captain-none")
                .test_support()
                .aria_label(SharedString::from(text.clone()))
                .flex_1()
                .p_3()
                .text_sm()
                .text_color(Tone::Muted.hsla(cx))
                .child(text)
                .into_any_element();
        }
        let lines = self.chat.iter().enumerate().map(|(i, (l, md))| {
            let you = l.who == Who::You;
            v_flex()
                .id(SharedString::from(format!("captain-msg-{i}")))
                .test_support()
                .aria_label(SharedString::from(tf!(
                    "{}：{}",
                    "{}: {}",
                    l.who.label(),
                    l.text
                )))
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .text_color(Tone::Muted.hsla(cx))
                        .child(l.who.label()),
                )
                .child(
                    div()
                        .text_sm()
                        .when(you, |d| d.text_color(Tone::Muted.hsla(cx)))
                        // Chat is plain words, not HTML: `<n>` must show as written (#658).
                        .child(
                            TextView::new(md)
                                .markdown_extensions(MarkdownExtensions::default().raw_html(false)),
                        ),
                )
        });
        v_flex()
            .id("captain-chat")
            .test_support()
            .flex_1()
            .min_h_0()
            .p_3()
            .gap_3()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .children(lines)
            .into_any_element()
    }

    /// Captain held at Claude's trust check: the card, with its yes one click away.
    fn trust_view(ask: &crate::store::model::Ask, cx: &Context<Self>) -> AnyElement {
        let text = trust::trust_text(ask);
        let ask = ask.clone();
        v_flex()
            .id("captain-trust")
            .test_support()
            .aria_label(SharedString::from(text.clone()))
            .flex_1()
            .p_3()
            .gap_3()
            .child(div().text_sm().child(text))
            .child(
                Button::new("captain-trust-yes")
                    .primary()
                    .label(t!("信任这个文件夹", "Trust this folder"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let (method, params) = trust::answer(&ask);
                        let task =
                            this.store
                                .read(cx)
                                .call(method, &params, &CallOptions::default(), cx);
                        cx.spawn(async move |this, cx| {
                            let reply = task.await;
                            let _ = this.update(cx, |this, cx| {
                                this.notice = reply.err().map(|e| {
                                    (failed(t!("信任工作区", "Trust the workspace"), &e), true)
                                });
                                cx.notify();
                            });
                        })
                        .detach();
                    })),
            )
            .into_any_element()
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
        let d = self.store.read(cx).data();
        let (method, params) = trust::route(d, captain_run(d), &text);
        self.input.update(cx, |s, cx| s.set_value("", window, cx));
        let task = self
            .store
            .read(cx)
            .call(method, &params, &CallOptions::default(), cx);
        cx.spawn(async move |this, cx| {
            let reply = task.await;
            let _ = this.update(cx, |this, cx| {
                this.notice = reply
                    .err()
                    .map(|e| (failed(t!("发给 Captain", "Send to Captain"), &e), true));
                cx.notify();
            });
        })
        .detach();
    }
}

/// The button switches to the other view, so it names that one.
fn mode_label(terminal: bool) -> &'static str {
    if terminal {
        t!("对话", "Chat")
    } else {
        t!("终端", "Terminal")
    }
}

fn wide_label(wide: bool) -> &'static str {
    if wide {
        t!("缩小", "Shrink")
    } else {
        t!("放大", "Enlarge")
    }
}

/// `Captain ◐ 在忙`; held at Claude's trust check it says what it waits for instead.
fn heading(state: State, held: bool) -> String {
    let state = match state {
        _ if held => t!(
            "⚠ 等你信任工作区",
            "⚠ Waiting for you to trust the workspace"
        ),
        State::Busy => t!("◐ 在忙", "◐ Busy"),
        State::Idle => t!("○ 空闲", "○ Idle"),
        State::Off => t!("· 未启动", "· Not started"),
    };
    format!("Captain {state}")
}

impl Render for CaptainPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = title(self.store.read(cx).data().captain.as_ref());
        let held = trust::trust_ask(self.store.read(cx).data()).cloned();
        let heading = heading(t.state, held.is_some());
        let empty = empty_text(self.store.read(cx).data());
        let body = if let Some(ask) = held {
            Self::trust_view(&ask, cx)
        } else if self.terminal {
            self.pane.as_ref().map_or_else(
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
            )
        } else {
            self.chat_view(empty, cx)
        };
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
                        Button::new("captain-mode")
                            .ghost()
                            .label(mode_label(self.terminal))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.terminal = !this.terminal;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("captain-wide")
                            .ghost()
                            .label(wide_label(self.wide))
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
                    .aria_label(t!("跟 Captain 说", "Talk to Captain"))
                    .p_2()
                    .child(Input::new(&self.input)),
            )
    }
}
