//! Answers to the person's comments that they have not read yet. The writer of a plan answers and
//! settles in one go, so the answer came up grey, cut to three lines and counted nowhere: whoever
//! asked read that as no answer (Mac mini 12/24). Until it is read, a settled comment shows like an
//! open one.

use std::collections::HashSet;

use gpui_kit::component::Sizable as _;
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Global};
use serde::{Deserialize, Serialize};

use super::data::Thread;
use super::model::Card;
use super::page::PlanPage;
use crate::t;
use crate::ui::{draft, parts, saved};

const FILE: &str = "desktop-answers-read.json";

/// Which answers the person has read, in Captain's home: a restart must not make old ones new.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct Answers {
    /// Answers up to here (RFC 3339 UTC) count as read: they are from before this was kept.
    pub since: String,
    /// Comment ids.
    pub read: HashSet<String>,
}

impl Global for Answers {}

/// The answer a thread of the person's ends with.
fn answer(t: &Thread) -> Option<&super::data::Comment> {
    let asked = t.comments.iter().any(|c| c.author == "user");
    t.comments.last().filter(|c| asked && c.author != "user")
}

impl Answers {
    fn is_new(&self, t: &Thread) -> bool {
        answer(t).is_some_and(|c| c.created_at > self.since && !self.read.contains(&c.id))
    }

    fn of(cx: &mut App) -> &mut Self {
        if !cx.has_global::<Self>() {
            let file = draft::in_home(FILE, cx);
            let known = file.as_ref().and_then(|f| saved::read::<Self>(f));
            let all = known.unwrap_or_else(|| {
                let first = Self {
                    since: format!("{:.3}", jiff::Timestamp::now()),
                    read: HashSet::new(),
                };
                if let Some(f) = &file {
                    saved::write(f, &first);
                }
                first
            });
            cx.set_global(all);
        }
        cx.global_mut::<Self>()
    }
}

impl PlanPage {
    /// Marks the comments with an answer to read.
    pub(super) fn mark_new(&self, talk: &mut [Card], cx: &mut App) {
        let answers = Answers::of(cx);
        for c in talk.iter_mut() {
            let t = self.data.threads.iter().find(|t| t.id == c.id);
            c.new_answer = t.is_some_and(|t| answers.is_new(t));
        }
    }

    pub(super) fn new_answers(&self) -> usize {
        self.talk.iter().filter(|c| c.new_answer).count()
    }

    /// The cards with an answer to read, the latest answer first: the one just asked for was "1 more"
    /// behind three older ones (a try with a real leader, 12/24).
    pub(super) fn newest_answers(&self) -> Vec<&Card> {
        let at = |c: &Card| {
            let t = self.data.threads.iter().find(|t| t.id == c.id);
            t.and_then(answer).map(|a| a.created_at.as_str())
        };
        let mut new: Vec<&Card> = self.talk.iter().filter(|c| c.new_answer).collect();
        new.sort_by_key(|c| std::cmp::Reverse(at(c)));
        new
    }

    /// The person has read the answer in this thread.
    pub(super) fn read_answer(&mut self, thread: &str, cx: &mut Context<Self>) {
        let t = self.data.threads.iter().find(|t| t.id == thread);
        let Some(id) = t.and_then(answer).map(|c| c.id.clone()) else {
            return;
        };
        if !self.talk.iter().any(|c| c.id == thread && c.new_answer) {
            return;
        }
        Answers::of(cx).read.insert(id.clone());
        if let Some(file) = draft::in_home(FILE, cx) {
            // A second app open on this home may have written others since.
            let mut all = saved::read(&file).unwrap_or_else(|| Answers::of(cx).clone());
            all.read.insert(id);
            saved::write(&file, &all);
        }
        self.show_talk(cx);
        cx.notify();
    }

    /// Under a new answer: read here, without opening the thread.
    pub(super) fn read_button(c: &Card, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let id = c.id.clone();
        c.new_answer.then(|| {
            gpui_kit::component::h_flex().pt_1().child(
                parts::secondary(
                    gpui_kit::SharedString::from(format!("plan-answer-read-{id}")),
                    t!("看过回答了", "I’ve read the answer"),
                    cx,
                )
                .xsmall()
                .on_click(cx.listener(move |p, _, _, cx| {
                    // Not also a click on the card, which opens the thread.
                    cx.stop_propagation();
                    p.read_answer(&id, cx);
                })),
            )
        })
    }
}
