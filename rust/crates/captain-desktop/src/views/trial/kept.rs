//! The half-written custom-variants form on the 评测 tab, kept while its page is built again.

use gpui_kit::component::input::InputState;
use gpui_kit::{Context, Entity, Window};

use super::page::TrialPage;
use crate::ui::kept;

/// The open custom-variants form.
#[derive(Debug, Clone)]
struct Custom {
    variants: String,
    budget: String,
}

fn key(task: &str) -> String {
    format!("trial {task} variants")
}

impl TrialPage {
    /// Gives a page built again its words back, then keeps what is open now. On each frame, since
    /// the form opens and closes in many places.
    pub(super) fn keep(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(task) = self.state.task.clone() else {
            return;
        };
        if self.resumed.as_ref() != Some(&task) {
            if let Some(c) = kept::get::<Custom>(&key(&task), cx) {
                self.custom = true;
                fill(&self.variants, c.variants, window, cx);
                fill(&self.budget, c.budget, window, cx);
            }
            self.form_error = None;
            self.resumed = Some(task);
        }
        self.keep_open(cx);
    }

    pub(super) fn keep_open(&self, cx: &mut Context<Self>) {
        let Some(task) = self.state.task.as_ref() else {
            return;
        };
        if self.resumed.as_ref() != Some(task) {
            return;
        }
        if self.custom {
            let form = Custom {
                variants: self.variants.read(cx).value().to_string(),
                budget: self.budget.read(cx).value().to_string(),
            };
            kept::put(&key(task), form, cx);
        } else {
            kept::forget(&key(task), cx);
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
