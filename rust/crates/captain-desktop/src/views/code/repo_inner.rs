//! A patch file in [`super::RepoView`]: drawn as the diff it holds, its text one click away.

use std::sync::Arc;

use gpui_kit::component::Sizable as _;
use gpui_kit::component::diff::DiffMode;
use gpui_kit::prelude::*;

use super::super::inner::is_patch;
use super::super::inner_draw::Inner;
use super::super::review::Side;
use super::{File, RepoView, Shown};
use crate::t;
use crate::ui::parts;

/// How a patch file is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Held {
    /// As the diff it holds.
    Drawn,
    Text,
}

impl File {
    /// The diff the file holds, unless its text is asked for.
    pub(super) fn drawn(&self, held: Held) -> Option<&Inner> {
        self.inner.as_ref().filter(|_| held == Held::Drawn)
    }
}

impl RepoView {
    /// `to`: the line to go to in the file.
    pub(super) fn draw_inner(&mut self, text: &str, to: Option<u32>, cx: &mut Context<Self>) {
        let Shown::File(f) = &mut self.shown else {
            return;
        };
        let was = f.inner.take();
        if !is_patch(&f.path, text) {
            return;
        }
        // Nothing is commented on here, so there is no diff to find a comment's place in.
        let place = (Arc::from(""), Side::New);
        f.inner = Inner::read(text, place, (false, DiffMode::Unified), was.as_ref(), cx);
        if let (Some(inner), Some(to)) = (&f.inner, to) {
            inner.go(to, cx);
        }
    }

    pub(super) fn raw_switch(
        &self,
        f: &File,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        f.inner.as_ref()?;
        let (label, other) = match self.held {
            Held::Text => (t!("画成 diff", "As a diff"), Held::Drawn),
            Held::Drawn => (t!("原文", "As text"), Held::Text),
        };
        Some(
            parts::secondary("repo-raw", label, cx)
                .small()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.held = other;
                    cx.notify();
                })),
        )
    }
}
