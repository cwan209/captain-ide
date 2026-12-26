//! The settings page: the config file's keys as read-only rows (a default drawn quieter), beside
//! the file itself. Pointing at a row lights up its line; a row the file does not have shows what
//! to write. Re-read on each visit and on “Reload”: the daemon reads the file at each use, so what
//! is shown is what applies.

use captain_client::Env;
use gpui_kit::component::{Disableable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Action, AnyElement, AnyView, App, Context, Entity, FontWeight, ScrollHandle, SharedString,
    TestSupportExt as _, Window, div, px, relative,
};

use super::agents_view::AgentsBox;
use super::file::{HIDDEN, Line};
use super::{Row, Settings, config_path, ensure_file};
use crate::app::nav::{self, Moved};
use crate::app::permission;
use crate::app::routes::Route;
use crate::app::shell::{DarkMode, LargerText, LightMode, NormalText, SmallerText, SystemMode};
use crate::ui::appearance::{self, Appearance};
use crate::ui::launch::{Job, launcher};
use crate::ui::mono;
use crate::ui::parts;
use crate::ui::scroll;
use crate::ui::text_size;
use crate::ui::tone::Tone;
use crate::{t, tf};

/// Below this the file stands under the rows: beside them and the panels there is no room.
const NARROW: f32 = 1180.;

pub fn page(_route: &Route, window: &mut Window, cx: &mut App) -> AnyView {
    let env = Env::from_process();
    let path = config_path(&env.captain_home());
    cx.new(|cx| {
        let mut page = SettingsPage::new(Settings::load(&path).with_editor_env(&env));
        page.with_agents(
            cx.new(|cx| {
                let mut agents = AgentsBox::default();
                agents.load(cx);
                agents
            }),
            cx,
        );
        page.follow(window, cx);
        page
    })
    .into()
}

#[derive(Debug)]
pub struct SettingsPage {
    pub settings: Settings,
    notice: Option<String>,
    /// The file's own lines scroll, so a clicked row's line can be brought into sight.
    file_scroll: ScrollHandle,
    /// Only the rows that are set.
    set_only: bool,
    /// The row under the pointer, and the one clicked, which stays lit.
    over: Option<&'static str>,
    kept: Option<&'static str>,
    agents: Option<Entity<AgentsBox>>,
}

impl SettingsPage {
    #[must_use]
    pub fn new(settings: Settings) -> Self {
        Self {
            settings,
            notice: None,
            file_scroll: ScrollHandle::new(),
            set_only: false,
            over: None,
            kept: None,
            agents: None,
        }
    }

    /// A choice made there is a change of the file shown here.
    pub fn with_agents(&mut self, agents: Entity<AgentsBox>, cx: &mut Context<Self>) {
        cx.observe(&agents, |this, _, cx| this.read_file(cx))
            .detach();
        self.agents = Some(agents);
    }

    /// The page outlives a visit, so it reads the file again on the next one, and when the person
    /// comes back from the editor.
    pub fn follow(&self, window: &mut Window, cx: &mut Context<Self>) {
        let navigator = nav::navigator(cx);
        cx.subscribe(&navigator, |this, _, Moved(route), cx| {
            if *route == Route::Settings {
                this.reload(cx);
            }
        })
        .detach();
        let store = nav::store(cx);
        let mut connects = store.read(cx).data().connects;
        cx.observe(&store, move |this, store, cx| {
            let now = store.read(cx).data().connects;
            if std::mem::replace(&mut connects, now) != now
                && let Some(agents) = &this.agents
            {
                agents.update(cx, AgentsBox::load);
            }
        })
        .detach();
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active()
                && *nav::navigator(cx).read(cx).current() == Route::Settings
            {
                this.reload(cx);
            }
        })
        .detach();
    }

    fn lit(&self) -> Option<&'static str> {
        self.over.or(self.kept)
    }

    fn read_file(&mut self, cx: &mut Context<Self>) {
        self.settings = Settings::load(&self.settings.path).with_editor_env(&Env::from_process());
        cx.notify();
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.read_file(cx);
        self.notice = None;
        if let Some(agents) = &self.agents {
            agents.update(cx, AgentsBox::load);
        }
        // Back from the system settings, maybe.
        permission::look(cx);
        cx.notify();
    }

    fn open_file(&mut self, cx: &mut Context<Self>) {
        let path = &self.settings.path;
        let opened =
            ensure_file(path).is_ok() && launcher(cx).run(&Job::Text(path.clone())).is_ok();
        self.notice = Some(if opened {
            t!(
                "已在编辑器里打开。保存后回来点「重新读取」。",
                "Opened in the editor. Save, then come back and click “Reload”."
            )
            .to_owned()
        } else {
            tf!(
                "没能打开编辑器，文件在 {}",
                "Couldn't open an editor; the file is at {}",
                path.display()
            )
        });
        cx.notify();
    }

    /// What belongs to this window and is kept apart from the file.
    fn window_group(cx: &App) -> impl IntoElement + use<> {
        let all = [
            (Appearance::Dark, t!("深色", "Dark"), "look-dark"),
            (Appearance::Light, t!("浅色", "Light"), "look-light"),
            (Appearance::System, t!("跟随系统", "System"), "look-system"),
        ];
        let now = appearance::current(cx);
        v_flex()
            .child(heading(t!("这个窗口", "This window"), cx))
            .child(
                h_flex()
                    .px_3()
                    .py_2()
                    .gap_3()
                    .child(div().flex_1().child(t!("颜色", "Colours")))
                    .child(h_flex().gap_1().children(all.map(|(a, label, id)| {
                        // The menu's own action, so its tick moves too.
                        parts::choice(id, label, a == now, cx).on_click(move |_, window, cx| {
                            let action: Box<dyn Action> = match a {
                                Appearance::Dark => Box::new(DarkMode),
                                Appearance::Light => Box::new(LightMode),
                                Appearance::System => Box::new(SystemMode),
                            };
                            window.dispatch_action(action, cx);
                        })
                    }))),
            )
            .child(
                h_flex()
                    .px_3()
                    .py_2()
                    .gap_3()
                    .child(div().flex_1().child(t!("文字大小", "Text size")))
                    .child(Self::text_size(cx)),
            )
            .when(permission::is_denied(cx), |d| {
                d.child(
                    h_flex()
                        .id("settings-notify-denied")
                        .test_support()
                        .aria_label(permission::words())
                        .px_3()
                        .py_2()
                        .gap_3()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_color(Tone::Failed.hsla(cx))
                                .child(permission::words()),
                        )
                        .child(
                            parts::secondary(
                                "settings-notify-allow",
                                t!("打开系统设置", "Open System Settings"),
                                cx,
                            )
                            .on_click(|_, _, cx| cx.open_url(permission::SYSTEM_SETTINGS)),
                        ),
                )
            })
    }

    /// Smaller, the size now (pressed: back to normal), larger. They send the menu's own actions,
    /// so the menu keeps up.
    fn text_size(cx: &App) -> impl IntoElement + use<> {
        let now = text_size::current(cx);
        h_flex()
            .gap_1()
            .child(
                parts::secondary("text-smaller", "−", cx)
                    .disabled(text_size::smaller(now) == now)
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(SmallerText), cx)),
            )
            .child(
                parts::quiet("text-normal", format!("{now}%"))
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(NormalText), cx)),
            )
            .child(
                parts::secondary("text-larger", "+", cx)
                    .disabled(text_size::larger(now) == now)
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(LargerText), cx)),
            )
    }

    fn filter(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let set = self.settings.rows.iter().filter(|r| !r.default).count();
        h_flex()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(t!(
                        "下面这些写在 config.json 里，点一行看它在文件的哪里。",
                        "These are written in config.json. Click one to see where."
                    )),
            )
            .child(
                div()
                    .id("settings-which")
                    .flex_none()
                    .child(parts::segmented(
                        "settings-which-tabs",
                        [
                            t!("全部", "All").to_owned(),
                            tf!("改过的 {set}", "Changed {set}"),
                        ],
                        usize::from(self.set_only),
                        {
                            let page = cx.weak_entity();
                            move |i, _, cx| {
                                let _ = page.update(cx, |p, cx| {
                                    p.set_only = i == 1;
                                    cx.notify();
                                });
                            }
                        },
                    )),
            )
    }

    fn rows(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let shown = |r: &&Row| !self.set_only || !r.default;
        let mut out = Vec::new();
        let mut group = "";
        for r in self.settings.rows.iter().filter(shown) {
            if r.group != group {
                group = r.group;
                out.push(div().pt_4().child(heading(group, cx)).into_any_element());
            }
            out.push(self.row(r, cx).into_any_element());
        }
        if out.is_empty() {
            out.push(
                div()
                    .py_6()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(t!("都还是默认值", "Everything is at its default"))
                    .into_any_element(),
            );
        }
        out
    }

    fn row(&self, r: &Row, cx: &Context<Self>) -> impl IntoElement + use<> {
        let key = r.key;
        let muted = Tone::Muted.hsla(cx);
        let said = if r.default {
            tf!("{}（默认）", "{} (default)", r.value)
        } else {
            r.value.clone()
        };
        parts::row(
            SharedString::from(format!("setting-row-{key}")),
            self.lit() == Some(key),
            cx,
        )
        .test_support()
        .aria_label(r.label)
        .px_3()
        .py_2()
        .gap_3()
        .on_hover(cx.listener(move |p, over: &bool, _, cx| {
            if *over {
                p.over = Some(key);
            } else if p.over == Some(key) {
                p.over = None;
            }
            cx.notify();
        }))
        .on_click(cx.listener(move |p, _, _, cx| {
            p.kept = (p.kept != Some(key)).then_some(key);
            let line = p.settings.lines.iter().position(|l| l.key == Some(key));
            if let Some(i) = line {
                p.file_scroll.scroll_to_item(i);
            }
            cx.notify();
        }))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(r.label)
                .child(div().text_sm().text_color(muted).child(r.note)),
        )
        .when(!r.default, |d| {
            d.child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(Tone::Running.hsla(cx))
                    .child(t!("改过", "changed")),
            )
        })
        .child(
            div()
                .id(SharedString::from(format!("setting-{key}")))
                .test_support()
                .aria_label(SharedString::from(said))
                .max_w(px(260.))
                .text_sm()
                .text_right()
                .font_family(mono(cx))
                .when(r.default, |d| d.text_color(muted))
                .child(r.value.clone()),
        )
    }

    fn file(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let s = &self.settings;
        let muted = Tone::Muted.hsla(cx);
        let small = move |text: SharedString| div().text_sm().text_color(muted).child(text);
        let lines = s.lines.iter().map(|l| self.line(l, cx)).collect::<Vec<_>>();
        let hidden = s.lines.iter().any(|l| l.text.contains(HIDDEN));
        v_flex()
            .size_full()
            .gap_3()
            .child(
                v_flex()
                    .child(
                        div()
                            .font_family(mono(cx))
                            .text_sm()
                            .child(s.path.display().to_string()),
                    )
                    .child(small(
                        if s.exists {
                            t!("改文件就行，保存后马上生效。", "Edit the file; it applies once saved.")
                        } else {
                            t!(
                                "还没有这个文件，全部用默认值。打开时会建一个空的。",
                                "There is no such file yet, so everything is at its default. Opening makes an empty one."
                            )
                        }
                        .into(),
                    )),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        parts::primary("settings-open", t!("在编辑器里打开", "Open in editor"))
                            .on_click(cx.listener(|p, _, _, cx| p.open_file(cx))),
                    )
                    .child(
                        parts::secondary("settings-reload", t!("重新读取", "Reload"), cx)
                            .on_click(cx.listener(|p, _, _, cx| p.reload(cx))),
                    ),
            )
            .children(self.notice.clone().map(|n| small(n.into())))
            .children(s.problem.clone().map(|p| {
                div()
                    .id("settings-problem")
                    .test_support()
                    .aria_label(SharedString::from(p.clone()))
                    .text_color(Tone::Failed.hsla(cx))
                    .child(p)
            }))
            .when(s.exists && !s.lines.is_empty(), |d| {
                d.child(
                    v_flex()
                        .id("settings-file")
                        .test_support()
                        .overflow_y_scroll()
                        .track_scroll(&self.file_scroll)
                        .py_2()
                        .rounded_lg()
                        .border_1()
                        .border_color(Tone::Border.hsla(cx))
                        .bg(Tone::Background.hsla(cx))
                        .font_family(mono(cx))
                        .text_sm()
                        .children(lines),
                )
            })
            .when(hidden, |d| {
                d.child(small(
                    t!(
                        "「…」是这里不显示的内容，里面可能有密钥。",
                        "“…” is not shown here: it may hold a secret."
                    )
                    .into(),
                ))
            })
            .children(self.missing(cx))
    }

    fn line(&self, l: &Line, cx: &Context<Self>) -> AnyElement {
        let lit = l.key.is_some() && l.key == self.lit();
        // The indent is padding, so a long value wraps under its own key.
        let text = l.text.trim_start();
        #[allow(clippy::cast_precision_loss)] // a few spaces
        let indent = (l.text.len() - text.len()) as f32 * 8.;
        let clear = gpui_kit::transparent_black();
        let line = div()
            .pl(px(12. + indent))
            .pr_3()
            .border_l_2()
            .border_color(if lit { Tone::Running.hsla(cx) } else { clear })
            .child(text.to_owned());
        if !lit {
            return line.into_any_element();
        }
        line.id("settings-line-lit")
            .test_support()
            .aria_label(SharedString::from(text.to_owned()))
            .bg(Tone::Selected.hsla(cx))
            .into_any_element()
    }

    /// The lit row is not in the file: what to write to set it.
    fn missing(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let r = self
            .settings
            .rows
            .iter()
            .find(|r| Some(r.key) == self.lit())?;
        r.default.then(|| {
            v_flex()
                .id("settings-example")
                .test_support()
                .aria_label(r.example)
                .p_3()
                .gap_1()
                .rounded_lg()
                .border_1()
                .border_dashed()
                .border_color(Tone::Border.hsla(cx))
                .child(div().text_sm().text_color(Tone::Muted.hsla(cx)).child(t!(
                    "现在用默认值。想改就这样写：",
                    "At its default now. To change it, write:"
                )))
                .child(div().font_family(mono(cx)).text_sm().child(r.example))
        })
    }
}

pub(super) fn heading(text: &'static str, cx: &App) -> impl IntoElement + use<> {
    div()
        .pb_1()
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(Tone::Text.hsla(cx))
        .child(text)
}

impl Render for SettingsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let narrow = window.viewport_size().width < px(NARROW);
        let main = v_flex()
            .w_full()
            .max_w(px(680.))
            .mx_auto()
            .gap_4()
            .child(
                div()
                    .text_xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t!("设置", "Settings")),
            )
            .children(self.agents.clone())
            .child(Self::window_group(cx))
            .child(self.filter(cx))
            .child(
                v_flex()
                    .id("settings-rows")
                    .w_full()
                    .children(self.rows(cx)),
            );
        let file = self.file(cx);
        let has_lines = self.settings.exists && !self.settings.lines.is_empty();
        let page = div().size_full().text_color(Tone::Text.hsla(cx));
        // A narrow window keeps the file in sight too, below the rows: a row points at its line.
        page.id("settings")
            .flex()
            .when(narrow, gpui_kit::Styled::flex_col)
            .child(div().flex_1().min_w_0().min_h_0().child(scroll::page(
                "settings-scroll",
                div().id("settings-main").p_6().child(main),
            )))
            .child(
                div()
                    .id("settings-aside")
                    .flex_none()
                    .map(|d| {
                        if narrow {
                            // Nothing to show there: the rows keep the height.
                            d.w_full()
                                .when(has_lines, |d| d.h(relative(0.45)))
                                .border_t_1()
                        } else {
                            d.w(px(340.)).h_full().border_l_1()
                        }
                    })
                    .border_color(Tone::Border.hsla(cx))
                    .bg(Tone::Surface.hsla(cx))
                    .p_4()
                    .child(file),
            )
    }
}
