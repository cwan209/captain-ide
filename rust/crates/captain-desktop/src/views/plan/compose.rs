//! The box for a new comment, at the head of the comments column (Luke 12/25: "just add a component
//! to the comments at the right to write one"). It was a popover at the words, over the plan and the
//! column alike. Selecting words, or the + of a task, puts what the comment is about above the box
//! and the cursor in it; with nothing picked it is about the whole plan. The words stay marked in
//! the plan while the person writes.

use std::ops::Range;

use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, KeyDownEvent, SharedString, TestSupportExt as _, Window, div,
};

use super::actions::{Action, comment, comment_node};
use super::anchor::{Quote, quote_at, quote_in};
use super::data::Field;
use super::model::{as_read, can_comment};
use super::page::PlanPage;
use crate::ui::tone::Tone;
use crate::ui::typing::one_line_tall;
use crate::ui::{kept, parts};
use crate::{t, tf};

/// What a new comment is about, when it is not the whole plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum About {
    /// These PLAN.md source bytes. Empty: the words are gone, and others have to be picked.
    Words(Range<usize>),
    /// Words that have no place in PLAN.md as the page has it, which stops before the tasks: of
    /// what a task's agent is told.
    Quote(Quote),
    /// A whole task.
    Task(String),
}

/// Where `kept` has what the unsent comment is about.
fn kept_as(task: &str) -> String {
    format!("plan {task} comment is about")
}

impl PlanPage {
    /// The comment is about the selected words (`range` in source bytes), or says why it can't be.
    pub(super) fn open_new(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.quote_of(&range).is_none() {
            self.notice = Some((
                t!(
                    "标题和任务信息行不能评论，选计划正文或任务说明里的文字",
                    "Headings and task fact lines can't be commented; select words in the plan or a task's text"
                )
                .to_owned(),
                true,
            ));
            cx.notify();
            return;
        }
        self.write_about(Some(About::Words(range)), window, cx);
    }

    /// The comment is about `words`, bytes of the brief of the task `id` as its row shows it.
    pub(super) fn open_words(
        &mut self,
        id: &str,
        words: &Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let quote = self
            .data
            .node(id)
            .and_then(|n| quote_in(id, Field::Brief, &n.brief, words.clone()));
        // Blank words, or a text that is being read anew: a comment on the task reaches the same agent.
        let about = quote.map_or_else(|| About::Task(id.to_owned()), About::Quote);
        self.write_about(Some(about), window, cx);
    }

    /// The comment is about a whole task.
    pub(super) fn open_task(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let whole = id == self.data.root_id && can_comment(&self.data);
        let about = (!whole).then(|| About::Task(id.to_owned()));
        self.write_about(about, window, cx);
    }

    /// The document menu's 评论选中文字: the last selection, or what to do first.
    pub(super) fn comment_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let was = match &self.about {
            Some(About::Words(r)) if !r.is_empty() => Some(r.clone()),
            _ => None,
        };
        if let Some(r) = self.doc.selected(cx).or(was) {
            self.open_new(r, window, cx);
        } else {
            self.notice = Some((
                t!(
                    "先在计划正文里选中要评论的文字（标题和任务信息行不能评论）",
                    "First select the text to comment on in the plan (headings and task fact lines can't be commented)"
                )
                .to_owned(),
                true,
            ));
            cx.notify();
        }
    }

    /// Shows the box with `about` over it and the cursor in it. Words already written stay. They go
    /// along from the whole plan, from one selection to another, and back by the ×; what was written
    /// about a task never goes to another one unseen.
    pub(super) fn write_about(
        &mut self,
        about: Option<About>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let on_task = |a: &Option<About>| matches!(a, Some(About::Task(_)));
        let moves = self.about.is_none()
            || about.is_none()
            || self.about == about
            || !(on_task(&self.about) || on_task(&about));
        self.notice = None;
        if moves || !self.note_written(cx) {
            self.set_about(about, cx);
        } else {
            self.say((unsent().to_owned(), true), cx);
        }
        if !self.reply_written(cx) {
            self.thread = None;
        }
        self.lend_list(cx);
        // After the click that picked it is done: the document takes focus on that same click,
        // and typing or Esc went nowhere (Mac mini check of #728).
        cx.defer_in(window, |p, window, cx| {
            p.note.update(cx, |s, cx| s.focus(window, cx));
        });
        cx.notify();
    }

    pub(super) fn set_about(&mut self, about: Option<About>, cx: &mut Context<Self>) {
        let key = kept_as(&self.task);
        // As a quote: when the page is built again the plan may have other words at those bytes.
        let quote = match &about {
            Some(About::Words(r)) => self.quote_of(r),
            Some(About::Quote(q)) => Some(q.clone()),
            Some(About::Task(id)) => Some(Quote {
                task_id: id.clone(),
                field: Field::Node,
                quote: String::new(),
                prefix: String::new(),
                suffix: String::new(),
                spot: None,
            }),
            None => None,
        };
        match quote {
            Some(q) => kept::put(&key, q.params("").to_string(), cx),
            None => kept::forget(&key, cx),
        }
        self.about = about;
        self.mockup_picks(cx);
        self.highlights_stale = true;
        cx.notify();
    }

    /// What the words that `kept` gave back to the box were about.
    pub(super) fn about_again(&mut self, cx: &mut Context<Self>) {
        let was = kept::get::<String>(&kept_as(&self.task), cx);
        let quote = was.and_then(|s| serde_json::from_str::<Quote>(&s).ok());
        self.about = quote.filter(|_| self.note_written(cx)).map(|q| {
            if q.field == Field::Node {
                About::Task(q.task_id)
            } else {
                About::Quote(q)
            }
        });
    }

    fn quote_of(&self, r: &Range<usize>) -> Option<Quote> {
        let doc = self.data.doc.as_ref()?;
        quote_at(&self.data, doc, r.clone())
    }

    /// The box holds words that were not sent.
    pub(super) fn note_written(&self, cx: &App) -> bool {
        !self.note.read(cx).value().trim().is_empty()
    }

    /// A press in the plan: words that were picked and not written about are let go.
    pub(super) fn let_go(&mut self, cx: &mut Context<Self>) {
        if self.about.is_some() && !self.note_written(cx) {
            self.set_about(None, cx);
        }
    }

    /// The plan changed under the comment: it follows its words. Words that are gone are let go; if
    /// something was written about them it stays, and waits for others to be picked.
    pub(super) fn follow_words(&mut self, before: &str, cx: &mut Context<Self>) {
        let Some(About::Words(r)) = &self.about else {
            return;
        };
        let now = self.data.doc.as_ref().map_or("", |d| d.markdown.as_str());
        let words = before.get(r.clone()).filter(|w| !w.is_empty());
        let found = words.and_then(|w| {
            let at = now
                .match_indices(w)
                .map(|(at, _)| at)
                .min_by_key(|at| at.abs_diff(r.start))?;
            Some(at..at + w.len())
        });
        self.about = match found {
            None if !self.note_written(cx) => None,
            found => Some(About::Words(found.unwrap_or_default())),
        };
    }

    /// Empties the box: it is about the whole plan again.
    pub(super) fn drop_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_about(None, cx);
        // What went wrong was about these words; the next ones showed it as their own.
        self.notice.take_if(|(_, bad)| *bad);
        self.note.update(cx, |s, cx| s.set_value("", window, cx));
        gpui_kit::base::TextSelection::clear(window, cx);
        self.list_back(cx);
        // ⌘↵ must still reach the page (#591).
        window.focus(&self.focus, cx);
    }

    /// The box's text goes in.
    pub(super) fn send_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sending {
            return;
        }
        let input = self.note.clone();
        let text = input.read(cx).value().to_string();
        let action: Option<Action> = match &self.about {
            None => comment_node(&self.data.root_id, &text),
            Some(About::Task(id)) => comment_node(id, &text),
            Some(About::Quote(q)) => comment(q, &text),
            Some(About::Words(r)) => {
                let Some(q) = self.quote_of(r) else {
                    self.notice = Some((gone().to_owned(), true));
                    cx.notify();
                    return;
                };
                comment(&q, &text)
            }
        };
        let Some(action) = action else {
            let empty = t!("评论是空的", "The comment is empty");
            self.notice = Some((empty.to_owned(), true));
            cx.notify();
            return;
        };
        self.send_text(action, &input, text, window, cx, |p, window, cx| {
            // Beside the text the list stays: the comment is in it now, and the answer comes there.
            // Over the text it goes, and the rail counts the comment.
            p.lent &= p.narrow;
            p.drop_note(window, cx);
        });
    }

    /// What the comment is about, in words; `None` when the words are gone from the plan.
    fn about_words(&self) -> Option<String> {
        match &self.about {
            None => Some(t!("整份计划", "The whole plan").to_owned()),
            Some(About::Task(id)) => super::model::about(&self.data, id),
            Some(About::Quote(q)) => Some(match &q.spot {
                Some(spot) => super::model::on_mockup(&self.data, spot, &q.quote),
                None => as_read(&q.quote),
            }),
            // Less than a selection over several fields.
            Some(About::Words(r)) => self.quote_of(r).map(|q| as_read(&q.quote)),
        }
        .map(|w| w.trim().to_owned())
    }

    pub(super) fn composer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let whole = can_comment(&self.data);
        if !whole && self.about.is_none() {
            return None;
        }
        let words = self.about_words();
        let quoted = matches!(self.about, Some(About::Words(_) | About::Quote(_)));
        let shown = match &words {
            None => gone().to_owned(),
            Some(w) if quoted => tf!("「{w}」", "“{w}”"),
            Some(w) if self.about.is_some() => tf!("评论「{w}」", "Comment on “{w}”"),
            Some(_) => t!("评论整份计划", "Comment on the whole plan").to_owned(),
        };
        let line = h_flex()
            .gap_2()
            .items_start()
            .child(
                div()
                    .id("plan-note-about")
                    .test_support()
                    .aria_label(SharedString::from(words.unwrap_or_else(|| shown.clone())))
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(Tone::Muted.hsla(cx))
                    // The colour its words have in the plan.
                    .when(quoted, |d| {
                        d.pl_2().border_l_2().border_color(Tone::Caution.hsla(cx))
                    })
                    .line_clamp(3)
                    .text_ellipsis()
                    .child(shown),
            )
            .children((whole && self.about.is_some()).then(|| {
                parts::quiet("plan-note-whole", "×")
                    .xsmall()
                    .tooltip(t!("改成评论整份计划", "Comment on the whole plan instead"))
                    .on_click(cx.listener(|p, _, window, cx| p.write_about(None, window, cx)))
            }));
        // Not by focus: a press on a card below would take the buttons away, and the card from
        // under the pointer.
        let busy = self.about.is_some() || self.note_written(cx);
        let buttons = busy.then(|| {
            h_flex()
                .gap_2()
                .child(
                    parts::primary("plan-note-send", t!("评论", "Comment"))
                        .on_click(cx.listener(|p, _, window, cx| p.send_note(window, cx))),
                )
                .child(
                    parts::secondary("plan-note-cancel", t!("取消", "Cancel"), cx)
                        .on_click(cx.listener(|p, _, window, cx| p.drop_note(window, cx))),
                )
        });
        Some(
            v_flex()
                .id("plan-note")
                .test_support()
                .aria_label(t!("写评论", "Write a comment"))
                .gap_2()
                .on_key_down(cx.listener(|p, ev: &KeyDownEvent, window, cx| {
                    if ev.keystroke.key == "escape" {
                        cx.stop_propagation();
                        // One key threw a long comment away. Cancel does that; this only leaves.
                        if p.note_written(cx) {
                            window.focus(&p.focus, cx);
                        } else {
                            p.drop_note(window, cx);
                        }
                    }
                }))
                .child(line)
                .children(
                    self.pick_hint(cx)
                        .map(|hint| div().text_xs().text_color(Tone::Muted.hsla(cx)).child(hint)),
                )
                .child(
                    div()
                        .id("plan-note-input")
                        .test_support()
                        // The column's grey hid the empty box.
                        .rounded_md()
                        .bg(Tone::Background.hsla(cx))
                        .child(one_line_tall(&self.note)),
                )
                .children(buttons)
                .into_any_element(),
        )
    }

    /// In the rail of the shut list: opens it to write.
    pub(super) fn write_button(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        can_comment(&self.data).then(|| {
            parts::secondary("plan-comment-whole", "+", cx)
                .xsmall()
                .tooltip(t!("写评论", "Write a comment"))
                .on_click(cx.listener(|p, _, window, cx| {
                    let about = p.about.clone();
                    p.write_about(about, window, cx);
                }))
        })
    }
}

fn gone() -> &'static str {
    t!(
        "这段文字已经不在计划里了，在计划里另选一段",
        "These words are gone from the plan; select others in it"
    )
}

/// Why a box with words in it does not turn to something else.
pub(super) fn unsent() -> &'static str {
    t!(
        "这里还有没发出的话，先发出去或点「取消」",
        "This box holds unsent text; send it or press Cancel first"
    )
}
