//! The title bar's button while the daemon is in safe mode. It starts no agents then, and nothing on
//! screen said so unless a run had been cut short; a card said "restart the daemon", which nothing in
//! the app could do (exploratory test 12/23).

use std::time::Duration;

use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::*;
use gpui_kit::{Context, SharedString, Window, div};

use crate::store::start;
use crate::t;
use crate::ui::parts;
use crate::ui::tone::Tone;

const ANSWERS_WITHIN: Duration = Duration::from_secs(10);

#[derive(Debug, Default)]
pub struct SafeMode {
    /// Asked to restart; the bar drops this button once the new daemon answers.
    restarting: bool,
    failed: Option<String>,
}

impl SafeMode {
    fn restart(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.restarting, true) {
            return;
        }
        self.failed = None;
        cx.notify();
        let done = cx.background_spawn(async {
            start::restart_daemon(&captain_client::Env::from_process())
        });
        cx.spawn(async move |this, cx| {
            let r = done.await;
            if r.is_ok() {
                // Until the new one answers: "restart" again would be read as "nothing happened".
                cx.background_executor().timer(ANSWERS_WITHIN).await;
            }
            let _ = this.update(cx, |s, cx| {
                s.restarting = false;
                s.failed = r.err();
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for SafeMode {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let why = self.failed.clone().unwrap_or_else(|| {
            t!(
                "Captain 后台连续崩溃，所以不再启动任务。重启后会接着跑；日志在 Captain 文件夹的 logs 里",
                "The Captain daemon crashed repeatedly, so it starts no tasks. They go on after a restart; its log is in logs, in Captain's folder"
            )
            .to_owned()
        });
        let label = if self.restarting {
            t!("正在重启后台…", "Restarting the daemon…")
        } else if self.failed.is_some() {
            t!("重启失败，再试一次", "Restart failed, try again")
        } else {
            t!(
                "后台崩溃，任务已停：重启",
                "Daemon crashed, tasks stopped: restart"
            )
        };
        div()
            .id("safe-mode-why")
            .flex_none()
            .text_color(Tone::NeedsYou.hsla(cx))
            .tooltip(move |window, cx| {
                Tooltip::new(SharedString::from(why.clone())).build(window, cx)
            })
            .child(
                parts::secondary("safe-mode", label, cx).on_click(cx.listener(|s, _, _, cx| {
                    cx.stop_propagation();
                    s.restart(cx);
                })),
            )
    }
}
