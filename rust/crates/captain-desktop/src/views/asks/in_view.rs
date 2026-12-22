//! The card the keys act on stays where the person sees it. With many cards `]` selected one below
//! the window and the next key answered it unseen (exploratory test 12/22, U5).

use gpui_kit::{Bounds, Context, Pixels, ScrollHandle, point, px};

use super::card::Card;
use super::view::Cards;

/// Room left between a card scrolled to and the edge.
const MARGIN: Pixels = px(8.);

/// Where the cards are on the screen, as last drawn.
#[derive(Debug, Clone, Default)]
pub(super) struct InView {
    /// The box that scrolls; the page around the cards owns it.
    pub scroll: ScrollHandle,
    /// The column of cards itself, whose first children are the cards: only their places are read.
    pub column: ScrollHandle,
}

impl InView {
    fn places(&self, card: usize) -> Option<(Bounds<Pixels>, Bounds<Pixels>)> {
        let view = self.scroll.bounds();
        let card = self.column.bounds_for_item(card)?;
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

    pub(super) fn bring_id(&self, cards: &[Card], id: &str, cx: &mut Context<Self>) -> bool {
        cards
            .iter()
            .position(|c| c.ask_id == id)
            .is_some_and(|at| self.bring(at, cx))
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
