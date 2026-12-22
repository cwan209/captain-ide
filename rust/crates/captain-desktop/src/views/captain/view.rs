//! The Captain panel: the conversation with Captain (#601) or, one click away, its real terminal
//! (its pty takes typing directly, no take-over); an input box under it for whole messages
//! (Chinese always works there) and a title with its state, model, context and spend. Home shows
//! it, with the Needs-you cards to its right.

use captain_client::{CallOptions, ClientOptions, Env};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::text::TextViewState;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Entity, ExternalPaths, FocusHandle, Focusable as _, ScrollEvent, ScrollHandle,
    SharedString, Subscription, Task, TestSupportExt as _, Window, div, px,
};
use serde_json::json;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::attach;
use super::bubbles::{self, OnLink, Thinking};
use super::chat::{self, Line, Sent, Who};
use super::mode::{self, Switch};
use super::recall::{self, OnRecall};
use super::rich;
use super::run_block::{OnRun, Run};
use super::title::{State, empty_text, title};
use super::tray::Tray;
use super::trust;
use crate::app::{nav, shell};
use crate::store::Store;
use crate::store::model::Data;
use crate::term::pane::{Connect, TermPane};
use crate::term::source::Source;
use crate::ui::tone::Tone;
use crate::ui::{open_path, parts, paths};
use crate::views::failed;
use crate::{t, tf};

#[allow(missing_debug_implementations)] // holds entities
pub struct CaptainPanel {
    store: Entity<Store>,
    /// Captain's live run and its terminal, rebuilt when Captain restarts as a new run.
    pane: Option<(String, Entity<TermPane>)>,
    input: Entity<TextareaState>,
    /// The images that go with the message being written.
    tray: Entity<Tray>,
    /// The real terminal instead of the conversation.
    terminal: bool,
    /// The conversation, each line with its Markdown laid out.
    chat: Vec<(Line, Entity<TextViewState>)>,
    /// The store's count of Captain events the conversation was last read at.
    chat_at: Option<u64>,
    /// The news count a `captain.history` read on its way was asked at; news meanwhile is read
    /// again after it (#844).
    chat_reading: Option<u64>,
    scroll: ScrollHandle,
    /// Keep the newest message in view; off once the person scrolls up to read, and a reply
    /// arriving then does not yank them down. Their own send or scrolling back down turns it on.
    follow: bool,
    /// The person's message from Enter until `captain.history` has it, shown at once.
    pending: Option<(Line, Entity<TextViewState>)>,
    notice: Option<(String, bool)>,
    /// When the person last sent a message that Captain has not yet reported working on.
    sent_at: Option<Instant>,
    /// Since when Captain has been working, as far as this panel saw it.
    busy_since: Option<Instant>,
    /// The last thing Captain did in the turn it is in.
    step: Option<String>,
    /// The command the person last ran from a ▶ in the conversation.
    run: Option<Run>,
    on_run: OnRun,
    on_recall: OnRecall,
    /// The message being taken back, until the daemon answers.
    recalling: Option<String>,
    on_link: OnLink,
    _subs: Vec<Subscription>,
}

/// How long a sent message shows Captain thinking before Captain reports working: a Captain that never reports
/// (no OSC 7501) must not think forever, and a new one takes a few seconds to start.
const SENT_GRACE: Duration = Duration::from_secs(15);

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
            TextareaState::new(window, cx)
                .auto_grow(1, 6)
                .submit_on_enter(true)
                .placeholder(t!(
                    "在这里输入，发给 Captain（中文也行）：回车发送，Shift+回车换行",
                    "Type here to send to Captain; Enter sends, Shift+Enter starts a new line"
                ))
        });
        let subs = vec![
            cx.observe_in(&store, window, |this, store, window, cx| {
                if chat::reports_working(store.read(cx).data()) {
                    this.sent_at = None;
                }
                this.sync_terminal(window, cx);
                this.sync_chat(cx);
                cx.notify();
            }),
            cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { shift: false, .. } = ev {
                    this.send(window, cx);
                }
            }),
            cx.observe_global_in::<mode::Wanted>(window, Self::take_switch),
        ];
        let me = cx.weak_entity();
        let on_run: OnRun = Arc::new(move |cmd, _, cx| {
            let _ = me.update(cx, |this, cx| this.start_run(cmd, cx));
        });
        let me = cx.weak_entity();
        let on_recall: OnRecall = Arc::new(move |text, window, cx| {
            let _ = me.update(cx, |this, cx| this.recall(text, window, cx));
        });
        let live = store.read(cx).is_live();
        let tray = cx.new(|_| Tray::new(live));
        let me = cx.weak_entity();
        let on_link: OnLink = Arc::new(move |url, cx| {
            let _ = me.update(cx, |_, cx| Self::open_link(url, cx));
        });
        let mut this = Self {
            store,
            pane: None,
            input,
            tray,
            terminal: false,
            chat: Vec::new(),
            chat_at: None,
            chat_reading: None,
            scroll: ScrollHandle::new(),
            follow: true,
            pending: None,
            notice: None,
            sent_at: None,
            busy_since: None,
            step: None,
            run: None,
            on_run,
            on_recall,
            recalling: None,
            on_link,
            _subs: subs,
        };
        this.sync_pane(cx);
        this.sync_chat(cx);
        // ⌘J on another page built this one.
        this.take_switch(window, cx);
        this
    }

    fn take_switch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match mode::take(cx) {
            Some(Switch::Toggle) => self.show(!self.terminal, window, cx),
            Some(Switch::Terminal) => self.show(true, window, cx),
            None => {}
        }
    }

    /// Shows the terminal or the conversation, ready to type in.
    fn show(&mut self, terminal: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.terminal = terminal;
        self.focus(window, cx);
        cx.notify();
    }

    /// Follows Captain's run and keeps the keys on what is on screen: the terminal being typed in
    /// may go with its run or under the trust card, and the box being typed in goes when the
    /// terminal comes back.
    fn sync_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let in_pane = self
            .pane
            .as_ref()
            .is_some_and(|(_, p)| p.read(cx).focus_handle().contains_focused(window, cx));
        let in_box = self.input.read(cx).focus_handle(cx).is_focused(window);
        self.sync_pane(cx);
        let shown = self.shown_pane(cx);
        if shown.is_some() && in_box && !self.input.read(cx).value().is_empty() {
            // Half a message: its rest must not go to the terminal.
            self.terminal = false;
        } else if in_box || in_pane && !shown.is_some_and(|p| p.contains_focused(window, cx)) {
            self.focus(window, cx);
        }
    }

    /// The terminal when it is on screen and takes typing: not with no Captain running, nor a
    /// headless one, nor with the trust card in its place.
    fn shown_pane(&self, cx: &Context<Self>) -> Option<FocusHandle> {
        let d = self.store.read(cx).data();
        let headless = d.captain.as_ref().is_some_and(|c| c.mode == "headless");
        let typable = self.terminal && !headless && trust::trust_ask(d).is_none();
        let (_, pane) = self.pane.as_ref().filter(|_| typable)?;
        Some(pane.read(cx).focus_handle().clone())
    }

    /// The keys go to the terminal when it is on screen, else to the input box.
    fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        let to = self
            .shown_pane(cx)
            .unwrap_or_else(|| self.input.read(cx).focus_handle(cx));
        window.focus(&to, cx);
    }

    /// A terminal supplied by the owner for `run`: a fake store has no daemon to attach to.
    pub fn put_pane(&mut self, run: String, pane: Entity<TermPane>, cx: &mut Context<Self>) {
        self.pane = Some((run, pane));
        cx.notify();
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
        // One read at a time: two in flight could land out of order, and an older page without
        // Captain's newest reply then replaced the newer one until the next news (#844). A read
        // that ends sees `chat_at` moved and reads again.
        if self.chat_reading.is_some() {
            return;
        }
        self.chat_reading = Some(at);
        let params = json!({"limit": 100});
        let task =
            self.store
                .read(cx)
                .call("captain.history", &params, &CallOptions::default(), cx);
        cx.spawn(async move |this, cx| {
            let reply = task.await;
            let _ = this.update(cx, |this, cx| {
                this.chat_reading = None;
                // News arrived during the read: this page may predate it.
                if this.chat_at != Some(at) {
                    this.chat_at = None;
                    this.sync_chat(cx);
                }
                // A failed read keeps the last conversation: the terminal view has it all anyway.
                let Ok(page) = reply else { return };
                let before = this.chat.len();
                this.step = chat::last_step(&page);
                let mut old = std::mem::take(&mut this.chat).into_iter();
                let mut pending = this.pending.take();
                // Unchanged messages keep their laid-out Markdown: new states start empty, and a
                // list of empty states scrolled "to the bottom" ended up at the top.
                for l in chat::lines(&page) {
                    let md = match old.next() {
                        Some((o, md)) if o == l => md,
                        _ if pending.as_ref().is_some_and(|(p, _)| p.same_words(&l)) => {
                            match pending.take() {
                                Some((_, md)) => md,
                                None => markdown(&l.text, cx),
                            }
                        }
                        _ => markdown(&l.text, cx),
                    };
                    this.chat.push((l, md));
                }
                // Not in the history yet: still shown until it is.
                this.pending = pending;
                // Captain answered even if it never reported working.
                if this.chat.len() > before
                    && this.chat.last().is_some_and(|(l, _)| l.who == Who::Captain)
                {
                    this.sent_at = None;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn thinking(&self, cx: &Context<Self>) -> bool {
        let just_sent = self.sent_at.is_some_and(|at| at.elapsed() < SENT_GRACE);
        chat::thinking(self.store.read(cx).data(), just_sent)
    }

    /// Starts and stops the clock in Captain's empty bubble; it ticks only while Captain works.
    fn sync_clock(&mut self, cx: &mut Context<Self>) {
        if !self.thinking(cx) {
            self.busy_since = None;
            return;
        }
        if self.busy_since.is_some() {
            return;
        }
        let since = Instant::now();
        self.busy_since = Some(since);
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let ticking = this.update(cx, |this, cx| {
                    cx.notify();
                    this.busy_since == Some(since)
                });
                if !matches!(ticking, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    fn chat_view(&self, empty: String, cx: &Context<Self>) -> AnyElement {
        let thinking = self.busy_since.map(|at| Thinking {
            text: chat::thinking_text(at.elapsed()),
            step: self.step.clone(),
            hint: chat::thinking_hint(at.elapsed()),
        });
        let shown: Vec<&(Line, Entity<TextViewState>)> =
            self.chat.iter().chain(self.pending.iter()).collect();
        if shown.is_empty() {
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
        let bubbles = {
            let lines: Vec<&Line> = shown.iter().map(|(l, _)| l).collect();
            let back = recall::Recall {
                at: chat::recallable(&lines, thinking.is_some()),
                shown: &lines,
                busy: self.recalling.is_some(),
                on: &self.on_recall,
            };
            bubbles::conversation(
                &shown,
                thinking.as_ref(),
                &back,
                &self.on_run,
                &self.on_link,
                cx,
            )
        };
        v_flex()
            .id("captain-chat")
            .test_support()
            .flex_1()
            .min_h_0()
            .p_3()
            .gap_3()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
                let dy = ev.delta.pixel_delta(px(20.)).y;
                if dy > px(0.) {
                    this.follow = false;
                } else if this.scroll.offset().y <= -this.scroll.max_offset().y + px(40.) {
                    this.follow = true;
                }
                cx.notify();
            }))
            .children(bubbles)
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
            .flex_none()
            .p_3()
            .gap_3()
            .border_b_1()
            .border_color(Tone::Border.hsla(cx))
            .child(div().text_sm().child(text))
            .child(
                parts::primary(
                    "captain-trust-yes",
                    t!("信任这个文件夹", "Trust this folder"),
                )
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
        self.pane = None;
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
            let pane = cx.new(|cx| {
                TermPane::new("Captain".into(), connect, cx).with_roots(open_path::captain_roots)
            });
            (run, pane)
        });
    }

    /// A clicked link: the web in the browser, a file in the editor. The notice line says how a
    /// file went.
    fn open_link(url: &str, cx: &mut Context<Self>) {
        let opened = match paths::from_uri(url) {
            Some(target) => open_path::open(target, open_path::captain_roots(cx), cx),
            None => Task::ready(Some((
                tf!(
                    "只能打开网页和文件，这个不行：{url}",
                    "Only web pages and files open, not {url}"
                ),
                Tone::NeedsYou,
            ))),
        };
        cx.spawn(async move |this, cx| {
            let Some((text, tone)) = opened.await else {
                return;
            };
            let notice = Some((text, tone == Tone::NeedsYou));
            let shown = this.update(cx, |this, cx| {
                this.notice.clone_from(&notice);
                cx.notify();
            });
            if shown.is_err() {
                return;
            }
            cx.background_executor().timer(Duration::from_secs(5)).await;
            let _ = this.update(cx, |this, cx| {
                if this.notice == notice {
                    this.notice = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Runs a block's command in Captain's workspace; a new one replaces (and stops) the last.
    fn start_run(&mut self, cmd: String, cx: &mut Context<Self>) {
        let d = self.store.read(cx).data();
        let dir = d
            .runs
            .values()
            .find(|r| r.role == "captain" && r.ended_at.is_none() && !r.cwd.is_empty())
            .map(|r| r.cwd.clone())
            .or_else(|| std::env::var("HOME").ok())
            .unwrap_or_default();
        let real = self.store.read(cx).is_live();
        self.run = Some(Run::start(cmd, &dir, real, cx));
        cx.notify();
    }

    /// The pane of the command run from a ▶, with its close button.
    fn run_view(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let me = cx.weak_entity();
        let close = move |_: &mut Window, cx: &mut gpui_kit::App| {
            let _ = me.update(cx, |this, cx| {
                this.run = None;
                cx.notify();
            });
        };
        Some(self.run.as_ref()?.render(close, cx))
    }

    /// Takes the message back from Captain and puts its text in the input box, in front of what
    /// the person has typed since.
    fn recall(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.recalling.is_some() {
            return;
        }
        self.recalling = Some(text.clone());
        cx.notify();
        let task = self.store.read(cx).call(
            "captain.recall",
            &json!({"text": text}),
            &CallOptions::default(),
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let reply = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.recalling = None;
                this.notice = match reply {
                    Ok(_) => {
                        this.sent_at = None;
                        if this.pending.as_ref().is_some_and(|(p, _)| p.text == text) {
                            this.pending = None;
                        }
                        this.put_back(&text, window, cx);
                        None
                    }
                    Err(e) => Some((failed(t!("撤回", "Take back"), &e), true)),
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// Images wait at the input box, so it comes back if the terminal hid it.
    fn drop_files(&mut self, files: &ExternalPaths, window: &mut Window, cx: &mut Context<Self>) {
        self.tray.update(cx, |t, cx| t.add_files(files.paths(), cx));
        self.show(false, window, cx);
    }

    /// A message back in the box, its images too.
    fn put_back(&mut self, message: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.tray.update(cx, |t, cx| t.put_back(message, cx));
        self.input.update(cx, |s, cx| {
            let value = recall::back_in_box(&text, &s.value());
            let end = value.len();
            s.set_value(value, window, cx);
            // Setting it puts the cursor in front.
            s.set_selections(vec![(end..end, false)], cx);
        });
        // Not into a box the terminal has hidden meanwhile.
        self.focus(window, cx);
    }

    /// The input box's message, whole, into Captain's terminal as the person's own words.
    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().trim().to_owned();
        let Some(text) = self.tray.update(cx, |t, cx| t.take(&text, cx)) else {
            return;
        };
        if text.is_empty() {
            return;
        }
        // A live Captain gets the words in its terminal; with none, captain.send starts one.
        let d = self.store.read(cx).data();
        let (method, params) = trust::route(d, captain_run(d), &text);
        self.input.update(cx, |s, cx| s.set_value("", window, cx));
        self.sent_at = Some(Instant::now());
        let line = Line {
            who: Who::You,
            text: text.clone(),
            at: None,
            sent: Sent::Plain,
            turn: String::new(),
        };
        let md = markdown(&line.text, cx);
        self.pending = Some((line, md));
        self.follow = true;
        // Clears the thinking bubble of a Captain that never reports working.
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SENT_GRACE).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
        let task = self
            .store
            .read(cx)
            .call(method, &params, &CallOptions::default(), cx);
        cx.spawn_in(window, async move |this, cx| {
            let reply = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if reply.is_err() {
                    this.sent_at = None;
                    this.pending = None;
                    // Not lost: an image is more work to find again than to resend.
                    this.put_back(&text, window, cx);
                }
                this.notice = reply
                    .err()
                    .map(|e| (failed(t!("发给 Captain", "Send to Captain"), &e), true));
                cx.notify();
            });
        })
        .detach();
    }
}

/// The Markdown of a message's words; the images it ends with are `bubbles`' own. Re-renders the
/// panel as it finishes laying out, so following the newest message reaches the real end.
fn markdown(text: &str, cx: &mut Context<CaptainPanel>) -> Entity<TextViewState> {
    let text = &attach::pictures(text).0;
    let md = cx.new(|cx| TextViewState::markdown(&rich::sanitize(text), cx));
    cx.observe(&md, |_, _, cx| cx.notify()).detach();
    if rich::has_image(text) {
        // gpui-kit keeps a block's first measured height; an image that loads later stayed cut
        // in half with everything after it hidden (Mac mini 12/21). Measure again as it loads.
        let weak = md.downgrade();
        cx.spawn(async move |_, cx| {
            for ms in [100, 400, 1200, 3000] {
                cx.background_executor()
                    .timer(Duration::from_millis(ms))
                    .await;
                let Some(md) = weak.upgrade() else { return };
                md.update(cx, TextViewState::invalidate_inline_layout);
            }
        })
        .detach();
    }
    md
}

/// `Captain ◐ 在忙`; held at Claude's trust check it says what it waits for instead.
fn heading(state: State, held: bool) -> String {
    let state = match state {
        _ if held => t!("⚠ 等你信任工作区", "⚠ Needs workspace trust"),
        State::Busy => t!("◐ 在忙", "◐ Busy"),
        State::Idle => t!("○ 空闲", "○ Idle"),
        State::Off => t!("· 未启动", "· Not started"),
    };
    format!("Captain {state}")
}

impl CaptainPanel {
    /// The images waiting to go, above the box and the button that adds more.
    fn input_view(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        div()
                    .id("captain-input")
                    .test_support()
                    .aria_label(t!("跟 Captain 说", "Talk to Captain"))
                    .p_2()
                    .child(self.tray.clone())
                    .child(
                        h_flex()
                            .gap_2()
                            .items_end()
                            .child(div().flex_1().min_w_0().child(
                                Textarea::new(&self.input).on_paste({
                                    let tray = self.tray.clone();
                                    move |item, _, cx| tray.update(cx, |t, cx| t.paste(item, cx))
                                }),
                            ))
                            .child(
                                parts::secondary("captain-image", t!("图片", "Image"), cx)
                                    .tooltip(t!(
                                        "加图片：也可以直接 ⌘V 粘贴截图，或把图片拖进来",
                                        "Add images. You can also paste a screenshot with ⌘V or drop images here"
                                    ))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.tray.update(cx, |_, cx| Tray::pick(cx));
                                    })),
                            ),
                    )
    }
}

impl Render for CaptainPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_clock(cx);
        if self.follow && !self.terminal {
            // Each frame, with this frame's layout: Markdown grows after it first lays out.
            self.scroll.scroll_to_bottom();
        }
        let d = self.store.read(cx).data();
        let t = title(d.captain.as_ref(), chat::reports_working(d));
        let held = trust::trust_ask(self.store.read(cx).data()).cloned();
        let heading = heading(t.state, held.is_some());
        let empty = empty_text(self.store.read(cx).data());
        // The card goes above the conversation, so what the person already sent stays in sight.
        let card = held.map(|ask| Self::trust_view(&ask, cx));
        let body = if card.is_some() {
            self.chat_view(empty.clone(), cx)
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
        let notice = self.notice.clone().map(|(text, failed)| {
            let tone = if failed { Tone::Caution } else { Tone::Muted };
            div()
                .id("captain-notice")
                .test_support()
                .aria_label(SharedString::from(text.clone()))
                .text_sm()
                .text_color(tone.hsla(cx))
                .child(text)
        });
        v_flex()
            .id("captain-panel")
            .size_full()
            .bg(Tone::Surface.hsla(cx))
            .drag_over::<ExternalPaths>(|s, _, _, cx| s.bg(Tone::Series(0).hsla(cx).opacity(0.12)))
            .on_drop(cx.listener(Self::drop_files))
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
                    .child(div().min_w_0().truncate().child(heading))
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .text_sm()
                            .text_color(Tone::Muted.hsla(cx))
                            .child(t.detail),
                    )
                    .child(parts::with_keys(
                        "captain-mode-keys",
                        parts::secondary("captain-mode", mode::label(self.terminal), cx).on_click(
                            cx.listener(|this, _, window, cx| {
                                this.show(!this.terminal, window, cx);
                            }),
                        ),
                        mode::tip(self.terminal),
                        parts::key(shell::KEYS[4]),
                    )),
            )
            .children(card)
            .child(body)
            .children(self.run_view(cx))
            .children(notice)
            // The terminal takes typing itself, so it gets the box's room too (Luke 12/22); an
            // unsent draft waits in `input` and `tray`.
            .when(self.shown_pane(cx).is_none(), |v| {
                v.child(self.input_view(cx))
            })
    }
}
