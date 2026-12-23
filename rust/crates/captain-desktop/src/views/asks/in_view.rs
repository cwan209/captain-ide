//! The card the keys act on stays where the person sees it. With many cards `]` selected one below
//! the window and the next key answered it unseen (exploratory test 12/22, U5).

use std::time::{Duration, Instant};

use gpui_kit::{Bounds, Context, Pixels, ScrollHandle, point, px};

use super::view::Cards;

/// Room left between a card scrolled to and the edge.
const MARGIN: Pixels = px(8.);
/// How long a card takes to open or fold (`motion::fold`, and a few frames).
pub(super) const FOLDS: Duration = Duration::from_millis(320);

/// Where the cards are on the screen, as last drawn.
#[derive(Debug, Clone, Default)]
pub(super) struct InView {
    /// The box that scrolls; the page around the cards owns it.
    pub scroll: ScrollHandle,
    /// The column of cards itself: only its children's places are read.
    pub column: ScrollHandle,
    /// Which child of the column each card is.
    pub rows: Vec<usize>,
    /// Until then the open card grows to its height: it is kept in view as it does.
    pub growing: Option<Instant>,
}

impl InView {
    fn places(&self, card: usize) -> Option<(Bounds<Pixels>, Bounds<Pixels>)> {
        let view = self.scroll.bounds();
        let card = self.column.bounds_for_item(*self.rows.get(card)?)?;
        // Not drawn yet, or in a page that does not scroll.
        (view.size.height > px(0.)).then_some((view, card))
    }

    /// The person sees card `card`: all of it, or half a window of one taller than the window.
    pub fn sees(&self, card: usize) -> bool {
        self.places(card).is_none_or(|(view, card)| {
            let shown = card.bottom().min(view.bottom()) - card.top().max(view.top());
            if card.size.height > view.size.height {
                shown >= view.size.height * 0.5
            } else {
                shown >= card.size.height - px(1.)
            }
        })
    }

    /// Scrolls no further than it takes to see card `card`; one taller than the window from its top.
    pub fn show(&self, card: usize) {
        let Some((view, place)) = self.places(card) else {
            return;
        };
        let up = view.top() + MARGIN - place.top();
        let down = view.bottom() - MARGIN - place.bottom();
        let by = if up > px(0.) || place.size.height + MARGIN * 2. > view.size.height {
            up
        } else {
            down.min(px(0.))
        };
        let at = self.scroll.offset();
        let y = (at.y + by).min(px(0.));
        self.scroll.set_offset(point(at.x, y));
    }
}

impl Cards {
    /// Tracks the box the page scrolls the cards in.
    #[must_use]
    pub fn scroll(&self) -> &ScrollHandle {
        &self.in_view.scroll
    }

    /// A key opened a card: it is as low as its heading now, and must be whole in the end.
    pub(super) fn grows(&mut self, cx: &mut Context<Self>) {
        self.in_view.growing = Some(cx.background_executor().now() + FOLDS);
        // One more look at its full height, if no frame of the opening was the last.
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FOLDS).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    /// Before drawing: scrolls after the card that opens, by where the last frame had it.
    pub(super) fn follow(&mut self, open: Option<usize>, cx: &Context<Self>) {
        let Some(until) = self.in_view.growing else {
            return;
        };
        if let Some(open) = open
            && !self.in_view.sees(open)
        {
            self.in_view.show(open);
        }
        if cx.background_executor().now() >= until {
            self.in_view.growing = None;
        }
    }

    /// Brings card `card` into view when it is not, and says whether it had to.
    pub(super) fn bring(&self, card: usize, cx: &mut Context<Self>) -> bool {
        let hidden = !self.in_view.sees(card);
        if hidden {
            self.in_view.show(card);
            cx.notify();
        }
        hidden
    }
}
