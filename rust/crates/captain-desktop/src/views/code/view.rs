//! The task page's code tab: the node's changed files on the left; on the right one file's diff
//! (gpui-kit `Diff`, split or unified, its default red/green: Luke 12/20) or, for a task without a
//! repository, the file's text in a read-only editor. Both colour code by language (tree-sitter,
//! the theme's light or dark palette). An unmerged subtask's row moves the page to that subtask.
//! The task page (line P) embeds this with [`CodeView::new`] and [`CodeView::set_task`].

use std::time::Instant;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::diff::{Diff, DiffFile, DiffMode, DiffState};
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
use crate::{t, tf};
use captain_client::CallOptions;

/// What the right side shows.
enum Shown {
    Nothing,
    Patch {
        path: String,
        state: Entity<DiffState>,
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
    _subs: Vec<Subscription>,
}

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
        });
    }

    fn open_file(&mut self, path: String, cx: &mut Context<Self>) {
        let task = self.task_id.clone();
        if self.state.is_plain(&task) {
            Self::send(&read_call(&task, &path), cx, move |this, reply, _| {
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
        let mode = self.mode;
        Self::send(
            &diff_call(&task, Some(&path)),
            cx,
            move |this, reply, cx| {
                let text = reply
                    .and_then(|v| parse::<super::model::DiffResult>("code.diff", v))
                    .map(|d| d.patch.unwrap_or_default());
                this.shown = match text.map(|p| DiffFile::parse(&p)) {
                    Ok(Ok(files)) => Shown::Patch {
                        path,
                        state: cx.new(|cx| DiffState::new(files, cx).with_mode(mode)),
                    },
                    Ok(Err(e)) => Shown::Error(
                        tf!(
                            "diff 读不懂：第 {} 行 {}",
                            "Could not read the diff: line {} {}",
                            e.line(),
                            e.message()
                        )
                        .into(),
                    ),
                    Err(e) => Shown::Error(e.body.message.into()),
                };
            },
        );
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
        let open = match &self.shown {
            Shown::Patch { path, .. } | Shown::Text { path, .. } => Some(path.clone()),
            _ => None,
        };
        let rows = self.rows().into_iter().enumerate().map(|(i, row)| {
            let (label, meta, path, pending): (String, String, Option<String>, Option<String>) =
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
                            "还没合并 · {files} 个文件",
                            "Not merged yet · {files} files"
                        ),
                        None,
                        Some(task_id),
                    ),
                };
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
                        this.refresh(true, cx);
                        this.open_file(p, cx);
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

    fn detail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match &self.shown {
            Shown::Nothing => div()
                .p_6()
                .text_color(Tone::Muted.hsla(cx))
                .child(t!("在左边选一个文件", "Pick a file on the left"))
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
            .when(matches!(self.shown, Shown::Patch { .. }), |d| {
                d.child(
                    h_flex().p_1().justify_end().child(
                        Button::new("code-mode")
                            .ghost()
                            .label(label)
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_mode(cx))),
                    ),
                )
            })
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
