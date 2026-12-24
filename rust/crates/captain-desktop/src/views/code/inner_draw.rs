//! A patch file drawn as the diff it holds ([`super::inner`]), with its files to jump to: the
//! diff of a reviewed pull request can have dozens.

use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::diff::{
    Diff, DiffAnnotation, DiffFile, DiffFileStatus, DiffLinePosition, DiffLineRange, DiffMode,
    DiffParseOptions, DiffSide, DiffState,
};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Entity, SharedString, TestSupportExt as _, div, px, uniform_list};

use super::grammars::with_languages;
use super::inner::Lines;
use super::model::FileStatus;
use super::notes::diff_side;
use super::review::Side;
use crate::tf;
use crate::ui::language::files as so_many_files;
use crate::ui::tone::Tone;

/// This many of the patch's files are in sight; the others are a scroll away.
const ROWS: usize = 6;
const ROW_H: f32 = 24.;

/// One file of the patch, in the list over the diff.
struct Row {
    path: SharedString,
    status: FileStatus,
    added: usize,
    deleted: usize,
}

/// Cheap to clone: a drawn patch is kept for going back to its file.
#[derive(Clone)]
#[allow(missing_debug_implementations)] // holds entities
pub struct Inner {
    /// The patch file's own diff with every line of it: what comments are placed in.
    pub full: Arc<str>,
    /// The side of that diff the patch is on.
    side: Side,
    lines: Rc<Lines>,
    rows: Rc<Vec<Row>>,
    state: Entity<DiffState>,
}

const fn side_of(s: DiffSide) -> Side {
    match s {
        DiffSide::Original => Side::Old,
        DiffSide::Modified => Side::New,
    }
}

fn number(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn parse(text: &str, cut: bool) -> Option<Vec<DiffFile>> {
    let read = |cut| DiffFile::parse_with(text, DiffParseOptions::new().truncated_hunks(cut)).ok();
    // One written or trimmed by hand may have fewer lines than its headers say.
    let files = read(cut).or_else(|| read(true))?;
    (!files.is_empty()).then_some(files)
}

impl Inner {
    /// `None` when the text is no patch that can be drawn: it is then shown as it is. `was`: the
    /// same file before it changed, whose place on screen is kept.
    pub fn read(
        text: &str,
        (full, side): (Arc<str>, Side),
        (cut, mode): (bool, DiffMode),
        was: Option<&Self>,
        cx: &mut App,
    ) -> Option<Self> {
        let files = parse(text, cut)?;
        let lines = Lines::of(text);
        let rows: Vec<Row> = files.iter().map(row).collect();
        // Lines are named by file and number: with a file in there twice (several commits), or read
        // in another way than the diff was, a comment could end up on the wrong one.
        let twice = (1..rows.len()).any(|i| rows[..i].iter().any(|r| r.path == rows[i].path));
        if twice || lines.files() != rows.len() {
            return None;
        }
        let files = with_languages(files);
        let state = if let Some(was) = was {
            let top = was.top(cx);
            was.state.update(cx, |s, cx| {
                s.set_files(files, cx);
                if let Some(top) = top {
                    s.scroll_to_line(top, cx);
                }
            });
            was.state.clone()
        } else {
            cx.new(|cx| DiffState::new(files, cx).with_mode(mode))
        };
        Some(Self {
            full,
            side,
            lines: Rc::new(lines),
            rows: Rc::new(rows),
            state,
        })
    }

    pub fn set_mode(&self, mode: DiffMode, cx: &mut App) {
        self.state.update(cx, |s, cx| s.set_mode(mode, cx));
    }

    pub fn has_selection(&self, cx: &App) -> bool {
        let s = self.state.read(cx);
        s.selected_lines().is_some() || !s.selected_text(cx).is_empty()
    }

    fn top(&self, cx: &App) -> Option<DiffLinePosition> {
        let s = self.state.read(cx);
        s.top_visible_line(DiffSide::Modified)
            .or_else(|| s.top_visible_line(DiffSide::Original))
    }

    /// To a line of the patch file, or the next one that is drawn.
    pub fn go(&self, line: u32, cx: &mut App) {
        let at = self.lines.near(line).and_then(|(file, side, n)| {
            let path = self.rows.get(file)?.path.clone();
            Some(DiffLinePosition::new(path, diff_side(side), n as usize))
        });
        if let Some(at) = at {
            self.state.update(cx, |s, cx| s.scroll_to_line(at, cx));
        }
    }

    #[must_use]
    pub const fn state(&self) -> &Entity<DiffState> {
        &self.state
    }

    fn file(&self, path: &str) -> Option<usize> {
        self.rows.iter().position(|r| r.path == path)
    }

    /// The patch file's line at the top.
    #[must_use]
    pub fn top_line(&self, cx: &App) -> Option<u32> {
        let top = self.top(cx)?;
        let file = self.file(top.path())?;
        self.lines.at(file, side_of(top.side()), number(top.line()))
    }

    /// The patch file's line that is selected here, else the one at the top.
    #[must_use]
    pub fn line(&self, cx: &App) -> Option<u32> {
        let Some(r) = self.state.read(cx).selected_lines() else {
            return self.top_line(cx);
        };
        let file = self.file(r.path())?;
        self.lines.at(file, side_of(r.side()), number(r.start()))
    }

    /// Lines picked here, as lines of the patch file itself (`path`).
    #[must_use]
    pub fn outer(&self, path: &str, r: &DiffLineRange) -> Option<DiffLineRange> {
        let from = (side_of(r.side()), number(r.start()));
        let to = (side_of(r.end_side()), number(r.end()));
        let at = self.lines.range(self.file(r.path())?, from, to)?;
        let (from, to) = (*at.start() as usize, *at.end() as usize);
        Some(DiffLineRange::new(
            path.to_owned(),
            diff_side(self.side),
            from,
            to,
        ))
    }

    /// A comment on the patch file, at the line drawn here. One on a line that is not code here, or
    /// not there any more, goes over the first file.
    #[must_use]
    pub fn mark(&self, a: &DiffAnnotation) -> DiffAnnotation {
        let drawn = a
            .position()
            .filter(|p| p.side() == diff_side(self.side))
            .and_then(|p| self.lines.drawn(number(p.line())))
            .and_then(|(file, side, n)| {
                let path = self.rows.get(file)?.path.clone();
                Some(DiffLinePosition::new(path, diff_side(side), n as usize))
            });
        match drawn {
            Some(at) => DiffAnnotation::line(a.id().clone(), at),
            None => DiffAnnotation::file(
                a.id().clone(),
                self.rows
                    .first()
                    .map(|r| r.path.clone())
                    .unwrap_or_default(),
            ),
        }
    }

    /// `with`: what the page adds to the diff, such as its comments.
    pub fn draw(&self, with: impl FnOnce(Diff) -> Diff, cx: &App) -> AnyElement {
        let diff = Diff::new(&self.state)
            .line_number(true)
            .sticky_header(true)
            .soft_wrap(true);
        v_flex()
            .size_full()
            .min_h_0()
            .when(self.rows.len() > 1, |d| d.child(self.files(cx)))
            .child(
                div()
                    .id("patch-diff")
                    .test_support()
                    .aria_label("diff")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(with(diff)),
            )
            .into_any_element()
    }

    /// The files in the patch; a click goes to one.
    fn files(&self, cx: &App) -> impl IntoElement + use<> {
        let sum = |of: fn(&Row) -> usize| self.rows.iter().map(of).sum::<usize>();
        let (added, deleted) = (sum(|r| r.added), sum(|r| r.deleted));
        let title: SharedString = tf!(
            "这个补丁改了 {}  +{added} −{deleted}",
            "This patch changes {}  +{added} −{deleted}",
            so_many_files(self.rows.len() as u64)
        )
        .into();
        let (rows, state) = (self.rows.clone(), self.state.clone());
        let seen = u16::try_from(rows.len().min(ROWS)).unwrap_or(1);
        v_flex()
            .flex_none()
            .w_full()
            .pb_1()
            .border_b_1()
            .border_color(Tone::Border.hsla(cx))
            .child(
                div()
                    .id("patch-files")
                    .test_support()
                    .aria_label(title.clone())
                    .px_3()
                    .py_1()
                    .text_xs()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(title),
            )
            .child(
                uniform_list(
                    "patch-file-list",
                    rows.len(),
                    move |range: Range<usize>, _, cx| {
                        let seen = rows.get(range.clone()).unwrap_or_default();
                        let rows = range.zip(seen).map(|(i, r)| file_row(i, r, &state, cx));
                        rows.collect::<Vec<_>>()
                    },
                )
                .w_full()
                .h(px(ROW_H * f32::from(seen))),
            )
    }
}

fn row(f: &DiffFile) -> Row {
    Row {
        path: f.path().clone(),
        status: match f.status() {
            DiffFileStatus::Added => FileStatus::Added,
            DiffFileStatus::Deleted => FileStatus::Deleted,
            DiffFileStatus::Renamed => FileStatus::Renamed,
            DiffFileStatus::Copied => FileStatus::Copied,
            _ => FileStatus::Modified,
        },
        added: f.additions(),
        deleted: f.deletions(),
    }
}

fn file_row(i: usize, r: &Row, state: &Entity<DiffState>, cx: &App) -> AnyElement {
    let (path, state) = (r.path.clone(), state.clone());
    let muted = Tone::Muted.hsla(cx);
    h_flex()
        .id(("patch-file", i))
        .test_support()
        .aria_label(path.clone())
        .w_full()
        .h(px(ROW_H))
        .px_3()
        .gap_2()
        .text_sm()
        .cursor_pointer()
        .hover(|d| d.bg(Tone::Selected.hsla(cx)))
        .child(
            div()
                .flex_none()
                .w(px(12.))
                .font_family(crate::ui::mono(cx))
                .text_color(muted)
                .child(r.status.letter().to_string()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                // Its name is at the end.
                .text_ellipsis_start()
                .font_family(crate::ui::mono(cx))
                .child(r.path.clone()),
        )
        .child(
            div()
                .flex_none()
                .text_xs()
                .text_color(muted)
                .child(format!("+{} −{}", r.added, r.deleted)),
        )
        .on_click(move |_, _, cx| state.update(cx, |s, cx| s.scroll_to_file(&path, cx)))
        .into_any_element()
}
