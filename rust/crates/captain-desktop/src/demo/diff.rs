//! Side-by-side diff of a task's change, with gpui-kit's virtualized diff view.
use gpui_kit::{
    Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Window,
    component::diff::{Diff, DiffFile, DiffMode, DiffState},
    div,
    prelude::*,
};

use super::sample;

#[derive(Debug)]
pub struct DiffPanel {
    state: Entity<DiffState>,
    parse_error: Option<String>,
}

impl DiffPanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let (files, parse_error) = match DiffFile::parse(sample::PATCH) {
            Ok(files) => (files, None),
            Err(e) => (
                Vec::new(),
                Some(format!("第 {} 行：{}", e.line(), e.message())),
            ),
        };
        let state = cx.new(|cx| DiffState::new(files, cx).with_mode(DiffMode::Split));
        Self { state, parse_error }
    }

    #[must_use]
    pub fn state(&self) -> &Entity<DiffState> {
        &self.state
    }
}

impl Render for DiffPanel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("diff")
            .size_full()
            .p_3()
            .children(self.parse_error.clone())
            .child(Diff::new(&self.state).line_number(true).sticky_header(true))
    }
}
