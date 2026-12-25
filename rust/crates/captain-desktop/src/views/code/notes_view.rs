//! How the comments in the diff look: where each one goes, its card, and the bar over the diff.

use gpui_kit::component::diff::{DiffAnnotation, DiffLinePosition};
use gpui_kit::component::input::Textarea;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, FontWeight, KeyDownEvent, MouseButton, Pixels, SharedString,
    TestSupportExt as _, Window, canvas, div, px,
};
use serde_json::json;

use super::half;
use super::notes::{Notes, Writing, diff_side};
use super::place::place;
use super::review::{Drafts, Spot, Thread};
use crate::app::nav;
use crate::ui::tone::Tone;
use crate::ui::{kept, parts};
use crate::views::Call;
use crate::{t, tf};

/// Element ids of the diff's annotations: `new`, `draft:<n>`, `thread:<id>`.
const NEW: &str = "new";
const DRAFT: &str = "draft:";
const THREAD: &str = "thread:";
/// From the box to the card's outer edge, and a little air.
const CARD_EDGE: Pixels = px(20.);

impl Notes {
    /// Where each comment of the shown file goes. Those whose lines are gone go under the file's
    /// header.
    #[must_use]
    pub fn marks(&self, path: &str, diff: &str, cx: &App) -> Vec<DiffAnnotation> {
        let name: SharedString = path.to_owned().into();
        let mark = |id: String, at: &Spot, line: Option<u32>| {
            let id = SharedString::from(id);
            match line {
                Some(n) => DiffAnnotation::line(
                    id,
                    DiffLinePosition::new(name.clone(), diff_side(at.side), n as usize),
                ),
                None => DiffAnnotation::file(id, name.clone()),
            }
        };
        let mut out = Vec::new();
        for t in &self.threads {
            if let Some(at) = t.code.as_ref().filter(|at| at.path == path) {
                let line = place(diff, at, &t.quote, &t.near);
                out.push(mark(format!("{THREAD}{}", t.id), at, line));
            }
        }
        for d in self.drafts(cx).iter().filter(|d| d.at.path == path) {
            let line = place(diff, &d.at, &d.quote, &d.near);
            out.push(mark(format!("{DRAFT}{}", d.id), &d.at, line));
        }
        if let Some(Writing::New(at, quote, near)) = &self.writing
            && at.path == path
        {
            out.push(mark(NEW.into(), at, place(diff, at, quote, near)));
        }
        out
    }

    /// The comments of a file the diff no longer has.
    pub fn cards_of(&mut self, path: &str, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let ids: Vec<String> = self
            .marks(path, "", cx)
            .iter()
            .map(|m| m.id().to_string())
            .collect();
        ids.iter().map(|id| self.card(id, false, cx)).collect()
    }

    /// One annotation. `placed`: it sits under its own lines, so they need no quote.
    pub fn card(&mut self, id: &str, placed: bool, cx: &mut Context<Self>) -> AnyElement {
        let body = if id == NEW {
            Some(self.editor(cx).into_any_element())
        } else if let Some(n) = id.strip_prefix(DRAFT).and_then(|n| n.parse::<u64>().ok()) {
            self.draft(n, placed, cx)
        } else {
            let id = id.strip_prefix(THREAD).unwrap_or(id);
            let t = self.threads.iter().find(|t| t.id == id).cloned();
            t.map(|t| self.thread(&t, placed, cx))
        };
        let Some(body) = body else {
            return div().into_any_element();
        };
        let seen = (!placed).then(|| (self.header_cards.clone(), id.to_owned()));
        div()
            .relative()
            .w_full()
            .children(seen.map(|(seen, id)| {
                canvas(
                    move |bounds, window, _| {
                        // Under the file's own bar, which stays on top of the list.
                        let top = window.content_mask().bounds.top() + CARD_EDGE;
                        if bounds.bottom() > top {
                            seen.borrow_mut().insert(id);
                        }
                    },
                    |_, (), _, _| (),
                )
                .absolute()
                .size_full()
            }))
            .font_family(cx.theme().font_family.clone())
            // A press in a card is not one on the diff, which would start selecting lines.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                v_flex()
                    .id(SharedString::from(format!("code-note-{id}")))
                    .test_support()
                    .max_w(px(680.))
                    .p_3()
                    .gap_2()
                    .rounded_lg()
                    .border_1()
                    .border_color(Tone::Border.hsla(cx))
                    .bg(Tone::Background.hsla(cx))
                    .child(body),
            )
            .into_any_element()
    }

    /// The box and its buttons, for whatever is being written.
    fn editor(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let reply = matches!(self.writing, Some(Writing::Reply(_)));
        let label = if reply {
            t!("回复", "Reply")
        } else {
            self.send_label(false, cx)
        };
        let reveal = self.reveal.clone();
        v_flex()
            .relative()
            .w_full()
            .gap_2()
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.put_away(cx);
                }
            }))
            .children(self.input.as_ref().map(|(i, _)| Textarea::new(i).w_full()))
            .child(
                h_flex()
                    // With large text the last button stuck out of a narrow window.
                    .flex_wrap()
                    .gap_2()
                    .child(
                        parts::primary("code-note-send", label)
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                    )
                    .when(!reply, |d| {
                        d.child(
                            parts::secondary(
                                "code-note-keep",
                                t!("先存着，等会一起发", "Keep for later"),
                                cx,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.put_away(cx);
                            })),
                        )
                    })
                    .child(
                        parts::secondary("code-note-cancel", t!("取消", "Cancel"), cx)
                            .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
                    ),
            )
            // Opened at the window's lower edge, its buttons would be out of sight. Last, as the text
            // asks for its own line and the list hears the last one.
            .child(
                canvas(
                    move |bounds, window, _| {
                        if reveal.replace(false) {
                            window.request_autoscroll(bounds.dilate(CARD_EDGE));
                        }
                    },
                    |_, (), _, _| (),
                )
                .absolute()
                .size_full(),
            )
    }

    fn draft(&self, id: u64, placed: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let d = self.drafts(cx).iter().find(|d| d.id == id)?.clone();
        if self.writing == Some(Writing::Draft(id)) {
            return Some(self.editor(cx).into_any_element());
        }
        let sending = self.sending.contains(&id);
        let state = if sending {
            t!("正在发送…", "Sending…")
        } else {
            t!("还没发出", "Not sent yet")
        };
        let text = d.body.clone();
        let buttons = h_flex()
            .gap_2()
            .child(
                parts::secondary(("code-draft-edit", id), t!("改", "Edit"), cx).on_click(
                    cx.listener(move |this, _, window, cx| {
                        this.open(Writing::Draft(id), &text, window, cx);
                    }),
                ),
            )
            .child(
                parts::secondary(("code-draft-delete", id), t!("删掉", "Delete"), cx).on_click(
                    parts::once(cx.listener(move |this, _, _, cx| {
                        let task = this.task.clone();
                        cx.default_global::<Drafts>().remove(&task, &[id]);
                        this.changed(cx);
                    })),
                ),
            );
        Some(
            v_flex()
                .gap_2()
                .children((!placed).then(|| moved(&d.at, &d.quote, cx)))
                .child(
                    div()
                        .text_xs()
                        .text_color(Tone::Muted.hsla(cx))
                        .child(state),
                )
                .child(div().text_sm().child(d.body))
                .children((!sending).then_some(buttons))
                .into_any_element(),
        )
    }

    fn thread(&self, t: &Thread, placed: bool, cx: &mut Context<Self>) -> AnyElement {
        let muted = Tone::Muted.hsla(cx);
        let id = t.id.clone();
        // The agent may resolve it while the person writes back: the box stays.
        let replying = self.writing == Some(Writing::Reply(t.id.clone()));
        if t.resolved() && !replying && !self.unfolded.contains(&id) {
            let last = t.comments.last();
            let line = last.map_or("", |c| c.body.lines().next().unwrap_or_default());
            let who = last.map(|c| author(&c.author, cx)).unwrap_or_default();
            return h_flex()
                .id(SharedString::from(format!("code-thread-fold-{id}")))
                .test_support()
                .w_full()
                .gap_2()
                .cursor_pointer()
                .text_sm()
                .text_color(muted)
                .child(div().flex_none().child(t!("✓ 已解决", "✓ Resolved")))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(tf!("{who}：{line}", "{who}: {line}")),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.unfolded.insert(id.clone());
                    this.changed(cx);
                }))
                .into_any_element();
        }
        let talk = t.comments.iter().enumerate().map(|(i, c)| {
            let who = author(&c.author, cx);
            v_flex()
                .id(SharedString::from(format!("code-comment-{}-{i}", t.id)))
                .test_support()
                .aria_label(SharedString::from(tf!("{who}：{}", "{who}: {}", c.body)))
                .when(i > 0, |d| {
                    d.pl_3().border_l_2().border_color(Tone::Border.hsla(cx))
                })
                .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).child(who))
                .child(div().text_sm().child(c.body.clone()))
        });
        v_flex()
            .gap_2()
            .children((!placed).then(|| moved_thread(t, cx)))
            .when(t.resolved(), |d| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(t!("已解决", "Resolved")),
                )
            })
            .children(talk)
            .child(if replying {
                self.editor(cx).into_any_element()
            } else {
                self.thread_buttons(t, cx).into_any_element()
            })
            .into_any_element()
    }

    fn thread_buttons(&self, t: &Thread, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (id, resolved) = (t.id.clone(), t.resolved());
        let (method, label) = if resolved {
            ("comment.reopen", t!("重新打开", "Reopen"))
        } else {
            ("comment.resolve", t!("解决", "Resolve"))
        };
        let reply = id.clone();
        h_flex()
            .gap_2()
            .child(
                parts::secondary(
                    SharedString::from(format!("code-reply-{id}")),
                    t!("回复", "Reply"),
                    cx,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    let begun = kept::get::<String>(&half::reply(&reply), cx).unwrap_or_default();
                    this.open(Writing::Reply(reply.clone()), &begun, window, cx);
                })),
            )
            .child(
                parts::secondary(SharedString::from(format!("code-resolve-{id}")), label, cx)
                    .disabled(self.busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let folded = id.clone();
                        let call = Call::new(method, json!({"threadId": id}));
                        this.act(&call, label, cx, move |this, _| {
                            this.unfolded.remove(&folded);
                        });
                    })),
            )
    }
}

fn author(author: &str, cx: &App) -> String {
    match author.strip_prefix("run:") {
        Some(run) => {
            let store = nav::store(cx);
            let role = store.read(cx).data().runs.get(run).map(|r| r.role.clone());
            match role.as_deref() {
                Some("leader") => t!("负责人", "Leader").into(),
                Some("worker") => t!("执行者", "Worker").into(),
                _ => "agent".into(),
            }
        }
        None if author == "user" => t!("你", "You").into(),
        None if author == "captain" => "Quoll".into(),
        None => author.to_owned(),
    }
}

fn moved_thread(t: &Thread, cx: &App) -> AnyElement {
    let at = t.code.clone().unwrap_or_default();
    moved(&at, &t.quote, cx)
}

/// Over a comment whose lines are not in the diff any more: which lines it was about.
fn moved(at: &Spot, quote: &str, cx: &App) -> AnyElement {
    let n = at.line;
    v_flex()
        .gap_1()
        .child(div().text_xs().text_color(Tone::Muted.hsla(cx)).child(tf!(
            "这段代码后来改了，原来在第 {n} 行：",
            "This code has changed since; it was at line {n}:"
        )))
        .child(
            div()
                .px_2()
                .py_1()
                .rounded_md()
                .bg(Tone::Surface.hsla(cx))
                .font_family(crate::ui::mono(cx))
                .text_xs()
                .line_clamp(6)
                .child(quote.to_owned()),
        )
        .into_any_element()
}

/// The bar over the diff: comments not sent yet, and what became of the last send.
impl Render for Notes {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let n = self.drafts(cx).len();
        let label = self.send_label(true, cx);
        h_flex()
            .id("code-notes-bar")
            .test_support()
            .min_w_0()
            .flex_1()
            .gap_2()
            .text_sm()
            .children((n > 0).then(|| {
                h_flex()
                    .flex_none()
                    .gap_2()
                    .child(tf!("{n} 条评论没发", "{n} unsent"))
                    .child(
                        parts::primary("code-notes-send-all", label)
                            .disabled(!self.sending.is_empty())
                            .on_click(cx.listener(|this, _, _, cx| this.send_all(cx))),
                    )
            }))
            .children(self.notice.clone().map(|(text, error)| {
                let tone = if error { Tone::Failed } else { Tone::Muted };
                div()
                    .id("code-notes-notice")
                    .test_support()
                    .aria_label(text.clone())
                    .min_w_0()
                    .text_color(tone.hsla(cx))
                    .child(text)
            }))
            .when(n == 0 && self.notice.is_none(), |d| {
                d.text_color(Tone::Muted.hsla(cx))
                    .child(div().min_w_0().child(t!(
                        "点行旁边的 + 写评论，拖行号能选几行",
                        "Click + beside a line to comment; drag over line numbers for several"
                    )))
            })
    }
}
