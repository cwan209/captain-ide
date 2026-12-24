//! The switch between a task's changes and its whole repository. Part of [`super::CodeView`].

use gpui_kit::component::{Sizable as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Div, Entity, div};

use super::super::model::Row;
use super::super::repo_view::RepoView;
use super::CodeView;
use crate::t;
use crate::ui::parts;
use crate::ui::tone::Tone;

/// The whole repository, kept once the person asked for it.
#[derive(Default)]
pub(super) struct Repo {
    view: Option<Entity<RepoView>>,
    on: bool,
}

impl CodeView {
    /// The whole repository, when it is what the person looks at. A list read again may say the
    /// task works without one.
    pub(super) fn repo_on_screen(&self) -> Option<&Entity<RepoView>> {
        self.repo
            .view
            .as_ref()
            .filter(|_| self.repo.on && !self.is_plain())
    }

    /// Either way the file open in one mode is the one open in the other, where that has it.
    fn show_repo(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.repo.on == on {
            return;
        }
        self.repo.on = on;
        let at = self.selected.clone();
        if !on {
            let there = self
                .repo
                .view
                .as_ref()
                .and_then(|r| r.read(cx).open_path().map(str::to_owned));
            let changed = there.filter(|p| {
                self.rows()
                    .iter()
                    .any(|r| matches!(r, Row::File { path, .. } if path == p))
            });
            if let Some(path) = changed
                && at.as_ref() != Some(&path)
            {
                self.open_file(path, cx);
            }
        } else if let Some(repo) = &self.repo.view {
            if let Some(d) = self.state.diff(&self.task_id) {
                repo.update(cx, |r, cx| {
                    r.listed(d, true, cx);
                    if let Some(path) = at.filter(|p| r.open_path() != Some(p.as_str())) {
                        r.show(path, cx);
                    }
                });
            }
        } else {
            let (task, stacked) = (self.task_id.clone(), self.stacked);
            let changes = self.state.diff(&task);
            self.repo.view = Some(cx.new(|cx| {
                let mut r = RepoView::new(&task, changes, at, cx);
                r.stacked = stacked;
                r
            }));
        }
        cx.notify();
    }

    /// The changes were listed again.
    pub(super) fn tell_repo(&self, follow: bool, cx: &mut Context<Self>) {
        if let Some(repo) = self.repo_on_screen()
            && let Some(d) = self.state.diff(&self.task_id)
        {
            repo.update(cx, |r, cx| r.listed(d, follow, cx));
        }
    }

    pub(in crate::views::code) fn shape_repo(&self, cx: &mut Context<Self>) {
        if let Some(repo) = &self.repo.view {
            repo.update(cx, |r, cx| {
                r.stacked = self.stacked;
                cx.notify();
            });
        }
    }

    /// Nothing to switch before the changes are listed, or without a repository.
    pub(super) fn mode_bar(&self, cx: &Context<Self>) -> Option<Div> {
        if self.is_plain() || self.state.diff(&self.task_id).is_none() {
            return None;
        }
        let choice = |id: &'static str, label: &'static str, repo: bool| {
            parts::choice(id, label, self.repo.on == repo, cx)
                .small()
                .on_click(cx.listener(move |this, _, _, cx| this.show_repo(repo, cx)))
        };
        // The whole repository is for reading anything, tests too.
        let tests = (!self.repo.on).then(|| self.tests_switch(cx)).flatten();
        Some(
            h_flex()
                .flex_none()
                .flex_wrap()
                .gap_1()
                .px_3()
                .py_1()
                .border_b_1()
                .border_color(Tone::Border.hsla(cx))
                .child(choice("code-mode-changes", t!("改动", "Changes"), false))
                .child(choice("code-mode-repo", t!("整个仓库", "Whole repo"), true))
                .children(tests.map(|b| div().ml_auto().child(b))),
        )
    }
}
