//! The connectors page drawn with gpui-kit: one row per connector with its status, tools and
//! roles, a right-click menu (登录 L, 工具 T, 移除 D with confirmation), the pending sign-in's
//! address with a paste box for a browser elsewhere, and an add form. Decisions live in `page.rs`.

use std::rc::Rc;
use std::time::{Duration, Instant};

use captain_client::CallOptions;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AnyView, App, Context, Entity, SharedString, Subscription, Task,
    TestSupportExt as _, Window, div, px,
};
use serde_json::json;

use super::page::{sent_name, sent_url};
use super::{Act, Conn, Page, ROLES, Status, parse_list};
use crate::app::nav::{self, Moved};
use crate::app::routes::Route;
use crate::ui::kept;
use crate::ui::menu::{Menu, MenuExt as _};
use crate::ui::parts;
use crate::ui::scroll;
use crate::ui::tone::Tone;
use crate::views::problem::was_offline;
use crate::views::report::model::role_name;
use crate::views::{Call, failed};
use crate::{t, tf};

pub fn page(_route: &Route, window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| ConnectorsPage::new(window, cx)).into()
}

/// What the add form's boxes are kept under.
const ADD_NAME: &str = "connector name";
const ADD_URL: &str = "connector url";

/// What a connector's changed allow-list is kept under.
fn tools_kept(name: &str) -> String {
    format!("connector {name} tools")
}

#[allow(missing_debug_implementations)] // holds GPUI entities
pub struct ConnectorsPage {
    pub page: Page,
    tools: Entity<InputState>,
    /// The connector whose allow-list the tools box holds, so a list read that picks the first
    /// connector fills it too, not only a click.
    tools_for: Option<String>,
    paste: Entity<InputState>,
    add_name: Entity<InputState>,
    add_url: Entity<InputState>,
    loaded: Instant,
    /// In view, not just alive behind another page.
    shown: bool,
    /// Reads the list again while in view or a sign-in is pending; dropped with the page.
    _ticker: Task<()>,
    /// Read the list again after a reconnect, and when the page is shown again: it lives on out of
    /// sight, and a role clicked on an old list did the opposite of what it said (12/23).
    _fresh: [Subscription; 2],
    /// Keep what is typed while the page is built again.
    _kept: [Subscription; 3],
}

impl ConnectorsPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = |hint: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).placeholder(hint))
        };
        let ticker = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(500))
                    .await;
                let Ok(()) = this.update(cx, |p, cx| {
                    if p.page.wants_reload(p.shown, p.loaded, Instant::now()) {
                        Self::reload(cx);
                    }
                }) else {
                    return;
                };
            }
        });
        let store = nav::store(cx);
        let mut connects = store.read(cx).data().connects;
        let back = cx.observe(&store, move |p: &mut Self, store, cx| {
            let now = store.read(cx).data().connects;
            if std::mem::replace(&mut connects, now) != now {
                p.page.notice.take_if(|(text, _)| was_offline(text));
                Self::reload(cx);
            }
        });
        let shown = cx.subscribe(&nav::navigator(cx), |p: &mut Self, _, Moved(route), cx| {
            p.shown = matches!(route, Route::Connectors);
            if p.shown {
                Self::reload(cx);
            }
        });
        let tools = input(
            t!(
                "允许的工具，逗号或空格分开；留空 = 只能读取",
                "Allowed tools, separated by commas or spaces; empty = reads only"
            ),
            window,
            cx,
        );
        let add_name = input(t!("名字，如 jira", "Name, e.g. jira"), window, cx);
        let add_url = input(
            t!("https://…（MCP 服务器地址）", "https://… (MCP server URL)"),
            window,
            cx,
        );
        let kept = [
            cx.observe(&tools, |p, _, cx| p.keep_tools(cx)),
            kept::keep(ADD_NAME.to_owned(), &add_name, window, cx),
            kept::keep(ADD_URL.to_owned(), &add_url, window, cx),
        ];
        let page = Self {
            page: Page::default(),
            tools,
            paste: input(
                t!(
                    "在别的设备登录的话，把登录后浏览器地址栏的地址粘贴到这里",
                    "If you signed in on another device, paste the browser's address after sign-in here"
                ),
                window,
                cx,
            ),
            add_name,
            add_url,
            tools_for: None,
            loaded: Instant::now(),
            shown: true,
            _ticker: ticker,
            _fresh: [back, shown],
            _kept: kept,
        };
        Self::reload(cx);
        page
    }

    fn reload(cx: &mut Context<Self>) {
        let store = nav::store(cx);
        let task = store
            .read(cx)
            .call("connector.list", &json!({}), &CallOptions::default(), cx);
        cx.spawn(async move |this, cx| {
            let r = task.await.and_then(|v| parse_list(&v));
            let _ = this.update(cx, |p, cx| {
                p.loaded = Instant::now();
                match r {
                    Ok(items) => p.page.set(items),
                    Err(e) => {
                        let why = failed(t!("读连接器", "Loading connectors"), &e);
                        // Read again and again: it must not cover what an action answered.
                        p.page.notice.get_or_insert((why, true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Runs an action: its call, then the answer, then a fresh list.
    pub fn act(&mut self, act: Act, cx: &mut Context<Self>) {
        let call: Call = self.page.act(&act);
        let opts = CallOptions {
            confirmed: call.confirmed,
            ..CallOptions::default()
        };
        let store = nav::store(cx);
        let task = store.read(cx).call(call.method, &call.params, &opts, cx);
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |p, cx| {
                if let (Act::SetTools(name, _), Ok(_)) = (&act, &r) {
                    kept::forget(&tools_kept(name), cx);
                }
                if let Some(url) = p.page.answer(act, r, Instant::now()) {
                    cx.open_url(&url);
                }
                Self::reload(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn select(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.page.selected = Some(name.to_owned());
        self.fill_tools(window, cx);
        cx.notify();
    }

    fn fill_tools(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tools_for == self.page.selected {
            return;
        }
        self.tools_for.clone_from(&self.page.selected);
        let kept = self
            .tools_for
            .as_ref()
            .and_then(|name| kept::get::<String>(&tools_kept(name), cx));
        let tools = kept.unwrap_or_else(|| self.listed_tools());
        self.tools
            .update(cx, |s, cx| s.set_value(tools, window, cx));
    }

    /// The selected connector's allow-list as the box shows it.
    fn listed_tools(&self) -> String {
        self.page
            .current()
            .map(|c| c.auto_approve.join(", "))
            .unwrap_or_default()
    }

    /// Keeps a changed allow-list that was not saved yet, for its own connector.
    fn keep_tools(&self, cx: &mut Context<Self>) {
        let Some(name) = self.tools_for.as_ref() else {
            return;
        };
        // Another one is selected and the box not filled for it yet.
        if self.page.selected.as_ref() != Some(name) {
            return;
        }
        let text = self.tools.read(cx).value().to_string();
        if text == self.listed_tools() {
            kept::forget(&tools_kept(name), cx);
        } else {
            kept::put(&tools_kept(name), text, cx);
        }
    }

    /// Empties the add form once its connector is there, but not of something typed since.
    fn clear_added(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((name, url)) = self.page.added.take() else {
            return;
        };
        let as_sent: [fn(&str) -> String; 2] = [sent_name, sent_url];
        for ((input, key, sent), as_sent) in [
            (&self.add_name, ADD_NAME, name),
            (&self.add_url, ADD_URL, url),
        ]
        .into_iter()
        .zip(as_sent)
        {
            if as_sent(&input.read(cx).value()) == sent {
                // Emptied while drawing, the box does not say that it changed.
                kept::forget(key, cx);
                input.update(cx, |s, cx| s.set_value("", window, cx));
            }
        }
    }

    fn menu(name: &str) -> Menu {
        Menu::new()
            .item("login", t!("登录", "Sign in"), Some('l'))
            .item(
                "tools",
                t!("改允许的工具", "Change allowed tools"),
                Some('t'),
            )
            .separator()
            .item("remove", t!("移除", "Remove"), Some('d'))
            .confirm(tf!(
                "确定移除连接器 {name}？它的登录也会删掉。",
                "Remove the connector {name}? Its sign-in is deleted too."
            ))
    }

    fn row(&self, c: &Conn, cx: &mut Context<Self>) -> AnyElement {
        let name = c.name.clone();
        let on = self.page.selected.as_deref() == Some(name.as_str());
        let tone = match c.status() {
            Status::Connected => Tone::Success,
            Status::NeedsLogin => Tone::Waiting,
            Status::Error => Tone::Failed,
        };
        let weak = cx.entity().downgrade();
        let pick_name = name.clone();
        let pick: crate::ui::menu::Pick = Rc::new(move |id, window, cx| {
            let n = pick_name.clone();
            let _ = weak.update(cx, |p, cx| match id {
                "login" => p.act(Act::Login(n), cx),
                "tools" => {
                    p.select(&n, window, cx);
                    p.tools.update(cx, |s, cx| s.focus(window, cx));
                }
                "remove" => p.act(Act::Remove(n), cx),
                _ => {}
            });
        });
        let mut roles = h_flex().gap_1();
        for role in ROLES {
            let has = c.roles.iter().any(|r| r == role);
            let n = name.clone();
            roles = roles.child(
                parts::choice(
                    SharedString::from(format!("role-{name}-{role}")),
                    // The daemon's own word goes to the daemon; the button says it as the app does.
                    role_name(role),
                    has,
                    cx,
                )
                .compact()
                .on_click(cx.listener(move |p, _, _, cx| {
                    p.act(Act::ToggleRole(n.clone(), role), cx);
                })),
            );
        }
        let sel = name.clone();
        let login = parts::secondary(
            SharedString::from(format!("login-{name}")),
            if c.status() == Status::Connected {
                t!("重新登录", "Sign in again")
            } else {
                t!("登录", "Sign in")
            },
            cx,
        )
        .on_click(parts::once(
            cx.listener(move |p, _, _, cx| p.act(Act::Login(name.clone()), cx)),
        ));
        // Wraps rather than overflows: at a narrow page the role chips and sign-in drop to their
        // own line instead of running under the Captain panel.
        let head = h_flex()
            .w_full()
            .flex_wrap()
            .gap_x_3()
            .gap_y_1()
            .child(
                div()
                    .w(px(120.))
                    .flex_none()
                    .text_color(Tone::Text.hsla(cx))
                    .child(c.name.clone()),
            )
            .child(
                div()
                    .id(SharedString::from(format!("status-{}", c.name)))
                    .test_support()
                    .aria_label(SharedString::from(c.status_text()))
                    .flex_1()
                    .min_w_0()
                    .text_color(tone.hsla(cx))
                    .child(c.status_text()),
            )
            .child(
                h_flex()
                    .flex_none()
                    .max_w_full()
                    .flex_wrap()
                    .gap_x_3()
                    .gap_y_1()
                    .child(roles)
                    .child(login),
            );
        v_flex()
            .id(SharedString::from(format!("conn-{}", c.name)))
            .test_support()
            .aria_label(SharedString::from(c.name.clone()))
            .w_full()
            .gap_1()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(Tone::Border.hsla(cx))
            .when(on, |d| d.bg(Tone::Selected.hsla(cx)))
            .on_click(cx.listener(move |p, _, window, cx| p.select(&sel, window, cx)))
            .child(head)
            .child(self.tools_line(c, cx))
            .captain_menu(Rc::new(Self::menu(&c.name)), pick)
            .into_any_element()
    }

    /// The allow-list under the row: one line with an ellipsis, and a toggle to show it all when
    /// it is long (a Slack connector allows dozens of tools).
    fn tools_line(&self, c: &Conn, cx: &mut Context<Self>) -> AnyElement {
        let open = self.page.tools_open.as_deref() == Some(c.name.as_str());
        let text = div()
            .id(SharedString::from(format!("tools-{}", c.name)))
            .test_support()
            .flex_1()
            .min_w_0()
            .text_sm()
            .text_color(Tone::Muted.hsla(cx))
            .when(!open, Styled::truncate)
            .child(c.tools_text());
        let name = c.name.clone();
        // Opened, the list is many lines and the toggle belongs by its first one, not mid-block.
        h_flex()
            .w_full()
            .when(open, Styled::items_start)
            .gap_2()
            .child(text)
            .when(c.tools_long(), |d| {
                d.child(
                    parts::secondary(
                        SharedString::from(format!("tools-more-{}", c.name)),
                        if open {
                            t!("收起", "Less").to_owned()
                        } else {
                            tf!("全部 {} 个", "All {}", c.auto_approve.len())
                        },
                        cx,
                    )
                    .compact()
                    .flex_none()
                    .on_click(cx.listener(move |p, _, _, cx| {
                        p.page.toggle_tools(&name);
                        cx.stop_propagation();
                        cx.notify();
                    })),
                )
            })
            .into_any_element()
    }

    fn detail(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut col = v_flex().gap_2();
        if let Some(c) = self.page.current() {
            let name = c.name.clone();
            col = col
                .child(
                    div()
                        .text_sm()
                        .text_color(Tone::Muted.hsla(cx))
                        .child(format!("{} · {}", c.name, c.url)),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .child(Input::new(&self.tools).id("tools-input")),
                        )
                        .child(
                            parts::secondary("tools-save", t!("保存工具", "Save tools"), cx)
                                .on_click(cx.listener(move |p, _, _, cx| {
                                    let text = p.tools.read(cx).value().to_string();
                                    p.act(Act::SetTools(name.clone(), text), cx);
                                })),
                        ),
                );
        }
        if let Some(pending) = &self.page.pending {
            col = col
                .child(
                    div()
                        .id("pending-url")
                        .test_support()
                        .aria_label(SharedString::from(pending.url.clone()))
                        .text_xs()
                        .text_color(Tone::Muted.hsla(cx))
                        .child(tf!(
                            "{} 的登录页：{}",
                            "{} sign-in page: {}",
                            pending.name,
                            pending.url
                        )),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .child(Input::new(&self.paste).id("paste-input")),
                        )
                        .child(
                            parts::secondary("paste-done", t!("完成登录", "Finish sign-in"), cx)
                                .on_click(cx.listener(|p, _, _, cx| {
                                    let url = p.paste.read(cx).value().to_string();
                                    if !url.trim().is_empty() {
                                        p.act(Act::Complete(url), cx);
                                    }
                                })),
                        ),
                );
        }
        col.into_any_element()
    }

    fn add_form(&self, cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .gap_2()
            .child(
                div()
                    .w(px(160.))
                    .child(Input::new(&self.add_name).id("add-name")),
            )
            .child(
                div()
                    .flex_1()
                    .child(Input::new(&self.add_url).id("add-url")),
            )
            .child(
                parts::secondary("add", t!("添加", "Add"), cx).on_click(cx.listener(
                    |p, _, _, cx| {
                        let name = p.add_name.read(cx).value().to_string();
                        let url = p.add_url.read(cx).value().to_string();
                        if let Some(add) = p.page.add(&name, &url) {
                            p.act(add, cx);
                        }
                        cx.notify();
                    },
                )),
            )
            .into_any_element()
    }
}

impl Render for ConnectorsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.fill_tools(window, cx);
        self.clear_added(window, cx);
        let items = self.page.items.clone();
        let mut list = v_flex().id("connector-list").w_full();
        if items.is_empty() {
            list = list.child(div().p_3().text_color(Tone::Muted.hsla(cx)).child(t!(
                "还没有连接器。在下面添加一个 MCP 服务器（如 Jira、Slack）。",
                "No connectors yet. Add an MCP server (such as Jira or Slack) below."
            )));
        }
        for c in &items {
            list = list.child(self.row(c, cx));
        }
        let notice = self.page.notice.clone().map(|(text, bad)| {
            parts::closable(
                "notice",
                div()
                    .id("notice")
                    .test_support()
                    .aria_label(SharedString::from(text.clone()))
                    .text_sm()
                    .text_color(if bad { Tone::Failed } else { Tone::Muted }.hsla(cx))
                    .child(text),
                bad,
                cx.listener(|p, _, _, cx| {
                    p.page.notice = None;
                    cx.notify();
                }),
                cx,
            )
        });
        scroll::page(
            "connectors-scroll",
            v_flex()
                .id("connectors")
                .test_support()
                .p_6()
                .gap_3()
                .child(div().text_xl().text_color(Tone::Text.hsla(cx)).child(t!("连接器", "Connectors")))
                .child(
                    div()
                        .text_sm()
                        .text_color(Tone::Muted.hsla(cx))
                        .child(t!("agent 通过 Quoll 用这些 MCP 服务器。读取都可以；写操作只允许列出的工具，其他一律拒绝。右键一行看全部操作。", "Agents use these MCP servers through Quoll. Reading is always allowed; of the tools that change something, only the listed ones are. Right-click a row for all actions.")),
                )
                .child(list)
                .children(notice)
                .child(self.detail(cx))
                .child(div().text_sm().text_color(Tone::Muted.hsla(cx)).child(t!("添加连接器", "Add connector")))
                .child(self.add_form(cx))
                .children(self.page.add_error.clone().map(|why| {
                    div()
                        .id("add-error")
                        .test_support()
                        .aria_label(SharedString::from(why.clone()))
                        .text_sm()
                        .text_color(Tone::Failed.hsla(cx))
                        .child(why)
                })),
        )
    }
}
