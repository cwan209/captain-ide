//! The conversation as chat bubbles (Luke 12/21: "说话要有泡泡、泡泡框组"): the person's on the
//! right, Captain's on the left, a run of messages from one side under one name. While Captain
//! works, an empty Captain bubble with a spinner stands where its answer will come ("loading 时候
//! 有一个空的 message，然后上面再转"), not a mark on the person's own message.

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::bubble::{Bubble, BubbleContent, BubbleGroup, BubbleVariant};
use gpui_kit::component::message::MessageAlignment;
use gpui_kit::component::shimmer::ShimmerText;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::text::TextViewState;
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Entity, SharedString, TestSupportExt as _, base::text::TextView, div, relative,
};

use super::chat::{self, Line, STAMP_GAP_SECS, Who};
use super::rich;
use super::run_block::{self, OnRun};
use crate::ui::tone::Tone;
use crate::{t, tf};

/// The bubbles, grouped by sender, oldest first; with `thinking`, Captain's empty bubble last.
pub fn conversation(
    shown: &[&(Line, Entity<TextViewState>)],
    thinking: bool,
    on_run: &OnRun,
    cx: &App,
) -> Vec<AnyElement> {
    let now = now_secs();
    // Sender, time of its first message, bubbles. A pause of more than STAMP_GAP_SECS starts a
    // new group, so each stretch of talk has its own time.
    let mut groups: Vec<(Who, Option<i64>, Vec<AnyElement>)> = Vec::new();
    let mut last_at: Option<i64> = None;
    for (i, (line, md)) in shown.iter().map(|m| (&m.0, &m.1)).enumerate() {
        let bubble = message(i, line, md, on_run, cx);
        // The person's message on its way has no time yet: it is now.
        let at = line.at.unwrap_or(now);
        let paused = last_at.is_some_and(|l| at - l > STAMP_GAP_SECS);
        last_at = Some(at);
        match groups.last_mut() {
            Some((who, _, items)) if *who == line.who && !paused => items.push(bubble),
            _ => groups.push((line.who, Some(at), vec![bubble])),
        }
    }
    if thinking {
        let placeholder = placeholder(cx);
        match groups.last_mut() {
            Some((Who::Captain, _, items)) => items.push(placeholder),
            _ => groups.push((Who::Captain, None, vec![placeholder])),
        }
    }
    groups
        .into_iter()
        .enumerate()
        .map(|(n, (who, at, items))| group(n, who, at.map(|a| chat::stamp(a, now)), items, cx))
        .collect()
}

fn align(who: Who) -> MessageAlignment {
    match who {
        Who::You => MessageAlignment::End,
        Who::Captain => MessageAlignment::Start,
    }
}

/// One sender's run: their name once, then the bubbles close together.
fn group(
    n: usize,
    who: Who,
    stamp: Option<String>,
    items: Vec<AnyElement>,
    cx: &App,
) -> AnyElement {
    let you = who == Who::You;
    let muted = Tone::Muted.hsla(cx);
    v_flex()
        .w_full()
        .gap_1()
        .when(you, Styled::items_end)
        .child(
            h_flex()
                .px_1()
                .gap_2()
                .text_xs()
                .text_color(muted)
                .child(who.label())
                .children(stamp.map(|s| {
                    div()
                        .id(SharedString::from(format!("captain-time-{n}")))
                        .test_support()
                        .aria_label(SharedString::from(s.clone()))
                        .opacity(0.8)
                        .child(s)
                })),
        )
        .child(BubbleGroup::new().w_full().gap_1().children(items))
        .into_any_element()
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// The person's side tinted blue, Captain's an outlined card: the theme's own bubble colours
/// were grey on grey in light mode and the panel's exact colour in dark mode (Mac mini 12/21).
fn surface(who: Who, cx: &App) -> (BubbleVariant, BubbleContent) {
    match who {
        Who::You => (
            BubbleVariant::Tinted,
            BubbleContent::new().bg(Tone::Series(0).hsla(cx).opacity(0.16)),
        ),
        Who::Captain => (BubbleVariant::Outline, BubbleContent::new()),
    }
}

fn message(
    i: usize,
    line: &Line,
    md: &Entity<TextViewState>,
    on_run: &OnRun,
    cx: &App,
) -> AnyElement {
    let (variant, content) = surface(line.who, cx);
    div()
        .id(SharedString::from(format!("captain-msg-{i}")))
        .test_support()
        .aria_label(SharedString::from(tf!(
            "{}：{}",
            "{}: {}",
            line.who.label(),
            line.text
        )))
        .w_full()
        .flex()
        .flex_col()
        .child(
            Bubble::new()
                .alignment(align(line.who))
                .with_variant(variant)
                // gpui-kit's TextView measures its height before the bubble's shrink-to-fit
                // width is known: a long message got the height of fewer, wider lines and was
                // clipped mid-line (#816). Only a message that cannot wrap may shrink.
                .when(!fits_one_line(&line.text), |b| b.w(relative(0.8)))
                .content(content)
                .child(
                    TextView::new(md)
                        .markdown_extensions(run_block::extend(
                            rich::extensions(),
                            Arc::clone(on_run),
                        ))
                        .image_source(rich::image_source),
                ),
        )
        .into_any_element()
}

/// A message short enough to stay on one line at the narrowest panel, so a bubble sized to it
/// measures right. Columns: a CJK character is two.
fn fits_one_line(text: &str) -> bool {
    const MAX_COLUMNS: usize = 24;
    !text.contains('\n')
        && text
            .chars()
            .map(|c| if c >= '\u{2E80}' { 2 } else { 1 })
            .sum::<usize>()
            <= MAX_COLUMNS
}

/// Captain's answer before it has any words: a spinner and a shimmering "在想…".
fn placeholder(cx: &App) -> AnyElement {
    let muted = Tone::Muted.hsla(cx);
    div()
        .id("captain-thinking")
        .test_support()
        .aria_label(t!("Captain 在想", "Captain is thinking"))
        .w_full()
        .flex()
        .flex_col()
        .child(
            Bubble::new()
                .alignment(MessageAlignment::Start)
                .with_variant(BubbleVariant::Outline)
                .child(
                    h_flex()
                        .gap_2()
                        .child(Spinner::new().small().color(muted))
                        .child(
                            ShimmerText::new(t!("在想…", "Thinking…"))
                                .id("captain-thinking-text")
                                .duration(Duration::from_millis(1600)),
                        ),
                ),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::fits_one_line;

    #[test]
    fn only_short_single_lines_shrink_their_bubble() {
        assert!(fits_one_line("Noted."));
        assert!(fits_one_line("好的，我去看一下。"));
        assert!(!fits_one_line("好的，我去看一下 worker 的结果再告诉你。"));
        assert!(!fits_one_line("one\ntwo"));
        assert!(!fits_one_line(&"word ".repeat(10)));
    }
}
