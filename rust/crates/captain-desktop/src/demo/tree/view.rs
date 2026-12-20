//! The task tree view: connector lines painted on a canvas, nodes as real elements so they get
//! hit testing, right-click menus and driver selectors (`id:node-<task id>`).
use gpui_kit::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, PathBuilder, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window,
    canvas,
    component::{
        ActiveTheme as _, h_flex,
        menu::{ContextMenuExt as _, PopupMenuItem},
        v_flex,
    },
    div, point,
    prelude::*,
    px,
};

use super::{
    edit,
    layout::{Metrics, NodeState, Rect, Tone, TreeNode, layout},
};
use crate::demo::{sample, tone};

#[derive(Debug)]
pub struct TreePanel {
    nodes: Vec<TreeNode>,
    selected: Option<usize>,
    status: SharedString,
}

/// What a node's right-click menu can do.
#[derive(Clone, Copy, Debug)]
enum Verb {
    Open,
    Split,
    Delete,
}

impl TreePanel {
    #[must_use]
    pub fn new() -> Self {
        Self {
            nodes: sample::tree(),
            selected: None,
            status: "右键节点：打开 / 拆分 / 删除".into(),
        }
    }

    #[must_use]
    pub fn nodes(&self) -> &[TreeNode] {
        &self.nodes
    }

    fn apply(&mut self, at: usize, verb: Verb, cx: &mut Context<Self>) {
        let Some(title) = self.nodes.get(at).map(|n| n.title.clone()) else {
            return;
        };
        self.status = match verb {
            Verb::Open => {
                self.selected = Some(at);
                format!("打开：{title}")
            }
            Verb::Split => match edit::add_child(&mut self.nodes, at, "新子任务") {
                Some(child) => {
                    self.selected = Some(child);
                    format!("已拆分：{title} 下加了一个草稿子任务")
                }
                None => "拆分失败".to_owned(),
            },
            Verb::Delete => {
                let n = edit::remove_subtree(&mut self.nodes, at);
                self.selected = None;
                format!("已删除：{title}（共 {n} 个）")
            }
        }
        .into();
        cx.notify();
    }

    fn node(&self, i: usize, node: &TreeNode, r: Rect, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let tone = node.state.tone();
        let accent = tone::accent(tone, cx);
        let selected = self.selected == Some(i);
        let this = cx.entity().downgrade();
        let mark = match node.state {
            NodeState::Done => "✓",
            NodeState::NeedsYou => "!",
            NodeState::Running => "●",
            NodeState::Todo => "○",
            NodeState::Draft => "◌",
        };
        v_flex()
            .id(SharedString::from(format!("node-{}", node.id)))
            .test_support()
            .aria_label(SharedString::from(format!(
                "{} {}",
                node.title,
                node.state.label()
            )))
            .absolute()
            .left(px(r.x))
            .top(px(r.y))
            .w(px(r.w))
            .h(px(r.h))
            .px_2()
            .py_1()
            .gap_0p5()
            .rounded(theme.radius)
            .bg(theme.background)
            .border_1()
            .when(
                node.state == NodeState::Draft,
                gpui_kit::Styled::border_dashed,
            )
            .border_color(if tone == Tone::Neutral {
                theme.border
            } else {
                accent
            })
            .when(selected, |d| d.border_2().border_color(theme.foreground))
            .on_click(cx.listener(move |this, _, _, cx| this.apply(i, Verb::Open, cx)))
            .child(
                h_flex()
                    .gap_1()
                    .child(div().text_color(accent).child(mark))
                    .child(div().text_sm().truncate().child(node.title.clone())),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(if tone == Tone::Neutral {
                        theme.muted_foreground
                    } else {
                        accent
                    })
                    .child(node.state.label()),
            )
            .context_menu(move |menu, _, _| {
                let item = |label: &str, verb: Verb| {
                    let this = this.clone();
                    PopupMenuItem::new(SharedString::from(label.to_owned())).on_click(
                        move |_, _, cx| {
                            let _ = this.update(cx, |p, cx| p.apply(i, verb, cx));
                        },
                    )
                };
                menu.item(item("打开", Verb::Open))
                    .item(item("拆分出子任务", Verb::Split))
                    .separator()
                    .item(item("删除", Verb::Delete))
            })
    }
}

impl Default for TreePanel {
    fn default() -> Self {
        Self::new()
    }
}

impl Render for TreePanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = layout(&self.nodes, Metrics::default());
        let line = cx.theme().muted_foreground.opacity(0.6);
        let edges = l.edges.clone();
        let nodes = self.nodes.clone();
        let mut boxes = Vec::with_capacity(nodes.len());
        for (i, n) in nodes.iter().enumerate() {
            boxes.push(self.node(i, n, l.boxes[i], cx).into_any_element());
        }
        v_flex()
            .size_full()
            .child(
                div()
                    .id("tree-status")
                    .test_support()
                    .aria_label(self.status.clone())
                    .px_4()
                    .py_2()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(self.status.clone()),
            )
            .child(
                div().id("tree-scroll").flex_1().overflow_scroll().child(
                    div()
                        .id("tree-canvas")
                        .relative()
                        .w(px(l.width))
                        .h(px(l.height))
                        .child(
                            canvas(
                                |_, _, _| (),
                                move |bounds, (), window, _| {
                                    for (_, pts) in &edges {
                                        let mut b = PathBuilder::stroke(px(1.5));
                                        let at = |(x, y): (f32, f32)| {
                                            bounds.origin + point(px(x), px(y))
                                        };
                                        b.move_to(at(pts[0]));
                                        for &p in &pts[1..] {
                                            b.line_to(at(p));
                                        }
                                        if let Ok(path) = b.build() {
                                            window.paint_path(path, line);
                                        }
                                    }
                                },
                            )
                            .absolute()
                            .size_full(),
                        )
                        .children(boxes),
                ),
            )
    }
}
