//! `Route::Problems`: the reports noted so far, to read over, change or delete, then pack into one
//! PDF and move off this Mac. The person looks before anything leaves: there is no send button
//! that skips this page.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;

use gpui_kit::component::{Disableable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyView, App, Context, Entity, ObjectFit, RenderImage, SharedString, Subscription,
    TestSupportExt as _, Window, div, img, px,
};

use super::shelf::{self, Shelf};
use super::{compose, send};
use crate::problems::store::Problem;
use crate::problems::{facts, pdf};
use crate::ui::launch::{Job, launcher};
use crate::ui::parts;
use crate::ui::scroll;
use crate::ui::tone::Tone;
use crate::{t, tf};

pub fn page(_: &mut Window, cx: &mut App) -> AnyView {
    let shelf = shelf::shelf(cx);
    cx.new(|cx| ProblemsPage::new(shelf, cx)).into()
}

/// How large a picture shows in the list.
const THUMB: (f32, f32) = (200., 128.);

/// A picture as it was written at that time: blacking out more writes the same file again.
type Version = (String, SystemTime);

#[allow(missing_debug_implementations)] // view state
pub struct ProblemsPage {
    shelf: Entity<Shelf>,
    /// The report whose 删掉 was pressed once.
    armed: Option<String>,
    packing: bool,
    /// macOS's `AirDrop` window is open: a second click must not open another.
    airdropping: bool,
    /// Small pictures, made here because gpui keeps showing the first one it read from a path.
    thumbs: HashMap<Version, Option<Arc<RenderImage>>>,
    notice: Option<String>,
    _follow: Subscription,
}

impl ProblemsPage {
    fn new(shelf: Entity<Shelf>, cx: &mut Context<Self>) -> Self {
        cx.on_release(|this, cx| {
            for old in std::mem::take(&mut this.thumbs).into_values().flatten() {
                cx.drop_image(old, None);
            }
        })
        .detach();
        let mut page = Self {
            _follow: cx.observe(&shelf, |this, _, cx| {
                this.load_thumbs(cx);
                cx.notify();
            }),
            shelf,
            armed: None,
            packing: false,
            airdropping: false,
            thumbs: HashMap::new(),
            notice: None,
        };
        page.load_thumbs(cx);
        page
    }

    fn version(&self, p: &Problem, cx: &App) -> Option<Version> {
        let file = self.shelf.read(cx).files.picture(&p.id);
        let at = std::fs::metadata(file).ok()?.modified().ok()?;
        Some((p.id.clone(), at))
    }

    fn load_thumbs(&mut self, cx: &mut Context<Self>) {
        let (list, files) = {
            let s = self.shelf.read(cx);
            (s.list.clone(), s.files.clone())
        };
        let now: Vec<Version> = list.iter().filter_map(|p| self.version(p, cx)).collect();
        self.thumbs.retain(|v, old| {
            let keep = now.contains(v);
            if let Some(old) = old.take_if(|_| !keep) {
                cx.drop_image(old, None);
            }
            keep
        });
        for v in now {
            if self.thumbs.contains_key(&v) {
                continue;
            }
            self.thumbs.insert(v.clone(), None);
            let (files, id) = (files.clone(), v.0.clone());
            let task = cx.background_spawn(async move {
                let picture = files.load_picture(&id).ok()?;
                // Twice the size, for a Retina screen.
                Some(compose::shrink(
                    &picture,
                    compose::fit_in(&picture, THUMB),
                    2.,
                ))
            });
            cx.spawn(async move |this, cx| {
                let small = task.await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(slot) = this.thumbs.get_mut(&v) {
                        *slot = small;
                        cx.notify();
                    }
                });
            })
            .detach();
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
        if std::mem::replace(&mut self.airdropping, true) {
            return;
        }
        self.notice = None;
        let launcher = launcher(cx);
        let task = cx.background_spawn(async move { launcher.run(&Job::AirDrop(file)) });
        cx.spawn(async move |this, cx| {
            let done = task.await;
            let _ = this.update(cx, |this, cx| {
                this.airdropping = false;
                // Nothing to say when it closes: macOS does not tell a cancel from a transfer.
                this.notice = done.err();
                cx.notify();
            });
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
        picture: Option<Arc<RenderImage>>,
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
                    div().w(px(THUMB.0)).h(px(THUMB.1)).flex_none().children(
                        picture.map(|p| img(p).size_full().object_fit(ObjectFit::Contain)),
                    ),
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
                                .child(if p.sent {
                                    tf!("{} · {} · 文字已发", "{} · {} · words sent", p.page, p.at)
                                } else {
                                    format!("{} · {}", p.page, p.at)
                                }),
                        )
                        .child(
                            h_flex()
                                .flex_wrap()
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
                                    .on_click(parts::once(
                                        cx.listener(move |this, _, _, cx| this.delete(&id, cx)),
                                    )),
                                ),
                        ),
                ),
        )
    }

    /// The finished PDF: look at it, then move it to a phone or anywhere else.
    fn packed(&self, file: &std::path::Path, cx: &mut Context<Self>) -> gpui_kit::Div {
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
                        .disabled(self.airdropping)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.airdrop(drop.clone(), cx);
                        })),
                ),
        )
    }
}

impl Render for ProblemsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (list, packed) = {
            let s = self.shelf.read(cx);
            (s.list.clone(), s.packed.clone())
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
        let unsent = list
            .iter()
            .filter(|p| !p.sent && !p.text.is_empty())
            .count();
        let rows: Vec<_> = list
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let small = self
                    .version(p, cx)
                    .and_then(|v| self.thumbs.get(&v)?.clone());
                self.row(i, p, small, cx)
            })
            .collect();
        scroll::page(
            "problems-scroll",
            v_flex()
                .id("problems")
                .p_4()
                .gap_3()
                .child(
                    h_flex()
                        // The buttons go under the title rather than out of the window.
                        .flex_wrap()
                        .gap_2()
                        .child(div().flex_auto().text_lg().child(tf!(
                            "问题报告（{}）",
                            "Problem reports ({})",
                            list.len()
                        )))
                        .when(unsent > 0, |r| {
                            r.child(
                                parts::secondary(
                                    "problems-send",
                                    tf!("只发文字（{}）…", "Send words only ({})…", unsent),
                                    cx,
                                )
                                .on_click(|_, window, cx| send::open(window, cx)),
                            )
                        })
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
                .children(packed.map(|f| self.packed(&f, cx)))
                .children(rows),
        )
        .into_any_element()
    }
}
