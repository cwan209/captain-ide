//! The conversation as a list that lays out only the messages in view: laying out all 100 took
//! two thirds of the main thread in a window redrawn at 60 Hz (12/22). It stays on the newest
//! message until the person scrolls up to read, and goes on with it once they are back at the end.

use std::collections::HashSet;
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::component::message_scroller::{MessageScroller, MessageScrollerState};
use gpui_kit::component::text::TextViewState;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, DispatchPhase, Entity, EntityId, ScrollEvent, StyleRefinement, Subscription,
    TestSupportExt as _, canvas, div, px,
};

use super::bubbles::Shown;
use super::chat::{Line, Who};
use super::still::Still;
use super::view::CaptainPanel;
use crate::t;

/// About a message of two lines: how much the scrollbar counts for one not laid out yet.
const GUESS: f32 = 80.;

/// A message as the list shows it.
#[derive(Debug)]
pub struct Row {
    pub line: Line,
    pub md: Entity<TextViewState>,
    /// The marks from the other side.
    pub marks: Vec<&'static str>,
    /// Which run of messages from one side it is in, and whether it begins it.
    pub run: usize,
    pub first: bool,
}

/// Numbers the runs of messages from one side.
#[must_use]
pub fn rows(
    messages: impl IntoIterator<Item = (Line, Entity<TextViewState>, Vec<&'static str>)>,
) -> Rc<[Row]> {
    let mut last: Option<(Who, usize)> = None;
    messages
        .into_iter()
        .map(|(line, md, marks)| {
            let first = last.is_none_or(|(who, _)| who != line.who);
            let run = last.map_or(0, |(_, run)| run + usize::from(first));
            last = Some((line.who, run));
            Row {
                line,
                md,
                marks,
                run,
                first,
            }
        })
        .collect()
}

#[allow(missing_debug_implementations)] // holds an entity's state without one
pub struct List {
    state: Entity<MessageScrollerState>,
    /// The items the state counts, by their Markdown, which stays with a message from one read of
    /// the history to the next; `None` is Captain's empty bubble.
    items: Vec<Option<EntityId>>,
    still: Still,
    /// The way back to the newest message comes and goes with the scrolling.
    _scrolled: Subscription,
}

impl List {
    pub fn new(cx: &mut Context<CaptainPanel>) -> Self {
        let state =
            cx.new(|cx| MessageScrollerState::new(0, cx).with_uniform_item_height(px(GUESS)));
        Self {
            _scrolled: cx.observe(&state, |_, _, cx| cx.notify()),
            state,
            items: Vec::new(),
            still: Still::default(),
        }
    }

    pub fn still(&self) -> Still {
        self.still.clone()
    }

    /// Back to the newest message, and on with it.
    pub fn to_end(&self, cx: &mut Context<CaptainPanel>) {
        self.state.update(cx, MessageScrollerState::scroll_to_end);
    }

    /// Tells the state which items came and went, so the ones in view stay where they are.
    pub fn sync(&mut self, rows: &[Row], thinking: bool, cx: &mut Context<CaptainPanel>) {
        let items = rows.iter().map(|r| Some(r.md.entity_id()));
        let items: Vec<_> = items.chain(thinking.then_some(None)).collect();
        if items == self.items {
            return;
        }
        // The first read of the history is the person opening the chat.
        if !self.items.is_empty() {
            let kept: HashSet<u64> = items.iter().flatten().map(|i| i.as_u64()).collect();
            let now = cx.background_executor().now();
            self.still.news(now, |m| kept.contains(&m));
        }
        // A page that moved on lost messages at one end and got some at the other: two changes,
        // or everything in between would count as new.
        let place = |of: Option<&Option<EntityId>>, all: &[Option<EntityId>]| {
            of.and_then(|item| all.iter().position(|i| i == item))
        };
        if let Some(gone) = place(items.first(), &self.items) {
            self.replace(0..gone, &[], cx);
        } else if let Some(came) = place(self.items.first(), &items) {
            self.replace(0..0, &items[..came], cx);
        }
        let same = |(a, b): &(&Option<EntityId>, &Option<EntityId>)| a == b;
        let start = self.items.iter().zip(&items).take_while(same).count();
        let (old, new) = (&self.items[start..], &items[start..]);
        let end = old.iter().rev().zip(new.iter().rev());
        let end = end.take_while(same).count();
        let old = start..self.items.len() - end;
        self.replace(old, &new[..new.len() - end], cx);
    }

    fn replace(
        &mut self,
        old: Range<usize>,
        new: &[Option<EntityId>],
        cx: &mut Context<CaptainPanel>,
    ) {
        if old.is_empty() && new.is_empty() {
            return;
        }
        self.state
            .update(cx, |s, cx| s.splice(old.clone(), new.len(), cx));
        self.items.splice(old, new.iter().copied());
    }

    pub fn render(&self, shown: Shown) -> AnyElement {
        let still = self.still();
        div()
            .id("captain-chat")
            .test_support()
            .flex_1()
            .min_h_0()
            // Before the list, which keeps the wheel to itself.
            .child(
                canvas(
                    |_, _, _| {},
                    move |_, (), window, _| {
                        window.on_mouse_event(move |_: &ScrollEvent, phase, _, cx| {
                            if phase == DispatchPhase::Capture {
                                still.wheel(cx.background_executor().now());
                            }
                        });
                    },
                )
                .absolute()
                .size_0(),
            )
            .child(
                MessageScroller::new("captain-list", self.state.clone(), move |i, window, cx| {
                    shown.item(i, window, cx)
                })
                .with_jump_button_label(t!("回到最新", "Jump to latest"))
                .with_jump_button_transition(Duration::ZERO)
                // Else the click also opens the diagram or picture that lies under the button.
                .with_jump_button_renderer(InteractiveElement::block_mouse_except_scroll)
                // The space between messages depends on who wrote them: the items bring it.
                .with_row_style(StyleRefinement::default().pb(px(0.)))
                .with_list_style(StyleRefinement::default().p(px(12.))),
            )
            .into_any_element()
    }
}
