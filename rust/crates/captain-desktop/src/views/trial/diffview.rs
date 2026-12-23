//! The comparison under the cards: the files either version changed, and the open one in a column
//! per version, or once with only what differs. Red and green as in the code tab, the one colour
//! exception Luke kept.

use gpui_kit::component::Sizable as _;
use gpui_kit::component::diff::{Diff, DiffFile, DiffMode, DiffState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Entity, FontWeight, IntoElement, SharedString, TestSupportExt as _, div,
    px,
};

use super::cards::muted;
use super::diff::{Mode, Of, Pane, name, pane_text};
use super::page::TrialPage;
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::views::code::grammars::with_languages;
use crate::{t, tf};

/// Tall enough for a screenful of patch; the tab itself scrolls past it. A file still being read
/// keeps the height: a shorter page would jump to its top (Mac mini 12/23).
const DIFF_H: f32 = 520.0;
/// Under this a column's lines are too short to read: the columns go under each other.
const COLUMN_MIN_W: f32 = 380.0;

/// Three or four rows of file names; a change with more of them scrolls.
const FILES_H: f32 = 120.0;

/// One column's diff view, made anew only when its patch changes.
#[derive(Debug)]
struct Drawn {
    of: Of,
    path: String,
    text: String,
    state: Result<Entity<DiffState>, String>,
}

#[derive(Debug, Default)]
pub struct DiffUi {
    drawn: Vec<Drawn>,
}

impl TrialPage {
    /// Brings the drawn columns up to what has been read.
    pub(super) fn sync_diff(&mut self, cx: &mut Context<Self>) {
        let c = &self.state.compare;
        let mut old = std::mem::take(&mut self.diff_ui.drawn);
        let path = c.path().unwrap_or_default();
        for of in c.columns() {
            let Pane::Patch { text, .. } = c.pane(of) else {
                continue;
            };
            let same = |d: &Drawn| d.of == of && d.path == path && d.text == text;
            if let Some(at) = old.iter().position(same) {
                self.diff_ui.drawn.push(old.swap_remove(at));
                continue;
            }
            let state = DiffFile::parse(text)
                .map(|files| {
                    let files = with_languages(files);
                    cx.new(|cx| DiffState::new(files, cx).with_mode(DiffMode::Unified))
                })
                .map_err(|e| {
                    tf!(
                        "diff 读不懂：第 {} 行 {}",
                        "Could not read the diff: line {} {}",
                        e.line(),
                        e.message()
                    )
                });
            self.diff_ui.drawn.push(Drawn {
                of,
                path: path.clone(),
                text: text.to_owned(),
                state,
            });
        }
    }

    fn mode_switch(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let now = self.state.compare.mode();
        let options = [
            (
                "compare-each",
                Mode::Each,
                t!("各自的改动", "Each one's changes"),
            ),
            (
                "compare-between",
                Mode::Between,
                t!("只看差别", "Only differences"),
            ),
        ];
        h_flex().gap_1().children(options.map(|(id, mode, label)| {
            parts::choice(id, label, mode == now, cx)
                .small()
                .on_click(cx.listener(move |p, _, _, cx| {
                    p.act(cx, |s| s.compare_mode(mode));
                }))
        }))
    }

    fn file_row(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.state.compare.path();
        h_flex()
            .id("compare-files")
            .flex_wrap()
            .gap_1()
            .max_h(px(FILES_H))
            .overflow_y_scroll()
            .children(self.state.compare.paths().into_iter().map(|p| {
                let to = p.clone();
                parts::choice(
                    SharedString::from(format!("compare-file-{p}")),
                    p.clone(),
                    open.as_ref() == Some(&p),
                    cx,
                )
                .small()
                .on_click(cx.listener(move |page, _, _, cx| {
                    page.act(cx, |s| s.compare_file(&to));
                }))
            }))
    }

    fn column(&self, of: Of, cx: &mut Context<Self>) -> impl IntoElement {
        let c = &self.state.compare;
        let pane = c.pane(of);
        let (id, title) = match of {
            Of::Own => ("compare-0".to_owned(), self.version_name(0)),
            Of::Variant(n) => (format!("compare-{n}"), self.version_name(n)),
            Of::Between(a, b) => (
                "compare-both".to_owned(),
                format!("{} → {}", self.version_name(a), self.version_name(b)),
            ),
        };
        let words = pane_text(of, pane);
        let cut = matches!(
            pane,
            Pane::Patch {
                truncated: true,
                ..
            }
        );
        let drawn = self.diff_ui.drawn.iter().find(|d| d.of == of);
        let body: AnyElement = match (words.clone(), drawn.map(|d| &d.state)) {
            (Some(w), _) => div().p_4().child(muted(w, cx)).into_any_element(),
            (None, Some(Ok(state))) => div()
                .h(px(DIFF_H))
                .child(Diff::new(state).line_number(true).header_visible(false))
                .into_any_element(),
            (None, Some(Err(e))) => div().p_4().child(muted(e.clone(), cx)).into_any_element(),
            (None, None) => div().into_any_element(),
        };
        v_flex()
            .id(SharedString::from(id))
            .test_support()
            .aria_label(SharedString::from(format!(
                "{title} {}",
                words.unwrap_or_default()
            )))
            .flex_1()
            .min_w(px(COLUMN_MIN_W))
            .overflow_hidden()
            .rounded_lg()
            .border_1()
            .border_color(Tone::Border.hsla(cx))
            .child(
                h_flex()
                    .gap_3()
                    .px_4()
                    .py_2()
                    .bg(Tone::Surface.hsla(cx))
                    .child(
                        div()
                            .flex_none()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .children(c.counts(of).map(|n| muted(n, cx)))
                    .when(cut, |d| {
                        d.child(
                            div()
                                .text_sm()
                                .text_color(Tone::Caution.hsla(cx))
                                .child(t!("太长，已截断", "Too long, truncated")),
                        )
                    }),
            )
            .child(div().min_h(px(DIFF_H)).child(body))
    }

    /// `#1 haiku`: the number the cards use, with the model behind it.
    fn version_name(&self, n: u32) -> String {
        let model = self
            .state
            .shown
            .iter()
            .flat_map(|t| &t.variants)
            .find(|v| v.variant == n)
            .map(super::labels::model_effort);
        match model {
            Some(m) => format!("{} {m}", name(n)),
            None => name(n),
        }
    }
}

pub(super) fn render(page: &TrialPage, cx: &mut Context<TrialPage>) -> Option<AnyElement> {
    let c = &page.state.compare;
    if c.ticks().is_empty() {
        return None;
    }
    let columns: Vec<_> = c
        .columns()
        .into_iter()
        .map(|of| page.column(of, cx).into_any_element())
        .collect();
    Some(
        v_flex()
            .id("trial-diff")
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .items_start()
                    .child(div().flex_1().min_w_0().child(page.file_row(cx)))
                    .when(c.pair().is_some(), |d| d.child(page.mode_switch(cx)))
                    .child(
                        parts::secondary("diff-close", t!("关闭", "Close"), cx)
                            .small()
                            .on_click(cx.listener(|p, _, _, cx| {
                                p.state.compare.close();
                                p.sync_diff(cx);
                                cx.notify();
                            })),
                    ),
            )
            .child(h_flex().flex_wrap().items_start().gap_3().children(columns))
            .into_any_element(),
    )
}
