//! The comment column of the plan tab: every thread in document order (click to scroll to its
//! words, right-click to reply or resolve), the box that writes a comment, a reply or a send-back
//! note, and the last notice.

use std::rc::Rc;

use gpui_kit::component::button::Button;
use gpui_kit::component::input::Input;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, SharedString, TestSupportExt as _, Window, div, px};

use super::actions::{comment, comment_node, reply, send_back, toggle_resolved};
use super::anchor::quote_at;
use super::edits::split;
use super::model::{Card, cards};
use super::page::PlanPage;
use crate::ui::menu::{Menu, MenuExt as _};
use crate::ui::tone::Tone;
use crate::{t, tf};

/// What the box under the comment column is typing: a new comment, a reply, or a send-back note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Draft {
    Comment,
    Reply(String),
    SendBack(String),
    /// A comment on a whole plan tree node.
    Node(String),
    /// The title of a new draft child under this node.
    Split(String),
}

impl PlanPage {
    /// The comment box's text went in: a comment on the selection, a reply, or a send-back note.
    pub(super) fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.draft.read(cx).value().to_string();
        let action = match self.drafting.clone() {
            Draft::Comment => {
                let sel = self
                    .doc
                    .read(cx)
                    .selected_source_range()
                    .filter(|r| !r.is_empty())
                    .map(|r| self.labels.range_to_source(&r))
                    .or_else(|| self.pending.clone());
                let quote = sel.and_then(|s| {
                    self.data
                        .doc
                        .as_ref()
                        .and_then(|d| quote_at(&self.data, d, s))
                });
                match quote {
                    None => Err(t!(
                        "先在计划正文里选中要评论的文字（标题和任务信息行不能评论）",
                        "First select the text to comment on in the plan (headings and task fact lines can't be commented)"
                    )),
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
            Draft::SendBack(ask) => self
                .data
                .reviews
                .iter()
                .find(|a| a.id == ask)
                .and_then(|a| send_back(a, &text))
                .ok_or(t!(
                    "要求修改要写一句为什么",
                    "Requesting changes needs a sentence on why"
                )),
            Draft::Node(task) => {
                comment_node(&task, &text).ok_or(t!("评论是空的", "The comment is empty"))
            }
            Draft::Split(task) => self
                .data
                .node(&task)
                .and_then(|n| split(n, &text))
                .ok_or(t!("子任务要有个标题", "The subtask needs a title")),
        };
        match action {
            Err(why) => self.notice = Some((why.to_owned(), true)),
            Ok(a) => {
                self.run(a, cx);
                self.pending = None;
                self.drafting = Draft::Comment;
                self.draft.update(cx, |s, cx| s.set_value("", window, cx));
                gpui_kit::base::TextSelection::clear(window, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn start(&mut self, d: Draft, window: &mut Window, cx: &mut Context<Self>) {
        self.drafting = d;
        self.draft.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    /// The comment box with its hint, send button and the last notice. It sits in the comment
    /// column, except while sending the plan back: then it opens in the bar under the button, where
    /// the person is looking (dogfood #604: the column's box was below the fold and 要求修改 seemed
    /// to do nothing).
    pub(super) fn composer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = Tone::Muted.hsla(cx);
        let hint = match &self.drafting {
            Draft::Comment => t!("评论选中的文字", "Comment on the selected text"),
            Draft::Reply(_) => t!("回复这条评论", "Reply to this comment"),
            Draft::SendBack(_) => t!(
                "要求修改：写给 Captain 的一句话，发送后它会改计划再交上来",
                "Request changes: a sentence for Captain; it revises the plan and sends it back"
            ),
            Draft::Node(_) => t!("评论整个节点", "Comment on the whole node"),
            Draft::Split(_) => t!("新子任务的标题", "New subtask's title"),
        };
        v_flex()
            .gap_2()
            .child(div().text_xs().text_color(muted).child(hint))
            .child(Input::new(&self.draft).id("plan-draft"))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("plan-submit")
                            .label(t!("发送", "Send"))
                            .on_click(cx.listener(|p, _, window, cx| p.submit(window, cx))),
                    )
                    .children(matches!(self.drafting, Draft::SendBack(_)).then(|| {
                        Button::new("plan-cancel")
                            .label(t!("取消", "Cancel"))
                            .on_click(cx.listener(|p, _, _, cx| {
                                p.drafting = Draft::Comment;
                                cx.notify();
                            }))
                    })),
            )
            .children(self.notice.as_ref().map(|(text, error)| {
                div()
                    .id("plan-notice")
                    .test_support()
                    .aria_label(SharedString::from(text.clone()))
                    .text_xs()
                    .text_color(if *error {
                        Tone::NeedsYou.hsla(cx)
                    } else {
                        muted
                    })
                    .child(text.clone())
            }))
    }

    pub(super) fn column(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let all = cards(&self.data);
        let open = all.iter().filter(|c| !c.resolved).count();
        let in_bar =
            matches!(self.drafting, Draft::SendBack(_)) && super::model::bar(&self.data).is_some();
        // #658: the box sat under every card, below the fold once a plan had a few comments, and
        // the page did not scroll to it. It now stays at the top of the column; only the cards and
        // the tree under it scroll.
        v_flex()
            .id("plan-column")
            .w(px(340.))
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
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .child(tf!("评论 · {open} 条没解决", "Comments · {open} open")),
                    )
                    .children((!in_bar).then(|| self.composer(cx))),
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
                    .children(all.iter().map(|c| self.card(c, cx)))
                    .child(self.outline(cx)),
            )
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
        let (this, id, range) = (cx.entity().downgrade(), c.id.clone(), c.range.clone());
        let pick: crate::ui::menu::Pick = Rc::new(move |which, window, cx| {
            let (id, thread) = (id.clone(), thread.clone());
            let _ = this.update(cx, |p, cx| match which {
                "reply" => p.start(Draft::Reply(id), window, cx),
                _ => {
                    if let Some(t) = &thread {
                        p.run(toggle_resolved(t), cx);
                    }
                }
            });
        });
        let reveal = range.clone();
        let doc = self.doc.clone();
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
            .when(c.resolved || c.orphaned, |d| d.opacity(0.7))
            .on_click(move |_, _, cx| {
                if let Some(r) = reveal.clone() {
                    let _ = doc.update(cx, |s, cx| s.reveal_range(r, cx));
                }
            })
            .child(div().text_xs().text_color(muted).child(tf!(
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
            )))
            .children(
                c.comments.iter().map(|(who, body)| {
                    div().text_sm().child(tf!("{who}：{body}", "{who}: {body}"))
                }),
            )
            .captain_menu(Rc::new(menu), pick)
            .into_any_element()
    }
}
