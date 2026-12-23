//! The card the keys act on stays where the person sees it. With many cards `]` selected one below
//! the window and the next key answered it unseen (exploratory test 12/22, U5).

use std::time::{Duration, Instant};

use gpui_kit::{Bounds, Context, Pixels, ScrollHandle, Task, point, px};

use super::view::Cards;

/// Room left between a card scrolled to and the edge.
const MARGIN: Pixels = px(8.);
/// How soon to look again while a card may still move.
const LOOK: Duration = Duration::from_millis(50);
/// How long a card takes to open or fold (`motion::fold`, and a few frames).
pub(super) const FOLDS: Duration = Duration::from_millis(320);

/// Where the cards are on the screen, as last drawn.
#[derive(Debug, Default)]
pub(super) struct InView {
    /// The box that scrolls; the page around the cards owns it.
    pub scroll: ScrollHandle,
    /// The column of cards itself: only its children's places are read.
    pub column: ScrollHandle,
    /// Which child of the column each card is.
    pub rows: Vec<usize>,
    /// The open card is kept in view, whatever grows, comes or goes around it, until the person
    /// scrolls. By the clock it was not: a busy app drew late, and a restarted daemon brought more
    /// cards (Mac mini 12/23).
    kept: bool,
    /// How far down the box was when last looked at. Elsewhere now: the person scrolled.
    at: Pixels,
    /// Where the card was then, below the box's top, and how high.
    was: Option<(Pixels, Pixels)>,
    /// Since when it is there.
    since: Option<Instant>,
    /// Draws again soon, until nothing moved for a while: a window behind others gets no frames
    /// while a card opens.
    again: Option<Task<()>>,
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

    /// `y` as far as the box scrolls.
    fn within(&self, y: Pixels) -> Pixels {
        y.max(-self.scroll.max_offset().y).min(px(0.))
    }

    /// Scrolls no further than it takes to see card `card`; one taller than the window from its
    /// top, or from its end while the person writes in the box there. Says whether it had to.
    fn show(&mut self, card: usize, writing: bool) -> bool {
        let Some((view, place)) = self.places(card) else {
            return false;
        };
        let up = view.top() + MARGIN - place.top();
        let down = view.bottom() - MARGIN - place.bottom();
        let tall = place.size.height + MARGIN * 2. > view.size.height;
        let by = if tall && writing {
            down
        } else if tall || up > px(0.) {
            up
        } else {
            down.min(px(0.))
        };
        let was = self.scroll.offset();
        self.at = self.within(was.y + by);
        let moves = (self.at - was.y).abs() >= px(1.);
        if moves {
            self.scroll.set_offset(point(was.x, self.at));
        }
        moves
    }

    /// The person scrolled since the last look. A box whose content got shorter moves by itself.
    fn scrolled(&self) -> bool {
        let y = self.scroll.offset().y;
        (y - self.at).abs() >= px(1.) && (y - self.within(self.at)).abs() >= px(1.)
    }
}

impl Cards {
    /// Tracks the box the page scrolls the cards in.
    #[must_use]
    pub fn scroll(&self) -> &ScrollHandle {
        &self.in_view.scroll
    }

    /// From now on the open card stays in view, until the person scrolls.
    pub(super) fn keep_in_view(&mut self) {
        self.in_view.kept = true;
        self.in_view.since = None;
        self.in_view.at = self.in_view.scroll.offset().y;
    }

    /// The person reads on in the card: it stays where it is.
    pub(super) fn let_go(&mut self) {
        self.in_view.kept = false;
    }

    /// After each drawing, by where it put the card.
    pub(super) fn look(&mut self, open: Option<usize>, writing: bool, cx: &mut Context<Self>) {
        if !self.in_view.kept {
            return;
        }
        if self.in_view.scrolled() {
            return self.let_go();
        }
        self.in_view.at = self.in_view.scroll.offset().y;
        let Some(open) = open else {
            return;
        };
        let now = cx.background_executor().now();
        let place = self.in_view.places(open);
        let place = place.map(|(view, card)| (card.top() - view.top(), card.size.height));
        if self.in_view.was != place || self.in_view.since.is_none() {
            self.in_view.was = place;
            self.in_view.since = Some(now);
        }
        // An animation starts with the frame after the one that asked for it: longer than one takes.
        let still = self.in_view.since.map(|since| now.duration_since(since));
        if still.is_some_and(|still| still < FOLDS + LOOK * 2) {
            self.in_view.again = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(LOOK).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            }));
        }
        if self.in_view.show(open, writing) {
            cx.notify();
        }
    }

    /// Brings card `card` into view when it is not, and says whether it had to.
    pub(super) fn bring(&mut self, card: usize, cx: &mut Context<Self>) -> bool {
        let hidden = !self.in_view.sees(card);
        if hidden {
            self.keep_in_view();
            self.in_view.show(card, false);
            cx.notify();
        }
        hidden
    }
}
