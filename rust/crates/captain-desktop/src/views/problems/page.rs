//! `Route::Problems`: the reports noted so far, to read over, change or delete, then pack into one
//! PDF and move off this Mac. The person looks before anything leaves: there is no send button
//! that skips this page.

use std::path::PathBuf;

use gpui_kit::component::{Disableable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyView, App, Context, Entity, ObjectFit, SharedString, Subscription, TestSupportExt as _,
    Window, div, img, px,
};

use super::compose;
use super::shelf::{self, Shelf};
use crate::problems::store::Problem;
use crate::problems::{airdrop, facts, pdf};
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::{t, tf};

pub fn page(_: &mut Window, cx: &mut App) -> AnyView {
    let shelf = shelf::shelf(cx);
    cx.new(|cx| ProblemsPage::new(shelf, cx)).into()
}

#[allow(missing_debug_implementations)] // view state
pub struct ProblemsPage {
    shelf: Entity<Shelf>,
    /// The report whose 删掉 was pressed once.
    armed: Option<String>,
    packing: bool,
    notice: Option<String>,
    _follow: Subscription,
}

impl ProblemsPage {
    fn new(shelf: Entity<Shelf>, cx: &mut Context<Self>) -> Self {
        Self {
            _follow: cx.observe(&shelf, |_, _, cx| cx.notify()),
            shelf,
            armed: None,
            packing: false,
            notice: None,
        }
    }

    fn pack(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.packing, true) {
            return;
        }
        self.notice = None;
        let (files, list) = {
            let s = self.shelf.read(cx);
            (s.files.clone(), s.list.clone())
        };
        let packed = list.clone();
        let task = cx.background_spawn(async move {
            let now = facts::now();
            pdf::pack(&files, &packed, now.split(' ').next().unwrap_or_default())
        });
        cx.spawn(async move |this, cx| {
            let done = task.await;
            let _ = this.update(cx, |this, cx| {
                this.packing = false;
                match done {
                    // A report changed meanwhile: the PDF shows what the person took out.
                    Ok(p) if this.shelf.read(cx).list != list => {
                        let _ = std::fs::remove_file(p);
                    }
                    Ok(p) => this.shelf.update(cx, |s, cx| {
                        s.packed = Some(p);
                        cx.notify();
                    }),
                    Err(e) => this.notice = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn airdrop(&mut self, file: PathBuf, cx: &mut Context<Self>) {
        self.notice = None;
        let task = cx.background_spawn(async move { airdrop::open(&file) });
        cx.spawn(async move |this, cx| {
            // Nothing to say when it closes: macOS does not tell a cancel from a transfer.
            if let Err(e) = task.await {
                let _ = this.update(cx, |this, cx| {
                    this.notice = Some(e);
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn delete(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.armed.as_deref() != Some(id) {
            self.armed = Some(id.to_owned());
            cx.notify();
            return;
        }
        self.armed = None;
        self.notice = self.shelf.update(cx, |s, cx| {
            let done = s.files.delete(id);
            s.changed(cx);
            done.err()
                .map(|e| tf!("没能删掉：{}", "Could not delete it: {}", e))
        });
        cx.notify();
    }

    fn row(
        &self,
        i: usize,
        p: &Problem,
        picture: PathBuf,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Div {
        let armed = self.armed.as_deref() == Some(p.id.as_str());
        let (problem, id) = (p.clone(), p.id.clone());
        let text = if p.text.is_empty() {
            t!("（没写说明）", "(nothing written)").to_owned()
        } else {
            p.text.clone()
        };
        parts::card(cx).child(
            h_flex()
                .gap_4()
                .items_start()
                .child(
                    img(picture)
                        .w(px(200.))
                        .h(px(128.))
                        .flex_none()
                        .object_fit(ObjectFit::Contain),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_2()
                        .child(
                            div()
                                .id(SharedString::from(format!("problem-{i}")))
                                .test_support()
                                .aria_label(SharedString::from(text.clone()))
                                .child(text),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(Tone::Muted.hsla(cx))
                                .child(format!("{} · {}", p.page, p.at)),
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                .child(
                                    parts::secondary(
                                        SharedString::from(format!("problem-open-{i}")),
                                        t!("看大图、改字、涂黑", "View, edit, black out"),
                                        cx,
                                    )
                                    .on_click(
                                        move |_, window, cx| {
                                            compose::reopen(problem.clone(), window, cx);
                                        },
                                    ),
                                )
                                .child(
                                    parts::secondary(
                                        SharedString::from(format!("problem-delete-{i}")),
                                        if armed {
                                            t!("确认删掉", "Confirm delete")
                                        } else {
                                            t!("删掉", "Delete")
                                        },
                                        cx,
                                    )
                                    .on_click(
                                        cx.listener(move |this, _, _, cx| this.delete(&id, cx)),
                                    ),
                                ),
                        ),
                ),
        )
    }

    /// The finished PDF: look at it, then move it to a phone or anywhere else.
    fn packed(file: &std::path::Path, cx: &mut Context<Self>) -> gpui_kit::Div {
        let name = file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let (look, drop, reveal) = (file.to_owned(), file.to_owned(), file.to_owned());
        parts::card(cx).child(
            h_flex()
                .gap_2()
                .child(
                    div()
                        .id("problems-packed")
                        .test_support()
                        .aria_label(SharedString::from(name.clone()))
                        .flex_1()
                        .min_w_0()
                        .child(tf!("已打包：{}", "Packed: {}", name)),
                )
                .child(
                    parts::secondary("problems-look", t!("打开看看", "Open"), cx)
                        .on_click(move |_, _, cx| cx.open_with_system(&look)),
                )
                .child(
                    parts::secondary(
                        "problems-reveal",
                        t!("在 Finder 里显示", "Show in Finder"),
                        cx,
                    )
                    .on_click(move |_, _, cx| cx.reveal_path(&reveal)),
                )
                .child(
                    parts::primary("problems-airdrop", t!("AirDrop 到手机", "AirDrop to phone"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.airdrop(drop.clone(), cx);
                        })),
                ),
        )
    }
}

impl Render for ProblemsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (list, packed, files) = {
            let s = self.shelf.read(cx);
            (s.list.clone(), s.packed.clone(), s.files.clone())
        };
        if list.is_empty() {
            return parts::empty(
                t!("还没有记下的问题", "No problems noted yet"),
                t!(
                    "看到不对的地方，点标题栏的“报告问题”",
                    "When something looks wrong, click “Report a problem” in the title bar"
                ),
                cx,
            )
            .into_any_element();
        }
        let rows: Vec<_> = list
            .iter()
            .enumerate()
            .map(|(i, p)| self.row(i, p, files.picture(&p.id), cx))
            .collect();
        v_flex()
            .id("problems")
            .size_full()
            .overflow_y_scroll()
            .p_4()
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().text_lg().child(tf!(
                        "问题报告（{}）",
                        "Problem reports ({})",
                        list.len()
                    )))
                    .when(packed.is_none(), |r| {
                        r.child(
                            parts::primary(
                                "problems-pack",
                                t!("打包成一个 PDF", "Pack into one PDF"),
                            )
                            .disabled(self.packing)
                            .on_click(cx.listener(|this, _, _, cx| this.pack(cx))),
                        )
                    }),
            )
            .child(div().text_sm().text_color(Tone::Muted.hsla(cx)).child(t!(
                "都只存在这台电脑上。先看一遍再打包，发不发由你。",
                "Kept on this computer only. Look them over, then pack; sending is up to you."
            )))
            .children(self.notice.clone().map(|n| {
                div()
                    .id("problems-notice")
                    .test_support()
                    .aria_label(SharedString::from(n.clone()))
                    .text_sm()
                    .text_color(Tone::Caution.hsla(cx))
                    .child(n)
            }))
            .children(packed.map(|f| Self::packed(&f, cx)))
            .children(rows)
            .into_any_element()
    }
}
