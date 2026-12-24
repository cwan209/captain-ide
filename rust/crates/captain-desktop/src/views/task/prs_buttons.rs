//! Merge and Ready for review in the PR strip: the buttons and what a press does. Which PR has
//! which is [`super::prs`]'s.

use std::collections::HashMap;

use captain_client::CallOptions;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::Button;
use gpui_kit::{ClickEvent, Context, SharedString};
use serde_json::Value;

use super::prs::{Act, Press, Prs, Row};
use super::prs_view::PrStrip;
use crate::app::strip;
use crate::t;
use crate::ui::parts;
use crate::views::failed;

/// By the PR's URL.
#[derive(Debug, Default)]
pub(super) struct Pressed {
    /// 合并 was pressed once and waits for the second press: a merge cannot be taken back. With
    /// what it would merge: a commit pushed in between is asked about again.
    asked: Option<(String, Press)>,
    sending: HashMap<String, Press>,
    /// GitHub did it, and nobody has read the PR since.
    done: HashMap<String, Press>,
}

impl Pressed {
    /// `prs` with what was just done to them.
    pub(super) fn apply(&self, prs: &mut Prs) {
        for p in &mut prs.items {
            if let (Some(press), Some(s)) = (self.done.get(&p.url), &mut p.status) {
                press.done_to(s);
            }
        }
    }

    /// The PRs were read again.
    pub(super) fn read_again(&mut self) {
        self.done.clear();
    }

    /// `r` while a press on it is under way.
    pub(super) fn under_way(&self, r: &Row) -> Option<Row> {
        let Act::Open(url) = &r.act else { return None };
        let press = self.sending.get(url)?;
        Some(r.under_way(press.under_way()))
    }
}

impl PrStrip {
    /// The button of row `n`, or the question it asks first.
    pub(super) fn press_buttons(&self, n: usize, r: &Row, cx: &mut Context<Self>) -> Vec<Button> {
        let (Some(press), Act::Open(url)) = (&r.press, &r.act) else {
            return Vec::new();
        };
        let id = |what: &str| SharedString::from(format!("pr-{what}-{n}"));
        let on = |ask_first: bool| {
            let (press, url) = (press.clone(), url.clone());
            cx.listener(move |this, ev: &ClickEvent, _, cx| {
                // The second half of a double click is no second press.
                if ev.click_count() > 1 {
                    return;
                }
                if ask_first {
                    this.pressed.asked = Some((url.clone(), press.clone()));
                    cx.notify();
                } else {
                    this.press(&press, &url, cx);
                }
            })
        };
        let merges = matches!(press, Press::Merge { .. });
        let asked = self.pressed.asked.as_ref();
        if merges && asked.is_some_and(|(at, what)| at == url && what == press) {
            let sure = parts::primary(id("sure"), t!("确认合并", "Confirm merge"));
            let no = parts::quiet(id("no"), t!("取消", "Cancel"));
            return vec![
                no.xsmall().on_click(cx.listener(|this, _, _, cx| {
                    this.pressed.asked = None;
                    cx.notify();
                })),
                sure.xsmall().on_click(on(false)),
            ];
        }
        let name = id(if merges { "merge" } else { "ready" });
        let button = parts::secondary(name, press.label(), cx).xsmall();
        vec![button.on_click(on(merges))]
    }

    fn press(&mut self, press: &Press, url: &str, cx: &mut Context<Self>) {
        self.pressed.asked = None;
        if self.pressed.sending.contains_key(url) {
            return;
        }
        self.pressed.sending.insert(url.to_owned(), press.clone());
        cx.notify();
        let call = press.call(&self.task, url);
        let opts = CallOptions {
            confirmed: call.confirmed,
            ..CallOptions::default()
        };
        let store = self.store.read(cx);
        let reply = store.call(call.method, &call.params, &opts, cx);
        let (press, url, this) = (press.clone(), url.to_owned(), cx.weak_entity());
        // Kept by the app: the person may go to another page meanwhile.
        let task = cx.spawn(async move |_, cx| {
            let reply = reply.await;
            cx.update(|cx| {
                let ok = match &reply {
                    // A merge queue took it, and merges it later.
                    Ok(v) if v.get("merged").and_then(Value::as_bool) == Some(false) => {
                        strip::say(
                            t!(
                                "GitHub 收下了，排到后会自动合并",
                                "GitHub took it and merges it when its turn comes"
                            ),
                            cx,
                        );
                        false
                    }
                    Ok(_) => {
                        strip::say(call.ok, cx);
                        true
                    }
                    Err(e) => {
                        strip::failed(failed(press.label(), e), cx);
                        false
                    }
                };
                let _ = this.update(cx, |this, cx| {
                    this.pressed.sending.remove(&url);
                    if ok {
                        this.pressed.done.insert(url, press);
                        this.pressed.apply(&mut this.prs);
                    }
                    // Refused or not, GitHub knows better now than what is on screen.
                    this.look(cx);
                    cx.notify();
                });
            });
        });
        strip::send(task, cx);
    }
}
