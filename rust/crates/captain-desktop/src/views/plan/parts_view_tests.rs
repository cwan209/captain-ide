//! A plan in parts on the page, over the demo's plan.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AppContext as _, Context, Entity, TestAppContext, WindowHandle, base::Root, px, size,
};

use super::page::PlanPage;
use crate::app::nav;
use crate::demo::plan;
use crate::store::Store;

pub(super) fn open_demo(
    width: f32,
    height: f32,
    cx: &mut TestAppContext,
) -> (WindowHandle<Root>, Entity<PlanPage>, Entity<Store>) {
    cx.update(gpui_kit::init);
    let shell = cx.update(|cx| nav::install(|_| plan::store(), cx));
    let mut page = None;
    let handle = cx.open_window(
        size(px(width), px(height)),
        |window, cx: &mut Context<Root>| {
            let view = cx.new(|cx| PlanPage::new(plan::ROOT, window, cx));
            page = Some(view.clone());
            Root::new(view, window, cx)
        },
    );
    cx.run_until_parked();
    (
        handle,
        page.expect("the window ran its builder"),
        shell.store,
    )
}

#[gpui_kit::test]
fn the_goal_comes_first_and_each_decision_has_its_code(cx: &mut TestAppContext) {
    let (handle, _, _) = open_demo(1200., 2400., cx);
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let top = |id: &'static str| window.find(id).bounds().top();
        let order = [
            "plan-goal",
            "plan-decision-0",
            "plan-decision-1",
            "plan-table",
            "plan-risk-0",
        ];
        assert!(order.windows(2).all(|w| top(w[0]) < top(w[1])), "in order");
        let texts = gpui_kit::base::test_support::texts(window);
        let shows = |t: &str| texts.iter().any(|x| x.text().contains(t));
        assert!(shows("retry(policy_for(method)"), "the code of decision 1");
        assert!(
            !shows("###") && !shows("**") && !shows("Alternative"),
            "{texts:?}"
        );
    })
    .unwrap();
}
