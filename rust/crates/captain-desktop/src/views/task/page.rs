//! The task page (DESKTOP-PLAN mockup, screen 2): tabs on top; the 工作区 tab is the tree list with
//! the selected node's detail on the left, its agent's terminal in the middle (title bar, input
//! box under it) and the links column on the right. The other tabs belong to R/C/E: until they
//! register a view in [`tab_view`], the tab says so.
//!
//! The page reads the store, never owns daemon state: tree, detail and links redraw from
//! `store::Changed`; menu picks become calls ([`super::menu::calls`]) run in order through
//! `Store::call` ([`super::sequence`]).

use std::rc::Rc;

use captain_client::{CallOptions, ClientOptions, Env};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AnyView, App, Context, Entity, SharedString, Subscription, TestSupportExt as _,
    Window, div, px,
};
use serde_json::json;

use super::detail::detail;
use super::detail_view::detail_view;
use super::empty;
use super::forms_view::{Send, open_child, open_edit, open_pick, open_rerun};
use super::links::{Artifact, WikiPage, fetches, groups, parse, pr_fetch, pr_line};
use super::links_view::{LinkEvent, LinksPanel};
use super::menu::Item;
use super::menu::calls::{Action, Call, Form, action};
use super::replay;
use super::rows::terminal_title;
use super::run::run;
use super::shipped;
use super::tree_list::{TreeEvent, TreeList};
use crate::app::nav::{self, Moved};
use crate::app::routes::{Route, TaskTab};
use crate::store::{Changed, Store};
use crate::t;
use crate::term::input_box::{OnSend, TermInput};
use crate::term::pane::{Connect, TermPane};
use crate::term::source::Source;
use crate::term::splits::TermSplits;
use crate::ui::tone::Tone;
use crate::views::code::view::CodeView;
use crate::views::plan::PlanPage;
use crate::views::report::page::ReportTab;
use crate::views::settings::browser::{self, Open};
use crate::views::settings::{Settings, config_path};
use crate::views::trial::page::TrialPage;

/// The page for a `Route::Task` (registered in `app/pages.rs`).
pub fn page(route: &Route, window: &mut Window, cx: &mut App) -> AnyView {
    let (id, tab) = match route {
        Route::Task { id, tab } => (id.clone(), *tab),
        _ => (String::new(), TaskTab::Work),
    };
    cx.new(|cx| TaskPage::new(&id, tab, window, cx)).into()
}

/// The tabs other lines build; each is made on first show and kept.
#[derive(Default)]
struct Tabs {
    plan: Option<Entity<PlanPage>>,
    report: Option<Entity<ReportTab>>,
    report_on: Option<String>,
    trial: Option<Entity<TrialPage>>,
    trial_on: Option<String>,
    code: Option<Entity<CodeView>>,
    /// The plan tab took focus since it was last switched to.
    plan_focused: bool,
}

/// The box under the terminal. Claude's own `›` prompt is right above it, so it says what it is
/// for: typing Chinese and several lines, which the terminal prompt makes awkward (#602).
/// A function, not a const: it follows the app's language.
fn agent_hint() -> &'static str {
    t!(
        "在这里输入，发给 Claude（中文、多行都行）：回车发送，⇧回车换行",
        "Type here to send to Claude (several lines are fine): Enter sends, ⇧Enter for a new line"
    )
}

/// How long a success notice stays in the tab bar.
const NOTICE_FOR: std::time::Duration = std::time::Duration::from_secs(8);

/// The run state before the daemon has started the agent's process.
const QUEUED: &str = "queued";

struct Pane {
    run: String,
    /// Replaying an ended run: read-only, nothing to send to.
    ended: bool,
    /// The run's pane; splits beside it are shells in the run's directory.
    first: Entity<TermPane>,
    splits: Entity<TermSplits>,
}

pub struct TaskPage {
    store: Entity<Store>,
    root: String,
    /// The task this page was opened for (its slot): coming back to it selects it again.
    opened: String,
    /// The person went to another page since; see [`Self::moved`].
    away: bool,
    tab: TaskTab,
    /// The person archived this tree from here: once it leaves the store, go to the archive.
    archived: bool,
    /// The store has had the tree: a task just made may not be in it yet.
    seen: bool,
    tree: Entity<TreeList>,
    links: Entity<LinksPanel>,
    pane: Option<Pane>,
    input: Entity<TermInput>,
    notice: Option<(SharedString, Tone)>,
    /// The tree Captain was asked to plan from here, while that request stands.
    plan_asked: Option<String>,
    /// `bumps["task"]` when the links were last fetched.
    links_at: Option<u64>,
    /// Other lines' tabs, made the first time they show.
    tabs: Tabs,
    _subs: Vec<Subscription>,
}

impl std::fmt::Debug for TaskPage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TaskPage")
            .field("root", &self.root)
            .field("tab", &self.tab)
            .field("run", &self.pane.as_ref().map(|p| &p.run))
            .finish_non_exhaustive()
    }
}

impl TaskPage {
    fn new(id: &str, tab: TaskTab, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = nav::store(cx);
        let data = Rc::new(store.read(cx).data().clone());
        let root = data.root_of(id).to_owned();
        let tree = cx.new(|cx| {
            let mut t = TreeList::new(Rc::clone(&data), root.clone(), cx);
            t.select(id, cx);
            t
        });
        let links = cx.new(|_| LinksPanel::default());
        let page = cx.weak_entity();
        let input = cx.new(|cx| {
            let on_send: OnSend = Box::new(move |text, _, cx| {
                let _ = page.update(cx, |p, cx| p.send_input(&text, cx));
            });
            TermInput::new(agent_hint(), on_send, window, cx)
        });
        let subs = vec![
            cx.subscribe(&store, |this, _, _: &Changed, cx| this.data_changed(cx)),
            cx.subscribe_in(&tree, window, Self::tree_event),
            cx.subscribe(&links, Self::link_event),
            cx.subscribe(&nav::navigator(cx), |this, _, Moved(route), cx| {
                this.moved(route, cx);
            }),
        ];
        let mut page = Self {
            store,
            root,
            opened: id.to_owned(),
            away: false,
            archived: false,
            seen: false,
            tab,
            tree,
            links,
            pane: None,
            input,
            notice: None,
            plan_asked: None,
            links_at: None,
            tabs: Tabs::default(),
            _subs: subs,
        };
        page.data_changed(cx);
        page
    }

    /// A tab change keeps the selection; coming back from another page (the sidebar, home, ⌘K)
    /// shows the task the page is for, not the child looked at last time (#597). The frame keeps
    /// this view per task, so without this the old selection would come back with it.
    fn moved(&mut self, route: &Route, cx: &mut Context<Self>) {
        match route {
            Route::Task { id, tab } if *id == self.opened => {
                self.tab = *tab;
                if std::mem::take(&mut self.away) {
                    let id = id.clone();
                    self.tree.update(cx, |t, cx| t.select(&id, cx));
                }
                cx.notify();
            }
            _ => self.away = true,
        }
    }

    fn selected(&self, cx: &App) -> String {
        self.tree.read(cx).selected().to_owned()
    }

    fn data_changed(&mut self, cx: &mut Context<Self>) {
        let data = Rc::new(self.store.read(cx).data().clone());
        // `task.tree` leaves archived and deleted trees out: a page left on one would be empty.
        let here = data.node(&self.root).is_some();
        if self.seen && !here {
            let to = if self.archived {
                Route::Archive
            } else {
                Route::Home
            };
            cx.defer(move |cx| nav::go(to, cx));
            return;
        }
        self.seen |= here;
        self.tree
            .update(cx, |t, cx| t.set_data(Rc::clone(&data), cx));
        self.follow_run(cx);
        let bump = data.bumps.get("task").copied().unwrap_or(0);
        if self.links_at != Some(bump) {
            self.links_at = Some(bump);
            self.fetch_links(cx);
        }
        cx.notify();
    }

    /// The middle terminal shows the selected node's run (the live one, else the one that did the
    /// work); a different run gets a fresh pane.
    fn follow_run(&mut self, cx: &mut Context<Self>) {
        let sel = self.selected(cx);
        let store = self.store.read(cx);
        let run = store
            .data()
            .node(&sel)
            .and_then(|n| store.data().run_of(n))
            .map(|r| {
                (
                    r.id.clone(),
                    r.cwd.clone(),
                    replay::ended(r),
                    (r.state.clone(), r.exit_code),
                )
            });
        match (run, &self.pane) {
            // A queued run has no process yet: an attach now answers not_found and the pane never
            // tries again (first open right after submitting, #583). It gets its pane once started.
            (Some((_, _, _, (state, _))), _) if state == QUEUED => self.pane = None,
            (Some((r, _, ended, _)), Some(p)) if p.run == r && p.ended == ended => {}
            (Some((r, dir, ended, state)), _) => {
                let opts = ClientOptions::from_env(&Env::from_process()).map_err(|e| e.to_string());
                let id = r.clone();
                // An ended run has no pty to attach to: its pane is fed a replay of its last
                // screen, loaded off the UI thread.
                let connect: Connect = if ended {
                    Box::new(|_, _| Ok(Source::fed()))
                } else {
                    let opts = opts.clone();
                    Box::new(move |cols, rows| {
                        opts.and_then(|o| Source::attach(&o, &id, cols, rows))
                    })
                };
                let first = cx.new(|cx| TermPane::new(r.clone(), connect, cx));
                if ended {
                    Self::replay(&first, opts, r.clone(), state, cx);
                }
                let splits = cx.new(|_| {
                    TermSplits::new(first.clone()).with_factory(Box::new(move |_, cx| {
                        let argv = shell_in(&dir);
                        let connect: Connect =
                            Box::new(move |cols, rows| Source::local(&argv, cols, rows));
                        Some(cx.new(|cx| TermPane::new("shell".into(), connect, cx)))
                    }))
                });
                self.pane = Some(Pane {
                    run: r,
                    ended,
                    first,
                    splits,
                });
            }
            (None, _) => self.pane = None,
        }
    }

    /// On the background executor rather than a thread of its own, so the replay reaches the pane
    /// the same way in a headless test as in the app.
    fn replay(
        pane: &Entity<TermPane>,
        opts: Result<ClientOptions, String>,
        run: String,
        (state, exit_code): (String, Option<i64>),
        cx: &mut Context<Self>,
    ) {
        let load =
            cx.background_spawn(async move { replay::load_or_say(opts, &run, &state, exit_code) });
        let pane = pane.downgrade();
        cx.spawn(async move |_, cx| {
            let events = load.await;
            let _ = pane.update(cx, |p, cx| {
                for ev in events {
                    p.feed(ev, cx);
                }
            });
        })
        .detach();
    }

    fn fetch_links(&mut self, cx: &mut Context<Self>) {
        let [(m1, p1), (m2, p2)] = fetches(&self.root);
        let store = self.store.read(cx);
        let made = store.call(m1, &p1, &CallOptions::default(), cx);
        let used = store.call(m2, &p2, &CallOptions::default(), cx);
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let made: Vec<Artifact> = made.await.map(|v| parse(&v)).unwrap_or_default();
            let used: Vec<WikiPage> = used.await.map(|v| parse(&v)).unwrap_or_default();
            let (mut history, mut cursor) = (Vec::new(), None);
            for _ in 0..shipped::MAX_PAGES {
                let call = shipped::history_call(&root, cursor.as_deref());
                let Ok(page) = this.update(cx, |this, cx| {
                    let store = this.store.read(cx);
                    store.call(call.method, &call.params, &CallOptions::default(), cx)
                }) else {
                    return;
                };
                let (items, next) = page
                    .await
                    .map(|v| shipped::read_page(&v))
                    .unwrap_or_default();
                history.extend(items);
                cursor = next;
                if cursor.is_none() {
                    break;
                }
            }
            let _ = this.update(cx, |this, cx| {
                let data = this.store.read(cx).data().clone();
                let title = |id: &str| data.node(id).map(|n| n.title.clone());
                let g = groups(&root, &made, &used, &title);
                let g = shipped::merge(g, &shipped::read(&history));
                let prs: Vec<String> = g
                    .iter()
                    .flat_map(|g| g.links.iter().filter_map(|l| l.pr.clone()))
                    .collect();
                this.links.update(cx, |l, cx| l.set_groups(g, cx));
                for url in prs {
                    this.refresh_pr(url, cx);
                }
            });
        })
        .detach();
    }

    fn refresh_pr(&mut self, url: String, cx: &mut Context<Self>) {
        let call = pr_fetch(&url);
        let task = self
            .store
            .read(cx)
            .call(call.method, &call.params, &CallOptions::default(), cx);
        cx.spawn(async move |this, cx| {
            let line = task.await.ok().and_then(|v| pr_line(&v));
            let _ = this.update(cx, |this, cx| {
                this.links.update(cx, |l, cx| l.set_pr(&url, line, cx));
            });
        })
        .detach();
    }

    fn link_event(&mut self, _: Entity<LinksPanel>, ev: &LinkEvent, cx: &mut Context<Self>) {
        match ev {
            LinkEvent::RefreshPr(url) => self.refresh_pr(url.clone(), cx),
            LinkEvent::Wiki(slug) => nav::go(
                Route::Wiki {
                    slug: Some(slug.clone()),
                },
                cx,
            ),
            LinkEvent::Task(id) => nav::go(Route::task(id.clone()), cx),
        }
    }

    fn tree_event(
        &mut self,
        _: &Entity<TreeList>,
        ev: &TreeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ev {
            TreeEvent::Select(_) => {
                self.follow_run(cx);
                cx.notify();
            }
            TreeEvent::Open(_) => {
                if let Some(p) = &self.pane {
                    let focus = p.first.read(cx).focus_handle().clone();
                    focus.focus(window, cx);
                }
            }
            TreeEvent::Diagram(id) => nav::go(Route::Tree { id: id.clone() }, cx),
            TreeEvent::Menu(id, item) => {
                let (id, item) = (id.clone(), *item);
                self.menu_pick(&id, item, window, cx);
            }
        }
    }

    /// A menu entry picked on task `id` (its confirm question, if any, was already asked).
    fn menu_pick(&mut self, id: &str, item: Item, window: &mut Window, cx: &mut Context<Self>) {
        let data = self.store.read(cx).data().clone();
        let Some(n) = data.node(id).cloned() else {
            return;
        };
        let page = cx.entity().downgrade();
        let send: Send = Rc::new(move |calls, _, cx| {
            let _ = page.update(cx, |p, cx| p.run_calls(calls, cx));
        });
        if n.id == self.root && matches!(item, Item::Archive | Item::ArchiveForce) {
            self.archived = true;
        }
        match action(&data, &n, item) {
            Action::Calls(calls) => self.run_calls(calls, cx),
            Action::Form(Form::Rerun) => open_rerun(&data, &n, send, window, cx),
            Action::Form(Form::Child) => open_child(&n, send, window, cx),
            Action::Form(Form::Edit) => open_edit(&n, send, window, cx),
            Action::Pick(pick) => open_pick(&data, &n, pick, send, window, cx),
            Action::OpenTrial => nav::go(
                Route::Task {
                    id: n.id.clone(),
                    tab: TaskTab::Trial,
                },
                cx,
            ),
            Action::OpenBrowser => self.open_browser(&n.id, cx),
            Action::Nothing => {}
        }
    }

    /// Sends `calls` one after another; the notice line says how it ended.
    pub fn run_calls(&mut self, calls: Vec<Call>, cx: &mut Context<Self>) {
        let task = run(&self.store, calls, cx);
        cx.spawn(async move |this, cx| {
            let notice = task.await;
            let _ = this.update(cx, |this, cx| {
                let failed = notice.as_ref().is_some_and(|(_, t)| *t == Tone::NeedsYou);
                if failed {
                    this.plan_asked = None;
                }
                this.notice = notice.map(|(text, tone)| (text.into(), tone));
                cx.notify();
                this.fade_notice(cx);
            });
        })
        .detach();
    }

    /// A success notice goes after a while: left up, it read as the task's state long after
    /// the fact (#631). A failure stays until the next action.
    fn fade_notice(&self, cx: &mut Context<Self>) {
        let Some((text, Tone::Muted)) = self.notice.clone() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(NOTICE_FOR).await;
            let _ = this.update(cx, |this, cx| {
                if this.notice.as_ref().is_some_and(|(t, _)| *t == text) {
                    this.notice = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// A draft's primary action (#589): Captain writes plans, so ask it for this tree's.
    fn ask_captain_to_plan(&mut self, cx: &mut Context<Self>) {
        let data = self.store.read(cx).data().clone();
        if self.plan_asked.is_some() {
            return;
        }
        if let Some(root) = data.node(&self.root) {
            let call = empty::plan_request(&data, root);
            // Asked once is enough (#638): the button stays off unless the request failed.
            self.plan_asked = Some(root.id.clone());
            self.run_calls(vec![call], cx);
        }
    }

    fn send_input(&mut self, text: &str, cx: &mut Context<Self>) {
        let Some(run) = self
            .pane
            .as_ref()
            .filter(|p| !p.ended)
            .map(|p| p.run.clone())
        else {
            self.notice = Some((
                t!("没有正在运行的 agent，消息没发出去：右键任务 → 启动运行", "No agent is running, so the message wasn't sent: right-click the task → Start run").into(),
                Tone::Muted,
            ));
            cx.notify();
            return;
        };
        self.run_calls(
            vec![Call::new("run.send", json!({"id": run, "text": text}), "")],
            cx,
        );
    }

    /// The task tree's Chrome, or why it has no window.
    fn open_browser(&mut self, id: &str, cx: &mut Context<Self>) {
        let home = Env::from_process().captain_home();
        let settings = Settings::load(&config_path(&home));
        match browser::open(&settings, id, "") {
            Open::Call(c) => self.run_calls(vec![Call::new(c.method, c.params, "")], cx),
            Open::Headless(why) => {
                self.notice = Some((why.into(), Tone::Muted));
                cx.notify();
            }
        }
    }

    /// R's plan tab and E's report and trial tabs, pointed at the selected task.
    fn other_tab(
        &mut self,
        tab: TaskTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let sel = self.selected(cx);
        let data = self.store.read(cx).data().clone();
        let store = self.store.clone();
        match tab {
            TaskTab::Plan => {
                let root = self.root.clone();
                let v = self
                    .tabs
                    .plan
                    .get_or_insert_with(|| cx.new(|cx| PlanPage::new(root, window, cx)))
                    .clone();
                if !std::mem::replace(&mut self.tabs.plan_focused, true) {
                    let focus = v.read(cx).focus_handle();
                    window.defer(cx, move |window, cx| window.focus(&focus, cx));
                }
                v.into_any_element()
            }
            TaskTab::Code => {
                let v = self
                    .tabs
                    .code
                    .get_or_insert_with(|| cx.new(|cx| CodeView::new(sel.clone(), cx)))
                    .clone();
                v.update(cx, |c, cx| c.set_task(&sel, cx));
                v.into_any_element()
            }
            TaskTab::Report => {
                let v = self
                    .tabs
                    .report
                    .get_or_insert_with(|| cx.new(|cx| ReportTab::new(store, cx)))
                    .clone();
                if self.tabs.report_on.as_deref() != Some(sel.as_str()) {
                    self.tabs.report_on = Some(sel.clone());
                    v.update(cx, |r, cx| r.open(&sel, cx));
                }
                v.into_any_element()
            }
            _ => {
                let v = self
                    .tabs
                    .trial
                    .get_or_insert_with(|| cx.new(|cx| TrialPage::new(store, window, cx)))
                    .clone();
                if self.tabs.trial_on.as_deref() != Some(sel.as_str()) {
                    self.tabs.trial_on = Some(sel.clone());
                    let leaf = data.children(&sel).next().is_none();
                    let title = data.node(&sel).map(|n| n.title.clone()).unwrap_or_default();
                    v.update(cx, |t, cx| t.open(&sel, leaf, &title, cx));
                }
                v.into_any_element()
            }
        }
    }

    fn tabs(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let sel = self.selected(cx);
        h_flex()
            .id("task-tabs")
            .gap_1()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(Tone::Border.hsla(cx))
            .children(TaskTab::ALL.map(|t| {
                let id = sel.clone();
                let b = Button::new(SharedString::from(format!("tab-{t:?}").to_lowercase()))
                    .label(t.label())
                    .on_click(move |_, _, cx| {
                        nav::go(
                            Route::Task {
                                id: id.clone(),
                                tab: t,
                            },
                            cx,
                        );
                    });
                if t == self.tab {
                    b.primary()
                } else {
                    b.ghost()
                }
            }))
            // The last call's outcome sits in the tab bar, so it never pushes the panes down
            // (a row that appears above them moved the tree under the pointer).
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .children(self.notice.clone().map(|(text, tone)| {
                        div()
                            .id("task-notice")
                            .test_support()
                            .aria_label(text.clone())
                            .px_2()
                            .text_xs()
                            .truncate()
                            .text_color(tone.hsla(cx))
                            .child(text)
                    })),
            )
            .child({
                let id = sel.clone();
                // A plain button, not a ghost: `v` works only in the tree list, since in the
                // terminal every key goes to the agent (#604).
                Button::new("task-tree")
                    .label(t!("看树图", "Tree view"))
                    .tooltip(t!(
                        "这棵任务树的方框图（在左边的树列表里按 v 也行）",
                        "Box diagram of this task tree (or press v in the tree list on the left)"
                    ))
                    .on_click(move |_, _, cx| nav::go(Route::Tree { id: id.clone() }, cx))
            })
    }

    fn work(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let data = self.store.read(cx).data().clone();
        let sel = self.selected(cx);
        let node = data.node(&sel);
        let detail = node.map(|n| detail_view(&detail(&data, n), cx));
        let title = node.map_or_else(String::new, |n| terminal_title(&data, n));
        let queued = node
            .and_then(|n| data.run_of(n))
            .is_some_and(|r| r.state == QUEUED);
        let live = self.pane.as_ref().is_some_and(|p| !p.ended);
        let term = if let Some(p) = &self.pane {
            div().size_full().child(p.splits.clone()).into_any_element()
        } else {
            let page = cx.entity().downgrade();
            let on_plan = move |cx: &mut App| {
                let _ = page.update(cx, TaskPage::ask_captain_to_plan);
            };
            empty::view(
                empty::kind(&data, node, queued),
                self.plan_asked.is_some(),
                on_plan,
                cx,
            )
        };
        h_flex()
            .size_full()
            .child(
                v_flex()
                    .w(px(300.))
                    .h_full()
                    .border_r_1()
                    .border_color(Tone::Border.hsla(cx))
                    .child(div().flex_1().min_h(px(120.)).child(self.tree.clone()))
                    .child(
                        div()
                            .border_t_1()
                            .border_color(Tone::Border.hsla(cx))
                            .max_h(px(360.))
                            .children(detail),
                    ),
            )
            .child(
                v_flex()
                    .flex_1()
                    .h_full()
                    .child(
                        div()
                            .id("term-title")
                            .test_support()
                            .aria_label(SharedString::from(title.clone()))
                            .px_2()
                            .py_1()
                            .text_sm()
                            .border_b_1()
                            .border_color(Tone::Border.hsla(cx))
                            .child(title),
                    )
                    .child(div().flex_1().child(term))
                    // Only a live run takes messages: no box under a replay or an empty column.
                    .when(live, |c| c.child(div().p_1().child(self.input.clone()))),
            )
            .child(
                div()
                    .w(px(260.))
                    .h_full()
                    .border_l_1()
                    .border_color(Tone::Border.hsla(cx))
                    .child(self.links.clone()),
            )
    }
}

impl Render for TaskPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.tab != TaskTab::Plan {
            self.tabs.plan_focused = false;
        }
        let body = match self.tab {
            TaskTab::Work => self.work(cx).into_any_element(),
            tab => self.other_tab(tab, window, cx),
        };
        v_flex()
            .id("task-page")
            .test_support()
            .size_full()
            .child(self.tabs(cx))
            .child(div().flex_1().min_h_0().child(body))
    }
}

impl gpui_kit::Focusable for TaskPage {
    fn focus_handle(&self, cx: &App) -> gpui_kit::FocusHandle {
        self.tree.read(cx).focus_handle(cx)
    }
}

/// A login shell started in `dir` (the run's worktree). The directory is passed as an argument,
/// never spliced into the script, so odd characters in a path can't run as commands.
fn shell_in(dir: &str) -> Vec<String> {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_owned());
    if dir.is_empty() {
        return vec![shell, "-l".into()];
    }
    vec![
        "/bin/sh".into(),
        "-c".into(),
        "cd \"$1\" && exec \"$2\" -l".into(),
        "sh".into(),
        dir.to_owned(),
        shell,
    ]
}
