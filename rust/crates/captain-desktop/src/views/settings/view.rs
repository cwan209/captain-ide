//! The settings page: the config file's keys as read-only rows (a default drawn quieter) and a
//! button that opens the file in the editor. Re-read on each visit and on t!("重新读取", "Reload"): the daemon
//! reads the file at each use, so what is shown is what applies.

use captain_client::Env;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyView, App, Context, SharedString, TestSupportExt as _, Window, div, px};

use super::{Settings, config_path, ensure_file};
use crate::app::routes::Route;
use crate::ui::launch::{Job, launcher};
use crate::ui::mono;
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::{t, tf};

pub fn page(_route: &Route, _window: &mut Window, cx: &mut App) -> AnyView {
    let env = Env::from_process();
    let path = config_path(&env.captain_home());
    cx.new(|_| SettingsPage::new(Settings::load(&path).with_editor_env(&env)))
        .into()
}

#[derive(Debug)]
pub struct SettingsPage {
    pub settings: Settings,
    notice: Option<String>,
}

impl SettingsPage {
    #[must_use]
    pub const fn new(settings: Settings) -> Self {
        Self {
            settings,
            notice: None,
        }
    }
}

impl SettingsPage {
    fn buttons(cx: &mut Context<Self>) -> gpui_kit::Div {
        h_flex()
            .gap_2()
            .child(
                parts::secondary("settings-reload", t!("重新读取", "Reload"), cx)
                    .on_click(cx.listener(|p, _, _, cx| {
                        p.settings = Settings::load(&p.settings.path)
                            .with_editor_env(&Env::from_process());
                        p.notice = None;
                        cx.notify();
                    })),
            )
            .child(
                parts::primary("settings-open", t!("在编辑器里打开", "Open in editor"))
                    .on_click(cx.listener(|p, _, _, cx| {
                        let path = &p.settings.path;
                        let opened = ensure_file(path).is_ok()
                            && launcher(cx).run(&Job::Text(path.clone())).is_ok();
                        p.notice = Some(if opened {
                            t!("已在编辑器里打开；保存后回来点“重新读取”。改动不用重启就生效。", "Opened in the editor; save, then come back and click “Reload”. Changes apply without a restart.")
                                .to_owned()
                        } else {
                            tf!("没能打开编辑器，文件在 {}", "Couldn't open an editor; the file is at {}", p.settings.path.display())
                        });
                        cx.notify();
                    })),
            )
    }
}

impl Render for SettingsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = &self.settings;
        let path = s.path.display().to_string();
        let mut rows = v_flex().id("settings-rows").w_full();
        for r in &s.rows {
            let tone = if r.default { Tone::Muted } else { Tone::Text };
            let value = if r.default {
                tf!("{}（默认）", "{} (default)", r.value)
            } else {
                r.value.clone()
            };
            rows = rows.child(
                h_flex()
                    .gap_3()
                    .py_1()
                    .border_b_1()
                    .border_color(Tone::Border.hsla(cx))
                    .child(
                        div()
                            .w(px(220.))
                            .text_color(Tone::Text.hsla(cx))
                            .child(r.label),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("setting-{}", r.key)))
                            .test_support()
                            .aria_label(SharedString::from(value.clone()))
                            .flex_1()
                            .text_color(tone.hsla(cx))
                            .child(value),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(Tone::Muted.hsla(cx))
                            .child(r.key),
                    ),
            );
        }
        let mut notes = v_flex().gap_1();
        if let Some(p) = &s.problem {
            notes = notes.child(div().text_color(Tone::NeedsYou.hsla(cx)).child(p.clone()));
        }
        if s.exists && s.problem.is_none() {
            // Not explained above: still there, as the file has it, without what may be secret.
            let lines = s.lines.iter().map(|l| div().child(l.text.clone()));
            notes = notes.child(v_flex().text_sm().font_family(mono(cx)).children(lines));
        }
        if let Some(n) = &self.notice {
            notes = notes.child(
                div()
                    .text_sm()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(n.clone()),
            );
        }
        v_flex()
            .id("settings")
            .size_full()
            .overflow_y_scroll()
            .p_6()
            .gap_3()
            .max_w(px(900.))
            .child(
                h_flex()
                    .justify_between()
                    .child(
                        div()
                            .text_xl()
                            .text_color(Tone::Text.hsla(cx))
                            .child(t!("设置", "Settings")),
                    )
                    .child(Self::buttons(cx)),
            )
            .child(div().text_sm().text_color(Tone::Muted.hsla(cx)).child(tf!(
                "设置就是这个文件：{path}。这里只读，改文件即可。",
                "Settings are this file: {path}. Read-only here; edit the file."
            )))
            .child(rows)
            .child(notes)
    }
}
