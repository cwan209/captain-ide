//! The images waiting in Captain's input box: pasted with ⌘V, dropped on the panel or picked with
//! the button, each a thumbnail that can be taken out again before sending.

use std::path::PathBuf;

use captain_client::Env;
use gpui_kit::component::{Sizable as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, ClipboardEntry, ClipboardItem, DragMoveEvent, ExternalPaths, InputEvent as _, ObjectFit,
    PathPromptOptions, SharedString, TestSupportExt as _, Window, div, img, px,
};

use super::attach::{self, Saved, Source};
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::{t, tf};

struct Item {
    /// Its place among the images: the order they were given in, not the order the copies finish.
    /// "The first picture" has to be the person's first one. 0 for those of an older message.
    place: usize,
    image: Saved,
    thumbnail: PathBuf,
    /// Copied for this message, so taking it out deletes the copy. One that came back with a
    /// recalled message may still show in the conversation.
    fresh: bool,
}

impl Item {
    fn new(place: usize, image: Saved, fresh: bool) -> Self {
        Self {
            place,
            thumbnail: attach::thumbnail(&image),
            image,
            fresh,
        }
    }
}

/// Makes a file dragged in from another app count as mouse input. gpui 0.3 leaves the window in
/// keyboard mode when a key was its last input (typing, then ⌘Tab to Finder); nothing counts as
/// hovered in that mode, so the drop would be lost without a word. A plain mouse move at the same
/// place ends it.
pub fn wake_mouse(e: &DragMoveEvent<ExternalPaths>, window: &mut Window, cx: &mut App) {
    if window.last_input_was_keyboard() {
        let moved = e.event.clone();
        window.defer(cx, move |window, cx| {
            window.dispatch_event(moved.to_platform_input(), cx);
        });
    }
}

#[allow(missing_debug_implementations)] // view state
pub struct Tray {
    dir: PathBuf,
    items: Vec<Item>,
    /// The place of the last image given.
    last: usize,
    /// Copies on their way.
    saving: usize,
    notice: Option<String>,
    /// The notice says to wait for a copy, so it goes when the last one is there.
    waits: bool,
}

impl Tray {
    /// `live`: false for a fake store (tests, driver scripts), which must not write into the
    /// person's Captain home.
    #[must_use]
    pub fn new(live: bool) -> Self {
        let home = if live {
            Env::from_process().captain_home()
        } else {
            std::env::temp_dir().join(format!("captain-desktop-{}", std::process::id()))
        };
        Self {
            dir: attach::dir(&home),
            items: Vec::new(),
            last: 0,
            saving: 0,
            notice: None,
            waits: false,
        }
    }

    pub fn add_files(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        self.add(paths.iter().cloned().map(Source::File).collect(), cx);
    }

    fn add(&mut self, sources: Vec<Source>, cx: &mut Context<Self>) {
        self.notice = None;
        self.waits = false;
        for source in sources {
            self.saving += 1;
            self.last += 1;
            let place = self.last;
            let dir = self.dir.clone();
            let task = cx.background_spawn(async move { attach::save(&dir, source) });
            cx.spawn(async move |this, cx| {
                let saved = task.await;
                let _ = this.update(cx, |this, cx| {
                    this.saving -= 1;
                    match saved {
                        Ok(image) => {
                            let at = this.items.partition_point(|i| i.place < place);
                            this.items.insert(at, Item::new(place, image, true));
                        }
                        Err(e) => this.refuse(e),
                    }
                    if this.saving == 0 && std::mem::take(&mut this.waits) {
                        this.notice = None;
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }

    /// Says why a file was not added, beside what is said of the others given with it.
    fn refuse(&mut self, why: String) {
        let waited = std::mem::take(&mut self.waits);
        self.notice = match self.notice.take() {
            Some(said) if !waited => Some(format!("{said}\n{why}")),
            _ => Some(why),
        };
    }

    /// Takes the paste when it holds an image; anything else goes into the box as text.
    pub fn paste(&mut self, item: &ClipboardItem, cx: &mut Context<Self>) -> bool {
        let mut sources = Vec::new();
        for e in &item.entries {
            match e {
                ClipboardEntry::Image(i) => sources.push(Source::Bytes(i.bytes.clone())),
                ClipboardEntry::ExternalPaths(p)
                    if p.paths().iter().any(|p| attach::looks_like_image(p)) =>
                {
                    sources.extend(p.paths().iter().cloned().map(Source::File));
                }
                _ => {}
            }
        }
        let took = !sources.is_empty();
        if took {
            self.add(sources, cx);
        }
        took
    }

    pub fn pick(cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(t!("选图片", "Choose images").into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                let _ = this.update(cx, |this, cx| {
                    this.add_files(&paths, cx);
                });
            }
        })
        .detach();
    }

    /// The message to send with `text`, emptying the tray; `None` while a copy is on its way.
    pub fn take(&mut self, text: &str, cx: &mut Context<Self>) -> Option<String> {
        if self.saving > 0 {
            self.waits = true;
            self.notice = Some(
                t!(
                    "图片还没加好，稍等再发",
                    "An image is still being added; send in a moment"
                )
                .to_owned(),
            );
            cx.notify();
            return None;
        }
        let images: Vec<Saved> = self.items.drain(..).map(|i| i.image).collect();
        self.notice = None;
        cx.notify();
        Some(attach::message(text, &images))
    }

    /// The message `text` would make now.
    #[must_use]
    pub fn message(&self, text: &str) -> String {
        let images: Vec<Saved> = self.items.iter().map(|i| i.image.clone()).collect();
        attach::message(text, &images)
    }

    /// A message back in the box: its images return here, its words to the caller.
    pub fn put_back(&mut self, message: &str, cx: &mut Context<Self>) -> String {
        let (text, images) = attach::split(message, &self.dir);
        let back = images.into_iter().map(|image| Item::new(0, image, false));
        self.items.splice(0..0, back);
        cx.notify();
        text
    }

    /// A draft's words, as [`Self::message`] wrote it down. Its images return here, unless the
    /// tray still has them.
    pub fn reopen(&mut self, draft: &str, cx: &mut Context<Self>) -> String {
        let (text, images) = attach::split(draft, &self.dir);
        if images.is_empty() {
            return draft.to_owned();
        }
        if self.items.is_empty() {
            return self.put_back(draft, cx);
        }
        text
    }

    fn remove(&mut self, i: usize, cx: &mut Context<Self>) {
        if i < self.items.len() {
            let gone = self.items.remove(i);
            if gone.fresh {
                cx.background_spawn(async move { attach::delete(&gone.image) })
                    .detach();
            }
        }
        cx.notify();
    }
}

impl Render for Tray {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let thumbs: Vec<_> = self
            .items
            .iter()
            .enumerate()
            .map(|(i, item)| {
                div()
                    .id(SharedString::from(format!("captain-image-{i}")))
                    .test_support()
                    .aria_label(SharedString::from(tf!(
                        "图片 {}",
                        "Image {}",
                        item.image.name
                    )))
                    .relative()
                    .flex_none()
                    .size(px(64.))
                    // `Cover` paints past the box, over the input for a tall image, and gpui clips
                    // to a rectangle: hence square corners.
                    .overflow_hidden()
                    .border_1()
                    .border_color(Tone::Muted.hsla(cx).opacity(0.5))
                    .child(
                        img(item.thumbnail.clone())
                            .size_full()
                            .object_fit(ObjectFit::Cover),
                    )
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .right_0()
                            .rounded_md()
                            // Over the picture, so the ✕ reads on any of them.
                            .bg(Tone::Surface.hsla(cx).opacity(0.85))
                            .child(
                                parts::secondary(
                                    SharedString::from(format!("captain-image-remove-{i}")),
                                    "✕",
                                    cx,
                                )
                                .xsmall()
                                .tooltip(t!("去掉这张图", "Remove this image"))
                                .on_click(cx.listener(move |this, _, _, cx| this.remove(i, cx))),
                            ),
                    )
            })
            .collect();
        let notice = self.notice.clone().map(|text| {
            div()
                .id("captain-image-notice")
                .test_support()
                .aria_label(SharedString::from(text.clone()))
                .w_full()
                .text_sm()
                .text_color(Tone::Caution.hsla(cx))
                .child(text)
        });
        let any = notice.is_some() || !thumbs.is_empty();
        h_flex()
            .flex_wrap()
            .gap_2()
            .when(any, Styled::pb_2)
            .children(notice)
            .children(thumbs)
    }
}
