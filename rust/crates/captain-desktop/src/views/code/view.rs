//! The task page's code tab: the node's changed files on the left; on the right one file's diff
//! (gpui-kit `Diff`, split or unified, its default red/green: Luke 12/20) or, for a task without a
//! repository, the file's text in a read-only editor. Both colour code by language (tree-sitter,
//! the theme's light or dark palette). An unmerged subtask's row moves the page to that subtask.
//! The task page (line P) embeds this with [`CodeView::new`] and [`CodeView::set_task`].

use std::sync::Arc;
use std::time::Instant;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::diff::{Diff, DiffMode, DiffSide, DiffState};
use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Entity, SharedString, Subscription, TestSupportExt as _, div, px};
use serde_json::Value;

use super::model::{Body, ReadResult, Row, diff_call, parse, read_call};
use super::state::CodeState;
use super::tree::language;
use crate::app::nav;
use crate::app::routes::{Route, TaskTab};
use crate::store::Store;
use crate::ui::tone::Tone;
use crate::views::Call;
use crate::views::task::editor;
use crate::{t, tf};
use captain_client::CallOptions;

#[path = "view_patch.rs"]
mod patch;

/// Rows the sticky headers hide at the top of the diff when it is scrolled.
const STICKY_ROWS: usize = 2;

/// What the right side shows.
enum Shown {
    Nothing,
    /// Asked for, not here yet: the row is selected at once.
    Loading,
    Patch {
        path: String,
        text: Arc<str>,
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
    Error(SharedString),
}

#[allow(missing_debug_implementations)] // holds entities
pub struct CodeView {
    task_id: String,
    state: CodeState,
    shown: Shown,
    mode: DiffMode,
    /// Task events seen when the diff was last asked for: new commits arrive as task events.
    seen: u64,
    /// How the last "open in editor" went.
    notice: Option<(String, Tone)>,
    /// The file last clicked: a slower reply for an earlier click must not replace it.
    selected: Option<String>,
    /// Diffs built lately, newest last, so going back to a file is instant.
    built: Vec<Built>,
    /// A patch is being fetched ahead.
    prefetching: bool,
    _subs: Vec<Subscription>,
}

/// A built diff: (node, path), the patch text it was built from, its state.
type Built = ((String, String), Arc<str>, Entity<DiffState>);

/// Diffs kept built for going back: each holds its rows and colours.
const BUILT_MAX: usize = 12;

fn task_events(store: &Store) -> u64 {
    store.data().bumps.get("task").copied().unwrap_or(0)
}

impl CodeView {
    pub fn new(task_id: impl Into<String>, cx: &mut Context<Self>) -> Self {
        let store = nav::store(cx);
        let subs = vec![cx.observe(&store, |this, store, cx| {
            let n = task_events(store.read(cx));
            if n != this.seen {
                this.seen = n;
                this.refresh(false, cx);
            }
        })];
        let mut this = Self {
            task_id: task_id.into(),
            state: CodeState::default(),
            shown: Shown::Nothing,
            mode: DiffMode::Split,
            seen: task_events(store.read(cx)),
            notice: None,
            selected: None,
            built: Vec::new(),
            prefetching: false,
            _subs: subs,
        };
        this.refresh(false, cx);
        this
    }

    /// The tree list selected another node.
    pub fn set_task(&mut self, task_id: &str, cx: &mut Context<Self>) {
        if self.task_id != task_id {
            task_id.clone_into(&mut self.task_id);
            self.shown = Shown::Nothing;
            self.selected = None;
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
    /// by hand) without any task event, so the list is asked again then (#684).
    fn refresh(&mut self, force: bool, cx: &mut Context<Self>) {
        let now = Instant::now();
        if !force && !self.state.wants_diff(&self.task_id, now) {
            return;
        }
        self.state.asked(&self.task_id, now);
        let task = self.task_id.clone();
        Self::send(&diff_call(&task, None), cx, move |this, reply, cx| {
            if let Some(next) = this.state.on_diff(&task, reply) {
                Self::send(&next, cx, move |this, reply, _| {
                    this.state.on_tree(&task, reply);
                });
            }
            this.prefetch(cx);
        });
    }

    fn open_file(&mut self, path: String, cx: &mut Context<Self>) {
        self.notice = None;
        let task = self.task_id.clone();
        self.selected = Some(path.clone());
        if self.state.is_plain(&task) {
            Self::send(&read_call(&task, &path), cx, move |this, reply, _| {
                if this.selected.as_deref() != Some(path.as_str()) {
                    return;
                }
                this.shown = match reply.and_then(|v| parse::<ReadResult>("code.read", v)) {
                    Ok(r) => Shown::Text {
                        path,
                        body: r.body(),
                        editor: None,
                    },
                    Err(e) => Shown::Error(e.body.message.into()),
                };
            });
            return;
        }
        // Shown at once from what was fetched before; asked again all the same, since a live
        // worktree's file can change without its counts changing.
        let sig = self.sig(&path);
        self.state.patches.unqueue(&task, &path);
        match self.state.patches.fresh(&task, &path, sig.as_ref()) {
            Some(text) => self.show_patch(&path, text, cx),
            None => self.shown = Shown::Loading,
        }
        cx.notify();
        Self::send(
            &diff_call(&task, Some(&path)),
            cx,
            move |this, reply, cx| {
                let text = reply
                    .and_then(|v| parse::<super::model::DiffResult>("code.diff", v))
                    .map(|d| Arc::<str>::from(d.patch.unwrap_or_default()));
                if let Ok(t) = &text {
                    this.state.patches.put(&task, &path, sig, t.clone());
                }
                if this.task_id != task || this.selected.as_deref() != Some(path.as_str()) {
                    return;
                }
                match text {
                    Ok(t) => this.show_patch(&path, t, cx),
                    Err(e) => this.shown = Shown::Error(e.body.message.into()),
                }
            },
        );
    }

    /// The open file in the person's editor, at the selected line, else the top line in view,
    /// else the first change (new-file numbering: that is what is on disk).
    fn open_in_editor(&mut self, cx: &mut Context<Self>) {
        let (path, line) = match &self.shown {
            Shown::Patch {
                path, state, first, ..
            } => {
                let s = state.read(cx);
                let line = s
                    .selected_lines()
                    .filter(|r| r.side() == DiffSide::Modified)
                    .map(|r| r.start())
                    // The sticky file and hunk headers cover the first rows the list counts as
                    // visible (Mac mini 12/21: line 6 on screen, :4 opened).
                    // Above the first change (not scrolled into the file yet) the first change
                    // is the better place.
                    .or_else(|| {
                        s.top_visible_line(DiffSide::Modified)
                            .map(|p| p.line() + STICKY_ROWS)
                            .and_then(|n| u32::try_from(n).ok())
                            .map(|n| first.map_or(n, |f| n.max(f)))
                            .and_then(|n| usize::try_from(n).ok())
                    })
                    .and_then(|n| u32::try_from(n).ok())
                    .or(*first);
                (path.clone(), line)
            }
            Shown::Text { path, .. } => (path.clone(), None),
            _ => return,
        };
        let task = editor::open(&nav::store(cx), &self.task_id, Some(path), line, cx);
        cx.spawn(async move |this, cx| {
            let notice = task.await;
            this.update(cx, |this, cx| {
                this.notice = Some(notice);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn toggle_mode(&mut self, cx: &mut Context<Self>) {
        self.mode = if self.mode == DiffMode::Split {
            DiffMode::Unified
        } else {
            DiffMode::Split
        };
        if let Shown::Patch { state, .. } = &self.shown {
            let mode = self.mode;
            state.update(cx, |s, cx| s.set_mode(mode, cx));
        }
        cx.notify();
    }

    fn rows(&self) -> Vec<Row> {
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
            None => self.state.diff(&self.task_id).and_then(|d| d.note.clone()),
        }
    }

    fn list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let plain = self.state.is_plain(&self.task_id);
        let open = self.selected.clone();
        let rows = self.rows().into_iter().enumerate().map(|(i, row)| {
            let (label, meta, path, pending) = row_text(row, plain);
            let selected = path.is_some() && path == open;
            let label: SharedString = label.into();
            div()
                .id(("code-row", i))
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
                        .text_color(Tone::Text.hsla(cx))
                        .child(label),
                )
                .when(!meta.is_empty(), |d| {
                    d.child(div().text_xs().text_color(Tone::Muted.hsla(cx)).child(meta))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(p) = path.clone() {
                        // The daemon answers one connection in order: the file first, then the
                        // list asked again (#684), or the diff waits for a whole re-list.
                        this.open_file(p, cx);
                        this.refresh(true, cx);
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
            .w(px(320.))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .border_r_1()
            .border_color(Tone::Border.hsla(cx))
            .children(note.map(|n| {
                div()
                    .p_2()
                    .text_xs()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(n)
            }))
            .children(rows)
    }

    fn ensure_editor(&mut self, window: &mut gpui_kit::Window, cx: &mut Context<Self>) {
        if let Shown::Text {
            path,
            body: Body::Text(text),
            editor: editor @ None,
        } = &mut self.shown
        {
            let lang = language(path).unwrap_or("text");
            let text = text.clone();
            *editor = Some(cx.new(|cx| {
                EditorState::new(window, cx)
                    .language(lang)
                    .line_number(true)
                    .soft_wrap(false)
                    .default_value(text)
            }));
        }
    }

    /// Above the open file: how the last open-in-editor went, the editor button, the diff mode.
    fn header(&self, mode_label: &'static str, cx: &mut Context<Self>) -> impl IntoElement {
        let patch = matches!(self.shown, Shown::Patch { .. });
        h_flex()
            .p_1()
            .gap_1()
            .justify_end()
            .children(self.notice.clone().map(|(text, tone)| {
                div()
                    .id("code-editor-notice")
                    .test_support()
                    .aria_label(text.clone())
                    .flex_1()
                    .min_w_0()
                    .px_2()
                    .text_xs()
                    .truncate()
                    .text_color(tone.hsla(cx))
                    .child(text)
            }))
            .child(
                crate::ui::parts::secondary("code-editor", t!("在编辑器打开此文件", "Open file in editor"))
                    .tooltip(t!(
                        "在你的编辑器里打开这个文件：停在点过的行号那一行，没点就停在看到的位置",
                        "Open this file in your editor at the line number you clicked, else where you are"
                    ))
                    .on_click(cx.listener(|this, _, _, cx| this.open_in_editor(cx))),
            )
            .when(patch, |d| {
                d.child(
                    Button::new("code-mode")
                        .ghost()
                        .label(mode_label)
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_mode(cx))),
                )
            })
    }

    fn detail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match &self.shown {
            Shown::Nothing => div()
                .p_6()
                .text_color(Tone::Muted.hsla(cx))
                .child(t!("在左边选一个文件", "Pick a file on the left"))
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
                        .h(gpui_kit::relative(1.))
                }))
                .into_any_element(),
            Shown::Patch { state, .. } => div()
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
                        .soft_wrap(true),
                )
                .into_any_element(),
        };
        let label = if self.mode == DiffMode::Split {
            t!("统一视图", "Unified")
        } else {
            t!("并排视图", "Side by side")
        };
        v_flex()
            .flex_1()
            // Without it a long diff line widens the column past the window and pushes the
            // mode button out of sight.
            .min_w_0()
            .h_full()
            .when(
                matches!(self.shown, Shown::Patch { .. } | Shown::Text { .. }),
                |d| d.child(self.header(label, cx)),
            )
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
        h_flex()
            .id("code")
            .size_full()
            .items_start()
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
                    "{counts} · 两个子任务都改了",
                    "{counts} · both subtasks changed it"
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
