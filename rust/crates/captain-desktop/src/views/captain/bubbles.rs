//! The conversation as chat bubbles (Luke 12/21: "说话要有泡泡、泡泡框组"): the person's on the
//! right, Captain's on the left, a run of messages from one side beside one avatar. While Captain
//! works, an empty Captain bubble with a spinner stands where its answer will come ("loading 时候
//! 有一个空的 message，然后上面再转"), not a mark on the person's own message. Every message says
//! when under its bubble, small and muted; hovering it gives the full date and time.

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::bubble::{Bubble, BubbleContent, BubbleVariant};
use gpui_kit::component::message::MessageAlignment;
use gpui_kit::component::text::TextViewState;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClickEvent, Div, Entity, ImageSource, ObjectFit, SharedString,
    StyleRefinement, TestSupportExt as _, Window,
    base::text::{TextView, TextViewStyle},
    div, img, px, relative,
};

use super::attach::{self, Saved};
use super::avatar;
use super::chat::{self, Line, Who};
use super::list::Row;
use super::marks::{DONE, DOWN, EYES, GIVEN, UNCLEAR};
use super::pages;
use super::quote::{self, OnQuote};
use super::recall::Recall;
use super::rich;
use super::run_block::{self, OnRun};
use super::still::Still;
use crate::ui::diagram::page::PictureFile;
use crate::ui::diagram::with_opening_diagrams;
use crate::ui::motion;
use crate::ui::parts;
use crate::ui::pictures;
use crate::ui::tone::Tone;
use crate::views::home::beside as panel;
use crate::{t, tf};

/// A click on a link in a message, with its destination.
pub type OnLink = Arc<dyn Fn(&SharedString, &mut App) + Send + Sync>;

/// The oldest messages are on screen.
pub type OnOldest = Box<dyn Fn(&mut App)>;

/// The widest bubble, of the space beside the avatar: about as wide as the 80 % of the panel
/// it had before there were avatars.
const WIDEST: f32 = 0.85;

/// What Captain's empty bubble says while it works.
#[derive(Debug)]
pub struct Thinking {
    pub text: String,
    /// The last thing it did in this turn.
    pub step: Option<String>,
    /// Where to see more, once it takes long.
    pub hint: Option<&'static str>,
}

/// A click on one of the marks under Captain's message.
pub type OnMark = Arc<dyn Fn(&Line, &'static str, &mut Window, &mut App)>;

/// What a click beside a message's time does.
#[allow(missing_debug_implementations)] // holds closures
pub struct Marks {
    on_mark: OnMark,
    on_quote: OnQuote,
}

impl Marks {
    #[must_use]
    pub fn new(on_mark: OnMark, on_quote: OnQuote) -> Self {
        Self { on_mark, on_quote }
    }

    /// Message `i`'s marks. Those on one of Captain's are buttons, the ones not given yet seen on
    /// hover.
    fn of(&self, i: usize, row: &Row, cx: &App) -> Vec<AnyElement> {
        let (line, on) = (&row.line, &row.marks);
        if line.who == Who::You {
            return on.iter().map(|m| theirs(i, m, cx)).collect();
        }
        if quote::quote(line).is_none() {
            return Vec::new();
        }
        let (given, open): (Vec<_>, Vec<_>) = GIVEN.into_iter().partition(|m| on.contains(m));
        let given = given.into_iter().map(|m| (m, true));
        given
            .chain(open.into_iter().map(|m| (m, false)))
            .map(|(m, given)| self.button(i, line, m, given, cx))
            .collect()
    }

    fn button(
        &self,
        i: usize,
        line: &Line,
        mark: &'static str,
        given: bool,
        cx: &App,
    ) -> AnyElement {
        let (on, line) = (Arc::clone(&self.on_mark), line.clone());
        let (name, says) = match mark {
            DOWN => ("down", t!("不同意，先别做", "I disagree: hold off on this")),
            UNCLEAR => (
                "unclear",
                t!("没看懂，说简单点", "I don’t get it: say it more simply"),
            ),
            _ => (
                "thumb",
                t!(
                    "点赞，等于回一句「好的」",
                    "Thumbs-up: the same as replying “OK”"
                ),
            ),
        };
        let (state, tip) = if given {
            let again = t!("再点一次撤回", "click again to take it back");
            ("ed", SharedString::from(format!("{says} · {again}")))
        } else {
            ("", SharedString::from(says))
        };
        let button = pill(mark, given, cx)
            .id(SharedString::from(format!("captain-{name}{state}-{i}")))
            .test_support()
            .aria_label(tip.clone())
            .cursor_pointer()
            .when(given, |d| d.bg(Tone::Series(0).hsla(cx).opacity(0.3)))
            .on_click(move |ev: &ClickEvent, window, cx| {
                // The second half of a double click would take the mark back, or give another one:
                // the marks move as one is given.
                if ev.click_count() == 1 {
                    on(&line, mark, window, cx);
                }
            })
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx));
        div()
            .when(!given, |d| {
                d.opacity(0.).group_hover(hover_group(i), |s| s.opacity(1.))
            })
            .child(button)
            .into_any_element()
    }
}

/// A mark of Captain's on the person's message `i`.
fn theirs(i: usize, mark: &'static str, cx: &App) -> AnyElement {
    let (id, says) = match mark {
        EYES => ("captain-seen", t!("Quoll 看到了", "Quoll has seen this")),
        DONE => (
            "captain-done",
            t!("你交代的事做完了", "The work you asked for is done"),
        ),
        _ => ("captain-liked", t!("Quoll 收到了", "Quoll says OK")),
    };
    pill(mark, true, cx)
        .id(SharedString::from(format!("{id}-{i}")))
        .test_support()
        .aria_label(says)
        .tooltip(move |window, cx| Tooltip::new(says).build(window, cx))
        .into_any_element()
}

/// How tall a mark is, and the row under a bubble with or without one: the chat must not move as
/// marks come.
const MARK_HEIGHT: f32 = 20.;

/// A reaction as group chats show it: the emoji and how many gave it, in a small rounded frame.
fn pill(mark: &'static str, given: bool, cx: &App) -> Div {
    h_flex()
        .h(px(MARK_HEIGHT))
        .px_2()
        .gap_1()
        .rounded_full()
        .bg(Tone::Surface.hsla(cx))
        .text_xs()
        .child(mark)
        .when(given, |d| {
            d.child(div().text_color(Tone::Muted.hsla(cx)).child("1"))
        })
}

/// The conversation at this moment, oldest first; with `thinking`, Captain's empty bubble last.
#[allow(missing_debug_implementations)] // holds closures
pub struct Shown {
    pub rows: Rc<[Row]>,
    pub thinking: Option<Thinking>,
    pub back: Recall,
    pub marks: Marks,
    pub on_run: OnRun,
    pub still: Still,
    pub on_link: OnLink,
    /// Told when the oldest messages are laid out, while there are older ones to read.
    pub on_oldest: Option<OnOldest>,
}

impl Shown {
    /// The list's item `i`.
    pub fn item(&self, i: usize, cx: &mut App) -> AnyElement {
        if let Some(on_oldest) = self.on_oldest.as_ref().filter(|_| i < pages::NEAR) {
            on_oldest(cx);
        }
        let cx = &*cx;
        let Some(row) = self.rows.get(i) else {
            let last = self.rows.last();
            let first = last.is_none_or(|r| r.line.who != Who::Captain);
            let run = last.map_or(0, |r| r.run + 1);
            let bubble = self.thinking.as_ref().map(|t| placeholder(t, cx));
            let bubble = bubble.unwrap_or_else(|| div().into_any_element());
            return beside(i, Who::Captain, first.then_some(run), bubble, cx);
        };
        let line = &row.line;
        let now = now_secs();
        // The person's message on its way has no time yet: it is now.
        let at = line.at.unwrap_or(now);
        let quote = quote::button(i, line, hover_group(i), &self.marks.on_quote, cx);
        let mark = self.marks.of(i, row, cx);
        let foot = foot(line.who, stamp(i, at, now, cx), mark, quote);
        let bubble = v_flex()
            .w_full()
            .gap_1()
            .child(message(
                i,
                line,
                &row.md,
                foot,
                (&self.on_run, &self.still),
                &self.on_link,
                cx,
            ))
            .children(self.back.under(i, line, cx))
            .into_any_element();
        beside(i, line.who, row.first.then_some(row.run), bubble, cx)
    }
}

fn align(who: Who) -> MessageAlignment {
    match who {
        Who::You => MessageAlignment::End,
        Who::Captain => MessageAlignment::Start,
    }
}

/// A bubble beside its sender's avatar, which only the first of a `run` has; the others keep
/// close to it, in line.
fn beside(i: usize, who: Who, run: Option<usize>, bubble: AnyElement, cx: &App) -> AnyElement {
    h_flex()
        .w_full()
        .items_start()
        .gap_2()
        .when(i > 0, |d| if run.is_some() { d.pt_3() } else { d.pt_1() })
        .when(who == Who::You, Styled::flex_row_reverse)
        .child(run.map_or_else(avatar::space, |run| avatar::avatar(who, run, cx)))
        .child(div().flex_1().min_w_0().child(bubble))
        .into_any_element()
}

/// When a message was sent, under its bubble: the wait between a question and its answer is
/// what the person looks for (Luke 12/21 "Add a timestamp to the messages").
fn stamp(i: usize, at: i64, now: i64, cx: &App) -> AnyElement {
    let short = chat::stamp(at, now);
    let full = SharedString::from(chat::full_stamp(at));
    div()
        .id(SharedString::from(format!("captain-time-{i}")))
        .test_support()
        .aria_label(SharedString::from(short.clone()))
        .text_xs()
        .text_color(Tone::Muted.hsla(cx))
        .opacity(0.8)
        .child(short)
        .tooltip(move |window, cx| Tooltip::new(full.clone()).build(window, cx))
        .into_any_element()
}

/// The pointer anywhere on message `i` shows its 引用.
fn hover_group(i: usize) -> SharedString {
    SharedString::from(format!("captain-msg-group-{i}"))
}

/// Links are blue: the theme gives them the text's colour. Its quote line is its border colour,
/// near black on a dark bubble (Mac mini 12/22).
pub fn text_style(cx: &App) -> TextViewStyle {
    crate::ui::markdown::style(cx)
        .with_link(Tone::Series(0).hsla(cx))
        .with_blockquote_style(StyleRefinement::default().border_color(Tone::Muted.hsla(cx)))
}

/// Under a bubble: its time at the sender's edge, then its marks and 引用.
fn foot(who: Who, time: AnyElement, marks: Vec<AnyElement>, quote: AnyElement) -> AnyElement {
    let row = h_flex()
        .w_full()
        .min_h(px(MARK_HEIGHT))
        .px_1()
        .pt_1()
        .gap_1p5();
    match who {
        Who::You => row.justify_end().child(quote).children(marks).child(time),
        Who::Captain => row.child(time).children(marks).child(quote),
    }
    .into_any_element()
}

#[must_use]
pub fn now_secs() -> i64 {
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
        Who::Captain => (
            BubbleVariant::Outline,
            BubbleContent::new().bg(parts::card_ground(cx)),
        ),
    }
}

fn message(
    i: usize,
    line: &Line,
    md: &Entity<TextViewState>,
    foot: AnyElement,
    (on_run, still): (&OnRun, &Still),
    on_link: &OnLink,
    cx: &App,
) -> AnyElement {
    let (variant, content) = surface(line.who, cx);
    let on_link = Arc::clone(on_link);
    let (words, images) = attach::pictures(&line.text);
    // A table asks for next to no width of its own: a bubble sized to the words around it broke
    // every cell over several lines, with half the window empty beside it.
    let content = content.when(has_table(&words), Styled::w_full);
    div()
        .id(SharedString::from(format!("captain-msg-{i}")))
        .test_support()
        .group(hover_group(i))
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
                .max_w(relative(WIDEST))
                .when(!fits_one_line(&words), |b| b.w(relative(WIDEST)))
                .content(content)
                .when(!words.is_empty(), |b| {
                    b.child(
                        div()
                            .id(SharedString::from(format!("captain-words-{i}")))
                            .test_support()
                            .child(
                                TextView::new(md)
                                    .style(text_style(cx))
                                    .markdown_extensions(with_opening_diagrams(
                                        run_block::extend(
                                            rich::extensions(),
                                            md.entity_id(),
                                            Arc::clone(on_run),
                                            still.clone(),
                                        ),
                                        Arc::new(panel::show_diagram),
                                    ))
                                    .image_source(pictures::own(
                                        md.entity_id(),
                                        rich::image_source,
                                        cx,
                                    ))
                                    .on_link_click(move |url, ev, _, cx| {
                                        if !ev.is_right_click() {
                                            on_link(url, cx);
                                        }
                                    }),
                            ),
                    )
                })
                .children(images.into_iter().enumerate().map(|(n, image)| {
                    let file = pictures::file(md.entity_id(), &image.path, cx);
                    picture(&format!("captain-pic-{i}-{n}"), image, file)
                })),
        )
        .child(foot)
        .into_any_element()
}

/// An image at the end of a message, small enough to read on past it. A click opens it
/// beside the chat.
fn picture(id: &str, image: Saved, file: ImageSource) -> AnyElement {
    let shown = match attach::shown_size(&image.path) {
        Some((w, h)) => img(file)
            .w(px(w))
            .h(px(h))
            .max_w_full()
            .object_fit(ObjectFit::Contain)
            .rounded_md()
            .into_any_element(),
        // The file is gone.
        None => div().child(format!("🖼 {}", image.name)).into_any_element(),
    };
    div()
        .id(SharedString::from(id.to_owned()))
        .test_support()
        .aria_label(SharedString::from(tf!("图片 {}", "Image {}", image.name)))
        .max_w_full()
        .flex()
        .items_start()
        .py_1()
        .child(
            div()
                .id("open")
                .max_w_full()
                .cursor_pointer()
                .tooltip(|window, cx| {
                    Tooltip::new(t!("点开看原图", "Open full size")).build(window, cx)
                })
                .on_click(move |_, _, cx| {
                    if !panel::show_picture(PictureFile::read(&image.path), cx) {
                        cx.open_with_system(&image.path);
                    }
                })
                .child(shown),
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

/// Whether a Markdown table is in `text`, told by the line under its header (`| --- | :-: |`).
fn has_table(text: &str) -> bool {
    text.lines().any(|line| {
        line.contains('|')
            && line.contains('-')
            && line
                .chars()
                .all(|c| matches!(c, '|' | '-' | ':' | '>') || c.is_whitespace())
    })
}

/// Captain's answer before it has any words: a spinner, how long it has worked and its last step.
fn placeholder(thinking: &Thinking, cx: &App) -> AnyElement {
    let muted = Tone::Muted.hsla(cx);
    let (variant, content) = surface(Who::Captain, cx);
    div()
        .id("captain-thinking")
        .test_support()
        .aria_label(t!("Quoll 在想", "Quoll is thinking"))
        .w_full()
        .flex()
        .flex_col()
        .child(
            Bubble::new()
                .alignment(MessageAlignment::Start)
                .with_variant(variant)
                .content(content)
                .max_w(relative(WIDEST))
                .child(
                    h_flex()
                        .gap_2()
                        .child(motion::spinner(px(14.), muted))
                        .child(motion::thinking_text(
                            SharedString::from(thinking.text.clone()),
                            parts::card_ground(cx),
                        )),
                )
                .children(thinking.step.clone().map(|step| {
                    let label = SharedString::from(tf!("刚才：{}", "Just now: {}", step));
                    div()
                        .id("captain-step")
                        .test_support()
                        .aria_label(label.clone())
                        .text_xs()
                        .text_color(muted)
                        // The end is the file name, all that tells two steps apart in the
                        // narrow panel (Mac mini 12/22).
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis_middle()
                        .child(label)
                }))
                .children(
                    thinking
                        .hint
                        .map(|h| div().text_xs().text_color(muted).truncate().child(h)),
                ),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{fits_one_line, has_table};

    #[test]
    fn only_short_single_lines_shrink_their_bubble() {
        assert!(fits_one_line("Noted."));
        assert!(fits_one_line("好的，我去看一下。"));
        assert!(!fits_one_line("好的，我去看一下 worker 的结果再告诉你。"));
        assert!(!fits_one_line("one\ntwo"));
        assert!(!fits_one_line(&"word ".repeat(10)));
    }

    #[test]
    fn a_table_is_told_by_the_line_under_its_header() {
        assert!(has_table(
            "Done:\n\n| Task | State |\n| --- | :-: |\n| a | b |"
        ));
        assert!(has_table("a | b\n--- | ---\n1 | 2"));
        assert!(!has_table("a | b"));
        assert!(!has_table("one\n\n---\n\n- two"));
    }
}
