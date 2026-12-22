//! A variant diff drawn with gpui-kit's `Diff` (split or unified, its default red/green: the one
//! colour exception Luke kept, as in the code tab). Files without a patch are listed by name.

use gpui_kit::component::diff::{Diff, DiffFile, DiffMode, DiffState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Entity, IntoElement, TestSupportExt as _, div, px};

use super::page::TrialPage;
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::views::code::grammars::with_languages;
use crate::{t, tf};

/// Tall enough for a screenful of patch; the tab itself scrolls past it.
const DIFF_H: f32 = 520.0;

/// The diff view for the patches read so far, rebuilt only when they change.
#[derive(Debug, Default)]
pub struct DiffUi {
    key: String,
    state: Option<Entity<DiffState>>,
    error: Option<String>,
    pub(super) mode: Option<DiffMode>,
}

impl TrialPage {
    /// Brings the diff view up to the state's diff once its patches are in.
    pub(super) fn sync_diff(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.state.diff.as_ref().filter(|d| d.ready()) else {
            if self.state.diff.is_none() {
                self.diff_ui = DiffUi {
                    mode: self.diff_ui.mode,
                    ..DiffUi::default()
                };
            }
            return;
        };
        let patch = d.patch();
        let key = format!("{}#{}#{}", d.title, d.files.len(), patch.len());
        if key == self.diff_ui.key {
            return;
        }
        let mode = self.diff_ui.mode.unwrap_or(DiffMode::Split);
        self.diff_ui.key = key;
        self.diff_ui.state = None;
        self.diff_ui.error = None;
        if patch.is_empty() {
            return;
        }
        match DiffFile::parse(&patch) {
            Ok(files) => {
                let files = with_languages(files);
                self.diff_ui.state = Some(cx.new(|cx| DiffState::new(files, cx).with_mode(mode)));
            }
            Err(e) => {
                self.diff_ui.error = Some(tf!(
                    "diff 读不懂：第 {} 行 {}",
                    "Could not read the diff: line {} {}",
                    e.line(),
                    e.message()
                ));
            }
        }
    }

    fn toggle_diff_mode(&mut self, cx: &mut Context<Self>) {
        let next = if self.diff_ui.mode.unwrap_or(DiffMode::Split) == DiffMode::Split {
            DiffMode::Unified
        } else {
            DiffMode::Split
        };
        self.diff_ui.mode = Some(next);
        self.diff_ui.key.clear();
        self.sync_diff(cx);
        cx.notify();
    }
}

fn muted(text: String, cx: &Context<TrialPage>) -> AnyElement {
    div()
        .text_sm()
        .text_color(Tone::Muted.hsla(cx))
        .child(text)
        .into_any_element()
}

pub(super) fn render(page: &TrialPage, cx: &mut Context<TrialPage>) -> Option<AnyElement> {
    let d = page.state.diff.as_ref().filter(|d| d.a != 0)?;
    let ui = &page.diff_ui;
    let split = ui.mode.unwrap_or(DiffMode::Split) == DiffMode::Split;
    let head = h_flex()
        .gap_2()
        .child(div().text_lg().child(tf!("改动 {}", "Changes {}", d.title)))
        .when(d.truncated, |h| {
            h.child(
                div()
                    .text_sm()
                    .text_color(Tone::Caution.hsla(cx))
                    .child(t!("太长，已截断", "Too long, truncated")),
            )
        })
        .child(div().flex_1())
        .child(
            parts::secondary(
                "diff-mode",
                if split {
                    t!("统一视图", "Unified")
                } else {
                    t!("并排视图", "Side by side")
                },
                cx,
            )
            .on_click(cx.listener(|p, _, _, cx| p.toggle_diff_mode(cx))),
        )
        .child(
            parts::secondary("diff-close", t!("关闭", "Close"), cx).on_click(cx.listener(
                |p, _, _, cx| {
                    p.state.close_diff();
                    p.sync_diff(cx);
                    cx.notify();
                },
            )),
        );
    let read = d
        .files
        .iter()
        .filter(|f| f.patch.is_some() || f.error.is_some())
        .count();
    let body = if !d.ready() {
        muted(
            tf!(
                "读取中… {read}/{}",
                "Loading… {read}/{}",
                d.files.len().max(1)
            ),
            cx,
        )
    } else if d.files.is_empty() && d.b == Some(0) {
        muted(t!("和原来的一样", "Same as the original").into(), cx)
    } else if d.files.is_empty() {
        muted(t!("没有改动", "No changes").into(), cx)
    } else if let Some(e) = &ui.error {
        muted(e.clone(), cx)
    } else if let Some(state) = &ui.state {
        div()
            .id("trial-diff-view")
            .test_support()
            .aria_label("diff")
            .h(px(DIFF_H))
            .child(Diff::new(state).line_number(true).sticky_header(true))
            .into_any_element()
    } else {
        div().into_any_element()
    };
    let unshown = if d.ready() { d.unshown() } else { Vec::new() };
    Some(
        v_flex()
            .id("trial-diff")
            .gap_2()
            .child(head)
            .child(body)
            .children(
                unshown
                    .into_iter()
                    .map(|(p, why)| muted(tf!("{p}（{why}）", "{p} ({why})"), cx)),
            )
            .into_any_element(),
    )
}
