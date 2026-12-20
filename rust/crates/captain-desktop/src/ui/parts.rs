//! Small building blocks so pages look alike: buttons by importance, cards, list rows, the empty
//! state and a status mark. Colours come from [`Tone`] only.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Div, ElementId, SharedString, Stateful, div};

use super::status::Shape;
use super::tone::Tone;

/// The one main action of an area (批准并开始, 发送).
pub fn primary(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    Button::new(id).primary().label(label)
}

/// Everything else that is a button.
pub fn secondary(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    Button::new(id).outline().label(label)
}

/// Toolbar and inline actions: no border until hovered.
pub fn quiet(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    Button::new(id).ghost().label(label)
}

/// A bordered block on the surface colour.
pub fn card(cx: &App) -> Div {
    v_flex()
        .gap_2()
        .p_3()
        .rounded_lg()
        .border_1()
        .border_color(Tone::Border.hsla(cx))
        .bg(Tone::Surface.hsla(cx))
}

/// A clickable row in a list; `selected` greys it (never a status colour).
pub fn row(id: impl Into<ElementId>, selected: bool, cx: &App) -> Stateful<Div> {
    let hover = Tone::Selected.hsla(cx);
    h_flex()
        .id(id)
        .w_full()
        .gap_2()
        .px_2()
        .py_1()
        .rounded_md()
        .cursor_pointer()
        .when(selected, move |r| r.bg(hover))
        .hover(move |r| r.bg(hover))
}

/// What an empty page or list says: what will be here, and how to get some.
pub fn empty(title: impl Into<SharedString>, hint: impl Into<SharedString>, cx: &App) -> Div {
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap_1()
        .child(div().text_color(Tone::Text.hsla(cx)).child(title.into()))
        .child(
            div()
                .text_sm()
                .text_color(Tone::Muted.hsla(cx))
                .child(hint.into()),
        )
}

/// A task's status mark: its shape in its tone.
pub fn status_mark(shape: Shape, cx: &App) -> Div {
    div()
        .flex_shrink_0()
        .text_color(shape.tone().hsla(cx))
        .child(shape.glyph())
}
