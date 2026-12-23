//! The new-task page: one box, one checkbox, one button. What it sends is in `mod.rs`.

use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyView, App, Context, Entity, ExternalPaths, Focusable as _, Global, Subscription,
    TestSupportExt as _, Window, div, px,
};

use super::{empty_text, message};
use crate::app::nav;
use crate::app::routes::Route;
use crate::t;
use crate::ui::draft::{self, Draft, Saved, Writing};
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::ui::typing::sends;
use crate::views::captain::mode;
use crate::views::captain::tray::{self, Tray};

pub fn page(_route: &Route, window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| NewTaskPage::new(window, cx)).into()
}

/// The images waiting with the words. The page can be built anew while one is half written, as
/// `kept` says, so they are not the page's own.
struct Images(Entity<Tray>);

impl Global for Images {}

fn images(cx: &mut App) -> Entity<Tray> {
    if let Some(kept) = cx.try_global::<Images>() {
        return kept.0.clone();
    }
    let live = nav::store(cx).read(cx).is_live();
    let tray = cx.new(|_| Tray::new(live));
    cx.set_global(Images(tray.clone()));
    tray
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refused {
    /// Nothing written.
    Empty,
    /// No daemon. The words stay here: Captain's box may hold another message (12/23).
    Offline,
}

impl Refused {
    fn text(self) -> (&'static str, &'static str) {
        match self {
            Self::Empty => ("new-task-empty", empty_text()),
            Self::Offline => (
                "new-task-offline",
                t!(
                    "没连上 Captain 后台，还没交出去；连上后再交",
                    "Not connected to the Captain daemon, so nothing was handed over; try again once connected"
                ),
            ),
        }
    }
}

#[allow(missing_debug_implementations)] // holds GPUI entities
pub struct NewTaskPage {
    description: Entity<TextareaState>,
    draft: Draft,
    images: Entity<Tray>,
    /// 先做计划: nothing runs until the person approves.
    plan: bool,
    /// Why the last submit handed nothing over.
    refused: Option<Refused>,
    _subs: [Subscription; 5],
}

impl NewTaskPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let description = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(6, 16)
                .placeholder(t!(
                    "要做什么？标题、仓库这些 Captain 来定",
                    "What should be done? Captain works out the title, repo and the rest"
                ))
        });
        // ⌘N means "let me type": no click into the only box first. The page is kept between
        // visits, so coming back to it focuses again (Mac mini 12/22: the typed words were lost).
        window.focus(&description.read(cx).focus_handle(cx), cx);
        let back = cx.observe_in(&nav::navigator(cx), window, |this, nav, window, cx| {
            if *nav.read(cx).current() == Route::NewTask {
                window.focus(&this.description.read(cx).focus_handle(cx), cx);
            }
        });
        let sub = cx.subscribe_in(
            &description,
            window,
            |this, input, ev: &InputEvent, window, cx| match ev {
                InputEvent::PressEnter {
                    secondary: true, ..
                } if sends(ev, input, window, cx) => this.submit(window, cx),
                InputEvent::Change if this.refused.is_some() => {
                    this.refused = None;
                    cx.notify();
                }
                _ => {}
            },
        );
        let images = images(cx);
        let left = draft::load(Writing::NewTask, cx);
        let written = images.update(cx, |t, cx| t.reopen(&left.text, cx));
        if !written.is_empty() {
            description.update(cx, |s, cx| {
                let end = written.len();
                s.set_value(written, window, cx);
                s.set_selections(vec![(end..end, false)], cx);
            });
        }
        let kept = cx.observe(&description, |this, _, cx| this.keep_draft(cx));
        let pictures = cx.observe(&images, |this, _, cx| this.keep_draft(cx));
        let back_online = cx.observe(&nav::store(cx), |this, store, cx| {
            if this.refused == Some(Refused::Offline) && store.read(cx).data().connected {
                this.refused = None;
                cx.notify();
            }
        });
        Self {
            description,
            draft: Draft::new(Writing::NewTask),
            images,
            plan: !left.no_plan,
            refused: None,
            _subs: [sub, back, kept, pictures, back_online],
        }
    }

    /// What is written, down in the file with its images, as Captain's box does.
    fn keep_draft(&mut self, cx: &mut Context<Self>) {
        let words = self.description.read(cx).value();
        let whole = self.images.read(cx).message(&words);
        let now = Saved {
            text: whole,
            no_plan: !self.plan,
        };
        self.draft.keep(now, cx);
    }

    /// Hands the words to Captain and shows its chat, where the answer comes.
    pub fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let words = self.description.read(cx).value().trim().to_owned();
        self.refused = if words.is_empty() {
            Some(Refused::Empty)
        } else if nav::store(cx).read(cx).data().connected {
            None
        } else {
            Some(Refused::Offline)
        };
        if self.refused.is_some() {
            cx.notify();
            return;
        }
        // `None` while an image is still being copied; the tray says so.
        let whole = self.images.update(cx, |t, cx| t.take(&words, cx));
        let Some(text) = whole.and_then(|w| message(&w, self.plan)) else {
            return;
        };
        self.description
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.plan = true;
        mode::say(text, cx);
        cx.notify();
    }
}

impl Render for NewTaskPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (paste, drop) = (self.images.clone(), self.images.clone());
        v_flex()
            .id("new-task")
            .on_drag_move(tray::wake_mouse)
            .on_drop(move |paths: &ExternalPaths, _, cx| {
                drop.update(cx, |t, cx| t.add_files(paths.paths(), cx));
            })
            .size_full()
            .overflow_y_scroll()
            .p_6()
            .gap_4()
            .max_w(px(820.))
            .child(
                div()
                    .text_xl()
                    .text_color(Tone::Text.hsla(cx))
                    .child(t!("新任务", "New task")),
            )
            .child(
                div()
                    .id("new-task-description")
                    .test_support()
                    .aria_label(t!("要做什么", "What to do"))
                    .child(self.images.clone())
                    .child(
                        Textarea::new(&self.description).on_paste(move |item, _, cx| {
                            paste.update(cx, |t, cx| t.paste(item, cx))
                        }),
                    ),
            )
            .children(self.refused.map(|why| {
                let (id, text) = why.text();
                div()
                    .id(id)
                    .test_support()
                    .aria_label(text)
                    .text_sm()
                    .text_color(Tone::NeedsYou.hsla(cx))
                    .child(text)
            }))
            .child(
                h_flex()
                    .justify_between()
                    .child(
                        Checkbox::new("new-task-plan")
                            .label(t!(
                                "先做计划，我同意后再开始",
                                "Plan first, start after I approve"
                            ))
                            .checked(self.plan)
                            .on_click(cx.listener(|this, on: &bool, _, cx| {
                                this.plan = *on;
                                this.keep_draft(cx);
                                cx.notify();
                            })),
                    )
                    .child(parts::with_keys(
                        "new-task-submit-tip",
                        parts::primary("new-task-submit", t!("交给 Captain", "Give to Captain"))
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                        t!("交给 Captain", "Give to Captain"),
                        parts::key("cmd-enter"),
                    )),
            )
    }
}
