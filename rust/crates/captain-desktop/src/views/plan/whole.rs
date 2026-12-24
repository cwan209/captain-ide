//! The comment on the whole plan. Comments could only be put on selected words or a task's row, so
//! "this needs more layers" had nowhere to go (Luke 12/24). It is a comment on the top-level task,
//! and its button is always at the head of the list, or in its rail.

use gpui_kit::Context;
use gpui_kit::component::Sizable as _;
use gpui_kit::prelude::*;

use super::comments::Draft;
use super::model::can_comment;
use super::page::PlanPage;
use crate::t;
use crate::ui::parts;

impl PlanPage {
    pub(super) fn whole_button(
        &self,
        label: &'static str,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        can_comment(&self.data).then(|| {
            parts::secondary("plan-comment-whole", label, cx)
                .xsmall()
                .tooltip(t!("评论整份计划", "Comment on the whole plan"))
                .on_click(cx.listener(|p, _, window, cx| {
                    let root = p.data.root_id.clone();
                    p.start(Draft::Node(root), window, cx);
                }))
        })
    }
}
