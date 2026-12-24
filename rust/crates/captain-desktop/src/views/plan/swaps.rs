//! Another option of a decision (`compare.rs`): the person picks it, and hands every pick to the
//! plan's writer in one go. Nothing is sent before that, and nothing is approved over it.

use gpui_kit::Context;
use serde::{Deserialize, Serialize};

use super::actions::{Action, send_back};
use super::model::bar;
use super::page::PlanPage;
use super::parts::{Decision, Parts};
use crate::{t, tf};

/// A decision by its words. The question too: "add it or not" has the same options each time.
pub(super) type Of = (Option<String>, String);

/// The option picked for a decision.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Pick {
    pub of: Of,
    pub to: String,
    /// It was handed over, and the plan came back without it.
    pub unmet: bool,
}

impl Pick {
    fn is_for(&self, d: &Decision) -> bool {
        d.question == self.of.0 && d.choice == self.of.1
    }
}

/// The picks as the plan's writer reads them; `None` when nothing was picked.
#[must_use]
pub(super) fn note(parts: &Parts, picked: &[Pick]) -> Option<String> {
    let lines: Vec<String> = chosen(parts, picked)
        .map(|(d, to)| {
            let swap = tf!(
                "把「{}」换成「{to}」",
                "Instead of “{}”, go with “{to}”",
                d.choice
            );
            match &d.question {
                Some(q) => format!("- {q} {swap}"),
                None => format!("- {swap}"),
            }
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
fn on(d: &Decision, picked: &[Pick]) -> usize {
    picked
        .iter()
        .find(|p| p.is_for(d))
        .and_then(|p| d.sides().iter().position(|s| s.name == p.to))
        .unwrap_or(0)
}

fn chosen<'a>(
    parts: &'a Parts,
    picked: &'a [Pick],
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

    /// The plan came back. A pick it does not follow stays, and says so: dropped, the main button
    /// would approve the option the person had turned down.
    pub(super) fn came_back(&mut self) {
        let mut swaps = std::mem::take(&mut self.swaps);
        let parts = self.parts();
        swaps.retain_mut(|p| {
            p.unmet = true;
            let one = std::slice::from_ref(p);
            parts.is_some_and(|parts| chosen(parts, one).next().is_some())
        });
        self.swaps = swaps;
    }

    /// Whether the plan came back without the option picked for `d`.
    pub(super) fn unmet(&self, d: &Decision) -> bool {
        self.swaps.iter().any(|p| p.unmet && p.is_for(d))
    }

    /// Whether picks can be handed over now: a plan that waits for the person, its writer still.
    pub(super) fn can_swap(&self, cx: &Context<Self>) -> bool {
        bar(&self.data).is_some_and(|b| b.can_send_back)
            && !self.checking(cx)
            && !self.reworking(cx)
    }

    /// Option `k` of `d`; the plan's own is no change.
    pub(super) fn pick(&mut self, d: &Decision, k: usize, cx: &mut Context<Self>) {
        self.swaps.retain(|p| !p.is_for(d));
        if let Some(side) = d.sides().get(k).filter(|_| k > 0) {
            self.swaps.push(Pick {
                of: (d.question.clone(), d.choice.clone()),
                to: side.name.to_owned(),
                unmet: false,
            });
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
            .and_then(|ask| send_back(ask, &self.with_picks("")));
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
        let pick = |s: &[(&str, &str)]| -> Vec<Pick> {
            let one = |(a, b): &(&str, &str)| Pick {
                of: (None, (*a).into()),
                to: (*b).into(),
                unmet: false,
            };
            s.iter().map(one).collect()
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

    #[test]
    fn a_pick_is_for_the_decision_it_was_made_in() {
        let d = |question: &str| Decision {
            question: Some(question.into()),
            choice: "不加".into(),
            alternative: Some("加".into()),
            ..Decision::default()
        };
        let p = Parts {
            decisions: vec![d("要不要加重试？"), d("要不要加缓存？")],
            ..Parts::default()
        };
        let picked = [Pick {
            of: (Some("要不要加缓存？".into()), "不加".into()),
            to: "加".into(),
            unmet: false,
        }];
        assert_eq!(on(&p.decisions[0], &picked), 0);
        assert_eq!(
            note(&p, &picked).as_deref(),
            Some("这几个决定换一下：\n- 要不要加缓存？ 把「不加」换成「加」")
        );
    }
}
