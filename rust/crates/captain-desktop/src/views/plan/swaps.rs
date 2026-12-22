//! "换成…" on a decision: the person picks the other choice, sees its code, and hands every pick to
//! the plan's writer in one go. Nothing is sent before that, and nothing is approved over it.

use gpui_kit::Context;

use super::actions::{Action, send_back};
use super::model::bar;
use super::page::PlanPage;
use super::parts::{Decision, Parts};
use crate::{t, tf};

/// The picks as the plan's writer reads them; `None` when nothing was picked.
#[must_use]
pub(super) fn note(parts: &Parts, picked: &[String]) -> Option<String> {
    let lines: Vec<String> = chosen(parts, picked)
        .filter_map(|d| {
            let to = d.alternative.as_deref()?;
            Some(tf!(
                "- 把「{}」换成「{to}」",
                "- Instead of “{}”, go with “{to}”",
                d.choice
            ))
        })
        .collect();
    (!lines.is_empty()).then(|| {
        format!(
            "{}\n{}",
            t!("这几个决定换一下：", "Change these decisions:"),
            lines.join("\n")
        )
    })
}

fn chosen<'a>(parts: &'a Parts, picked: &'a [String]) -> impl Iterator<Item = &'a Decision> {
    parts
        .decisions
        .iter()
        .filter(|d| d.alternative.is_some() && picked.contains(&d.choice))
}

impl PlanPage {
    /// Decisions the person wants the other way. A pick goes with its words: once the plan no
    /// longer says them there is nothing left to change.
    pub(super) fn swapped(&self) -> usize {
        self.parts().map_or(0, |p| chosen(p, &self.swaps).count())
    }

    pub(super) fn is_swapped(&self, d: &Decision) -> bool {
        d.alternative.is_some() && self.swaps.contains(&d.choice)
    }

    /// Whether picks can be handed over now: a plan that waits for the person, its writer still.
    pub(super) fn can_swap(&self, cx: &Context<Self>) -> bool {
        bar(&self.data).is_some_and(|b| b.can_send_back)
            && !self.checking(cx)
            && !self.reworking(cx)
    }

    pub(super) fn swap(&mut self, choice: &str, cx: &mut Context<Self>) {
        match self.swaps.iter().position(|c| c == choice) {
            Some(i) => {
                self.swaps.remove(i);
            }
            None => self.swaps.push(choice.to_owned()),
        }
        cx.notify();
    }

    /// `words` for the writer with the picks before them: both go in one message, since the answer
    /// closes the review.
    pub(super) fn with_swaps(&self, words: &str) -> String {
        match self.parts().and_then(|p| note(p, &self.swaps)) {
            Some(n) if words.trim().is_empty() => n,
            Some(n) => format!("{n}\n\n{}", words.trim()),
            None => words.to_owned(),
        }
    }

    /// 交给负责人改 N 处.
    pub(super) fn hand_over(&mut self, cx: &mut Context<Self>) {
        let action: Option<Action> = self
            .data
            .review()
            .and_then(|ask| send_back(ask, &self.with_swaps("")));
        if let Some(a) = action {
            self.run(a, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_note_names_both_choices_and_skips_what_the_plan_no_longer_says() {
        let d = |choice: &str, alternative: Option<&str>| Decision {
            choice: choice.into(),
            alternative: alternative.map(Into::into),
            ..Decision::default()
        };
        let p = Parts {
            decisions: vec![d("Python", Some("Rust")), d("先设计", None)],
            ..Parts::default()
        };
        let pick = |s: &[&str]| -> Vec<String> { s.iter().map(|s| (*s).to_owned()).collect() };
        assert_eq!(
            note(&p, &pick(&["Python", "先设计", "旧的"])).as_deref(),
            Some("这几个决定换一下：\n- 把「Python」换成「Rust」")
        );
        assert_eq!(note(&p, &pick(&["旧的"])), None);
    }
}
