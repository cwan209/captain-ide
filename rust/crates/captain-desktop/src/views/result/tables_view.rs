//! The drawing of a task's tables on the 产出 page: read through the daemon, laid out once.

use captain_client::CallOptions;
use gpui_kit::base::text::{TextView, TextViewState};
use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, AsyncApp, Entity, FontWeight, SharedString, TestSupportExt as _,
    base::MarkdownExtensions, div,
};
use serde_json::Value;

use super::tables::{self, Drawn};
use crate::store::Store;
use crate::tf;
use crate::ui::diagram::with_diagrams;
use crate::views::task::files;
use crate::views::task::menu::calls::Call;

pub struct TablesView {
    drawn: Drawn,
    laid: Entity<TextViewState>,
}

/// Reads the SQL files the task added; none is what most tasks have.
pub async fn read(store: &Entity<Store>, task: &str, cx: &mut AsyncApp) -> Option<Drawn> {
    let diff = ask(store, &files::diff_call(task), cx).await?;
    let mut all = Vec::new();
    for path in tables::files(&diff) {
        all.extend(ask(store, &tables::read_call(task, &path), cx).await);
    }
    tables::draw(all.iter().filter_map(tables::content))
}

async fn ask(store: &Entity<Store>, c: &Call, cx: &mut AsyncApp) -> Option<Value> {
    let got = cx.update(|cx| {
        let store = store.read(cx);
        store.call(c.method, &c.params, &CallOptions::default(), cx)
    });
    got.await.ok()
}

impl TablesView {
    /// The view for `drawn`: the one there was when it says the same, so nothing moves.
    pub fn next(old: Option<Self>, drawn: Option<Drawn>, cx: &mut App) -> Option<Self> {
        let drawn = drawn?;
        if let Some(old) = old.filter(|o| o.drawn == drawn) {
            return Some(old);
        }
        let text = format!("```mermaid\n{}```", drawn.source);
        let laid = cx.new(|cx| TextViewState::markdown(&text, cx));
        Some(Self { drawn, laid })
    }

    pub fn show(&self) -> AnyElement {
        let n = self.drawn.count;
        let title = SharedString::from(if n == 1 {
            tf!("{n} 张表", "{n} table")
        } else {
            tf!("{n} 张表", "{n} tables")
        });
        let picture = TextView::new(&self.laid)
            .markdown_extensions(with_diagrams(MarkdownExtensions::default().raw_html(false)));
        v_flex()
            .id("result-tables")
            .test_support()
            .aria_label(title.clone())
            .gap_2()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(picture)
            .into_any_element()
    }
}
