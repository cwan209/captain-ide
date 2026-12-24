//! Picks that did not reach the daemon yet. They outlive the page and the app like the words in its
//! boxes (`ui/kept.rs`): without that the page built again after a language switch, or after eight
//! others were opened, said 批准 over the options the person had turned down (HS131, 12/24).

use gpui_kit::Context;

use super::page::PlanPage;
use super::swaps::Pick;
use crate::ui::kept;

fn key(task: &str) -> String {
    format!("plan {task} unsent picks")
}

impl PlanPage {
    pub(super) fn keep_picks(&self, cx: &mut Context<Self>) {
        let key = key(&self.task);
        if self.picks.is_empty() {
            if kept::has(&key, cx) {
                kept::forget(&key, cx);
            }
            return;
        }
        if let Ok(text) = serde_json::to_string(&self.picks) {
            kept::put(&key, text, cx);
        }
    }

    pub(super) fn pick_up(&mut self, cx: &mut Context<Self>) {
        let kept = kept::get::<String>(&key(&self.task), cx);
        self.picks = kept
            .and_then(|t| serde_json::from_str::<Vec<Pick>>(&t).ok())
            .unwrap_or_default();
    }
}
