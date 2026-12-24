//! Another option of a decision (`compare.rs`): the person picks it, and hands every pick to the
//! plan's writer in one go. Nothing is sent before that, and nothing is approved over it.

use gpui_kit::Context;

use super::actions::{Action, send_back};
use super::model::bar;
use super::page::PlanPage;
use super::parts::{Decision, Parts};
use crate::{t, tf};

/// The picks as the plan's writer reads them; `None` when nothing was picked.
#[must_use]
pub(super) fn note(parts: &Parts, picked: &[(String, String)]) -> Option<String> {
    let lines: Vec<String> = chosen(parts, picked)
        .map(|(d, to)| {
            tf!(
                "- 把「{}」换成「{to}」",
                "- Instead of “{}”, go with “{to}”",
                d.choice
            )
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

/// The option of `d` that is on: the plan's own, 0, unless another was picked that it still has.
fn on(d: &Decision, picked: &[(String, String)]) -> usize {
    picked
        .iter()
        .find(|(of, _)| *of == d.choice)
        .and_then(|(_, to)| d.sides().iter().position(|s| s.name == to))
        .unwrap_or(0)
}

fn chosen<'a>(
    parts: &'a Parts,
    picked: &'a [(String, String)],
) -> impl Iterator<Item = (&'a Decision, &'a str)> {
    parts.decisions.iter().filter_map(|d| {
        let k = on(d, picked);
        (k > 0).then(|| d.sides().get(k).map(|s| (d, s.name)))?
    })
}

impl PlanPage {
    /// Decisions the person wants the other way. A pick goes with its words: once the plan no
    /// longer says them there is nothing left to change.
    pub(super) fn swapped(&self) -> usize {
        self.parts().map_or(0, |p| chosen(p, &self.swaps).count())
    }

    /// Which option of `d` is on.
    pub(super) fn picked(&self, d: &Decision) -> usize {
        on(d, &self.swaps)
    }

    /// Whether picks can be handed over now: a plan that waits for the person, its writer still.
    pub(super) fn can_swap(&self, cx: &Context<Self>) -> bool {
        bar(&self.data).is_some_and(|b| b.can_send_back)
            && !self.checking(cx)
            && !self.reworking(cx)
    }

    /// Option `k` of `d`; the plan's own is no change.
    pub(super) fn pick(&mut self, d: &Decision, k: usize, cx: &mut Context<Self>) {
        self.swaps.retain(|(of, _)| *of != d.choice);
        if let Some(side) = d.sides().get(k).filter(|_| k > 0) {
            self.swaps.push((d.choice.clone(), side.name.to_owned()));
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
        let pick = |s: &[(&str, &str)]| -> Vec<(String, String)> {
            s.iter().map(|(a, b)| ((*a).into(), (*b).into())).collect()
        };
        let all = [("Python", "Rust"), ("先设计", "先写"), ("旧的", "Rust")];
        assert_eq!(
            note(&p, &pick(&all)).as_deref(),
            Some("这几个决定换一下：\n- 把「Python」换成「Rust」")
        );
        // An option that the plan no longer has.
        assert_eq!(note(&p, &pick(&[("Python", "Go")])), None);
        assert_eq!(note(&p, &pick(&[("旧的", "Rust")])), None);
    }
}
