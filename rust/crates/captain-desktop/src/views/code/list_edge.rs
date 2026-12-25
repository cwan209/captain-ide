//! Draws the file list and the open file with a line between them that drags; a double click on it
//! goes back to the default. The size itself is [`list_size`].

use std::path::PathBuf;

use gpui_kit::component::InteractiveElementExt as _;
use gpui_kit::component::resizable::resize_handle;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Axis, Div, DragMoveEvent, Empty, EntityId, Global, Window, div, px, relative,
};

use super::list_size::{self, LIST_MIN_H, LIST_MIN_W, MOST_W, Size};
use crate::t;
use crate::ui::grip;

/// The one size of the app. `file`: none in tests, which write nothing.
#[derive(Debug, Default)]
pub struct ListSize {
    size: Size,
    file: Option<PathBuf>,
    /// The view it was dragged in, where the list is as high as the person made it. Elsewhere a
    /// list of two files leaves the rest to the diff.
    dragged_in: Option<EntityId>,
}

impl Global for ListSize {}

impl ListSize {
    /// Reads the last size.
    #[must_use]
    pub fn kept_in(file: PathBuf) -> Self {
        Self {
            size: list_size::load(&file),
            file: Some(file),
            dragged_in: None,
        }
    }

    fn save(&self) {
        if let Some(file) = &self.file {
            list_size::save(file, &self.size);
        }
    }
}

/// How high a list over the diff is until someone drags the line.
#[derive(Debug, Clone, Copy)]
pub(super) enum Over {
    /// As high as its rows, at most this share.
    Most(f32),
    /// Always this share: a list that scrolls by itself has no height of its own.
    Always(f32),
}

/// Gives the list its room.
pub(super) fn sized<T: Styled>(
    list: T,
    stacked: bool,
    default: Over,
    view: EntityId,
    cx: &App,
) -> T {
    let kept = cx.try_global::<ListSize>();
    let size = kept.map(|k| k.size).unwrap_or_default();
    // Fixed: as a flex child it shrank to fit whatever diff was open.
    let list = list.flex_none();
    if !stacked {
        let list = list.h_full();
        return match size.left {
            Some(w) => list.w(px(w)).min_w(px(LIST_MIN_W)).max_w(relative(MOST_W)),
            // A share of a narrow window: 320 px left the diff a few letters a line there.
            None => list.w(relative(0.36)).max_w(px(320.)),
        };
    }
    let list = list.w_full();
    let here = kept.is_some_and(|k| k.dragged_in == Some(view));
    match (size.over, default) {
        (Some(s), Over::Always(_)) => list.h(relative(s)).min_h(px(LIST_MIN_H)),
        (Some(s), Over::Most(_)) if here => list.h(relative(s)).min_h(px(LIST_MIN_H)),
        (Some(s), Over::Most(_)) | (None, Over::Most(s)) => list.max_h(relative(s)),
        (None, Over::Always(s)) => list.h(relative(s)),
    }
}

/// The line is being dragged.
#[derive(Clone, Copy)]
struct Edge;

/// The list, the open file, and the line between them. `view` draws again as the line moves.
pub(super) fn split(
    list: impl IntoElement,
    file: impl IntoElement,
    stacked: bool,
    view: EntityId,
) -> Div {
    let axis = if stacked {
        Axis::Vertical
    } else {
        Axis::Horizontal
    };
    div()
        .size_full()
        .flex()
        .when(stacked, Styled::flex_col)
        .on_drag_move::<Edge>(move |ev: &DragMoveEvent<Edge>, _, cx| {
            let (at, page) = (ev.event.position - ev.bounds.origin, ev.bounds.size);
            let (at, whole) = if stacked {
                (at.y, page.height)
            } else {
                (at.x, page.width)
            };
            let kept = cx.default_global::<ListSize>();
            kept.size.drag(stacked, f32::from(at), f32::from(whole));
            kept.dragged_in = Some(view);
            cx.notify(view);
        })
        .child(list)
        .child(
            div()
                .relative()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .map(|d| if stacked { d.w_full() } else { d.h_full() })
                .child(file)
                // After the file: half of its band lies over it.
                .child(edge(axis, stacked, view)),
        )
}

fn edge(axis: Axis, stacked: bool, view: EntityId) -> AnyElement {
    resize_handle("code-list-edge", axis)
        .with_appearance(grip::appearance())
        .aria_label(t!(
            "拖动调整文件列表的大小，双击恢复默认",
            "Drag to resize the file list, double-click for the default"
        ))
        .on_drag(Edge, |_, _, _, cx: &mut App| {
            let held = cx.new(|_| Empty);
            // However the drag ends, also outside the window.
            cx.observe_release(&held, |_, cx| cx.default_global::<ListSize>().save())
                .detach();
            held
        })
        .on_double_click(move |_, _: &mut Window, cx: &mut App| {
            let kept = cx.default_global::<ListSize>();
            kept.size.reset(stacked);
            kept.dragged_in = None;
            kept.save();
            cx.notify(view);
        })
        .into_any_element()
}
