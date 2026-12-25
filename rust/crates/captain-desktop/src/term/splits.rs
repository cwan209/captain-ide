//! A terminal area split into panes (`split.rs` is the tree), drawn with gpui-kit's resizable
//! groups, whose dividers drag. ⌘D adds a pane to the right of the focused one, ⇧⌘D below it,
//! ⌘W closes the focused pane (never the last one). New panes come from the owner's factory:
//! the task page decides what a new pane shows (another run, a shell in the worktree), so with
//! no factory ⌘D does nothing.
//!
//! Closing drops the pane: a run's terminal connection detaches and its take-over is handed back
//! (`holder.rs`), a local program gets SIGHUP.

use std::collections::HashMap;

use gpui_kit::component::resizable::{h_resizable, v_resizable};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Entity, KeyDownEvent, Window, div};

use super::pane::TermPane;
use super::split::{Axis, Layout, Node, PaneId};

/// Around the panes: ⌘W is theirs there.
pub const CONTEXT: &str = "TermSplits";

/// Makes the pane a split shows; `None` declines (the owner has nothing to show).
pub type Factory = Box<dyn Fn(&mut Window, &mut Context<TermSplits>) -> Option<Entity<TermPane>>>;

/// The id of the pane the area was made with.
const FIRST: PaneId = 0;

pub struct TermSplits {
    layout: Layout,
    panes: HashMap<PaneId, Entity<TermPane>>,
    next: PaneId,
    factory: Option<Factory>,
}

impl std::fmt::Debug for TermSplits {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TermSplits")
            .field("layout", &self.layout)
            .finish_non_exhaustive()
    }
}

impl TermSplits {
    #[must_use]
    pub fn new(first: Entity<TermPane>) -> Self {
        Self {
            layout: Layout::single(FIRST),
            panes: HashMap::from([(FIRST, first)]),
            next: 1,
            factory: None,
        }
    }

    #[must_use]
    pub fn with_factory(mut self, factory: Factory) -> Self {
        self.factory = Some(factory);
        self
    }

    #[must_use]
    pub const fn layout(&self) -> &Layout {
        &self.layout
    }

    /// The panes in reading order.
    #[must_use]
    pub fn panes(&self) -> Vec<Entity<TermPane>> {
        self.layout
            .panes()
            .iter()
            .filter_map(|id| self.panes.get(id).cloned())
            .collect()
    }

    /// The panes but the first one.
    pub fn others(&self) -> impl Iterator<Item = &Entity<TermPane>> {
        self.panes
            .iter()
            .filter(|(id, _)| **id != FIRST)
            .map(|(_, p)| p)
    }

    /// Shows `pane` in the first one's place, also when that was closed; the others go on.
    pub fn set_first(&mut self, pane: Entity<TermPane>, factory: Factory, cx: &mut Context<Self>) {
        if self.panes.insert(FIRST, pane).is_none() {
            self.layout.put_first(FIRST);
        }
        self.factory = Some(factory);
        cx.notify();
    }

    /// Adds `pane` next to the focused pane (or the last one) and focuses it.
    pub fn split(
        &mut self,
        axis: Axis,
        pane: Entity<TermPane>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let at = self
            .focused(window, cx)
            .or_else(|| self.layout.panes().last().copied())
            .unwrap_or(0);
        let id = self.next;
        self.next += 1;
        if self.layout.split(at, axis, id) {
            let handle = pane.read(cx).focus_handle().clone();
            self.panes.insert(id, pane);
            window.focus(&handle, cx);
            cx.notify();
        }
    }

    /// Closes the focused pane, focusing its neighbour. The last pane stays.
    pub fn close_focused(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.focused(window, cx) else {
            return;
        };
        let next = self.layout.neighbour(id);
        if self.layout.close(id) {
            self.panes.remove(&id);
            if let Some(pane) = next.and_then(|n| self.panes.get(&n)) {
                let handle = pane.read(cx).focus_handle().clone();
                window.focus(&handle, cx);
            }
            cx.notify();
        }
    }

    /// Closes `pane` wherever the keyboard is; its neighbour gets the keys only if it had them.
    /// False when it is the last one, which stays.
    pub fn close(
        &mut self,
        pane: &Entity<TermPane>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(id) = self.panes.iter().find(|(_, p)| *p == pane).map(|(i, _)| *i) else {
            return true;
        };
        if self.focused(window, cx) == Some(id) {
            self.close_focused(window, cx);
        } else if self.layout.close(id) {
            self.panes.remove(&id);
            cx.notify();
        }
        !self.panes.contains_key(&id)
    }

    fn focused(&self, window: &Window, cx: &App) -> Option<PaneId> {
        self.panes
            .iter()
            .find(|(_, p)| p.read(cx).focus_handle().contains_focused(window, cx))
            .map(|(id, _)| *id)
    }

    fn key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        if !k.modifiers.platform {
            return;
        }
        let axis = match k.key.as_str() {
            "d" if k.modifiers.shift => Axis::Column,
            "d" => Axis::Row,
            "w" => {
                self.close_focused(window, cx);
                cx.stop_propagation();
                return;
            }
            _ => return,
        };
        cx.stop_propagation();
        let made = self.factory.as_ref().and_then(|f| f(window, cx));
        if let Some(pane) = made {
            self.split(axis, pane, window, cx);
        }
    }

    fn render_node(&self, node: &Node, path: &str) -> AnyElement {
        match node {
            Node::Pane(id) => match self.panes.get(id) {
                Some(p) => div().size_full().child(p.clone()).into_any_element(),
                None => div().into_any_element(),
            },
            Node::Split(axis, children) => {
                let group = match axis {
                    Axis::Row => h_resizable(format!("term-split{path}")),
                    Axis::Column => v_resizable(format!("term-split{path}")),
                };
                group
                    .children(
                        children
                            .iter()
                            .enumerate()
                            .map(|(i, c)| self.render_node(c, &format!("{path}-{i}"))),
                    )
                    .into_any_element()
            }
        }
    }
}

impl Render for TermSplits {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("term-splits")
            .key_context(CONTEXT)
            .size_full()
            .on_key_down(cx.listener(Self::key_down))
            .child(self.render_node(&self.layout.root, ""))
    }
}
