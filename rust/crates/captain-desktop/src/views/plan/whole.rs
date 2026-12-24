//! The comment on the whole plan. Comments could only be put on selected words or a task's row, so
//! "this needs more layers" had nowhere to go (Luke 12/24). It is a comment on the top-level task,
//! and its button is always at the head of the comments.

use gpui_kit::component::Sizable as _;
use gpui_kit::prelude::*;
use gpui_kit::{Context, SharedString};

use super::comments::Draft;
use super::model::can_comment;
use super::page::PlanPage;
use crate::t;
use crate::ui::parts;

impl PlanPage {
    pub(super) fn whole_button(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        can_comment(&self.data).then(|| {
            let label: SharedString = t!("评论整份计划", "Comment on the whole plan").into();
            parts::secondary("plan-comment-whole", label, cx)
                .xsmall()
                .on_click(cx.listener(|p, _, window, cx| {
                    let root = p.data.root_id.clone();
                    p.start(Draft::Node(root), window, cx);
                }))
        })
    }
}
