//! The card the keys act on stays where the person sees it. With many cards `]` selected one below
//! the window and the next key answered it unseen (exploratory test 12/22, U5).

use std::time::{Duration, Instant};

use gpui_kit::{Bounds, Context, Pixels, ScrollHandle, Task, point, px};

use super::view::Cards;

/// Room left between a card scrolled to and the edge.
const MARGIN: Pixels = px(8.);
/// How often a card that opens is looked at, and how many times at most.
const LOOK: Duration = Duration::from_millis(50);
const LOOKS: usize = 60;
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
    /// The open card grows to its height: it is kept in view as it does.
    growing: Option<Growing>,
    /// Looks at the card that grows; a newer one takes its place.
    looks: Option<Task<()>>,
}

/// How far a card is in opening, by the frames drawn. The clock alone does not say: a busy app
/// draws late, and the last frame looked at was half a card (Mac mini 12/23).
#[derive(Debug, Clone, Copy)]
enum Growing {
    /// Opened, and not drawn since.
    Asked,
    /// Drawn first while opening; it has its height from then on.
    Until(Instant),
    /// A frame was drawn at its full height.
    Whole,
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

    /// A card opens: it is as low as its heading now, and must be whole in the end.
    pub(super) fn grows(&mut self, cx: &mut Context<Self>) {
        self.in_view.growing = Some(Growing::Asked);
        // By a timer, not the window's frames: a window behind others gets none.
        self.in_view.looks = Some(cx.spawn(async move |this, cx| {
            for _ in 0..LOOKS {
                cx.background_executor().timer(LOOK).await;
                let more = this.update(cx, |this, cx| {
                    let more = this.in_view.growing.is_some();
                    if more {
                        cx.notify();
                    }
                    more
                });
                if !matches!(more, Ok(true)) {
                    return;
                }
            }
            let _ = this.update(cx, |this, _| this.in_view.growing = None);
        }));
    }

    /// The person scrolls: the card that opens no longer pulls the page back.
    pub(super) fn let_go(&mut self) {
        self.in_view.growing = None;
    }

    /// Before drawing: scrolls after the card that opens, by where the last frame had it.
    pub(super) fn follow(&mut self, open: Option<usize>, cx: &Context<Self>) {
        let Some(growing) = self.in_view.growing else {
            return;
        };
        let Some(open) = open else {
            self.in_view.growing = None;
            return;
        };
        let sees = self.in_view.sees(open);
        if !sees {
            self.in_view.show(open);
        }
        let now = cx.background_executor().now();
        self.in_view.growing = match growing {
            Growing::Asked => Some(Growing::Until(now + FOLDS)),
            Growing::Until(at) if now >= at => Some(Growing::Whole),
            Growing::Until(_) => Some(growing),
            Growing::Whole => (!sees).then_some(growing),
        };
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
