//! The box that sends the reports' words. It shows them exactly as they will go out, and only its
//! 发送 button sends. The first time it asks for the address and token instead.

use std::path::PathBuf;

use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{Disableable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, Global, SharedString, TestSupportExt as _, Window, div, px};

use super::shelf;
use crate::problems::facts;
use crate::problems::send::{A_POST, Endpoint, Words, post, unsent};
use crate::problems::store::Problem;
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::{t, tf};

/// Posts the words; tests, which must not reach the network, put their own here.
#[derive(Clone, Copy, Debug)]
pub struct Poster(pub fn(&Endpoint, &[Words]) -> Result<(), String>);

impl Global for Poster {}

pub fn open(window: &mut Window, cx: &mut App) {
    let shelf = shelf::shelf(cx);
    let (home, words) = {
        let s = shelf.read(cx);
        (s.home.clone(), unsent(&s.list, &facts::app_version()))
    };
    let me = cx.new(|cx| Send::new(home, words, window, cx));
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(t!("只发文字", "Send words only"))
            .w(px(620.))
            .overlay_closable(false)
            // ⏎ must not send: what goes out needs a press on the button that says so.
            .on_ok(|_, _, _| false)
            .child(me.clone())
    });
}

#[allow(missing_debug_implementations)] // view state
pub struct Send {
    home: PathBuf,
    /// Fixed when the box opens, so what goes out is what it shows.
    words: Vec<(Problem, Words)>,
    to: Option<Endpoint>,
    url: Entity<InputState>,
    token: Entity<InputState>,
    sending: bool,
    notice: Option<String>,
}

impl Send {
    fn new(
        home: PathBuf,
        words: Vec<(Problem, Words)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let to = Endpoint::load(&home);
        let url = to.as_ref().map(|e| e.url.clone()).unwrap_or_default();
        Self {
            home,
            words,
            to,
            url: cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(url)
                    .placeholder("https://script.google.com/macros/s/…/exec")
            }),
            token: cx.new(|cx| {
                InputState::new(window, cx)
                    .masked(true)
                    .placeholder(t!("口令", "Token"))
            }),
            sending: false,
            notice: None,
        }
    }

    fn keep_address(&mut self, cx: &mut Context<Self>) {
        let made = Endpoint::new(&self.url.read(cx).value(), &self.token.read(cx).value())
            .and_then(|e| {
                e.save(&self.home)
                    .map_err(|e| tf!("没能存下：{}", "Could not keep it: {}", e))?;
                Ok(e)
            });
        match made {
            Ok(e) => (self.to, self.notice) = (Some(e), None),
            Err(e) => self.notice = Some(e),
        }
        cx.notify();
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(to) = self.to.clone() else { return };
        if std::mem::replace(&mut self.sending, true) {
            return;
        }
        self.notice = None;
        let post = cx.try_global::<Poster>().map_or(post as _, |p| p.0);
        let files = shelf::shelf(cx).read(cx).files.clone();
        let words = self.words.clone();
        let task = cx.background_spawn(async move {
            for part in words.chunks(A_POST) {
                let out: Vec<Words> = part.iter().map(|(_, w)| w.clone()).collect();
                post(&to, &out)?;
                for (p, _) in part {
                    files.mark_sent(p).map_err(|e| {
                        tf!(
                            "发出去了，但没能记下：{}",
                            "Sent, but could not note it: {}",
                            e
                        )
                    })?;
                }
            }
            Ok::<(), String>(())
        });
        cx.spawn_in(window, async move |this, cx| {
            let done = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.sending = false;
                shelf::shelf(cx).update(cx, shelf::Shelf::sent);
                match done {
                    Ok(()) => {
                        window.close_dialog(cx);
                        let said = tf!("文字已发出（{}）", "Words sent ({})", this.words.len());
                        window.push_notification(SharedString::from(said), cx);
                    }
                    Err(e) => {
                        // An earlier part may have gone out: only the rest is sent again.
                        let list = shelf::shelf(cx).read(cx).list.clone();
                        this.words
                            .retain(|(p, _)| !list.iter().any(|l| l.id == p.id && l.sent));
                        this.notice = Some(e);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn address(&self, cx: &mut Context<Self>) -> gpui_kit::Div {
        v_flex()
            .gap_2()
            .child(small(
                t!(
                    "先填你自己的接收地址和口令，只填一次，存在这台电脑上",
                    "First your own endpoint's address and token; asked once, kept on this computer"
                ),
                cx,
            ))
            .child(Input::new(&self.url).id("send-url"))
            .child(Input::new(&self.token).id("send-token"))
            .child(
                h_flex().justify_end().gap_2().child(cancel(cx)).child(
                    parts::primary("send-address", t!("存下，看要发什么", "Keep, then preview"))
                        .on_click(cx.listener(|this, _, _, cx| this.keep_address(cx))),
                ),
            )
    }

    fn preview(&self, to: &Endpoint, cx: &mut Context<Self>) -> gpui_kit::Div {
        let rows = self.words.iter().enumerate().map(|(i, (_, w))| {
            let about = format!("{} · {}", w.page, w.version);
            v_flex()
                .id(SharedString::from(format!("send-{i}")))
                .test_support()
                .aria_label(SharedString::from(format!("{} · {about}", w.text)))
                .child(w.text.clone())
                .child(small(about, cx))
        });
        v_flex()
            .gap_2()
            .child(small(
                t!(
                    "下面就是会发出去的全部内容，另加口令。截图、任务名都不发",
                    "This is all that goes out, plus the token. No pictures, no task names"
                ),
                cx,
            ))
            .child(
                v_flex()
                    .id("send-words")
                    .max_h(px(320.))
                    .overflow_y_scroll()
                    .gap_3()
                    .children(rows),
            )
            .child(small(tf!("发到 {}", "To {}", to.url), cx))
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        parts::secondary("send-change", t!("改地址", "Change address"), cx)
                            .disabled(self.sending)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.to = None;
                                cx.notify();
                            })),
                    )
                    .child(cancel(cx))
                    .child(
                        parts::primary(
                            "send-now",
                            if self.sending {
                                t!("在发…", "Sending…").to_owned()
                            } else {
                                tf!("发送这 {} 条", "Send these ({})", self.words.len())
                            },
                        )
                        .disabled(self.sending)
                        .on_click(cx.listener(|this, _, window, cx| this.send(window, cx))),
                    ),
            )
    }
}

fn small(text: impl Into<SharedString>, cx: &App) -> gpui_kit::Div {
    div()
        .text_xs()
        .text_color(Tone::Muted.hsla(cx))
        .child(text.into())
}

fn cancel(cx: &App) -> impl IntoElement + use<> {
    parts::secondary("send-cancel", t!("取消", "Cancel"), cx)
        .on_click(|_, window, cx| window.close_dialog(cx))
}

impl Render for Send {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let notice = self.notice.clone().map(|n| {
            div()
                .id("send-notice")
                .test_support()
                .aria_label(SharedString::from(n.clone()))
                .text_sm()
                .text_color(Tone::Caution.hsla(cx))
                .child(n)
        });
        v_flex()
            .id("send-box")
            .gap_2()
            .children(notice)
            .child(match self.to.clone() {
                Some(to) => self.preview(&to, cx),
                None => self.address(cx),
            })
    }
}
