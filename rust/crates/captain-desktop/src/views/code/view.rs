//! The task page's code tab: the node's changed files on the left; on the right one file's diff
//! (gpui-kit `Diff`, split or unified, its default red/green: Luke 12/20) or, for a task without a
//! repository, the file's text in a read-only editor. Both colour code by language (tree-sitter,
//! the theme's light or dark palette). An unmerged subtask's row moves the page to that subtask.
//! The task page (line P) embeds this with [`CodeView::new`] and [`CodeView::set_task`].

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use gpui_kit::component::diff::{Diff, DiffAnnotation, DiffMode, DiffSide, DiffState};
use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Entity, SharedString, Subscription, TestSupportExt as _, div, px, relative,
};
use serde_json::Value;

use super::editor_line::{line_in_view, new_line_for_old};
use super::grammars;
use super::live::Watch;
use super::model::{Body, ReadResult, Row, diff_call, parse, read_call};
use super::note::diff_note;
use super::notes::Notes;
use super::patches::has_lines;
use super::review::{counts, gone};
use super::state::{CodeState, STALE};
use super::tree::language;
use crate::app::nav;
use crate::app::routes::{Route, TaskTab};
use crate::store::Store;
use crate::ui::tone::Tone;
use crate::views::Call;
use crate::views::reader::file::is_markdown;
use crate::{t, tf};
use captain_client::CallOptions;

#[path = "view_page.rs"]
mod page;
#[path = "view_patch.rs"]
mod patch;

/// Rows the sticky headers hide at the top of the diff when it is scrolled.
const STICKY_ROWS: u32 = 2;

/// What the right side shows.
enum Shown {
    Nothing,
    /// Asked for, not here yet: the row is selected at once.
    Loading,
    Patch {
        path: String,
        text: Arc<str>,
        /// The daemon left out the end of it.
        cut: bool,
        state: Entity<DiffState>,
        /// Where "open in editor" goes when nothing is selected or scrolled to.
        first: Option<u32>,
    },
    Text {
        path: String,
        body: Body,
        /// Made at the first render, which has the window an editor needs.
        editor: Option<Entity<EditorState>>,
    },
    /// A file with comments that the diff does not list any more.
    Gone(String),
    Error(SharedString),
}

#[allow(missing_debug_implementations)] // holds entities
pub struct CodeView {
    task_id: String,
    state: CodeState,
    shown: Shown,
    mode: DiffMode,
    /// The mode the person picked, and whether the page was stacked then: what suits the wide page
    /// does not suit the column beside the terminal. Until then the room decides.
    picked: Option<(bool, DiffMode)>,
    /// The file list is over the diff: beside the terminal there is no room for it at the left.
    pub(super) stacked: bool,
    /// Set by the page that holds this view; [`CodeView::watch`] also reads again.
    pub(crate) watch: Watch,
    /// The open file as a document, and which files are shown as one.
    page: Option<page::Page>,
    pages: page::AsPage,
    /// Task events seen when the diff was last asked for: new commits arrive as task events.
    seen: u64,
    /// The file last clicked: a slower reply for an earlier click must not replace it.
    selected: Option<String>,
    /// Diffs built lately, newest last, so going back to a file is instant.
    built: Vec<Built>,
    /// A patch is being fetched ahead.
    prefetching: bool,
    /// The list will be asked for again shortly.
    later: bool,
    /// Lists asked for and not answered yet.
    asking: usize,
    notes: Entity<Notes>,
    /// Where the comments go in the shown diff, and what that was worked out from.
    marks: (u64, Option<Arc<str>>, Vec<DiffAnnotation>),
    _subs: Vec<Subscription>,
}

/// A built diff: (node, path), the patch text it was built from, its state.
type Built = ((String, String), Arc<str>, Entity<DiffState>);

/// Diffs kept built for going back: each holds its rows and colours.
const BUILT_MAX: usize = 12;

fn task_events(store: &Store) -> u64 {
    store.data().news("task")
}

impl CodeView {
    pub fn new(task_id: impl Into<String>, cx: &mut Context<Self>) -> Self {
        let store = nav::store(cx);
        let task_id = task_id.into();
        let notes = cx.new(|cx| Notes::new(&task_id, cx));
        let subs = vec![
            cx.observe(&store, |this, store, cx| {
                let n = task_events(store.read(cx));
                if n != this.seen && this.watch != Watch::Away {
                    this.seen = n;
                    // Clicked while the daemon was down: the file is still the one wanted.
                    if let (Shown::Error(_), Some(path)) = (&this.shown, this.selected.clone()) {
                        this.open_file(path, cx);
                    }
                    this.refresh(false, cx);
                    this.notes.update(cx, Notes::fetch);
                }
            }),
            cx.observe(&notes, |_, _, cx| cx.notify()),
        ];
        let mut this = Self {
            task_id,
            state: CodeState::default(),
            shown: Shown::Nothing,
            mode: DiffMode::Split,
            picked: None,
            stacked: false,
            watch: Watch::Open,
            page: None,
            pages: page::AsPage {
                diffs: false,
                files: true,
            },
            seen: task_events(store.read(cx)),
            selected: None,
            built: Vec::new(),
            prefetching: false,
            later: false,
            asking: 0,
            notes,
            marks: (0, None, Vec::new()),
            _subs: subs,
        };
        this.refresh(false, cx);
        Self::keep_current(cx);
        this
    }

    /// The first list for this node is on its way: nothing to pick from yet.
    pub(super) fn reading(&self) -> bool {
        self.asking() && self.state.diff(&self.task_id).is_none()
    }

    pub(super) const fn asking(&self) -> bool {
        self.asking > 0
    }

    pub(super) fn task(&self) -> &str {
        &self.task_id
    }

    /// The tree list selected another node.
    pub fn set_task(&mut self, task_id: &str, cx: &mut Context<Self>) {
        if self.task_id != task_id {
            task_id.clone_into(&mut self.task_id);
            self.shown = Shown::Nothing;
            self.selected = None;
            self.page = None;
            self.notes.update(cx, |n, cx| n.set_task(task_id, cx));
            self.refresh(false, cx);
        }
    }

    fn send(
        call: &Call,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Result<Value, captain_protocol::CaptainError>, &mut Context<Self>)
        + 'static,
    ) {
        let task =
            nav::store(cx)
                .read(cx)
                .call(call.method, &call.params, &CallOptions::default(), cx);
        cx.spawn(async move |this, cx| {
            let reply = task.await;
            this.update(cx, |this, cx| {
                done(this, reply, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// `force`: the person clicked; files can change outside Captain (a commit, a file added
    /// by hand) without any task event, so the list is asked again then (#684),
    /// or opened the tab. Otherwise a list asked for a moment ago is asked again once it is
    /// [`STALE`], so the last of several quick events is never missed.
    ///
    /// The open file follows the list.
    pub fn refresh(&mut self, force: bool, cx: &mut Context<Self>) {
        let now = Instant::now();
        if !force && !self.state.wants_diff(&self.task_id, now) {
            if !std::mem::replace(&mut self.later, true) {
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(STALE).await;
                    let _ = this.update(cx, |this, cx| {
                        this.later = false;
                        this.refresh(true, cx);
                    });
                })
                .detach();
            }
            return;
        }
        self.relist(true, cx);
    }

    /// Ask for the list again. `follow`: the open file too; a click asked for that one already.
    pub(super) fn relist(&mut self, follow: bool, cx: &mut Context<Self>) {
        self.state.asked(&self.task_id, Instant::now());
        self.asking += 1;
        let task = self.task_id.clone();
        Self::send(&diff_call(&task, None), cx, move |this, reply, cx| {
            this.asking -= 1;
            let here = this.task_id == task;
            if let Some(next) = this.state.on_diff(&task, reply) {
                Self::send(&next, cx, move |this, reply, _| {
                    this.state.on_tree(&task, reply);
                });
            }
            if follow && here {
                this.follow(cx);
            }
            this.open_first(cx);
            this.prefetch(cx);
        });
    }

    /// A comment half written on another file is kept as one not sent, where the bar counts it.
    fn select(&mut self, path: &str, cx: &mut Context<Self>) {
        if self.selected.as_deref() != Some(path) {
            self.selected = Some(path.to_owned());
            self.notes.update(cx, |n, cx| {
                n.put_away(cx);
            });
        }
    }

    #[must_use]
    pub const fn notes(&self) -> &Entity<Notes> {
        &self.notes
    }

    pub(super) fn open_file(&mut self, path: String, cx: &mut Context<Self>) {
        let task = self.task_id.clone();
        self.select(&path, cx);
        if self.state.is_plain(&task) {
            Self::send(&read_call(&task, &path), cx, move |this, reply, cx| {
                if this.selected.as_deref() != Some(path.as_str()) {
                    return;
                }
                this.shown = match reply.and_then(|v| parse::<ReadResult>("code.read", v)) {
                    Ok(r) => Shown::Text {
                        path,
                        body: r.body(),
                        editor: None,
                    },
                    Err(e) => Shown::Error(crate::views::problem::reason(&e).into()),
                };
                this.read_page(cx);
            });
            return;
        }
        // Shown at once from what was fetched before; asked again all the same, since a live
        // worktree's file can change without its counts changing.
        let sig = self.sig(&path);
        match self.state.patches.fresh(&task, &path, sig.as_ref()) {
            Some(p) => self.show_patch(&path, p, cx),
            None => self.shown = Shown::Loading,
        }
        cx.notify();
        self.read_page(cx);
        self.fetch_patch(path, false, cx);
    }

    /// The open file and the line to open it at in the person's editor: the selected line, else
    /// the top line in view, else the first change (new-file numbering: that is what is on disk).
    /// `None` when no file is open. The task page's editor button asks.
    #[must_use]
    pub fn editor_target(&self, cx: &App) -> Option<(String, Option<u32>)> {
        match &self.shown {
            Shown::Patch {
                path,
                text,
                state,
                first,
                ..
            } => {
                let s = state.read(cx);
                let number = |n: usize| u32::try_from(n).ok();
                let selected = s.selected_lines().and_then(|r| {
                    let n = number(r.start())?;
                    if r.side() == DiffSide::Modified {
                        Some(n)
                    } else {
                        new_line_for_old(text, n)
                    }
                });
                // The sticky file and hunk headers cover the first rows the list counts as
                // visible (Mac mini 12/21: line 6 on screen, :4 opened).
                let in_view = || {
                    let top = number(s.top_visible_line(DiffSide::Modified)?.line())?;
                    Some(line_in_view(text, top, STICKY_ROWS, *first))
                };
                Some((path.clone(), selected.or_else(in_view).or(*first)))
            }
            Shown::Text { path, .. } => Some((path.clone(), None)),
            _ => None,
        }
    }

    pub(super) fn set_mode(&mut self, mode: DiffMode, cx: &mut Context<Self>) {
        self.mode = mode;
        if let Shown::Patch { state, .. } = &self.shown {
            state.update(cx, |s, cx| s.set_mode(mode, cx));
        }
        cx.notify();
    }

    /// The page changed its shape: the mode picked for this one is back.
    pub(super) fn mode_again(&mut self, cx: &mut Context<Self>) {
        if let Some((stacked, mode)) = self.picked
            && stacked == self.stacked
        {
            self.set_mode(mode, cx);
        }
    }

    pub(super) fn open_path(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    pub(super) fn is_plain(&self) -> bool {
        self.state.is_plain(&self.task_id)
    }

    pub(super) fn rows(&self) -> Vec<Row> {
        if self.state.is_plain(&self.task_id) {
            return self
                .state
                .plain_files(&self.task_id)
                .map(|t| {
                    t.files
                        .iter()
                        .map(|p| Row::File {
                            task_id: self.task_id.clone(),
                            path: p.clone(),
                            label: p.clone(),
                            status: super::model::FileStatus::Other,
                            counts: String::new(),
                            overlap: false,
                        })
                        .collect()
                })
                .unwrap_or_default();
        }
        self.state.rows(&self.task_id)
    }

    /// The line above the file list: the load error, the no-repo note, or the diff's own note.
    fn list_note(&self, plain: bool) -> Option<String> {
        match self.state.error(&self.task_id) {
            Some(e) => Some(e.to_owned()),
            None if plain => Some(no_repo_note()),
            None => self.state.diff(&self.task_id).and_then(diff_note),
        }
    }

    fn list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let plain = self.state.is_plain(&self.task_id);
        let open = self.selected.clone();
        let notes = self.notes.read(cx);
        let (threads, drafts) = (notes.threads(), notes.drafts(cx));
        let counts = counts(threads, drafts);
        let all = self.rows();
        let listed: Vec<&str> = all
            .iter()
            .filter_map(|r| match r {
                Row::File { path, .. } => Some(path.as_str()),
                Row::Pending { .. } => None,
            })
            .collect();
        let lost = if plain || self.state.diff(&self.task_id).is_none() {
            Vec::new()
        } else {
            gone(threads, drafts, &listed)
        };
        let lost: Vec<AnyElement> = lost
            .into_iter()
            .enumerate()
            .map(|(i, path)| {
                let n = counts.get(&path).copied().unwrap_or(0);
                self.gone_row(i, path, n, cx).into_any_element()
            })
            .collect();
        let rows = all.into_iter().enumerate().map(|(i, row)| {
            let (label, mut meta, path, pending) = row_text(row, plain);
            if let Some(n) = path.as_ref().and_then(|p| counts.get(p)) {
                meta = tf!("{meta} · {n} 条评论", "{meta} · comments: {n}");
            }
            let selected = path.is_some() && path == open;
            let label: SharedString = label.into();
            div()
                .id(("code-row", i))
                .test_support()
                .aria_label(label.clone())
                .px_3()
                .py_1()
                // One line a file over the diff, two in the narrow column at the left.
                .when(self.stacked, |d| {
                    d.flex().items_center().justify_between().gap_2()
                })
                .cursor_pointer()
                .when(selected, |d| d.bg(Tone::Selected.hsla(cx)))
                .hover(|d| d.bg(Tone::Selected.hsla(cx)))
                .child(
                    div()
                        .min_w_0()
                        .font_family(crate::ui::mono(cx))
                        .text_color(Tone::Text.hsla(cx))
                        .child(label),
                )
                .when(!meta.is_empty(), |d| {
                    let meta = div().text_xs().text_color(Tone::Muted.hsla(cx)).child(meta);
                    d.child(meta.when(self.stacked, Styled::flex_none))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(p) = path.clone() {
                        // The daemon answers one connection in order: the file first, then the
                        // list asked again (#684), or the diff waits for a whole re-list.
                        this.open_file(p, cx);
                        this.relist(false, cx);
                    } else if let Some(t) = pending.clone() {
                        nav::go(
                            Route::Task {
                                id: t,
                                tab: TaskTab::Code,
                            },
                            cx,
                        );
                    }
                }))
        });
        let note = self.list_note(plain);
        v_flex()
            .id("code-files")
            // Fixed: as a flex child it shrank to fit whatever diff was open.
            .flex_none()
            .map(|d| {
                if self.stacked {
                    d.w_full().max_h(relative(0.3)).border_b_1()
                } else {
                    // A share of a narrow window: 320 px left the diff a few letters a line there.
                    d.w(relative(0.36)).max_w(px(320.)).h_full().border_r_1()
                }
            })
            .overflow_y_scroll()
            .border_color(Tone::Border.hsla(cx))
            .children(note.map(|n| {
                div()
                    .p_2()
                    .text_xs()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(n)
            }))
            .children(rows)
            .children(lost)
    }

    /// A file whose comments outlived it in the diff.
    fn gone_row(
        &self,
        i: usize,
        path: String,
        n: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let selected = self.selected.as_deref() == Some(path.as_str());
        let label: SharedString = path.clone().into();
        div()
            .id(("code-gone", i))
            .test_support()
            .aria_label(label.clone())
            .px_3()
            .py_1()
            .cursor_pointer()
            .when(selected, |d| d.bg(Tone::Selected.hsla(cx)))
            .hover(|d| d.bg(Tone::Selected.hsla(cx)))
            .child(
                div()
                    .font_family(crate::ui::mono(cx))
                    .text_color(Tone::Muted.hsla(cx))
                    .child(label),
            )
            .child(div().text_xs().text_color(Tone::Muted.hsla(cx)).child(tf!(
                "已经不在 diff 里 · {n} 条评论",
                "No longer in the diff · comments: {n}"
            )))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select(&path, cx);
                this.shown = Shown::Gone(path.clone());
                cx.notify();
            }))
    }

    /// The comments on the shown diff, placed again only when they or the diff changed.
    fn place_notes(&mut self, cx: &mut Context<Self>) {
        let Shown::Patch { path, text, .. } = &self.shown else {
            return;
        };
        let notes = self.notes.read(cx);
        let v = notes.version();
        let same = self.marks.1.as_ref().is_some_and(|t| Arc::ptr_eq(t, text));
        if !same || self.marks.0 != v {
            self.marks = (v, Some(text.clone()), notes.marks(path, text, cx));
        }
    }

    fn ensure_editor(&mut self, window: &mut gpui_kit::Window, cx: &mut Context<Self>) {
        if let Shown::Text {
            path,
            body: Body::Text(text),
            editor: editor @ None,
        } = &mut self.shown
        {
            grammars::register();
            let lang = language(path).unwrap_or("text");
            let text = text.clone();
            *editor = Some(cx.new(|cx| {
                EditorState::new(window, cx)
                    .language(lang)
                    .line_number(true)
                    .soft_wrap(is_markdown(Path::new(path)))
                    .default_value(text)
            }));
        }
    }

    /// Above an open diff: the comments not sent yet, and side by side or unified.
    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        // The bar says how to comment on a line, and a rendered page has none; what was not sent
        // yet stays in sight.
        let unsent = !self.notes.read(cx).drafts(cx).is_empty();
        let patch = !matches!(self.shown, Shown::Text { .. }) && (unsent || !self.as_page());
        h_flex()
            .p_1()
            .pl_3()
            .gap_2()
            .justify_between()
            // Long words there wrap; they pushed the switch out of the window.
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .when(patch, |d| d.child(self.notes.clone())),
            )
            .child(div().flex_none().child(self.view_switch(cx)))
    }

    fn nothing_open(&self) -> &'static str {
        if self.reading() {
            t!("正在读取改动…", "Loading the changes…")
        } else if self.stacked {
            t!("在上面选一个文件", "Pick a file above")
        } else {
            t!("在左边选一个文件", "Pick a file on the left")
        }
    }

    fn detail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let markdown = matches!(&self.shown, Shown::Text { path, body: Body::Text(_), .. }
            if is_markdown(Path::new(path)));
        let body = match &self.shown {
            _ if self.as_page() => self.page_body(cx),
            Shown::Nothing => div()
                .p_6()
                .text_color(Tone::Muted.hsla(cx))
                .child(self.nothing_open())
                .into_any_element(),
            Shown::Loading => div()
                .p_6()
                .text_color(Tone::Muted.hsla(cx))
                .child(t!("正在读取 diff…", "Loading the diff…"))
                .into_any_element(),
            Shown::Error(e) => div()
                .p_6()
                .text_color(Tone::Muted.hsla(cx))
                .child(e.clone())
                .into_any_element(),
            Shown::Text {
                body: Body::Note(n),
                ..
            } => div()
                .p_6()
                .text_color(Tone::Muted.hsla(cx))
                .child(n.clone())
                .into_any_element(),
            Shown::Text {
                body: Body::Text(_),
                editor,
                ..
            } => div()
                .id("code-text")
                .test_support()
                .aria_label(t!("文件内容", "File content"))
                .size_full()
                .font_family(crate::ui::mono(cx))
                .text_sm()
                .children(editor.as_ref().map(|e| {
                    Editor::new(e)
                        .readonly(true)
                        .bordered(false)
                        .h(relative(1.))
                }))
                .into_any_element(),
            Shown::Gone(path) => self.gone_page(path, cx),
            // The library would say here that nothing changed.
            Shown::Patch {
                cut: true, text, ..
            } if !has_lines(text) => div().into_any_element(),
            Shown::Patch { state, text, .. } => div()
                .id("code-diff")
                .test_support()
                .aria_label("diff")
                .size_full()
                .child(
                    // Wrapped, not clipped: split columns otherwise cut long lines at their edge
                    // and only a shared sideways scroll shows the rest (desktop dogfood #604).
                    Diff::new(state)
                        .line_number(true)
                        .sticky_header(true)
                        .soft_wrap(true)
                        .annotations(self.marks.2.iter().cloned())
                        .render_annotation({
                            let notes = self.notes.clone();
                            move |a, _, cx| {
                                let id = a.id().to_string();
                                let placed = a.position().is_some();
                                notes.update(cx, |n, cx| n.card(&id, placed, cx))
                            }
                        })
                        .on_add_annotation({
                            let (notes, text) = (self.notes.clone(), text.clone());
                            move |range, window, cx| {
                                notes.update(cx, |n, cx| n.comment_on(range, &text, window, cx));
                            }
                        }),
                )
                .into_any_element(),
        };
        v_flex()
            .relative()
            .child(self.room(cx))
            .flex_1()
            // Without it a long diff line widens the column past the window and pushes the
            // view switch out of sight.
            .min_w_0()
            .map(|d| {
                if self.stacked {
                    d.w_full().min_h_0()
                } else {
                    d.h_full()
                }
            })
            .when(
                markdown || matches!(self.shown, Shown::Patch { .. } | Shown::Gone(_)),
                |d| d.child(self.header(cx)),
            )
            .children(self.cut_line(cx))
            .children(self.flipped_line(cx))
            .child(body)
    }
}

impl Render for CodeView {
    fn render(
        &mut self,
        window: &mut gpui_kit::Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.ensure_editor(window, cx);
        self.place_notes(cx);
        self.notes.read(cx).header_cards.borrow_mut().clear(); // the cards say so again as they are laid out
        div()
            .id("code")
            .size_full()
            .flex()
            .map(|d| {
                if self.stacked {
                    d.flex_col()
                } else {
                    d.items_start()
                }
            })
            .child(self.list(cx))
            .child(self.detail(cx))
    }
}

fn no_repo_note() -> String {
    t!(
        "这个任务不用仓库，没有 diff：下面是它目录里的文件",
        "This task has no repo and no diff: below are the files in its folder"
    )
    .to_owned()
}

/// A file row's label and grey line, the file it opens, or the subtask it goes to.
fn row_text(row: Row, plain: bool) -> (String, String, Option<String>, Option<String>) {
    match row {
        Row::File {
            path,
            label,
            status,
            counts,
            overlap,
            ..
        } => {
            let mark = if plain {
                String::new()
            } else {
                format!("{} ", status.letter())
            };
            let meta = if overlap {
                tf!(
                    "{counts} · 不止一个子任务改了",
                    "{counts} · changed by several subtasks"
                )
            } else {
                counts
            };
            (format!("{mark}{label}"), meta, Some(path), None)
        }
        Row::Pending {
            task_id,
            title,
            files,
        } => (
            format!("⏳ {title}"),
            tf!(
                "还没合并 · {}",
                "Not merged yet · {}",
                crate::ui::language::files(files as u64)
            ),
            None,
            Some(task_id),
        ),
    }
}
