//! The plan tree beside the document: batches, plan-time facts (never run state, #162), open
//! comment counts, and shapes instead of colours for option / draft / approved. Right-click a node
//! for comment / split / model / effort / pick / delete; drag a node onto another to move it.

use std::rc::Rc;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Pixels, SharedString, TestSupportExt as _, Window, div, px,
};

use super::actions::{check, pick};
use super::comments::Draft;
use super::data::PlanNode;
use super::edits::{Setting, delete, reparent, set};
use super::model::{Row, rows};
use super::page::PlanPage;
use crate::ui::menu::{Menu, MenuExt as _, Pick};
use crate::ui::tone::Tone;
use crate::{t, tf};

const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// What a node drag carries, and the chip that follows the pointer.
#[derive(Debug, Clone)]
pub struct Dragged {
    id: String,
    title: SharedString,
}

impl Render for Dragged {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(Tone::Border.hsla(cx))
            .bg(Tone::Surface.hsla(cx))
            .text_sm()
            .child(self.title.clone())
    }
}

impl PlanPage {
    pub(super) fn outline(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = Tone::Muted.hsla(cx);
        v_flex()
            .id("plan-tree")
            .gap_1()
            .pt_3()
            .border_t_1()
            .border_color(Tone::Border.hsla(cx))
            .child(
                div()
                    .text_sm()
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .child(t!("计划树", "Plan tree")),
            )
            .children(rows(&self.data).into_iter().map(|r| {
                v_flex()
                    .children(r.batch.clone().map(|b| {
                        div()
                            .pl(indent(r.depth))
                            .text_xs()
                            .text_color(muted)
                            .child(b)
                    }))
                    .child(self.node_row(&r, cx))
                    .children((!r.facts.is_empty()).then(|| {
                        div()
                            .pl(indent(r.depth) + px(20.))
                            .text_xs()
                            .text_color(muted)
                            .child(r.facts)
                    }))
            }))
    }

    fn node_row(&self, r: &Row, cx: &mut Context<Self>) -> AnyElement {
        let node = self.data.node(&r.id).cloned();
        let dragged = Dragged {
            id: r.id.clone(),
            title: SharedString::from(r.title.clone()),
        };
        let this = cx.entity().downgrade();
        let onto = r.id.clone();
        let row = h_flex()
            .id(SharedString::from(format!("plan-node-{}", r.id)))
            .test_support()
            .aria_label(SharedString::from(r.title.clone()))
            .pl(indent(r.depth))
            .gap_2()
            .text_sm()
            .rounded_sm()
            // Shapes, not colours: ◇ an option, ○ a draft, ● approved.
            .child(if r.option {
                "◇"
            } else if r.draft {
                "○"
            } else {
                "●"
            })
            .child(div().flex_1().child(r.title.clone()))
            .children((r.open_comments > 0).then(|| {
                div()
                    .text_xs()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(format!("💬{}", r.open_comments))
            }))
            .on_drag(dragged, |d, _, _, cx| cx.new(|_| d.clone()))
            .drag_over::<Dragged>(|s, _, _, cx| s.bg(Tone::Selected.hsla(cx)))
            .on_drop(move |d: &Dragged, _, cx| {
                let _ = this.update(cx, |p, cx| p.dropped(&d.id, &onto, cx));
            });
        match node {
            Some(n) => {
                let (menu, pick) = Self::node_menu(n, cx);
                row.captain_menu(Rc::new(menu), pick).into_any_element()
            }
            None => row.into_any_element(),
        }
    }

    fn node_menu(n: PlanNode, cx: &mut Context<Self>) -> (Menu, Pick) {
        let menu = Menu::new()
            .item(
                "node-comment",
                t!("评论这个节点", "Comment on this node"),
                Some('c'),
            )
            .item("node-split", t!("加子任务", "Add subtask"), Some('a'))
            .separator()
            .item("model-haiku", t!("模型 haiku", "Model haiku"), Some('1'))
            .item("model-sonnet", t!("模型 sonnet", "Model sonnet"), Some('2'))
            .item("model-opus", t!("模型 opus", "Model opus"), Some('3'))
            .item("model-default", t!("模型 默认", "Model default"), Some('0'))
            .item(
                "effort",
                format!(
                    "effort → {}",
                    next_effort(n.effort.as_deref()).unwrap_or(t!("默认", "default"))
                ),
                Some('e'),
            )
            .separator()
            .item(
                "node-check",
                t!("检查这个拆分", "Check this split"),
                Some('k'),
            )
            .item("node-pick", t!("选这个方案", "Pick this option"), Some('p'))
            .disabled(!n.is_option)
            .item("node-delete", t!("删除", "Delete"), Some('d'))
            .confirm(tf!("确定要删除「{}」吗？", "Delete “{}”?", n.title));
        let this = cx.entity().downgrade();
        let pick: Pick = Rc::new(move |which, window: &mut Window, cx: &mut App| {
            let n = n.clone();
            let _ = this.update(cx, |p, cx| {
                let a = match which {
                    "node-comment" => return p.start(Draft::Node(n.id), window, cx),
                    "node-split" => return p.start(Draft::Split(n.id), window, cx),
                    "model-haiku" => set(&n, Setting::Model, Some("haiku")),
                    "model-sonnet" => set(&n, Setting::Model, Some("sonnet")),
                    "model-opus" => set(&n, Setting::Model, Some("opus")),
                    "model-default" => set(&n, Setting::Model, None),
                    "effort" => set(&n, Setting::Effort, next_effort(n.effort.as_deref())),
                    "node-check" => check(p.split_of(&n)),
                    "node-pick" => match pick(&n) {
                        Some(a) => a,
                        None => return,
                    },
                    // The menu already asked again.
                    _ => {
                        let mut a = delete(&n);
                        a.call.confirmed = true;
                        a
                    }
                };
                p.run(a, cx);
            });
        });
        (menu, pick)
    }

    /// K (#109) checks the split under a node, or its parent's split for a leaf, as the TUI does.
    fn split_of<'a>(&'a self, n: &'a PlanNode) -> &'a PlanNode {
        let leaf = !self
            .data
            .nodes
            .iter()
            .any(|c| c.parent_id.as_deref() == Some(&n.id));
        let parent = n.parent_id.as_deref().and_then(|id| self.data.node(id));
        match parent {
            Some(up) if leaf => up,
            _ => n,
        }
    }

    fn dropped(&mut self, moving: &str, onto: &str, cx: &mut Context<Self>) {
        let (Some(m), Some(o)) = (self.data.node(moving), self.data.node(onto)) else {
            return;
        };
        match reparent(&self.data, m, o) {
            Ok(a) => self.run(a, cx),
            Err(why) => {
                self.notice = Some((why, true));
                cx.notify();
            }
        }
    }
}

/// The effort a press of E sets: the next level, wrapping back to the default after `max`.
fn next_effort(now: Option<&str>) -> Option<&'static str> {
    match now.and_then(|e| EFFORTS.iter().position(|x| *x == e)) {
        None => Some(EFFORTS[0]),
        Some(i) => EFFORTS.get(i + 1).copied(),
    }
}

fn indent(depth: usize) -> Pixels {
    px(16. * f32::from(u16::try_from(depth).unwrap_or(u16::MAX)))
}
