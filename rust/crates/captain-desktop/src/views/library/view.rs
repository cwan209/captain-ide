//! What both library shelves share: the switch, the search box and the list on the left, one
//! article on the right. A shelf hands in its rows and its article.

use std::cell::Cell;
use std::time::Duration;

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Div, Entity, FontWeight, Global, ScrollHandle, SharedString,
    Stateful, Subscription, Task, TestSupportExt as _, Window, div, px,
};

use super::Shelf;
use crate::app::nav;
use crate::app::routes::Route;
use crate::t;
use crate::ui::tone::Tone;
use crate::ui::{motion, parts};
use crate::views::status::Status;
use crate::views::status_mark::StatusMark;
use crate::views::wiki::model::Item;

/// Below this the list gives some of its width to the article.
const NARROW: f32 = 1000.;
/// A search waits for a pause in the typing.
const PAUSE: Duration = Duration::from_millis(200);

/// One line of a shelf's list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub kind: SharedString,
    pub when: String,
    pub title: SharedString,
    /// The words found, or where it came from.
    pub sub: Option<String>,
    /// Replaced by a newer page: still listed, quieter.
    pub old: bool,
    pub open: bool,
}

/// The frame of a shelf: `list` scrolls by `scroll`, the article by itself.
pub fn shelf(
    on: Shelf,
    search: &Entity<InputState>,
    scroll: &ScrollHandle,
    list: Vec<AnyElement>,
    article: AnyElement,
    window: &Window,
    cx: &App,
) -> Div {
    let narrow = window.viewport_size().width < px(NARROW);
    let at = Shelf::ALL.iter().position(|s| *s == on).unwrap_or(0);
    let switch = parts::segmented(
        "library-shelves",
        Shelf::ALL.map(Shelf::label),
        at,
        |i, _, cx| nav::go(Shelf::ALL[i.min(1)].route(), cx),
    );
    h_flex()
        .size_full()
        .items_start()
        .text_color(Tone::Text.hsla(cx))
        .child(
            v_flex()
                .flex_none()
                .w(px(if narrow { 240. } else { 320. }))
                .h_full()
                .border_r_1()
                .border_color(Tone::Border.hsla(cx))
                .child(
                    v_flex()
                        .p_3()
                        .gap_2()
                        .child(h_flex().child(switch))
                        .child(Input::new(search).id("library-search")),
                )
                .child(
                    v_flex()
                        .id("library-list")
                        .flex_1()
                        .min_h_0()
                        .px_2()
                        .pb_3()
                        .gap_0p5()
                        .overflow_y_scroll()
                        .track_scroll(scroll)
                        .children(list),
                ),
        )
        .child(
            div()
                .id("library-article")
                .flex_1()
                // Without it the column takes the title's width and a long title is cut.
                .min_w_0()
                .h_full()
                .overflow_y_scroll()
                .px_8()
                .py_6()
                .child(article),
        )
}

/// A row; the caller adds what a click does.
pub fn row(id: (&'static str, usize), l: &Line, cx: &App) -> Stateful<Div> {
    let muted = Tone::Muted.hsla(cx);
    parts::row(id, l.open, cx)
        .flex_none()
        .flex_col()
        .items_start()
        .gap_0p5()
        .px_3()
        .py_2()
        .when(l.old, |d| d.opacity(0.62))
        .child(
            h_flex()
                .w_full()
                .gap_2()
                .text_xs()
                .text_color(muted)
                .child(l.kind.clone())
                .when(l.old, |d| d.child(t!("已被取代", "replaced")))
                .child(div().ml_auto().flex_none().child(l.when.clone())),
        )
        .child(
            div()
                .w_full()
                .font_weight(FontWeight::MEDIUM)
                .child(l.title.clone()),
        )
        .children(l.sub.clone().map(|s| {
            div()
                .w_full()
                .text_sm()
                .text_color(muted)
                .truncate()
                .child(s)
        }))
}

/// Said in place of the rows or of the article.
pub fn note(text: impl Into<SharedString>, cx: &App) -> AnyElement {
    div()
        .px_3()
        .py_6()
        .text_center()
        .text_color(Tone::Muted.hsla(cx))
        .child(text.into())
        .into_any_element()
}

/// The article's column, which fades in when another article (`key`) is opened.
pub fn article(key: &str, content: impl IntoIterator<Item = AnyElement>) -> AnyElement {
    let column = v_flex()
        .relative()
        .w_full()
        .max_w(px(680.))
        .mx_auto()
        .gap_4()
        .children(content);
    motion::fade_in("library-article", key.to_owned(), column)
}

/// The article's title, what it is and from whom, and its button.
pub fn head(title: &str, meta: String, button: Option<AnyElement>, cx: &App) -> AnyElement {
    let title = SharedString::from(title.to_owned());
    v_flex()
        .gap_1()
        .child(
            h_flex()
                .items_start()
                .gap_3()
                .child(
                    div()
                        .id("article-title")
                        .test_support()
                        .aria_label(title.clone())
                        .flex_1()
                        .min_w_0()
                        .text_2xl()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .children(button),
        )
        .child(div().text_sm().text_color(Tone::Muted.hsla(cx)).child(meta))
        .into_any_element()
}

/// What the article has to do with: rows under a line at its end.
pub fn related(rows: Vec<AnyElement>, cx: &App) -> Option<AnyElement> {
    (!rows.is_empty()).then(|| {
        v_flex()
            .mt_4()
            .pt_4()
            .gap_1()
            .border_t_1()
            .border_color(Tone::Border.hsla(cx))
            .child(
                div()
                    .text_sm()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(t!("和它有关", "Related")),
            )
            .children(rows)
            .into_any_element()
    })
}

/// The words in the 知识 search box, what they found and how far the list is scrolled. Every wiki
/// page is a view of its own, so without this a click on a hit emptied the box, blanked the list
/// and jumped it to its top.
#[derive(Default)]
struct Place {
    words: String,
    found: Vec<Item>,
    scroll: ScrollHandle,
}

impl Global for Place {}

#[must_use]
pub fn list_scroll(cx: &mut App) -> ScrollHandle {
    cx.default_global::<Place>().scroll.clone()
}

/// The list as it stood last, for a page that has yet to read it.
#[must_use]
pub fn last_found(cx: &mut App) -> Vec<Item> {
    cx.default_global::<Place>().found.clone()
}

pub fn keep_found(items: &[Item], cx: &mut App) {
    items.clone_into(&mut cx.default_global::<Place>().found);
}

/// Puts the words of the last search in the box, when another page's box has changed them.
pub fn same_words(input: &Entity<InputState>, window: &mut Window, cx: &mut App) {
    let words = cx.default_global::<Place>().words.clone();
    if input.read(cx).value().as_ref() != words {
        input.update(cx, |s, cx| s.set_value(words, window, cx));
    }
}

pub fn keep_words(words: &str, cx: &mut App) {
    words.clone_into(&mut cx.default_global::<Place>().words);
}

/// Calls `search` once the typing pauses, or at once on Enter.
pub fn on_words<V: 'static>(
    input: &Entity<InputState>,
    cx: &mut Context<V>,
    search: fn(&mut V, &mut Context<V>),
) -> Subscription {
    let waiting = Cell::new(Task::ready(()));
    cx.subscribe(input, move |this, _, ev: &InputEvent, cx| match ev {
        InputEvent::PressEnter { .. } => {
            waiting.set(Task::ready(()));
            search(this, cx);
        }
        InputEvent::Change => {
            waiting.set(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(PAUSE).await;
                let _ = this.update(cx, search);
            }));
        }
        _ => {}
    })
}

/// One row of [`related`]: what it is called, and what it is to the article.
pub fn link(
    id: SharedString,
    label: String,
    role: &'static str,
    mark: Option<StatusMark>,
    to: Option<Route>,
    cx: &App,
) -> AnyElement {
    let row = h_flex()
        .id(id)
        .test_support()
        .aria_label(SharedString::from(label.clone()))
        .gap_2()
        .px_2()
        .py_2()
        .rounded_md()
        .children(mark)
        .child(div().flex_1().min_w_0().child(label))
        .child(
            div()
                .flex_none()
                .text_sm()
                .text_color(Tone::Muted.hsla(cx))
                .child(role),
        );
    match to {
        Some(to) => row
            .cursor_pointer()
            .hover(|d| d.bg(Tone::Selected.hsla(cx)))
            .on_click(move |_, _, cx| nav::go(to.clone(), cx))
            .into_any_element(),
        None => row.into_any_element(),
    }
}

/// A row to the task `id`, with its state now.
pub fn task_link(
    id: SharedString,
    task: &str,
    label: String,
    role: &'static str,
    cx: &App,
) -> AnyElement {
    let store = nav::store(cx);
    let data = store.read(cx).data();
    let mark = data.node(task).map(|n| {
        StatusMark::new(
            SharedString::from(format!("{id}-mark")),
            Status::of(data, n),
        )
    });
    link(id, label, role, mark, Some(Route::opening(data, task)), cx)
}

/// The switch of the outputs page, until that page stands in the same frame.
pub fn shelves(on: Shelf, cx: &App) -> impl IntoElement + use<> {
    h_flex()
        .id("library-shelves")
        .w_full()
        .flex_none()
        .gap_1()
        .px_2()
        .py_1()
        .border_b_1()
        .border_color(Tone::Border.hsla(cx))
        .children(Shelf::ALL.map(|s| {
            let b = if s == on {
                parts::primary(s.key(), s.label())
            } else {
                parts::quiet(s.key(), s.label())
            };
            b.on_click(move |_, _, cx| nav::go(s.route(), cx))
        }))
}
