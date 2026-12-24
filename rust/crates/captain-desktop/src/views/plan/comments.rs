//! The comment column of the plan tab: every thread in document order (click to open it at its
//! words, right-click to reply or resolve), the box for a node comment, a split or a send-back
//! note, and the last notice. Comments on words and replies are written in the popover
//! (`popover.rs`).

use std::rc::Rc;

use captain_client::CallOptions;
use gpui_kit::component::input::TextareaState;
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Entity, KeyDownEvent, SharedString, TestSupportExt as _, Window, div, px,
};

use super::actions::{Action, comment, comment_node, reply, send_back, toggle_resolved};
use super::anchor::quote_at;
use super::model::Card;
use super::page::PlanPage;
use super::popover::Pop;
use crate::ui::menu::{Menu, MenuExt as _};
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::ui::typing::one_line_tall;
use crate::{t, tf};

/// What to say when there is nothing to comment on.
fn no_selection() -> &'static str {
    t!(
        "先在计划正文里选中要评论的文字（标题和任务信息行不能评论）",
        "First select the text to comment on in the plan (headings and task fact lines can't be commented)"
    )
}

/// What the box under the comment column is typing: a new comment, a reply, or a send-back note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Draft {
    Comment,
    Reply(String),
    SendBack(String),
    /// A comment on a whole task (the table's 💬).
    Node(String),
}

/// An answer as one stretch of plain words. A line limit counts for each paragraph alone: one of
/// eight lines showed whole, cut mid-sentence twice (Mac mini 12/23).
fn in_one(body: &str) -> String {
    let plain = body.replace("**", "").replace('`', "");
    plain.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The comment column's width.
pub(super) const COLUMN_W: f32 = 340.;

impl PlanPage {
    /// A box's text went in: a comment on the selection, a reply, a node comment or a
    /// send-back note.
    pub(super) fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sending.is_some() {
            return;
        }
        let in_pop = !matches!(self.drafting, Draft::SendBack(_));
        let input = if in_pop {
            self.pop_input.clone()
        } else {
            self.draft.clone()
        };
        let text = input.read(cx).value().to_string();
        let action = match self.drafting.clone() {
            Draft::Comment => {
                let sel = match &self.pop {
                    Some(Pop::New(r)) => Some(r.clone()),
                    _ => self.pending.clone(),
                };
                let quote = sel.and_then(|s| {
                    self.data
                        .doc
                        .as_ref()
                        .and_then(|d| quote_at(&self.data, d, s))
                });
                match quote {
                    None => Err(no_selection()),
                    Some(q) => comment(&q, &text).ok_or(t!("评论是空的", "The comment is empty")),
                }
            }
            Draft::Reply(id) => self
                .data
                .threads
                .iter()
                .find(|t| t.id == id)
                .and_then(|t| reply(t, &text))
                .ok_or(t!("回复是空的", "The reply is empty")),
            Draft::SendBack(ask) if !self.data.reviews.iter().any(|a| a.id == ask) => Err(t!(
                "没发出：这份计划已经不在等你审阅",
                "Not sent: this plan no longer waits for your review"
            )),
            Draft::SendBack(ask) => self
                .data
                .reviews
                .iter()
                .find(|a| a.id == ask)
                .filter(|_| !text.trim().is_empty())
                .and_then(|a| send_back(a, &self.with_picks(&text)))
                .ok_or(t!(
                    "要求修改要写一句为什么",
                    "Requesting changes needs a sentence on why"
                )),
            Draft::Node(task) => {
                comment_node(&task, &text).ok_or(t!("评论是空的", "The comment is empty"))
            }
        };
        match action {
            Err(why) => self.notice = Some((why.to_owned(), true)),
            Ok(a) => self.send_text(a, &input, text, window, cx),
        }
        cx.notify();
    }

    /// Sends what a box holds. The box keeps it until the daemon took it: with the daemon gone the
    /// words were lost (exploratory test 12/22).
    fn send_text(
        &mut self,
        a: Action,
        input: &Entity<TextareaState>,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sending = Some(self.drafting.clone());
        let commented = self.data.own_comments() + 1;
        let opts = CallOptions {
            confirmed: a.call.confirmed,
            ..CallOptions::default()
        };
        let reply = self
            .store
            .read(cx)
            .call(a.call.method, &a.call.params, &opts, cx);
        let input = input.clone();
        cx.spawn_in(window, async move |this, cx| {
            let r = reply.await;
            let _ = this.update_in(cx, |p, window, cx| {
                if let (Some(draft), true) = (p.sending.take(), r.is_ok()) {
                    if !matches!(draft, Draft::SendBack(_)) {
                        p.commented = commented;
                    }
                    p.sent(&draft, &input, &text, window, cx);
                }
                p.ran(&a, &r, cx);
            });
        })
        .detach();
    }

    /// `text` went out of `input`: empties it, and closes the box if it is still the one open.
    fn sent(
        &mut self,
        draft: &Draft,
        input: &Entity<TextareaState>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Draft::SendBack(ask) = draft {
            // Answered: a ⌘↵ before the page reads that must not approve the plan just sent back.
            self.data.reviews.retain(|r| r.id != *ask);
        }
        // Words typed since are the next message.
        if input.read(cx).value().as_ref() != text {
            return;
        }
        input.update(cx, |s, cx| s.set_value("", window, cx));
        // After a reply the thread stays open: Captain's answer lands under it.
        if self.drafting == *draft && !matches!(draft, Draft::Reply(_)) {
            self.close_pop(window, cx);
            self.pending = None;
            self.drafting = Draft::Comment;
            gpui_kit::base::TextSelection::clear(window, cx);
            // The box that had focus is gone: ⌘↵ must still reach the page (#591).
            window.focus(&self.focus, cx);
        }
    }

    pub(super) fn start(&mut self, d: Draft, window: &mut Window, cx: &mut Context<Self>) {
        match d {
            Draft::Comment => self.comment_selection(window, cx),
            Draft::Reply(id) => self.open_thread(id, None, window, cx),
            Draft::Node(id) => self.open_task(&id, window, cx),
            d @ Draft::SendBack(_) => {
                if !self.pop_gives_way(window, cx) {
                    return;
                }
                self.close_pop(window, cx);
                // Whatever it says is about something else.
                self.notice = None;
                // One box serves both: its placeholder still said to select text and comment
                // while the person was sending the plan back (Mac mini 12/21).
                let placeholder = t!("要改什么？", "What should change?");
                let words = self.swap_words(&d, cx);
                self.drafting = d;
                self.draft.update(cx, |s, cx| {
                    s.set_placeholder(placeholder, window, cx);
                    if let Some(words) = words {
                        s.set_value(words, window, cx);
                    }
                    s.focus(window, cx);
                });
                cx.notify();
            }
        }
    }

    /// The box is about to be for `d`: words written for something else are put by, or they would be
    /// sent there (P5, 12/22: a comment on 甲 went to 丙). What to put in the box, unless what it
    /// holds is for `d` already.
    fn swap_words(&mut self, d: &Draft, cx: &Context<Self>) -> Option<String> {
        let was = self.draft_for.replace(d.clone());
        if was.as_ref() == Some(d) {
            return None;
        }
        let text = self.draft.read(cx).value().to_string();
        if let Some(was) = was.filter(|_| !text.trim().is_empty()) {
            self.put_by.push((was, text));
        }
        let mine = self.put_by.iter().position(|(for_, _)| for_ == d);
        Some(mine.map_or_else(String::new, |i| self.put_by.remove(i).1))
    }

    /// The document menu's 评论选中文字: the popover on the last selection, or what to do first.
    pub(super) fn comment_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let sel = self.doc.selected(cx).or_else(|| self.pending.clone());
        if let Some(r) = sel {
            self.open_new(r, None, window, cx);
        } else {
            self.notice = Some((no_selection().to_owned(), true));
            cx.notify();
        }
    }

    /// The comment box with its hint, send button and the last notice. It sits in the comment
    /// column, except while sending the plan back: then it opens in the bar under the button, where
    /// the person is looking (dogfood #604: the column's box was below the fold and 要求修改 seemed
    /// to do nothing).
    pub(super) fn composer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = Tone::Muted.hsla(cx);
        let hint: SharedString = match &self.drafting {
            // Words and replies are written in the popover; the column box never shows these.
            Draft::Comment | Draft::Reply(_) | Draft::Node(_) => "".into(),
            Draft::SendBack(_) => t!(
                "要求修改：说一句要改什么，写计划的负责人会改好再交上来",
                "Request changes: say what to change; the agent that wrote the plan (usually the tree's leader) revises it and sends it back"
            )
            .into(),
        };
        v_flex()
            .gap_2()
            .on_key_down(cx.listener(|p, ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" {
                    cx.stop_propagation();
                    p.drop_draft(window, cx);
                }
            }))
            .child(div().text_xs().text_color(muted).child(hint))
            .child(
                div()
                    .id("plan-draft")
                    .test_support()
                    .child(one_line_tall(&self.draft)),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        parts::secondary("plan-submit", t!("发送", "Send"), cx)
                            .on_click(cx.listener(|p, _, window, cx| p.submit(window, cx))),
                    )
                    .children(matches!(self.drafting, Draft::SendBack(_)).then(|| {
                        parts::secondary("plan-cancel", t!("取消", "Cancel"), cx)
                            .on_click(cx.listener(|p, _, window, cx| p.drop_draft(window, cx)))
                    })),
            )
            .children(self.notice_line(cx))
    }

    /// Closes the box, as 取消 and Esc do in the popover. Its words go too: left in a box that is gone
    /// they would hold back ⌘↵ with nothing to see.
    fn drop_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.drafting = Draft::Comment;
        self.draft.update(cx, |s, cx| s.set_value("", window, cx));
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// The last notice, in whichever box is open, else at the top of the column.
    pub(super) fn notice_line(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (text, error) = self.notice.as_ref()?;
        Some(
            parts::closable(
                "plan-notice",
                div()
                    .id("plan-notice")
                    .test_support()
                    .aria_label(SharedString::from(text.clone()))
                    .text_xs()
                    .text_color(if *error {
                        Tone::NeedsYou.hsla(cx)
                    } else {
                        Tone::Muted.hsla(cx)
                    })
                    .child(text.clone()),
                *error,
                cx.listener(|this, _, _, cx| {
                    this.notice = None;
                    cx.notify();
                }),
                cx,
            )
            .into_any_element(),
        )
    }

    /// Something to act on in the comments.
    fn has_talk(&self) -> bool {
        self.talk.iter().any(|c| !c.settled()) || matches!(self.drafting, Draft::SendBack(_))
    }

    /// The box and the notice as they show outside the popover and the bar: (box, notice).
    fn loose_parts(&self) -> (bool, bool) {
        let boxed = match self.drafting {
            Draft::Comment | Draft::Reply(_) | Draft::Node(_) => false,
            Draft::SendBack(_) => super::model::bar(&self.data).is_none(),
        };
        // The notice shows here only while no box carries it.
        let loose = !boxed && self.pop.is_none() && !matches!(self.drafting, Draft::SendBack(_));
        (boxed, loose)
    }

    /// How many comments are open, and the way from one to the next.
    fn count(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let open = self.talk.iter().filter(|c| !c.resolved).count();
        let new = self.talk.iter().filter(|c| c.new_answer).count();
        let words = [
            Some(t!("评论", "Comments").to_owned()),
            (open > 0).then(|| tf!("{open} 条没解决", "{open} open")),
            (new > 0).then(|| tf!("{new} 条新回答", "new answers: {new}")),
        ];
        let words = words.into_iter().flatten().collect::<Vec<_>>().join(" · ");
        h_flex()
            .gap_2()
            .child(
                div()
                    .id("plan-comments-count")
                    .test_support()
                    .aria_label(SharedString::from(words.clone()))
                    .flex_1()
                    .text_sm()
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .child(words),
            )
            .children(self.whole_button(cx))
            .children((open + new > 0).then(|| Self::steps(cx)))
    }

    /// Over the text while the comments sit under their words: a plan in parts, or a window with
    /// no room for the column (P9, 12/22: at 900 px it cut the table's columns off).
    pub(super) fn strip(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        (self.has_talk() || super::model::can_comment(&self.data)).then(|| {
            let (boxed, _) = self.loose_parts();
            v_flex()
                .id("plan-strip")
                .test_support()
                .flex_none()
                .w_full()
                .px_5()
                .py_2()
                .gap_2()
                .border_b_1()
                .border_color(Tone::Border.hsla(cx))
                .child(self.count(cx))
                .children(boxed.then(|| self.composer(cx)))
                .into_any_element()
        })
    }

    /// The notice over the plan's corner where there is no column for it. In the strip it pushed
    /// the whole table down after every edit and let it jump back when it faded, so the next click
    /// or drag met another row (12/23).
    pub(super) fn toast(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (_, loose) = self.loose_parts();
        let line = loose.then(|| self.notice_line(cx)).flatten()?;
        Some(
            div()
                .id("plan-toast")
                .absolute()
                .top_2()
                .right_5()
                .max_w(px(480.))
                .px_3()
                .py_2()
                .rounded_md()
                .border_1()
                .border_color(Tone::Border.hsla(cx))
                .bg(Tone::Surface.hsla(cx))
                .shadow_lg()
                .occlude()
                .child(line)
                .into_any_element(),
        )
    }

    /// The comments that belong under a row, as cards.
    pub(super) fn under(
        &self,
        fits: impl Fn(&Card) -> bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let mine: Vec<AnyElement> = self
            .talk
            .iter()
            .filter(|c| fits(c))
            .map(|c| self.card(c, cx))
            .collect();
        (!mine.is_empty()).then(|| {
            v_flex()
                .pt_2()
                .gap_2()
                .max_w(px(560.))
                .children(mine)
                .into_any_element()
        })
    }

    pub(super) fn column(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let all = &self.talk;
        let (boxed, loose) = self.loose_parts();
        // #658: the box sat under every card, below the fold once a plan had a few comments, and
        // the page did not scroll to it. It now stays at the top of the column; only the cards
        // under it scroll.
        v_flex()
            .id("plan-column")
            .test_support()
            .w(px(COLUMN_W))
            .flex_none()
            .h_full()
            .border_l_1()
            .border_color(Tone::Border.hsla(cx))
            .bg(Tone::Surface.hsla(cx))
            .child(
                v_flex()
                    .flex_none()
                    .p_4()
                    .gap_3()
                    .child(self.count(cx))
                    .children((all.is_empty() && !boxed).then(|| {
                        div().text_xs().text_color(Tone::Muted.hsla(cx)).child(t!(
                            "在计划里选中文字就能评论，也可以评论整份计划；写计划的 agent 的回复会接在你的评论下面",
                            "Select words in the plan to comment, or comment on the whole plan; replies from the agent that wrote it go under yours"
                        ))
                    }))
                    .children(boxed.then(|| self.composer(cx)))
                    .children(loose.then(|| self.notice_line(cx)).flatten()),
            )
            .child(
                v_flex()
                    .id("plan-column-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_4()
                    .pb_4()
                    .gap_3()
                    .children(all.iter().map(|c| self.card(c, cx))),
            )
    }

    /// To the comment before or after this one, wherever in the plan its words are.
    fn steps(cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let step = |id, mark, tip, back| {
            parts::secondary(id, mark, cx)
                .xsmall()
                .tooltip(tip)
                .on_click(cx.listener(move |p, _, window, cx| p.step_thread(back, window, cx)))
        };
        h_flex()
            .gap_1()
            .child(step(
                "plan-prev-comment",
                "↑",
                t!("上一条评论", "Previous comment"),
                true,
            ))
            .child(step(
                "plan-next-comment",
                "↓",
                t!("下一条评论", "Next comment"),
                false,
            ))
    }

    /// A settled thread is short: what was asked, and how it ended. A click opens all of it.
    fn settled(c: &Card, cx: &Context<Self>) -> impl IntoElement + use<> {
        let asked = c.comments.first().map(|(who, body)| {
            let line = body.lines().next().unwrap_or_default();
            div()
                .text_xs()
                .text_color(Tone::Muted.hsla(cx))
                .truncate()
                .child(tf!("{who}：{line}", "{who}: {line}"))
        });
        let ended = c.comments.iter().skip(1).last().map(|(who, body)| {
            let body = in_one(body);
            div()
                .id(SharedString::from(format!("plan-answer-{}", c.id)))
                .test_support()
                .text_sm()
                .line_clamp(3)
                .text_ellipsis()
                .child(tf!("{who}：{body}", "{who}: {body}"))
        });
        v_flex().gap_1().children(asked).children(ended)
    }

    fn card(&self, c: &Card, cx: &mut Context<Self>) -> AnyElement {
        let muted = Tone::Muted.hsla(cx);
        let thread = self.data.threads.iter().find(|t| t.id == c.id).cloned();
        let label = if c.resolved {
            t!("重新打开", "Reopen")
        } else {
            t!("解决", "Resolve")
        };
        let menu = Menu::new()
            .item("reply", t!("回复", "Reply"), Some('r'))
            .item("resolve", label, Some('x'));
        let (this, id) = (cx.entity().downgrade(), c.id.clone());
        let pick: crate::ui::menu::Pick = Rc::new(move |which, window, cx| {
            let (id, thread) = (id.clone(), thread.clone());
            let _ = this.update(cx, |p, cx| match which {
                "reply" => p.open_thread(id, None, window, cx),
                _ => {
                    if let Some(t) = &thread {
                        p.read_answer(&t.id, cx);
                        p.run(toggle_resolved(t), cx);
                    }
                }
            });
        });
        let (open, id) = (cx.entity().downgrade(), c.id.clone());
        v_flex()
            .id(SharedString::from(format!("plan-card-{}", c.id)))
            .test_support()
            .aria_label(SharedString::from(tf!(
                "{}：{}",
                "{}: {}",
                c.quote,
                c.comments.first().map_or("", |x| x.1.as_str())
            )))
            .p_2()
            .gap_1()
            .rounded_md()
            .border_1()
            .border_color(Tone::Border.hsla(cx))
            .bg(Tone::Background.hsla(cx))
            .when(c.settled() || c.orphaned, |d| d.opacity(0.7))
            .on_click(move |_, window, cx| {
                let _ = open.update(cx, |p, cx| p.open_thread(id.clone(), None, window, cx));
            })
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .when(c.settled(), gpui_kit::Styled::truncate)
                    .child(tf!(
                        "{}「{}」",
                        "{} “{}”",
                        if c.orphaned {
                            t!("原文找不到了 · ", "original text gone · ")
                        } else if c.resolved {
                            t!("已解决 · ", "resolved · ")
                        } else {
                            ""
                        },
                        c.quote
                    )),
            )
            .children(c.settled().then(|| Self::settled(c, cx)))
            .children(c.comments.iter().filter(|_| !c.settled()).enumerate().map(
                |(i, (who, body))| {
                    // Replies sit under the first comment, as in the popover's thread.
                    div()
                        .text_sm()
                        .when(i > 0, |d| {
                            d.ml_2()
                                .pl_2()
                                .border_l_2()
                                .border_color(Tone::Border.hsla(cx))
                        })
                        .child(crate::ui::marks::styled(
                            &tf!("{who}：{body}", "{who}: {body}"),
                            cx,
                        ))
                },
            ))
            .children(Self::read_button(c, cx))
            .captain_menu(Rc::new(menu), pick)
            .into_any_element()
    }
}
