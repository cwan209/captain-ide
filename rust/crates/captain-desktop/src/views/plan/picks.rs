//! What the person picked on the page and did not hand over yet. It outlives the page like the words
//! in its boxes (`ui/kept.rs`): without it the page built again after a language switch, or after
//! eight others were opened, said 批准 over the options the person had turned down (HS131, 12/24).

use gpui_kit::Context;
use serde::{Deserialize, Serialize};

use super::page::PlanPage;
use super::swaps::Pick;
use crate::ui::kept;

#[derive(Default, PartialEq, Serialize, Deserialize)]
struct Picks {
    swaps: Vec<Pick>,
    down: Vec<String>,
    /// The review they were handed over with: the plan that comes back is another one.
    handed: Option<String>,
}

fn key(task: &str) -> String {
    format!("plan {task} picks")
}

impl PlanPage {
    pub(super) fn keep_picks(&self, cx: &mut Context<Self>) {
        let key = key(&self.task);
        if self.swaps.is_empty() && self.down.is_empty() {
            if kept::has(&key, cx) {
                kept::forget(&key, cx);
            }
            return;
        }
        let picks = Picks {
            swaps: self.swaps.clone(),
            down: self.down.clone(),
            handed: self.handed.clone(),
        };
        if let Ok(text) = serde_json::to_string(&picks) {
            kept::put(&key, text, cx);
        }
    }

    pub(super) fn pick_up(&mut self, cx: &mut Context<Self>) {
        let kept = kept::get::<String>(&key(&self.task), cx);
        let Some(picks) = kept.and_then(|t| serde_json::from_str::<Picks>(&t).ok()) else {
            return;
        };
        self.swaps = picks.swaps;
        self.down = picks.down;
        self.handed = picks.handed;
        self.show_down(cx);
    }
}
