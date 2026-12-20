//! A variant diff, file by file. Until line C's shared diff view is in main this draws the patch
//! lines itself with the app's diff tones; swapping to C's component is a one-call change here.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, IntoElement, SharedString, div};

use super::diff::DiffView;
use super::page::TrialPage;
use crate::ui::tone::Tone;

/// Lines shown per file before "…"; the whole patch is one click away in the code tab.
const MAX_LINES: usize = 400;

/// macOS has no font named "monospace": GPUI falls back to the proportional UI font there.
#[cfg(target_os = "macos")]
const MONO: &str = "Menlo";
#[cfg(not(target_os = "macos"))]
const MONO: &str = "monospace";

pub(super) fn render(d: &DiffView, cx: &mut Context<TrialPage>) -> AnyElement {
    let mut col = v_flex().id("trial-diff").gap_2().child(
        h_flex()
            .gap_2()
            .child(div().text_lg().child(format!("改动 {}", d.title)))
            .when(d.truncated, |h| {
                h.child(
                    div()
                        .text_sm()
                        .text_color(Tone::Caution.hsla(cx))
                        .child("太长，已截断"),
                )
            })
            .child(div().flex_1())
            .child(
                Button::new("diff-close")
                    .label("关闭")
                    .ghost()
                    .on_click(cx.listener(|p, _, _, cx| {
                        p.state.close_diff();
                        cx.notify();
                    })),
            ),
    );
    if !d.ready() {
        col = col.child(
            div()
                .text_sm()
                .text_color(Tone::Muted.hsla(cx))
                .child("读取中…"),
        );
    } else if d.files.is_empty() {
        col = col.child(
            div()
                .text_sm()
                .text_color(Tone::Muted.hsla(cx))
                .child("没有改动"),
        );
    }
    for (i, f) in d.files.iter().enumerate() {
        let counts = format!(
            "+{} −{}",
            f.additions.unwrap_or(0),
            f.deletions.unwrap_or(0)
        );
        let mut file = v_flex()
            .id(SharedString::from(format!("diff-file-{i}")))
            .child(
                h_flex()
                    .gap_2()
                    .child(div().text_sm().child(f.path.clone()))
                    .child(
                        div()
                            .text_xs()
                            .text_color(Tone::Muted.hsla(cx))
                            .child(counts),
                    ),
            );
        let body = if f.binary {
            Some("（二进制文件）".to_owned())
        } else {
            f.error.as_ref().map(|e| format!("（读不了：{e}）"))
        };
        if let Some(b) = body {
            file = file.child(div().text_xs().text_color(Tone::Muted.hsla(cx)).child(b));
        }
        if let Some(p) = &f.patch {
            for line in p.lines().take(MAX_LINES) {
                let bg = if line.starts_with('+') && !line.starts_with("+++") {
                    Some(Tone::DiffAdd)
                } else if line.starts_with('-') && !line.starts_with("---") {
                    Some(Tone::DiffDelete)
                } else {
                    None
                };
                file = file.child(
                    div()
                        .font_family(MONO)
                        .text_xs()
                        .whitespace_nowrap()
                        .when_some(bg, |d, t| d.bg(t.hsla(cx)))
                        .when(line.starts_with("@@"), |d| {
                            d.text_color(Tone::Muted.hsla(cx))
                        })
                        .child(line.to_owned()),
                );
            }
        }
        col = col.child(file);
    }
    col.into_any_element()
}
