//! The code tab while an agent works. Captain hears of a commit when the agent's turn ends, and of
//! an edit never, so a long turn left the open page on what it was at the start (12/23).

use std::time::Duration;

use gpui_kit::prelude::*;

use super::view::CodeView;
use crate::app::nav;
use crate::app::routes::{Route, TaskTab};
use crate::store::model::Data;
use crate::views::task::menu::subtree_live_runs;

/// How often the list is asked for again while someone looks at it and an agent works.
pub const WORKING_RELOAD: Duration = Duration::from_secs(5);

/// Looks for which a selection keeps the open file as it is: long enough to copy it, not so long
/// that a forgotten one leaves an old file on screen.
const HELD: u8 = 12;

/// Whether an agent is in a turn on `task` or on something under it.
fn working(d: &Data, task: &str) -> bool {
    d.node(task)
        .is_some_and(|n| subtree_live_runs(d, n).iter().any(|r| r.at_work()))
}

impl CodeView {
    /// The next look starts once the last answer is in: a slow repository is never asked twice.
    /// One more follows the end of the work, for what was written since the last look.
    pub(super) fn keep_current(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let (mut last, mut held) = (false, 0);
            loop {
                cx.background_executor().timer(WORKING_RELOAD).await;
                let look = this.update(cx, |this, cx| {
                    let now = working(nav::store(cx).read(cx).data(), this.task());
                    let seen = matches!(
                        nav::navigator(cx).read(cx).current(),
                        Route::Task {
                            tab: TaskTab::Code,
                            ..
                        }
                    );
                    if seen && !this.asking() && (now || last) {
                        held = if this.has_selection(cx) && held < HELD {
                            held + 1
                        } else {
                            0
                        };
                        last = now || held > 0;
                        this.relist(held == 0, cx);
                    }
                });
                if look.is_err() {
                    return;
                }
            }
        })
        .detach();
    }
}
