//! The cards of the comments column and what goes out of its boxes. A new comment is written at the
//! head of the column (`compose.rs`), a reply in its thread's card (`threads.rs`).

use std::rc::Rc;

use captain_client::CallOptions;
use gpui_kit::component::input::TextareaState;
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Entity, SharedString, TestSupportExt as _, Window, div, px};

use super::actions::{Action, toggle_resolved};
use super::model::Card;
use super::page::PlanPage;
use crate::ui::menu::{Menu, MenuExt as _};
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::{t, tf};

/// An answer as one stretch of plain words. A line limit counts for each paragraph alone: one of
/// eight lines showed whole, cut mid-sentence twice (Mac mini 12/23).
pub(super) fn in_one(body: &str) -> String {
    let plain = body.replace("**", "").replace('`', "");
    plain.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl PlanPage {
    /// Sends what a box holds. The box keeps it until the daemon took it: with the daemon gone the
    /// words were lost (exploratory test 12/22). `sent` runs when it did.
    pub(super) fn send_text(
        &mut self,
        a: Action,
        input: &Entity<TextareaState>,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
        sent: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.sending = true;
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
                p.sending = false;
                if r.is_ok() {
                    p.spoke(cx);
                    p.commented = commented;
                    // Words typed since are the next message.
                    if input.read(cx).value().as_ref() == text {
                        sent(p, window, cx);
                    }
                }
                p.ran(&a, &r, cx);
            });
        })
        .detach();
    }

    /// The last notice, under the box at the top of the column.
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
                        Tone::Failed.hsla(cx)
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

    /// The notice over the plan's corner while the list is shut. In a strip over the text it pushed
    /// the whole table down after every edit and let it jump back when it faded, so the next click
    /// or drag met another row (12/23).
    pub(super) fn toast(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.list_shows(cx) {
            return None;
        }
        let line = self.notice_line(cx)?;
        Some(
            div()
                .id("plan-toast")
                .absolute()
                .top_2()
                // Beside the rail, whose button it covered.
                .right(px(super::side::RAIL_W + 12.))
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

    /// To the comment before or after this one, wherever in the plan its words are.
    pub(super) fn steps(cx: &mut Context<Self>) -> impl IntoElement + use<> {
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

    pub(super) fn card(
        &self,
        c: &Card,
        stand: Option<(&'static str, Tone)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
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
                "reply" => p.open_thread(&id, window, cx),
                _ => {
                    if let Some(t) = &thread {
                        p.read_answer(&t.id, cx);
                        p.run(toggle_resolved(t), cx);
                    }
                }
            });
        });
        let is_open = self.is_open(c);
        let short = c.settled() && !is_open;
        let id = c.id.clone();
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
            .border_color(if is_open { Tone::Focus } else { Tone::Border }.hsla(cx))
            .bg(Tone::Background.hsla(cx))
            .when((short || c.orphaned) && !is_open, |d| d.opacity(0.7))
            .when(!is_open, |d| {
                d.on_click(cx.listener(move |p, _, window, cx| {
                    p.open_thread(&id, window, cx);
                }))
            })
            .children(stand.map(|(words, tone)| {
                div()
                    .id(SharedString::from(format!("plan-stand-{}", c.id)))
                    .test_support()
                    .aria_label(words)
                    .text_xs()
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .text_color(tone.hsla(cx))
                    .child(words)
            }))
            .child(Self::card_head(c, is_open, cx))
            .children(short.then(|| Self::settled(c, cx)))
            .children(
                c.comments
                    .iter()
                    .filter(|_| !short && !is_open)
                    .enumerate()
                    .map(|(i, (who, body))| {
                        // Only at the start of a line is it code.
                        let gap = if body.starts_with("```") { "\n" } else { "" };
                        // Replies sit under the first comment, as in the open thread.
                        div()
                            .text_sm()
                            .when(i > 0, |d| {
                                d.ml_2()
                                    .pl_2()
                                    .border_l_2()
                                    .border_color(Tone::Border.hsla(cx))
                            })
                            .child(crate::ui::marks::styled(
                                &tf!("{who}：{gap}{body}", "{who}: {gap}{body}"),
                                cx,
                            ))
                    }),
            )
            .children(is_open.then(|| self.thread_box(c, cx)))
            .children(Self::read_button(c, cx))
            .captain_menu(Rc::new(menu), pick)
            .into_any_element()
    }

    /// What the comment is on. A click on it shuts the open thread.
    fn card_head(c: &Card, is_open: bool, cx: &Context<Self>) -> impl IntoElement + use<> {
        let short = c.settled() && !is_open;
        div()
            .id(SharedString::from(format!("plan-card-head-{}", c.id)))
            .test_support()
            .when(is_open, |d| {
                d.on_click(cx.listener(|p, _, window, cx| {
                    if !p.reply_written(cx) {
                        p.close_thread(window, cx);
                    }
                }))
            })
            .text_xs()
            .text_color(Tone::Muted.hsla(cx))
            .when(short, gpui_kit::Styled::truncate)
            .when(!short, |d| d.line_clamp(2).text_ellipsis())
            .child(match (c.orphaned, c.range.is_some()) {
                (true, _) => tf!(
                    "原文找不到了 · 「{}」",
                    "original text gone · “{}”",
                    c.quote
                ),
                (_, true) => tf!("「{}」", "“{}”", c.quote),
                // On the whole plan or a task: its name, nobody's words.
                (_, false) => c.quote.clone(),
            })
    }
}
