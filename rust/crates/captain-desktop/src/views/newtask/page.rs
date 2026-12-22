//! The new-task page (⌘N): the form drawn with gpui-kit, sent through the store. Everything it
//! decides is in `form.rs` / `flow.rs`; this file only lays it out and runs the calls.

use captain_client::CallOptions;
use gpui_kit::component::button::Button;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AnyView, App, Context, Entity, SharedString, TestSupportExt as _, Window, div, px,
};

use super::form::{EFFORTS, MODELS, REPOS_SHOWN, shown_repos};
use super::{Field, Flow, Form, Mode, RepoChoice, Repos, Step};
use crate::app::nav;
use crate::app::routes::Route;
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::views::{Call, failed};
use crate::{t, tf};

pub fn page(_route: &Route, window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| NewTaskPage::new(window, cx)).into()
}

#[allow(missing_debug_implementations)] // holds GPUI entities
pub struct NewTaskPage {
    pub form: Form,
    /// `None` until `system.repos` answers.
    pub repos: Option<Repos>,
    pub title: Entity<InputState>,
    pub brief: Entity<TextareaState>,
    pub acceptance: Entity<TextareaState>,
    pub new_repo: Entity<InputState>,
    pub repo_search: Entity<InputState>,
    pub errors: Vec<(Field, String)>,
    /// What already happened that a failure does not undo (a repository made).
    pub notes: Vec<String>,
    pub failure: Option<String>,
    flow: Option<Flow>,
    /// The inputs are emptied on the next frame (they need the window).
    clear: bool,
}

impl NewTaskPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let title = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t!("要做什么，一句话", "What to do, in one sentence"))
        });
        let brief = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 10)
                .placeholder(t!("brief：背景、范围、怎么做（先做计划时可以留空，交给 leader 拆）", "brief: background, scope, approach (may be left empty when planning first; the leader splits it)"))
        });
        let acceptance = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 8)
                .placeholder(t!(
                    "验收标准：怎样算完成",
                    "Acceptance: what counts as done"
                ))
        });
        let new_repo = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t!("新仓库名，如 budget", "New repo name, e.g. budget"))
        });
        let repo_search = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t!("搜仓库名", "Search repos by name"))
        });
        cx.observe(&repo_search, |_, _, cx| cx.notify()).detach();
        let page = Self {
            form: Form::default(),
            repos: None,
            title,
            brief,
            acceptance,
            new_repo,
            repo_search,
            errors: Vec::new(),
            notes: Vec::new(),
            failure: None,
            flow: None,
            clear: false,
        };
        Self::load_repos(cx);
        page
    }

    fn load_repos(cx: &mut Context<Self>) {
        let store = nav::store(cx);
        let task = store.read(cx).call(
            "system.repos",
            &serde_json::json!({}),
            &CallOptions::default(),
            cx,
        );
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |p, cx| {
                match r {
                    Ok(v) => p.repos = Some(Repos::from_result(&v)),
                    Err(e) => p.failure = Some(failed(t!("查仓库", "Search repos"), &e)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn read_inputs(&mut self, cx: &App) {
        self.form.title = self.title.read(cx).value().to_string();
        self.form.brief = self.brief.read(cx).value().to_string();
        self.form.acceptance = self.acceptance.read(cx).value().to_string();
        if let RepoChoice::New { name, .. } = &mut self.form.repo {
            *name = self.new_repo.read(cx).value().to_string();
        }
    }

    /// Checks the form and, when it passes, starts the calls.
    pub fn submit(&mut self, cx: &mut Context<Self>) {
        if self.flow.is_some() {
            return;
        }
        self.read_inputs(cx);
        self.failure = None;
        let repos = self.repos.clone().unwrap_or(Repos {
            workspace_is_repo: true,
            names: Vec::new(),
        });
        match self.form.check(&repos) {
            Err(errs) => self.errors = errs,
            Ok(task) => {
                self.errors.clear();
                let (flow, first) = Flow::start(task);
                self.flow = Some(flow);
                self.step(first, cx);
            }
        }
        cx.notify();
    }

    fn step(&mut self, step: Step, cx: &mut Context<Self>) {
        match step {
            Step::Call(call) => Self::send(&call, cx),
            Step::Done { id } => {
                self.finish();
                self.clear = true;
                self.form = Form::default();
                nav::go(Route::task(id), cx);
            }
            Step::Failed {
                field,
                message,
                task,
            } => {
                self.finish();
                match (field, task) {
                    (Some(f), _) => self.errors = vec![(f, message)],
                    // The draft exists: its page says what is missing for approval.
                    (None, Some(id)) => {
                        self.failure = Some(message);
                        nav::go(Route::task(id), cx);
                    }
                    (None, None) => self.failure = Some(message),
                }
            }
        }
        cx.notify();
    }

    /// The flow is over: keep its notes, and a repository it made is picked from now on.
    fn finish(&mut self) {
        if let Some(flow) = self.flow.take() {
            self.notes.extend(flow.notes);
            if let Some(name) = flow.repo_made {
                if let Some(r) = &mut self.repos {
                    r.names.push(name.clone());
                }
                self.form.repo = RepoChoice::Existing(name);
            }
        }
    }

    fn send(call: &Call, cx: &mut Context<Self>) {
        let opts = CallOptions {
            confirmed: call.confirmed,
            ..CallOptions::default()
        };
        let store = nav::store(cx);
        let task = store.read(cx).call(call.method, &call.params, &opts, cx);
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |p, cx| {
                let next = p.flow.as_mut().map(|f| f.answer(r));
                if let Some(next) = next {
                    p.step(next, cx);
                }
            });
        })
        .detach();
    }

    fn error(&self, field: Field, cx: &App) -> Option<AnyElement> {
        let msg = self.errors.iter().find(|(f, _)| *f == field)?;
        let id = SharedString::from(format!("error-{field:?}").to_lowercase());
        Some(
            div()
                .id(id)
                .test_support()
                .aria_label(SharedString::from(msg.1.clone()))
                .text_sm()
                .text_color(Tone::NeedsYou.hsla(cx))
                .child(msg.1.clone())
                .into_any_element(),
        )
    }

    fn choice(
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        on: bool,
        cx: &mut Context<Self>,
        pick: impl Fn(&mut Self) + 'static,
    ) -> Button {
        parts::choice(id.into(), label, on, cx).on_click(cx.listener(move |this, _, _, cx| {
            pick(this);
            this.errors.clear();
            cx.notify();
        }))
    }

    fn repo_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(repos) = self.repos.clone() else {
            return div()
                .text_color(Tone::Muted.hsla(cx))
                .child(t!("查仓库…", "Search repos…"))
                .into_any_element();
        };
        let cur = self.form.repo.clone();
        let mut row = h_flex().gap_1().flex_wrap();
        if repos.workspace_is_repo {
            row = row.child(Self::choice(
                "repo-workspace",
                t!("工作区", "Work"),
                cur == RepoChoice::Unset,
                cx,
                |p| {
                    p.form.repo = RepoChoice::Unset;
                },
            ));
        }
        let many = repos.names.len() > REPOS_SHOWN;
        let query = self.repo_search.read(cx).value().to_string();
        let query = if many { query.as_str() } else { "" };
        let (names, more) = shown_repos(&repos.names, query, &cur);
        let nothing = names.is_empty() && !query.trim().is_empty();
        for name in names {
            let on = cur == RepoChoice::Existing(name.clone());
            let pick = name.clone();
            row = row.child(Self::choice(
                format!("repo-{name}"),
                name,
                on,
                cx,
                move |p| {
                    p.form.repo = RepoChoice::Existing(pick.clone());
                },
            ));
        }
        let new_on = matches!(cur, RepoChoice::New { .. });
        row = row
            .child(Self::choice(
                "repo-new",
                t!("+ 新建仓库", "+ New repo"),
                new_on,
                cx,
                |p| {
                    p.form.repo = RepoChoice::New {
                        name: String::new(),
                        github: false,
                    };
                },
            ))
            .child(Self::choice(
                "repo-none",
                t!("不用仓库", "No repo"),
                cur == RepoChoice::None,
                cx,
                |p| {
                    p.form.repo = RepoChoice::None;
                },
            ));
        let mut col = v_flex()
            .gap_1()
            .when(many, |c| {
                c.child(
                    div()
                        .w(px(240.))
                        .child(Input::new(&self.repo_search).id("repo-search")),
                )
            })
            .child(row);
        let hint = if nothing {
            Some(t!("没有叫这个名字的仓库", "No repo with that name").to_owned())
        } else {
            (more > 0).then(|| {
                tf!(
                    "还有 {more} 个没显示，用搜索框找",
                    "{more} more not shown; use the search box"
                )
            })
        };
        col = col.children(hint.map(|h| repo_hint(h, cx)));
        if let RepoChoice::New { github, .. } = cur {
            col = col.child(self.new_repo_row(github, cx));
        }
        // Explains the no-repo option before a pick; after one it would read as about that pick.
        if !repos.workspace_is_repo && matches!(cur, RepoChoice::Unset) {
            col = col.child(div().text_xs().text_color(Tone::Muted.hsla(cx)).child(t!(
                "不用仓库 = 文件放在 workspace 的 Artifacts/",
                "No repo = files go in the workspace's Artifacts/"
            )));
        }
        col.children(self.error(Field::Repo, cx)).into_any_element()
    }

    /// The name of a repository to make, and whether it goes on GitHub too.
    fn new_repo_row(&self, github: bool, cx: &mut Context<Self>) -> gpui_kit::Div {
        h_flex()
            .gap_2()
            .child(
                div()
                    .w(px(240.))
                    .child(Input::new(&self.new_repo).id("new-repo-name")),
            )
            .child(
                Checkbox::new("new-repo-github")
                    .label(t!(
                        "同时建 GitHub 远程（要你在“等你处理”里同意）",
                        "Also create a GitHub remote (you agree under “Needs you”)"
                    ))
                    .checked(github)
                    .on_click(cx.listener(|this, on: &bool, _, cx| {
                        if let RepoChoice::New { github, .. } = &mut this.form.repo {
                            *github = *on;
                        }
                        cx.notify();
                    })),
            )
    }

    fn texts(&self, run: bool, cx: &App) -> gpui_kit::Div {
        let (brief_hint, accept_hint) = if run {
            (
                t!("brief（直接跑必须写）", "Brief (required for Run now)"),
                t!(
                    "验收标准（直接跑必须写）",
                    "Acceptance (required for Run now)"
                ),
            )
        } else {
            (t!("brief", "Brief"), t!("验收标准", "Acceptance"))
        };
        v_flex()
            .gap_3()
            .child(label(brief_hint, cx))
            .child(
                div()
                    .id("new-task-brief")
                    .test_support()
                    .aria_label("brief")
                    .child(Textarea::new(&self.brief)),
            )
            .children(self.error(Field::Brief, cx))
            .child(label(accept_hint, cx))
            .child(
                div()
                    .id("new-task-acceptance")
                    .test_support()
                    .aria_label(t!("验收标准", "Acceptance"))
                    .child(Textarea::new(&self.acceptance)),
            )
            .children(self.error(Field::Acceptance, cx))
    }

    fn footer(&self, cx: &App) -> gpui_kit::Div {
        v_flex()
            .gap_2()
            .children(self.notes.iter().map(|n| {
                div()
                    .text_sm()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(n.clone())
            }))
            .children(self.failure.clone().map(|f| {
                div()
                    .id("new-task-failure")
                    .test_support()
                    .aria_label(SharedString::from(f.clone()))
                    .text_sm()
                    .text_color(Tone::NeedsYou.hsla(cx))
                    .child(f)
            }))
    }

    fn pick_row(
        prefix: &'static str,
        options: &'static [&'static str],
        cur: Option<&str>,
        cx: &mut Context<Self>,
        set: fn(&mut Form, Option<String>),
    ) -> AnyElement {
        let mut row = h_flex().gap_1().child(Self::choice(
            format!("{prefix}-default"),
            t!("默认", "Default"),
            cur.is_none(),
            cx,
            move |p| set(&mut p.form, None),
        ));
        for opt in options {
            row = row.child(Self::choice(
                format!("{prefix}-{opt}"),
                *opt,
                cur == Some(*opt),
                cx,
                move |p| set(&mut p.form, Some((*opt).to_owned())),
            ));
        }
        row.into_any_element()
    }
}

fn repo_hint(hint: String, cx: &App) -> AnyElement {
    div()
        .id("repo-search-hint")
        .test_support()
        .aria_label(SharedString::from(hint.clone()))
        .text_xs()
        .text_color(Tone::Muted.hsla(cx))
        .child(hint)
        .into_any_element()
}

fn label(text: &'static str, cx: &App) -> gpui_kit::Div {
    div().text_sm().text_color(Tone::Muted.hsla(cx)).child(text)
}

impl Render for NewTaskPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.clear {
            self.clear = false;
            for s in [&self.title, &self.new_repo, &self.repo_search] {
                s.update(cx, |s, cx| s.set_value("", window, cx));
            }
            for s in [&self.brief, &self.acceptance] {
                s.update(cx, |s, cx| s.set_value("", window, cx));
            }
        }
        let run = self.form.mode == Mode::Run;
        let busy = self.flow.is_some();
        let mode = h_flex()
            .gap_1()
            .child(Self::choice(
                "mode-plan",
                t!(
                    "先做计划（草稿，批准前不会跑）",
                    "Plan first (draft, nothing runs before you approve)"
                ),
                !run,
                cx,
                |p| {
                    p.form.mode = Mode::Plan;
                },
            ))
            .child(Self::choice(
                "mode-run",
                t!(
                    "直接跑（马上批准，worker 开工）",
                    "Run now (approved at once, a worker starts)"
                ),
                run,
                cx,
                |p| {
                    p.form.mode = Mode::Run;
                },
            ));
        let models = Self::pick_row(
            "model",
            &MODELS,
            self.form.model.clone().as_deref(),
            cx,
            |f, v| f.model = v,
        );
        let efforts = Self::pick_row(
            "effort",
            &EFFORTS,
            self.form.effort.clone().as_deref(),
            cx,
            |f, v| f.effort = v,
        );
        v_flex()
            .id("new-task")
            .size_full()
            .overflow_y_scroll()
            .p_6()
            .gap_3()
            .max_w(px(820.))
            // The button sits by the heading so it stays in view however long the form grows.
            .child(
                h_flex()
                    .justify_between()
                    .child(
                        div()
                            .text_xl()
                            .text_color(Tone::Text.hsla(cx))
                            .child(t!("新任务", "New task")),
                    )
                    .child(
                        parts::primary(
                            "new-task-submit",
                            if run {
                                t!("建好并开始", "Create and start")
                            } else {
                                t!("建草稿", "Create draft")
                            },
                        )
                        .loading(busy)
                        .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                    ),
            )
            // Results sit under the button that caused them, not past the end of a long form.
            .when(!self.notes.is_empty() || self.failure.is_some(), |c| {
                c.child(self.footer(cx))
            })
            .child(label(t!("标题", "Title"), cx))
            .child(Input::new(&self.title).id("new-task-title"))
            .children(self.error(Field::Title, cx))
            .child(label(t!("怎么开始", "How to start"), cx))
            .child(mode)
            .child(label(t!("仓库", "Repo"), cx))
            .child(self.repo_row(cx))
            .child(self.texts(run, cx))
            .child(label(t!("模型", "Model"), cx))
            .child(models)
            .child(label(t!("effort", "Effort"), cx))
            .child(efforts)
    }
}
