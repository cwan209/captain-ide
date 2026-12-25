//! The library's 经验 shelf (route `Lessons`): what finished tasks taught, those waiting for the
//! person first, and the open one on the right with what it was made from.

use std::collections::HashMap;

use captain_client::CallOptions;
use captain_protocol::ErrorCode;
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AnyView, App, Entity, ScrollHandle, SharedString, Subscription,
    TestSupportExt as _, Window, div, px,
};
use serde_json::json;

use super::model::{Lesson, parse_list};
use super::{given, waiting};
use crate::app::nav;
use crate::app::routes::Route;
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::views::captain::mode;
use crate::views::library::view::{self as library, Line};
use crate::views::library::{self as shelves, Shelf};
use crate::views::settings::{Settings, config_path};
use crate::views::{Call, failed};
use crate::{t, tf};

pub fn page(window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| LessonsView::new(window, cx)).into()
}

/// A lesson being reworded.
struct Editing {
    title: Entity<InputState>,
    body: Entity<TextareaState>,
}

#[allow(missing_debug_implementations)] // holds entities
pub struct LessonsView {
    search: Entity<InputState>,
    scroll: ScrollHandle,
    items: Vec<Lesson>,
    listed: bool,
    /// The one on the right, by id.
    open: Option<String>,
    /// By lesson: what was typed stays while the person looks at another one.
    editing: HashMap<String, Editing>,
    /// 丢掉 was pressed on a kept one, which cannot be brought back: it asks once more.
    dropping: bool,
    busy: bool,
    error: Option<SharedString>,
    seen: u64,
    _subs: Vec<Subscription>,
}

impl LessonsView {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t!("搜经验、仓库和任务", "Search lessons"))
        });
        let store = nav::store(cx);
        let subs = vec![
            cx.observe(&store, |this, store, cx| {
                // Lessons have no topic of their own; the daemon notes on the task that it read it.
                let n = store.read(cx).data().news("task.logged");
                if n != this.seen {
                    this.seen = n;
                    Self::load(cx);
                }
            }),
            cx.observe(&search, |_, _, cx| cx.notify()),
            // Decided in a terminal meanwhile: read again on the way in.
            cx.subscribe(&nav::navigator(cx), |this, nav, _: &nav::Moved, cx| {
                if *nav.read(cx).current() == Route::Lessons {
                    if let Some(id) = given::wanted(cx) {
                        this.select(Some(id), cx);
                    }
                    Self::load(cx);
                }
            }),
        ];
        Self::load(cx);
        Self {
            search,
            scroll: ScrollHandle::new(),
            items: Vec::new(),
            listed: false,
            open: given::wanted(cx),
            editing: HashMap::new(),
            dropping: false,
            busy: false,
            error: None,
            seen: store.read(cx).data().news("task.logged"),
            _subs: subs,
        }
    }

    fn load(cx: &mut Context<Self>) {
        let store = nav::store(cx);
        let opts = CallOptions::default();
        let task = store.read(cx).call("lesson.list", &json!({}), &opts, cx);
        let removed = json!({ "state": "removed" });
        let removed = store.read(cx).call("lesson.list", &removed, &opts, cx);
        cx.spawn(async move |this, cx| {
            // An older daemon removes none and refuses the word.
            let removed = removed.await.and_then(parse_list).unwrap_or_default();
            let reply = task.await.and_then(parse_list).map(|mut items| {
                items.extend(removed);
                items
            });
            let _ = this.update(cx, |this, cx| match reply {
                // Read after every line a task logs: mostly nothing is new.
                Ok(items) if this.listed && items == this.items && this.error.is_none() => {}
                Ok(items) => {
                    waiting::seen(&items, cx);
                    this.items = items;
                    this.listed = true;
                    this.error = None;
                    if this.shown().is_none() {
                        this.select(this.items.first().map(|l| l.id.clone()), cx);
                    }
                    cx.notify();
                }
                Err(e) => {
                    this.error = Some(crate::views::problem::reason(&e).into());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn shown(&self) -> Option<&Lesson> {
        let open = self.open.as_deref()?;
        self.items.iter().find(|l| l.id == open)
    }

    fn edited(&self) -> Option<&Editing> {
        self.editing.get(self.open.as_deref()?)
    }

    fn stop_editing(&mut self) {
        if let Some(id) = &self.open {
            self.editing.remove(id);
        }
    }

    fn select(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        if self.open != id {
            self.open = id;
            self.dropping = false;
            self.error = None;
        }
        cx.notify();
    }

    fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(l) = self.shown().cloned() else {
            return;
        };
        let title = cx.new(|cx| InputState::new(window, cx).default_value(l.title));
        let body = cx.new(|cx| TextareaState::new(window, cx).default_value(l.body));
        body.update(cx, |s, cx| s.focus(window, cx));
        self.editing.insert(l.id, Editing { title, body });
        self.dropping = false;
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let (Some(l), Some(e)) = (self.shown(), self.edited()) else {
            return;
        };
        let call = l.reword(&e.title.read(cx).value(), &e.body.read(cx).value());
        if let Some(call) = call {
            self.decide(&call, t!("保存", "Saving"), cx);
        } else {
            self.error = Some(t!("标题和内容都要写", "Write both a title and the text").into());
            cx.notify();
        }
    }

    /// Hands the open script to Quoll and takes it off the shelf: from here on it is a task.
    fn hand_over(&mut self, cx: &mut Context<Self>) {
        let Some(l) = self.shown().filter(|_| !self.busy) else {
            return;
        };
        if !nav::store(cx).read(cx).data().connected {
            self.error = Some(t!("没连上 Quoll，稍后再点", "Not connected; try again soon").into());
            cx.notify();
            return;
        }
        let (words, done) = (l.as_task(), l.drop_it());
        self.decide(&done, t!("交给 Quoll", "Handing over"), cx);
        if let Some(words) = words {
            mode::say(words, cx);
        }
    }

    fn press_drop(&mut self, cx: &mut Context<Self>) {
        let Some(l) = self.shown() else {
            return;
        };
        if l.waits() || self.dropping {
            let call = l.drop_it();
            self.decide(&call, t!("丢掉", "Dropping"), cx);
        } else {
            self.dropping = true;
            cx.notify();
        }
    }

    /// Makes the call for the open lesson, then opens the next one that waits.
    fn decide(&mut self, call: &Call, label: &'static str, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let waited = self.shown().is_some_and(Lesson::waits);
        let id = self.open.clone();
        let store = nav::store(cx);
        let task = store
            .read(cx)
            .call(call.method, &call.params, &CallOptions::default(), cx);
        cx.spawn(async move |this, cx| {
            let reply = task.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match reply {
                    Ok(_) => {
                        if let Some(id) = &id {
                            this.editing.remove(id);
                        }
                        this.dropping = false;
                        // The person may have opened another one meanwhile.
                        if waited && this.open == id {
                            let next = this
                                .items
                                .iter()
                                .find(|l| l.waits() && Some(&l.id) != id.as_ref());
                            if let Some(next) = next.map(|l| l.id.clone()) {
                                this.select(Some(next), cx);
                            }
                        }
                        Self::load(cx);
                    }
                    Err(e) => {
                        if e.code() == ErrorCode::NotFound {
                            // Dropped in a terminal meanwhile: pressing again would not help.
                            this.items.retain(|l| Some(&l.id) != id.as_ref());
                            waiting::seen(&this.items, cx);
                        }
                        this.error = Some(failed(label, &e).into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn list(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let words = self.search.read(cx).value();
        let rows: Vec<_> = self
            .items
            .iter()
            .filter(|l| l.matches(&words))
            .enumerate()
            .map(|(i, l)| {
                let line = Line {
                    kind: l.kind_label().into(),
                    when: shelves::when(&l.updated_at),
                    title: l.title.clone().into(),
                    sub: Some(l.sub()),
                    old: l.removed().then(|| t!("已删掉", "removed")),
                    open: self.open.as_ref() == Some(&l.id),
                };
                let id = l.id.clone();
                library::row(("lesson-row", i), &line, cx)
                    .test_support()
                    .aria_label(line.title.clone())
                    .on_click(cx.listener(move |this, _, _, cx| this.select(Some(id.clone()), cx)))
                    .into_any_element()
            })
            .collect();
        if !rows.is_empty() || !self.listed {
            return rows;
        }
        let none = if self.items.is_empty() {
            t!("还没有经验", "No lessons yet")
        } else {
            t!("没找到", "Not found")
        };
        vec![library::note(none, cx)]
    }

    fn article(&self, cx: &Context<Self>) -> AnyElement {
        let error = self.error.clone().map(|e| {
            div()
                .id("lesson-error")
                .test_support()
                .aria_label(e.clone())
                .text_color(Tone::Failed.hsla(cx))
                .child(e)
                .into_any_element()
        });
        let Some(l) = self.shown() else {
            let how = how(is_on());
            let how = self.listed.then(|| library::note(how, cx));
            return error.or(how).unwrap_or_else(|| library::note("", cx));
        };
        let meta = [
            l.kind_label().to_owned(),
            l.repo_name().to_owned(),
            shelves::when(&l.updated_at),
        ]
        .join(" · ");
        let store = nav::store(cx);
        let known = store.read(cx).data().node(&l.task_id).is_some();
        let role = t!("来自这个任务", "From this task");
        let from = if known {
            library::task_link(
                "lesson-task".into(),
                &l.task_id,
                l.task_title.clone(),
                role,
                cx,
            )
        } else {
            library::link(
                "lesson-task".into(),
                l.task_title.clone(),
                role,
                None,
                None,
                cx,
            )
        };
        let content = if let Some(e) = self.edited() {
            vec![Self::editor(e), self.save_buttons(cx)]
        } else {
            let quote = (!l.evidence.is_empty()).then(|| evidence(l, cx));
            let body = div().id("lesson-body").test_support();
            let body = body.aria_label(l.body.clone()).child(l.body.clone());
            let why = l.removed_why.as_ref().filter(|_| l.removed()).map(|why| {
                let why = tf!(
                    "每周整理时删掉的：{why}",
                    "Removed by the weekly tidy-up: {why}"
                );
                div()
                    .id("lesson-why")
                    .test_support()
                    .aria_label(why.clone())
                    .child(why)
                    .into_any_element()
            });
            [
                Some(library::head(&l.title, meta, None, cx)),
                why,
                Some(body.into_any_element()),
                quote,
                Some(self.buttons(l, cx)),
            ]
            .into_iter()
            .flatten()
            .collect()
        };
        let related = library::related(vec![from], cx);
        library::article(&l.id, content.into_iter().chain(error).chain(related))
    }

    fn editor(e: &Editing) -> AnyElement {
        v_flex()
            .gap_3()
            .child(Input::new(&e.title).id("lesson-title"))
            .child(
                div()
                    .id("lesson-text")
                    .test_support()
                    .aria_label(t!("经验的内容", "The lesson's text"))
                    .child(Textarea::new(&e.body).h(px(140.))),
            )
            .into_any_element()
    }

    fn save_buttons(&self, cx: &Context<Self>) -> AnyElement {
        let save = if self.shown().is_some_and(Lesson::waits) {
            t!("就这样留下", "Keep this")
        } else if self.shown().is_some_and(Lesson::removed) {
            t!("就这样恢复", "Bring this back")
        } else {
            t!("保存", "Save")
        };
        h_flex()
            .gap_2()
            .child(
                parts::primary("lesson-save", save)
                    .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
            )
            .child(
                parts::secondary("lesson-cancel", t!("取消", "Cancel"), cx).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.stop_editing();
                        this.error = None;
                        cx.notify();
                    },
                )),
            )
            .into_any_element()
    }

    fn buttons(&self, l: &Lesson, cx: &Context<Self>) -> AnyElement {
        let drop_label = if self.dropping {
            t!("真的丢掉，不能恢复", "Drop it for good")
        } else {
            t!("丢掉", "Drop")
        };
        let (edit_label, says) = if l.removed() {
            (
                t!("改一下再恢复", "Reword and bring back"),
                t!(
                    "以后的任务不再拿到它。恢复后，整理时不会再删它。",
                    "Later tasks no longer get it. Once you bring it back, the tidy-up leaves it alone."
                ),
            )
        } else if l.is_script() {
            (
                t!("修改", "Edit"),
                t!(
                    "点了以后 Quoll 直接开工，做好了给你看 PR。",
                    "Quoll starts at once and shows you the pull request when it is done."
                ),
            )
        } else if l.waits() {
            (
                t!("改一下再留下", "Reword and keep"),
                t!(
                    "留下后，这个仓库以后的任务会看到它。",
                    "Once kept, later tasks in this repository get it."
                ),
            )
        } else {
            (
                t!("修改", "Edit"),
                t!(
                    "这个仓库以后的任务会看到它。",
                    "Later tasks in this repository get it."
                ),
            )
        };
        let keep = l.keep();
        let (keep_label, keeping) = if l.removed() {
            (t!("恢复", "Bring back"), t!("恢复", "Bringing back"))
        } else {
            (t!("留下", "Keep"), t!("留下", "Keeping"))
        };
        v_flex()
            .gap_3()
            .child(div().text_sm().text_color(Tone::Muted.hsla(cx)).child(says))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .when(l.waits() || l.removed(), |d| {
                        d.child(
                            parts::primary("lesson-keep", keep_label).on_click(parts::once(
                                cx.listener(move |this, _, _, cx| {
                                    this.decide(&keep, keeping, cx);
                                }),
                            )),
                        )
                    })
                    .when(l.is_script() && !l.removed(), |d| {
                        d.child(
                            parts::primary("lesson-script", t!("让 Quoll 做", "Let Quoll do it"))
                                .on_click(parts::once(
                                    cx.listener(|this, _, _, cx| this.hand_over(cx)),
                                )),
                        )
                    })
                    .child(
                        parts::secondary("lesson-edit", edit_label, cx)
                            .on_click(cx.listener(|this, _, window, cx| this.edit(window, cx))),
                    )
                    .child(
                        parts::lesser("lesson-drop", drop_label, cx).on_click(parts::once(
                            cx.listener(|this, _, _, cx| this.press_drop(cx)),
                        )),
                    ),
            )
            .into_any_element()
    }
}

fn is_on() -> bool {
    let home = captain_client::Env::from_process().captain_home();
    Settings::load(&config_path(&home)).lessons_on()
}

/// What an empty shelf says.
fn how(on: bool) -> &'static str {
    if on {
        t!(
            "任务做完几分钟后，值得记的会出现在这里，每个任务最多三条，直接给同一个仓库以后的任务看。不要的在这里丢掉。每周自动整理一次，删掉重复的和过时的；删了的也列在这里，可以恢复。",
            "A few minutes after a task is finished, what is worth noting shows here, at most three a task. Later tasks in the same repository get it. Drop here what you do not want. Once a week repeats and outdated ones are removed; those stay listed here, and you can bring them back."
        )
    } else {
        t!(
            "现在关着：做完的任务不记经验，以后的任务也拿不到。设置页写着怎么打开。",
            "Lessons are off: finished tasks leave none, and later tasks get none. Settings says how to turn them on."
        )
    }
}

/// What it was made from: how the person judges it.
fn evidence(l: &Lesson, cx: &App) -> AnyElement {
    v_flex()
        .gap_1()
        .pl_3()
        .border_l_2()
        .border_color(Tone::Border.hsla(cx))
        .text_sm()
        .text_color(Tone::Muted.hsla(cx))
        .child(if l.is_script() {
            t!("记录里数出来的", "Counted in the records")
        } else {
            t!("依据（任务记录里的原话）", "Taken from the task's record")
        })
        .child(l.evidence.clone())
        .into_any_element()
}

impl Render for LessonsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (list, article) = (self.list(cx), self.article(cx));
        let (search, scroll) = (&self.search, &self.scroll);
        library::shelf(Shelf::Lessons, search, scroll, list, article, window, cx).id("lessons")
    }
}
