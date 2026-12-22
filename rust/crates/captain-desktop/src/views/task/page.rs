//! The task page (DESKTOP-PLAN mockup, screen 2): tabs on top; the 工作区 tab is the task's agent
//! terminal (title bar, input box under it) with its detail and links on the right. The task tree
//! is the sidebar's (Luke 12/21: the page's own tree list showed the same tree twice): a click
//! there opens that task's page, and its right-click menu is the one every page shares. The other tabs belong to R/C/E: until they
//! register a view in [`tab_view`], the tab says so.
//!
//! The page reads the store, never owns daemon state: detail and links redraw from
//! `store::Changed`; its own calls run in order through `Store::call` ([`super::sequence`]).

use std::rc::Rc;
use std::time::Instant;

use captain_client::{CallOptions, ClientOptions, Env};
use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AnyView, App, Context, Entity, FocusHandle, SharedString, Subscription,
    TestSupportExt as _, Window, div, px,
};
use serde_json::json;

use super::detail::detail;
use super::detail_view::DetailPanel;
use super::empty;
use super::links::{Artifact, WikiPage, fetches, groups, parse, pr_fetch, pr_line};
use super::links_view::{LinkEvent, LinksPanel};
use super::menu::calls::Call;
use super::pr_track;
use super::replay;
use super::rows::terminal_title;
use super::run::run;
use super::shipped;
use super::side_width;
use super::talk::{self, Talk};
use super::talk_view::{self, shell_in};
use crate::app::nav::{self, Moved};
use crate::app::routes::{Route, TaskTab};
use crate::store::{Changed, Store};
use crate::t;
use crate::term::input_box::{OnSend, TermInput};
use crate::term::pane::{Connect, TermPane};
use crate::term::source::Source;
use crate::term::splits::TermSplits;
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::views::asks::view::Cards;
use crate::views::code::view::CodeView;
use crate::views::plan::PlanPage;
use crate::views::report::page::ReportTab;
use crate::views::settings::browser;
use crate::views::sidebar::menu::Say;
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
    /// The task this page is for (its slot): the terminal, detail and tabs are its.
    opened: String,
    /// The person went to another page since; see [`Self::moved`].
    away: bool,
    tab: TaskTab,
    /// The store has had the tree: a task just made may not be in it yet.
    seen: bool,
    focus: FocusHandle,
    detail: Entity<DetailPanel>,
    /// The right column's saved width when the page opened ([`side_width`]).
    side: f32,
    links: Entity<LinksPanel>,
    /// What this task and those under it wait on the person for.
    asks: Entity<Cards>,
    pane: Option<Pane>,
    input: Entity<TermInput>,
    notice: Option<(SharedString, Tone)>,
    /// The tree Captain was asked to plan from here and when, while that request stands.
    plan_asked: Option<(String, Instant)>,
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
        let root = store.read(cx).data().root_of(id).to_owned();
        let links = cx.new(|_| LinksPanel::default());
        let detail = cx.new(|_| DetailPanel::new(store.clone()));
        let page = cx.weak_entity();
        let say_to = page.clone();
        let say: Say = Rc::new(move |text, failed, cx| {
            let _ = say_to.update(cx, |p, cx| p.say(text, failed, cx));
        });
        let side = side_width::load(&side_width::path(&Env::from_process().captain_home()));
        detail.update(cx, |d, cx| {
            d.set_say(say);
            d.set_width(side, cx);
        });
        let input = cx.new(|cx| {
            let on_send: OnSend = Box::new(move |text, _, cx| {
                let _ = page.update(cx, |p, cx| p.send_input(&text, false, cx));
            });
            TermInput::new(agent_hint(), on_send, window, cx)
        });
        let subs = vec![
            cx.subscribe(&store, |this, _, _: &Changed, cx| this.data_changed(cx)),
            cx.subscribe(&links, Self::link_event),
            cx.subscribe_in(
                &nav::navigator(cx),
                window,
                |this, _, Moved(route), window, cx| {
                    this.moved(route, window, cx);
                },
            ),
        ];
        let mut page = Self {
            store,
            root,
            opened: id.to_owned(),
            away: false,
            seen: false,
            tab,
            focus: cx.focus_handle(),
            detail,
            side,
            links,
            asks: cx.new(|cx| Cards::new(Some(id.to_owned()), cx)),
            pane: None,
            input,
            notice: None,
            plan_asked: None,
            links_at: None,
            tabs: Tabs::default(),
            _subs: subs,
        };
        page.data_changed(cx);
        page.focus_terminal(window, cx);
        page
    }

    /// Picking a task in the sidebar is picking its terminal: it gets the keyboard, as a
    /// double-click in the page's old tree list did.
    fn focus_terminal(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab != TaskTab::Work {
            return;
        }
        if let Some(p) = self.pane.as_ref().filter(|p| !p.ended) {
            let focus = p.first.read(cx).focus_handle().clone();
            window.defer(cx, move |window, cx| window.focus(&focus, cx));
        }
    }

    /// The tab follows the route; coming back from another page (the sidebar, home, ⌘K) hands the
    /// keyboard to the terminal again.
    fn moved(&mut self, route: &Route, window: &mut Window, cx: &mut Context<Self>) {
        match route {
            Route::Task { id, tab } if *id == self.opened => {
                self.tab = *tab;
                if std::mem::take(&mut self.away) {
                    // Its tree may have been archived while another page was up.
                    self.data_changed(cx);
                    self.focus_terminal(window, cx);
                }
                cx.notify();
            }
            _ => self.away = true,
        }
    }

    fn selected(&self, _: &App) -> String {
        self.opened.clone()
    }

    fn data_changed(&mut self, cx: &mut Context<Self>) {
        let data = Rc::new(self.store.read(cx).data().clone());
        // `task.tree` leaves archived and deleted trees out: a page left on one would be empty.
        let here = data.node(&self.root).is_some();
        if self.seen && !here {
            // The frame keeps pages it left. One of those must not take the person away from the
            // page they are on.
            if !self.away {
                cx.defer(|cx| nav::go(Route::Home, cx));
            }
            return;
        }
        self.seen |= here;
        let next = data.node(&self.opened).map(|n| detail(&data, n));
        self.detail.update(cx, |p, cx| p.set(next, cx));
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
        let node = store.data().node(&sel);
        let run = node
            .and_then(|n| Some((n, store.data().run_of(n)?)))
            .map(|(n, r)| {
                (
                    r.id.clone(),
                    r.cwd.clone(),
                    replay::ended(r),
                    (
                        r.state.clone(),
                        r.exit_code,
                        talk::talk(n, r, replay::ended(r)).is_some(),
                    ),
                )
            });
        match (run, &self.pane) {
            // A queued run has no process yet: an attach now answers not_found and the pane never
            // tries again (first open right after submitting, #583). It gets its pane once started.
            (Some((_, _, _, (state, ..))), _) if state == QUEUED => self.pane = None,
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
                let first = cx.new(|cx| TermPane::new(r.clone(), connect, cx).in_dir(&dir));
                if ended {
                    Self::replay(&first, opts, r.clone(), state, cx);
                }
                let splits = cx.new(|_| {
                    TermSplits::new(first.clone()).with_factory(Box::new(move |_, cx| {
                        let argv = shell_in(&dir);
                        let connect: Connect =
                            Box::new(move |cols, rows| Source::local(&argv, cols, rows));
                        Some(cx.new(|cx| TermPane::new("shell".into(), connect, cx).in_dir(&dir)))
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
        (state, exit_code, boxed): (String, Option<i64>, bool),
        cx: &mut Context<Self>,
    ) {
        let load = cx.background_spawn(async move {
            replay::load_or_say(opts, &run, &state, exit_code, boxed)
        });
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
                    this.refresh_pr(url, false, cx);
                }
            });
        })
        .detach();
    }

    /// `follow`: the person asked (刷新状态), so a PR no source polls gets followed and polled
    /// first ([`pr_track`]); the page's own reads never add a source.
    fn refresh_pr(&mut self, url: String, follow: bool, cx: &mut Context<Self>) {
        let c = pr_fetch(&url);
        let first = self
            .store
            .read(cx)
            .call(c.method, &c.params, &CallOptions::default(), cx);
        cx.spawn(async move |this, cx| {
            let call = |c: Call, cx: &mut gpui_kit::AsyncApp| {
                this.update(cx, |this, cx| {
                    let store = this.store.read(cx);
                    store.call(c.method, &c.params, &CallOptions::default(), cx)
                })
            };
            let mut look = first.await.ok();
            if follow && !look.as_ref().is_some_and(pr_track::tracked) {
                if let Ok(list) = call(Call::new("source.list", json!({}), ""), cx)
                    && let Ok(list) = list.await
                    && let Some(add) = pr_track::follow_call(&list, &url)
                    && let Ok(added) = call(add, cx)
                {
                    let _ = added.await;
                }
                if let Ok(polled) = call(pr_track::poll_call(), cx) {
                    let _ = polled.await;
                }
                if let Ok(again) = call(pr_fetch(&url), cx) {
                    look = again.await.ok();
                }
            }
            let line = look.and_then(|v| pr_line(&v));
            let _ = this.update(cx, |this, cx| {
                this.links.update(cx, |l, cx| l.set_pr(&url, line, cx));
            });
        })
        .detach();
    }

    fn link_event(&mut self, _: Entity<LinksPanel>, ev: &LinkEvent, cx: &mut Context<Self>) {
        match ev {
            LinkEvent::RefreshPr(url) => self.refresh_pr(url.clone(), true, cx),
            LinkEvent::Wiki(slug) => nav::go(
                Route::Wiki {
                    slug: Some(slug.clone()),
                },
                cx,
            ),
            LinkEvent::Task(id) => nav::go(Route::task(id.clone()), cx),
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

    /// The task's code in the person's editor (`super::editor`), at the file the code tab shows:
    /// the editor gets the folder too, so one button does both. The notice says which editor.
    fn open_in_editor(&mut self, cx: &mut Context<Self>) {
        let shown = (self.tab == TaskTab::Code)
            .then(|| self.tabs.code.as_ref()?.read(cx).editor_target(cx))
            .flatten();
        let (file, line) = shown.map_or((None, None), |(f, l)| (Some(f), l));
        let task = super::editor::open(&self.store, &self.selected(cx), file, line, cx);
        cx.spawn(async move |this, cx| {
            let (text, tone) = task.await;
            let _ = this.update(cx, |this, cx| {
                this.notice = Some((text.into(), tone));
                cx.notify();
                this.fade_notice(cx);
            });
        })
        .detach();
    }

    /// How a pick on the detail title's menu went, on the notice line.
    pub(super) fn say(&mut self, text: String, failed: bool, cx: &mut Context<Self>) {
        let tone = if failed { Tone::NeedsYou } else { Tone::Muted };
        self.notice = Some((text.into(), tone));
        cx.notify();
        self.fade_notice(cx);
    }

    /// A success notice goes after a while: left up, it read as the task's state long after
    /// the fact (#631). A failure stays until the next action.
    fn fade_notice(&self, cx: &mut Context<Self>) {
        let Some((text, Tone::Muted)) = self.notice.clone() else {
            return;
        };
        if browser::is_pending(&text) {
            return;
        }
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

    /// A draft's primary action (#589): its tree's leader writes the plan (Luke 12/21).
    fn ask_for_plan(&mut self, cx: &mut Context<Self>) {
        let data = self.store.read(cx).data().clone();
        if self.plan_asked.is_some() {
            return;
        }
        if let Some(root) = data.node(&self.root) {
            let call = empty::plan_request(root);
            // Asked once is enough (#638): the button stays off unless the request failed.
            self.plan_asked = Some((root.id.clone(), Instant::now()));
            self.run_calls(vec![call], cx);
        }
    }

    /// What a message from the box does now ([`talk`]); `None` when nobody would get it.
    fn talk(&self, cx: &App) -> Option<Talk> {
        let pane = self.pane.as_ref()?;
        let data = self.store.read(cx).data();
        talk::talk(
            data.node(&self.opened)?,
            data.runs.get(&pane.run)?,
            pane.ended,
        )
    }

    pub(super) fn send_input(&mut self, text: &str, reopen: bool, cx: &mut Context<Self>) {
        let (Some(talk), Some(pane)) = (self.talk(cx), &self.pane) else {
            return;
        };
        let data = self.store.read(cx).data();
        let Some(node) = data.node(&self.opened) else {
            return;
        };
        let calls = talk::calls(talk, node, &pane.run, text, reopen);
        self.run_calls(calls, cx);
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
                let id_ = SharedString::from(format!("tab-{t:?}").to_lowercase());
                let b = if t == self.tab {
                    parts::primary(id_, t.label())
                } else {
                    parts::quiet(id_, t.label())
                };
                b.on_click(move |_, _, cx| {
                    nav::go(
                        Route::Task {
                            id: id.clone(),
                            tab: t,
                        },
                        cx,
                    );
                })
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
            .child(
                parts::secondary(
                    "task-editor",
                    t!("在编辑器打开", "Open in editor"),
                    cx,
                )
                .tooltip(t!(
                    "用你的编辑器打开这个任务的代码；代码页里开着文件时，停在那个文件你点过或看到的那一行",
                    "Open this task's code in your editor; with a file open in the Code tab, at the line you clicked or are looking at"
                ))
                .on_click(cx.listener(|this, _, _, cx| this.open_in_editor(cx))),
            )
            .child({
                let id = sel.clone();
                // A plain button, not a ghost: in the terminal every key goes to the agent, so
                // this is the way to the diagram from here (#604).
                parts::secondary("task-tree", t!("任务树图", "Task tree"), cx)
                    .tooltip(t!("这棵任务树的方框图", "Box diagram of this task tree"))
                    .on_click(move |_, _, cx| nav::go(Route::Tree { id: id.clone() }, cx))
            })
    }

    fn work(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let data = self.store.read(cx).data().clone();
        let sel = self.selected(cx);
        let node = data.node(&sel);
        let title = node.map_or_else(String::new, |n| terminal_title(&data, n));
        let queued = node
            .and_then(|n| data.run_of(n))
            .is_some_and(|r| r.state == QUEUED);
        let asked = self
            .plan_asked
            .as_ref()
            .filter(|(id, _)| *id == self.root)
            .map(|(_, at)| *at);
        let state = empty::kind(&data, node, queued, asked);
        let root = self.root.clone();
        let on_review = move |cx: &mut App| {
            nav::go(
                Route::Task {
                    id: root.clone(),
                    tab: TaskTab::Plan,
                },
                cx,
            );
        };
        // The leader stays live (idle) after it submits, so its terminal fills the column: the
        // written plan still needs its way to the Plan tab above it (Mac mini 12/21).
        let mut review_bar = None;
        let term = if let Some(p) = &self.pane {
            review_bar = empty::review_bar(&state, on_review, cx);
            div().size_full().child(p.splits.clone()).into_any_element()
        } else {
            let page = cx.entity().downgrade();
            let on_plan = move |cx: &mut App| {
                let _ = page.update(cx, TaskPage::ask_for_plan);
            };
            empty::view(state, on_plan, on_review, cx)
        };
        let main = v_flex()
            .size_full()
            .min_w_0()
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
            .children(review_bar)
            .children(Cards::section(&self.asks, cx))
            .child(div().flex_1().min_h_0().child(term))
            .children(
                self.talk(cx)
                    .map(|t| talk_view::view(t, &self.input, &cx.entity(), cx)),
            );
        let right = v_flex()
            .size_full()
            .border_l_1()
            .border_color(Tone::Border.hsla(cx))
            // The detail takes what it needs and scrolls past that; the links keep a
            // floor below it (Luke 12/21: a long brief cut the panel off).
            .child(
                div()
                    .id("task-detail-scroll")
                    .flex_shrink(1.)
                    .min_h(px(120.))
                    .overflow_y_scroll()
                    .border_b_1()
                    .border_color(Tone::Border.hsla(cx))
                    .child(self.detail.clone())
                    .test_support(),
            )
            .child(div().flex_1().min_h(px(120.)).child(self.links.clone()));
        // The right column's edge drags; its width is kept for every task page (Luke 12/21).
        h_resizable("task-work")
            .child(resizable_panel().child(main))
            .child(
                resizable_panel()
                    .size(px(self.side))
                    .size_range(px(side_width::MIN)..px(side_width::MAX))
                    .fixed()
                    .child(right),
            )
            .on_resize({
                let detail = self.detail.clone();
                move |state, _, cx| {
                    if let Some(w) = state.read(cx).sizes().get(1).copied() {
                        let file = side_width::path(&Env::from_process().captain_home());
                        side_width::save(&file, f32::from(w));
                        detail.update(cx, |d, cx| d.set_width(f32::from(w), cx));
                    }
                }
            })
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
    fn focus_handle(&self, _: &App) -> gpui_kit::FocusHandle {
        self.focus.clone()
    }
}
