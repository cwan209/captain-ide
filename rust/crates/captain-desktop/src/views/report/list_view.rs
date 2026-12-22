//! The bars of the report's list on screen. A row's bars are painted in one go instead of being an
//! element each: a long report has thousands, and they all move when the view changes.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, BorderStyle, Bounds, FontWeight, Hsla, IntoElement, Pixels, SharedString,
    TestSupportExt as _, canvas, div, point, px, quad, size,
};

use super::costs::Part;
use super::list::{Bar, List, Mode, What, legend};
use super::model::Kind;
use crate::ui::tone::Tone;

const THIN_H: f32 = 2.0;

/// The view the bars come from, the one they go to, and how far they are.
#[derive(Debug, Clone, Copy)]
pub struct Slide {
    pub from: Mode,
    pub to: Mode,
    pub t: f32,
}

/// One colour per kind, none red or green; idle is the quiet grey.
#[must_use]
pub fn kind_tone(kind: Option<Kind>) -> Tone {
    match kind {
        Some(Kind::Llm) => Tone::Series(2),
        Some(Kind::Tool) => Tone::Series(1),
        Some(Kind::Subagent) => Tone::Series(0),
        Some(Kind::WaitPerson) => Tone::Series(3),
        Some(Kind::Captain) => Tone::Series(4),
        Some(Kind::Idle) | None => Tone::Series(5),
    }
}

#[must_use]
pub fn tone(what: What) -> Tone {
    match what {
        What::Life => Tone::Border,
        What::Stretch(kind, _) => kind_tone(kind),
        What::Sum(kind, _) => kind_tone(Some(kind)),
        What::Money(part, _) => match part {
            Part::Startup => Tone::Series(0),
            Part::Rewarm => Tone::Series(1),
            Part::PlanCheck => Tone::Series(2),
            Part::Reread => Tone::Series(3),
            Part::Work => Tone::Series(4),
        },
    }
}

/// Whose bars to paint: the total's, or a row's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Whose {
    Total,
    Row(usize),
}

fn bars(l: &List, whose: Whose) -> &[Bar] {
    match whose {
        Whose::Total => &l.total,
        Whose::Row(i) => l.items.get(i).map_or(&[], |x| x.bars.as_slice()),
    }
}

/// Paints the bars over the whole of its box, whose bounds it leaves in `area`.
pub fn strip(
    list: Rc<List>,
    whose: Whose,
    slide: Slide,
    height: f32,
    area: Rc<Cell<Bounds<Pixels>>>,
    cx: &App,
) -> impl IntoElement + use<> {
    let colours: Vec<Hsla> = bars(&list, whose)
        .iter()
        .map(|b| tone(b.what).hsla(cx))
        .collect();
    let failed = Tone::Caution.hsla(cx);
    canvas(
        move |bounds, _, _| area.set(bounds),
        move |bounds, (), window, _| {
            // Long lists: only what is on screen costs anything.
            if !window.content_mask().bounds.intersects(&bounds) {
                return;
            }
            for (b, colour) in bars(&list, whose).iter().zip(&colours) {
                let p = b
                    .place(slide.from)
                    .towards(b.place(slide.to), f64::from(slide.t));
                if p.alpha < 0.01 {
                    continue;
                }
                #[allow(clippy::cast_possible_truncation)]
                let (left, wide, alpha, tall) =
                    (p.left as f32, p.width as f32, p.alpha as f32, p.tall as f32);
                let h = THIN_H + (height - THIN_H) * tall;
                // A stretch too short for the row still shows as a sliver.
                let w = (bounds.size.width * wide - px(1.0)).max(px(2.0 * alpha));
                let at = Bounds::new(
                    bounds.origin
                        + point(bounds.size.width * left, (bounds.size.height - px(h)) / 2.0),
                    size(w, px(h)),
                );
                let edge = if b.failed {
                    px(2.0).min(w / 2.0)
                } else {
                    px(0.0)
                };
                window.paint_quad(quad(
                    at,
                    px(3.0).min(w / 2.0),
                    colour.opacity(alpha),
                    edge,
                    failed.opacity(alpha),
                    BorderStyle::Solid,
                ));
            }
        },
    )
    .size_full()
}

fn muted(text: impl Into<SharedString>, cx: &App) -> gpui_kit::Div {
    div()
        .text_xs()
        .text_color(Tone::Muted.hsla(cx))
        .child(text.into())
}

/// The bar over the list with what its colours mean.
pub fn total(
    list: &Rc<List>,
    slide: Slide,
    title: &'static str,
    toggle: Option<AnyElement>,
    cx: &App,
) -> impl IntoElement {
    let area = Rc::new(Cell::new(Bounds::default()));
    let bar = strip(Rc::clone(list), Whose::Total, slide, 22.0, area, cx);
    let legend = legend(list, slide.to);
    let label = legend
        .iter()
        .map(|(_, name, v)| format!("{name} {v}"))
        .collect::<Vec<_>>()
        .join("，"); // lang: as-is (read aloud, never shown)
    v_flex()
        .id("report-total")
        .test_support()
        .aria_label(SharedString::from(label))
        .gap_2()
        .child(
            h_flex()
                .justify_between()
                .min_h(px(28.0))
                .child(heading(title))
                .children(toggle),
        )
        .child(div().h(px(22.0)).w_full().child(bar))
        .child(
            h_flex()
                .flex_wrap()
                .gap_x_5()
                .gap_y_1()
                .text_xs()
                .children(legend.into_iter().map(|(what, name, v)| {
                    h_flex()
                        .gap_2()
                        .child(div().size(px(11.0)).rounded_sm().bg(tone(what).hsla(cx)))
                        .child(name)
                        .child(muted(v, cx))
                })),
        )
}

#[must_use]
pub fn heading(text: &'static str) -> gpui_kit::Div {
    div()
        .text_base()
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
}
