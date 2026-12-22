//! What is half written on the 评测 tab, kept while its page is built again.

use gpui_kit::component::input::InputState;
use gpui_kit::{Context, Entity, Window};

use super::page::TrialPage;
use crate::ui::kept;

/// The open pick box.
#[derive(Debug, Clone)]
pub(super) struct Picked {
    trial: String,
    variant: u32,
    reason: String,
}

/// The open custom-variants form.
#[derive(Debug, Clone)]
struct Custom {
    variants: String,
    budget: String,
}

/// Where the page is with what was kept.
#[derive(Debug, Default)]
pub(super) struct Resume {
    /// The task whose words were given back.
    task: Option<String>,
    /// A pick box that waits for its trial to be read.
    pick: Option<Picked>,
}

fn keys(task: &str) -> [String; 2] {
    [
        format!("trial {task} pick"),
        format!("trial {task} variants"),
    ]
}

impl TrialPage {
    /// Gives a page built again its words back, then keeps what is open now. On each frame, since a
    /// box opens and closes in many places.
    pub(super) fn keep(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(task) = self.state.task.clone() else {
            return;
        };
        if self.resume.task.as_ref() != Some(&task) {
            let [pick, custom] = keys(&task);
            self.resume.pick = kept::get(&pick, cx);
            if let Some(c) = kept::get::<Custom>(&custom, cx) {
                self.custom = true;
                fill(&self.variants, c.variants, window, cx);
                fill(&self.budget, c.budget, window, cx);
            }
            self.resume.task = Some(task);
        }
        let shown = self.state.shown.as_ref().map(|t| &t.trial);
        if let Some(p) = self.resume.pick.take_if(|p| shown == Some(&p.trial)) {
            if self.state.start_pick(p.variant) {
                fill(&self.reason, p.reason, window, cx);
            } else {
                self.resume.pick = Some(p);
            }
        }
        self.keep_open(cx);
    }

    pub(super) fn keep_open(&self, cx: &mut Context<Self>) {
        let Some(task) = self.state.task.as_ref() else {
            return;
        };
        if self.resume.task.as_ref() != Some(task) {
            return;
        }
        let [pick, custom] = keys(task);
        if self.custom {
            let form = Custom {
                variants: self.variants.read(cx).value().to_string(),
                budget: self.budget.read(cx).value().to_string(),
            };
            kept::put(&custom, form, cx);
        } else {
            kept::forget(&custom, cx);
        }
        if let Some(p) = &self.state.picking {
            let picked = Picked {
                trial: p.trial.clone(),
                variant: p.variant,
                reason: self.reason.read(cx).value().to_string(),
            };
            kept::put(&pick, picked, cx);
        } else if self.resume.pick.is_none() {
            kept::forget(&pick, cx);
        }
    }
}

fn fill(
    input: &Entity<InputState>,
    text: String,
    window: &mut Window,
    cx: &mut Context<TrialPage>,
) {
    input.update(cx, |s, cx| s.set_value(text, window, cx));
}
