//! The scroll bar of a long page. It always shows while there is more than fits: gpui-kit's own
//! follows the Mac's setting and hides until the page moves, so a long plan looked as if it ended
//! at the window's edge (Luke 12/24).

use gpui_kit::component::scroll::{Scrollbar, ScrollbarHandle, ScrollbarMode};
use gpui_kit::prelude::*;
use gpui_kit::{App, Div, ElementId, ScrollHandle, ViewElement, Window, div};

/// `area`, which scrolls with `handle`, with a bar at its right edge. The result fills its parent.
pub fn with_bar<H: ScrollbarHandle + Clone>(area: impl IntoElement, handle: &H) -> Div {
    div()
        .relative()
        .size_full()
        .min_h_0()
        .child(area)
        .child(Scrollbar::vertical(handle).mode(ScrollbarMode::Always))
}

/// A whole page that scrolls, with its bar. `id` keeps how far it is scrolled.
pub fn page(
    id: impl Into<ElementId>,
    area: impl StatefulInteractiveElement + Styled + IntoElement + 'static,
) -> impl IntoElement {
    Page {
        id: id.into(),
        area,
    }
}

struct Page<E> {
    id: ElementId,
    area: E,
}

// By hand: the derive names the crate `gpui`, which is only here as gpui-kit.
impl<E: StatefulInteractiveElement + Styled + IntoElement + 'static> IntoElement for Page<E> {
    type Element = ViewElement<Self>;

    #[track_caller]
    fn into_element(self) -> Self::Element {
        ViewElement::new(self)
    }
}

impl<E: StatefulInteractiveElement + Styled + IntoElement + 'static> RenderOnce for Page<E> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let handle = window
            .use_keyed_state(self.id, cx, |_, _| ScrollHandle::new())
            .read(cx)
            .clone();
        let area = self.area.size_full().overflow_y_scroll();
        with_bar(area.track_scroll(&handle), &handle)
    }
}
