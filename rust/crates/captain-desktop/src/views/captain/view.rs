//! The Captain panel: the conversation with Captain (#601) or, one click away, its real terminal
//! (its pty takes typing directly, no take-over); an input box under it for whole messages
//! (Chinese always works there) and a title with its state, model, context and spend. Home shows
//! it, with the Needs-you cards to its right.

use captain_client::{CallOptions, ClientOptions, Env};
use gpui_kit::component::input::{InputEvent, TextareaState};
use gpui_kit::component::text::TextViewState;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Entity, EventEmitter, ExternalPaths, FocusHandle, Focusable as _, SharedString,
    Subscription, TestSupportExt as _, Window, div,
};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::bubbles::{self, OnLink, Shown, Thinking};
use super::chat::{self, Line};
use super::input_box;
use super::links::{self, Links};
use super::list::{List, Row};
use super::made::Made;
use super::marks::Desk;
use super::mode::{self, Switch};
use super::pages::Pages;
use super::picker::Picker;
use super::quote::QuoteBar;
use super::recall::{self, OnRecall};
use super::run_block::{Command, OnRun, Run};
use super::title::{State, empty_text, title};
use super::tray::Tray;
use super::trust;
use crate::app::{nav, shell};
use crate::store::Store;
use crate::store::model::Data;
use crate::t;
use crate::term::pane::{Connect, TermPane};
use crate::term::source::Source;
use crate::ui::draft::{self, Draft, Writing};
use crate::ui::tone::Tone;
use crate::ui::{open_path, parts};
use crate::views::failed;
use crate::views::problem::was_offline;

mod history;
mod marks;
mod notice;
mod send;

#[allow(missing_debug_implementations)] // holds entities
pub struct CaptainPanel {
    store: Entity<Store>,
    /// Captain's live run and its terminal, rebuilt when Captain restarts as a new run.
    pane: Option<(String, Entity<TermPane>)>,
    input: Entity<TextareaState>,
    /// The images that go with the message being written.
    tray: Entity<Tray>,
    /// The message quoted above it.
    quote: Entity<QuoteBar>,
    /// What is written and not sent, kept across a restart.
    draft: Draft,
    /// The list `@` opens above the box.
    picker: Entity<Picker>,
    /// The real terminal instead of the conversation.
    terminal: bool,
    /// The conversation, each line with its Markdown laid out.
    chat: Vec<(Line, Entity<TextViewState>)>,
    /// The store's count of Captain events the conversation was last read at.
    pub(super) chat_at: Option<u64>,
    /// The news count a `captain.history` read on its way was asked at; news meanwhile is read
    /// again after it (#844).
    chat_reading: Option<u64>,
    /// What `chat` was made of.
    pages: Pages,
    /// The cursor an older page on its way was asked at.
    older_reading: Option<String>,
    list: List,
    /// What the list shows of `chat` and `pending`, until something changes it: a redraw for a
    /// key typed does not go through the whole conversation.
    rows: Option<Rc<[Row]>>,
    /// The person's messages from Enter until `captain.history` has them, shown at once. There are
    /// several while a dialog in the terminal holds Captain up.
    pending: Vec<(Line, Entity<TextViewState>)>,
    notice: Option<(String, bool)>,
    /// When the person last sent a message that Captain has not yet reported working on.
    sent_at: Option<Instant>,
    /// The start of the box: messages that could not be sent, in the order they were.
    not_sent: String,
    /// When a new task's words last came from its page.
    said_at: Option<Instant>,
    /// Since when Captain has been working for the person, as far as this panel saw it.
    busy_since: Option<Instant>,
    /// The command the person last ran from a ▶ in the conversation.
    run: Option<Run>,
    on_run: OnRun,
    on_recall: OnRecall,
    /// The message being taken back, until the daemon answers.
    recalling: Option<String>,
    /// The person's messages Captain is on: 👀.
    desk: Desk,
    /// The tasks those led to: ✅.
    made: Made,
    on_link: OnLink,
    links: Links,
    /// The store's `connects` when the terminal was last looked at.
    connects: u64,
    _subs: Vec<Subscription>,
}

/// How long a sent message shows Captain thinking before Captain reports working: a Captain that never reports
/// (no OSC 7501) must not think forever, and a new one takes a few seconds to start.
const SENT_GRACE: Duration = Duration::from_secs(15);

/// How long ⌘↵ sends nothing after a new task was handed over with it.
const SETTLE: Duration = Duration::from_millis(1000);

/// Captain's live run, if it has one.
#[must_use]
pub fn captain_run(d: &Data) -> Option<String> {
    d.runs
        .values()
        .find(|r| r.role == "captain" && r.ended_at.is_none())
        .map(|r| r.id.clone())
}

/// Attaches to Captain's own terminal.
fn attach(run: &str) -> Connect {
    let id = run.to_owned();
    let opts = ClientOptions::from_env(&Env::from_process()).map_err(|e| e.body.message);
    Box::new(move |cols, rows| opts.and_then(|o| Source::attach_direct(&o, &id, cols, rows)))
}

/// A clicked link was dealt with. The click gave the keyboard to the words around it.
#[derive(Debug, Clone, Copy)]
pub struct LinkFollowed;

impl EventEmitter<LinkFollowed> for CaptainPanel {}

impl CaptainPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = nav::store(cx);
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 6)
                .submit_on_enter(true)
                .placeholder(t!(
                    "发给 Quoll，⇧回车换行",
                    "Message Quoll, ⇧Enter: new line"
                ))
        });
        let mut subs = vec![
            cx.observe_in(&store, window, |this, store, window, cx| {
                if store.read(cx).data().connected {
                    this.notice.take_if(|(text, _)| was_offline(text));
                }
                let rests = chat::rests(store.read(cx).data());
                this.desk
                    .observe(rests, Instant::now(), bubbles::now_secs());
                if chat::reports_working(store.read(cx).data()) {
                    this.sent_at = None;
                }
                this.sync_terminal(window, cx);
                this.sync_chat(cx);
                this.sync_links(cx);
                this.sync_made(cx);
                this.rows = None;
                cx.notify();
            }),
            cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, window, cx| {
                if let InputEvent::PressEnter {
                    shift: false,
                    secondary,
                } = ev
                    && !(*secondary && this.just_said())
                {
                    this.send(window, cx);
                }
            }),
            cx.observe_global_in::<mode::Wanted>(window, Self::take_switch),
        ];
        let me = cx.weak_entity();
        let on_run: OnRun = Arc::new(move |cmd, window, cx| {
            let _ = me.update(cx, |this, cx| this.start_run(cmd, window, cx));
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
        let picker = cx.new(|cx| Picker::new(store.clone(), input.clone(), cx));
        let quote = cx.new(|_| QuoteBar::default());
        subs.extend([
            cx.observe(&input, |this, _, cx| this.keep_draft(cx)),
            cx.observe(&tray, |this, _, cx| this.keep_draft(cx)),
            cx.observe(&quote, |this, _, cx| this.keep_draft(cx)),
        ]);
        let mut this = Self {
            store,
            pane: None,
            input,
            tray,
            quote,
            draft: Draft::new(Writing::Chat),
            picker,
            terminal: false,
            chat: Vec::new(),
            chat_at: None,
            chat_reading: None,
            pages: Pages::default(),
            older_reading: None,
            connects: 0,
            list: List::new(cx),
            rows: None,
            pending: Vec::new(),
            notice: None,
            sent_at: None,
            not_sent: String::new(),
            said_at: None,
            busy_since: None,
            run: None,
            on_run,
            on_recall,
            recalling: None,
            desk: Desk::default(),
            made: Made::default(),
            on_link,
            links: Links::default(),
            _subs: subs,
        };
        this.fill(&draft::load(Writing::Chat, cx).text, window, cx);
        this.sync_pane(cx);
        this.sync_chat(cx);
        // ⌘J or a new task on another page built this one.
        this.take_switch(window, cx);
        this
    }

    /// ⌘↵ pressed twice on the new-task page: the second one is not for the draft that waits here.
    fn just_said(&self) -> bool {
        self.said_at.is_some_and(|at| at.elapsed() < SETTLE)
    }

    fn take_switch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match mode::take(cx) {
            Some(Switch::Toggle) => self.show(!self.terminal, window, cx),
            Some(Switch::Terminal) => self.show(true, window, cx),
            Some(Switch::Say(text)) => {
                self.said_at = Some(Instant::now());
                self.show(false, window, cx);
                self.send_text(&text, window, cx);
                self.list.to_end(cx);
            }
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
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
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

    fn thinking(&self, cx: &Context<Self>) -> bool {
        let just_sent = self.sent_at.is_some_and(|at| at.elapsed() < SENT_GRACE);
        chat::thinking(self.store.read(cx).data(), just_sent)
    }

    /// Whether the person waits for an answer. Captain also works on agents' reports and on the
    /// daemon's errands, and a thinking Quoll nobody asked anything puzzled Luke (12/25).
    fn answering(&self, cx: &Context<Self>) -> bool {
        // A message on its way is not in the history the desk reads.
        self.thinking(cx)
            && (self.sent_at.is_some() || !self.pending.is_empty() || self.desk.for_person())
    }

    /// Starts and stops the clock in Captain's empty bubble; it ticks only while that shows.
    fn sync_clock(&mut self, cx: &mut Context<Self>) {
        if !self.answering(cx) {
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

    fn chat_view(&mut self, empty: String, cx: &mut Context<Self>) -> AnyElement {
        let thinking = self.busy_since.map(|at| Thinking {
            text: chat::thinking_time(at.elapsed()),
            hint: chat::thinking_hint(at.elapsed()),
        });
        let rows = self.rows(cx);
        self.list.sync(&rows, thinking.is_some(), cx);
        if rows.is_empty() {
            let text = if self.pane.is_some() {
                t!("还没有对话。在下面说一句话；Quoll 的全部输出在「Quoll 终端」里。", "No conversation yet. Say something below; all of Quoll's output is under “Quoll's terminal”.").to_owned()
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
        let lines: Vec<&Line> = rows.iter().map(|r| &r.line).collect();
        let at = chat::recallable(&lines, self.thinking(cx));
        let back = recall::Recall {
            at: at.map(|i| (i, lines[i].text.clone())),
            messages: lines.len(),
            busy: self.recalling.is_some(),
            on: Arc::clone(&self.on_recall),
        };
        self.list.render(Shown {
            marks: self.on_marks(cx),
            rows,
            thinking,
            back,
            on_run: Arc::clone(&self.on_run),
            still: self.list.still(),
            on_link: Arc::clone(&self.on_link),
            on_oldest: self.on_oldest(cx),
        })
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
                .on_click(parts::once(cx.listener(move |this, _, _, cx| {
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
                }))),
            )
            .into_any_element()
    }

    fn sync_pane(&mut self, cx: &mut Context<Self>) {
        let run = captain_run(self.store.read(cx).data());
        let connects = self.store.read(cx).data().connects;
        let again = std::mem::replace(&mut self.connects, connects) != connects;
        if self.pane.as_ref().map(|(r, _)| r) == run.as_ref() {
            // Opened while the daemon was down: its terminal could not be attached then.
            if let Some((run, pane)) = self.pane.as_ref().filter(|_| again)
                && pane.read(cx).missed()
            {
                let connect = attach(run);
                pane.update(cx, |p, cx| p.connect_again(connect, cx));
            }
            return;
        }
        self.pane = None;
        // No daemon behind a fake store (tests): no terminal to attach.
        if !self.store.read(cx).is_live() {
            return;
        }
        self.pane = run.map(|run| {
            let connect = attach(&run);
            let pane = cx.new(|cx| {
                TermPane::new("Quoll".into(), connect, cx).with_roots(open_path::captain_roots)
            });
            (run, pane)
        });
    }

    /// Opens a clicked link; the notice line says how it went when nothing shows it.
    fn open_link(url: &str, cx: &mut Context<Self>) {
        let opened = links::open(url, cx);
        cx.spawn(async move |this, cx| {
            let said = opened.await;
            let _ = this.update(cx, |_, cx| cx.emit(LinkFollowed));
            let Some((text, tone)) = said else {
                return;
            };
            let notice = Some((text, tone == Tone::Failed));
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
    fn start_run(&mut self, cmd: Command, window: &mut Window, cx: &mut Context<Self>) {
        let d = self.store.read(cx).data();
        let dir = d
            .runs
            .values()
            .find(|r| r.role == "captain" && r.ended_at.is_none() && !r.cwd.is_empty())
            .map(|r| r.cwd.clone())
            .or_else(|| std::env::var("HOME").ok())
            .unwrap_or_default();
        let real = self.store.read(cx).is_live();
        self.run = Some(Run::start(cmd, &dir, real, Self::focus, window, cx));
        cx.notify();
    }

    /// The pane of the command run from a ▶: a fake store runs nothing, so its owner feeds it.
    #[must_use]
    pub fn run_pane(&self) -> Option<Entity<TermPane>> {
        self.run.as_ref().map(|r| r.pane.clone())
    }

    /// The pane of the command run from a ▶, with its close button.
    fn run_view(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let me = cx.weak_entity();
        let close = move |window: &mut Window, cx: &mut gpui_kit::App| {
            let _ = me.update(cx, |this, cx| {
                this.run = None;
                this.focus(window, cx);
                cx.notify();
            });
        };
        Some(self.run.as_ref()?.render(close, cx))
    }
}

/// `Quoll ◐ 在忙`, only `Quoll` while it has nothing to do; held at Claude's trust check it
/// says what it waits for instead.
fn heading(state: State, held: bool) -> String {
    let state = match state {
        _ if held => t!("⚠ 等你信任工作区", "⚠ Needs workspace trust"),
        State::Busy => t!("◐ 在忙", "◐ Busy"),
        State::Idle => return "Quoll".to_owned(),
        State::Off => t!("· 未启动", "· Not started"),
    };
    format!("Quoll {state}")
}

impl Render for CaptainPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_clock(cx);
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
        v_flex()
            .id("captain-panel")
            .test_support()
            .size_full()
            // As on the task pages: on the sidebar's own grey the two ran into each other (Luke 12/25).
            .bg(Tone::Background.hsla(cx))
            .drag_over::<ExternalPaths>(|s, _, _, cx| s.bg(Tone::Series(0).hsla(cx).opacity(0.12)))
            .on_drag_move(crate::ui::file_drop::wake_mouse)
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
            .children(self.notice_line(cx))
            // The terminal takes typing itself, so it gets the box's room too (Luke 12/22); an
            // unsent draft waits in `input`, `tray` and `quote`.
            .when(self.shown_pane(cx).is_none(), |v| {
                v.child(input_box::render(
                    &self.input,
                    &self.tray,
                    &self.quote,
                    &self.picker,
                    &self.store,
                    cx,
                ))
            })
    }
}
