//! `@` in Captain's input box: a list above it of tasks and pull requests to name (Luke 12/22).
//! What is picked stands in the box as a chip and is sent as a link ([`mention`]).
//!
//! `@` is ordinary text too, so the list opens only while something matches, Esc closes it,
//! and Enter picks only once the person typed a name or moved in the list. While a Chinese
//! input method is composing, every key is its own.

use gpui_kit::component::input::{
    Enter, Escape, IndentInline, InlineToken, InlineTokenContext, InputContent, InputToken,
    MoveDown, MoveUp, TextareaState,
};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Div, Entity, Focusable as _, SharedString, Subscription, TestSupportExt as _,
    Window, deferred, div, px,
};
use serde_json::json;

use captain_client::CallOptions;

use super::mention::{self, Target};
use super::refs;
use crate::store::Store;
use crate::tf;
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::views::status::Status;

/// Leads a pull request in the list and in its chip, where a task has its state's shape.
const PR: &str = "PR";

#[allow(missing_debug_implementations)] // holds entities
pub struct Picker {
    store: Entity<Store>,
    input: Entity<TextareaState>,
    /// What the list shows; empty when it is closed.
    found: Vec<Target>,
    /// How many more there are than the list has room for.
    more: usize,
    typed: String,
    selected: usize,
    /// The person went up or down in the list.
    moved: bool,
    /// Where the `@` is that Esc closed the list of.
    closed: Option<usize>,
    prs: Vec<Target>,
    /// The store's count of artifact events the pull requests were read at.
    prs_at: Option<u64>,
    _subs: [Subscription; 1],
}

impl Picker {
    pub fn new(store: Entity<Store>, input: Entity<TextareaState>, cx: &mut Context<Self>) -> Self {
        let subs = [cx.observe(&input, |this, _, cx| this.look(cx))];
        Self {
            store,
            input,
            found: Vec::new(),
            more: 0,
            typed: String::new(),
            selected: 0,
            moved: false,
            closed: None,
            prs: Vec::new(),
            prs_at: None,
            _subs: subs,
        }
    }

    #[must_use]
    pub fn is_open(&self) -> bool {
        !self.found.is_empty()
    }

    /// Follows the box: its text, its cursor and its input method.
    fn look(&mut self, cx: &mut Context<Self>) {
        let input = self.input.read(cx);
        let value = input.value();
        let query = mention::query(&value, input.cursor());
        let query = query.filter(|_| !input.is_composing() && input.selected_range().is_empty());
        let Some((range, typed)) = query else {
            if !input.is_composing() {
                self.closed = None;
            }
            return self.close(cx);
        };
        if self.closed == Some(range.start) {
            return;
        }
        self.closed = None;
        if self.found.is_empty() || self.typed != typed {
            self.selected = 0;
            self.moved = false;
            typed.clone_into(&mut self.typed);
        }
        self.read_prs(cx);
        let mut found = mention::find(self.store.read(cx).data(), &self.prs, &self.typed);
        let more = found.len().saturating_sub(mention::MAX);
        found.truncate(mention::MAX);
        if found != self.found || more != self.more {
            self.found = found;
            self.more = more;
            cx.notify();
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if !self.found.is_empty() {
            self.found.clear();
            cx.notify();
        }
    }

    /// Reads the pull requests when there is news about them since the last read.
    fn read_prs(&mut self, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let at = store.data().news("artifact");
        if self.prs_at == Some(at) {
            return;
        }
        self.prs_at = Some(at);
        let params = json!({"kind": "pr"});
        let task = store.call("artifact.list", &params, &CallOptions::default(), cx);
        cx.spawn(async move |this, cx| {
            let reply = task.await;
            let _ = this.update(cx, |this, cx| match reply {
                Ok(v) => {
                    this.prs = mention::prs(&v, this.store.read(cx).data());
                    this.look(cx);
                }
                // Asked again at the next `@`; the tasks are there without it.
                Err(_) => this.prs_at = None,
            });
        })
        .detach();
    }

    fn step(&mut self, down: bool, cx: &mut Context<Self>) {
        let n = self.found.len();
        self.selected = (self.selected + if down { 1 } else { n - 1 }) % n;
        self.moved = true;
        cx.notify();
    }

    /// Puts the chip where the `@…` was.
    fn pick(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.found.get(i).cloned() else {
            return;
        };
        self.close(cx);
        self.input.update(cx, |s, cx| {
            let (value, cursor) = (s.value(), s.cursor());
            let Some((range, _)) = mention::query(&value, cursor) else {
                return;
            };
            let end = range.start + target.link().len();
            if s.replace_range_with_token(
                range,
                chip(&target.label, &target.url, target.link()),
                window,
                cx,
            )
            .is_err()
            {
                return;
            }
            s.set_selections(vec![(end..end, false)], cx);
            s.focus(window, cx);
        });
    }

    /// The box with the list above it, the list's keys taken before the box sees them.
    pub fn around(this: &Entity<Self>, input: impl IntoElement) -> Div {
        let keys = |f: fn(&mut Self, &mut Window, &mut Context<Self>) -> bool| {
            let this = this.clone();
            move |window: &mut Window, cx: &mut gpui_kit::App| {
                if this.update(cx, |p, cx| p.is_open() && f(p, window, cx)) {
                    cx.stop_propagation();
                }
            }
        };
        let up = keys(|p, _, cx| {
            p.step(false, cx);
            true
        });
        let down = keys(|p, _, cx| {
            p.step(true, cx);
            true
        });
        let esc = keys(|p, _, cx| {
            let input = p.input.read(cx);
            p.closed = mention::query(&input.value(), input.cursor()).map(|(r, _)| r.start);
            p.close(cx);
            true
        });
        let tab = keys(|p, window, cx| {
            p.pick(p.selected, window, cx);
            true
        });
        // A bare `@` and Enter is a message that ends in `@`.
        let enter = keys(|p, window, cx| {
            let meant = p.moved || !p.typed.is_empty();
            if meant {
                p.pick(p.selected, window, cx);
            }
            meant
        });
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .capture_action(move |_: &MoveUp, w, cx| up(w, cx))
            .capture_action(move |_: &MoveDown, w, cx| down(w, cx))
            .capture_action(move |_: &Escape, w, cx| esc(w, cx))
            .capture_action(move |_: &IndentInline, w, cx| tab(w, cx))
            .capture_action(move |a: &Enter, w, cx| {
                if !a.shift && !a.secondary {
                    enter(w, cx);
                }
            })
            .child(input.into_any_element())
            .child(this.clone())
    }

    fn row(&self, i: usize, t: &Target, cx: &Context<Self>) -> AnyElement {
        let muted = Tone::Muted.hsla(cx);
        let (mark, tone, state) = match t.status {
            Some(s) => (s.shape(), s.tone().hsla(cx), s.label()),
            None => (PR, muted, PR),
        };
        parts::row(
            SharedString::from(format!("captain-at-{i}")),
            i == self.selected,
            cx,
        )
        .test_support()
        .aria_label(SharedString::from(tf!("{} {}", "{} {}", state, t.label)))
        .aria_selected(i == self.selected)
        .text_sm()
        .child(div().flex_none().text_color(tone).child(mark))
        .child(div().min_w_0().truncate().child(t.label.clone()))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(muted)
                .child(t.of.clone()),
        )
        .on_click(cx.listener(move |this, _, window, cx| this.pick(i, window, cx)))
        .into_any_element()
    }
}

/// A chip in the box: shows `label`, is `text` in the message.
fn chip(label: &str, url: &str, text: String) -> InlineToken {
    InlineToken::new(url.to_owned(), text).with_label(label.to_owned())
}

/// Draws a chip: led by its task's state as it is now, or `PR`, and clearly not text.
pub fn token(
    store: &Entity<Store>,
) -> impl Fn(&InlineTokenContext, &mut Window, &mut App) -> Div + use<> {
    let store = store.clone();
    move |c, _, cx| {
        let d = store.read(cx).data();
        let id = refs::task_id(c.token().id());
        let mark = id.map_or(Some(PR), |id| {
            let id = refs::full_id(id, d.nodes.iter().map(|n| n.id.as_str()))?;
            Some(Status::of(d, d.node(id)?).shape())
        });
        let label = c.token().label();
        let label = mark.map_or_else(|| label.to_string(), |m| format!("{m} {label}"));
        let blue = Tone::Series(0).hsla(cx);
        let fill = if c.is_selected() { 0.4 } else { 0.18 };
        // Lower than the line, so that chips on two lines do not touch; a little narrower than the
        // row, or a long one leaves an empty line in front of it. The gap is for two in a row.
        h_flex().h(c.line_height()).px(px(1.5)).child(
            InputToken::label(label)
                .h(c.line_height() - px(4.))
                .max_w((c.available_width() - px(12.)).max(px(60.)))
                .bg(blue.opacity(fill))
                .border_color(blue.opacity(0.6)),
        )
    }
}

/// A message back in the box, its links chips again.
#[must_use]
pub fn content(text: &str) -> InputContent {
    let mut out = InputContent::new(text.to_owned());
    for l in mention::links(text) {
        let token = chip(&l.label, l.url, text[l.range.clone()].to_owned());
        // One that cannot be a chip stays as text.
        if let Ok(with) = out.clone().with_token(l.range, token) {
            out = with;
        }
    }
    out
}

impl Render for Picker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.input.read(cx).focus_handle(cx).is_focused(window);
        let open = focused && self.is_open();
        div().absolute().left_0().right_0().top_0().when(open, |d| {
            let rows: Vec<_> = self
                .found
                .iter()
                .enumerate()
                .map(|(i, t)| self.row(i, t, cx))
                .collect();
            let muted = Tone::Muted.hsla(cx);
            let more = (self.more > 0).then(|| {
                let text = SharedString::from(tf!(
                    "还有 {} 个，打几个字来找",
                    "{} more; type to find them",
                    self.more
                ));
                div()
                    .id("captain-at-more")
                    .test_support()
                    .aria_label(text.clone())
                    .px_2()
                    .py_1()
                    .text_xs()
                    .text_color(muted)
                    .child(text)
            });
            d.child(deferred(
                h_flex()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .w_full()
                    .pb_1()
                    .child(
                        v_flex()
                            .id("captain-at")
                            .test_support()
                            .occlude()
                            .w_full()
                            .p_1()
                            .rounded_lg()
                            .border_1()
                            .border_color(muted.opacity(0.5))
                            .bg(Tone::Background.hsla(cx))
                            .shadow_lg()
                            .children(rows)
                            .children(more),
                    ),
            ))
        })
    }
}
