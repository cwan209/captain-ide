//! One page in the place its owner gives it. It is read again when its file changes, and its process
//! ends when nobody has looked at it for a while.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Entity, EventEmitter, SharedString, Task, TestSupportExt as _, Window, div,
};

use super::host::{Event, Host};
pub use super::host::{Pick, picture};
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::ui::typing::PAGE;
use crate::views::reader::file::{Stamp, stamp};
use crate::{t, tf};

/// How often the file is looked at while the page is on screen.
const EVERY: Duration = Duration::from_secs(2);
/// A page out of sight this long is closed: each has a process of its own. Coming back opens it
/// again at its top.
const KEEP: Duration = Duration::from_secs(120);

/// Whether the owner is on screen now.
pub type Here = Rc<dyn Fn(&App) -> bool>;

enum Shown {
    /// Opened at the next draw, which has the window it needs.
    Closed,
    Opening(Host),
    Open(Host),
    Failed(String),
}

#[allow(missing_debug_implementations)] // holds a view of the system's
pub struct WebView {
    file: PathBuf,
    here: Here,
    shown: Shown,
    /// The place in the page it is at, or goes to once it is open. Empty: its top.
    at: String,
    /// The width it is laid out at, when its owner chose one.
    width: Option<u32>,
    /// Whether a click names an element instead of working the page.
    picking: bool,
    /// The file as the page has it.
    stamp: Option<Stamp>,
    seen: Instant,
    events: Task<()>,
    _watch: Task<()>,
}

impl WebView {
    pub fn new(file: PathBuf, here: Here, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| Self {
            stamp: stamp(&file),
            file,
            here,
            shown: Shown::Closed,
            at: String::new(),
            width: None,
            picking: false,
            seen: Instant::now(),
            events: Task::ready(()),
            _watch: cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(EVERY).await;
                    let Ok(path) = this.update(cx, |this: &mut Self, cx| this.rest(cx)) else {
                        return;
                    };
                    if let Some(path) = path {
                        let now = cx.background_spawn(async move { stamp(&path) }).await;
                        let _ = this.update(cx, |this, cx| this.changed(now, cx));
                    }
                }
            }),
        })
    }

    #[must_use]
    pub fn file(&self) -> &Path {
        &self.file
    }

    /// Goes to `at` (`#home`) in the page, laid out `width` points wide and scaled to the room it has:
    /// a phone's page wants no more room than its width. For a press of the person, not for every draw:
    /// it also brings back a page that has gone elsewhere by itself.
    pub fn show(&mut self, at: &str, width: u32, cx: &mut Context<Self>) {
        at.clone_into(&mut self.at);
        self.width = Some(width);
        if let Shown::Opening(host) | Shown::Open(host) = &self.shown {
            host.width(width);
            host.go(at);
        }
        cx.notify();
    }

    /// The place in the page it is at (`#home`, empty for its top): what was chosen, or where a link
    /// in the page led since. It notifies when that changes.
    #[must_use]
    pub fn at(&self) -> &str {
        &self.at
    }

    /// While on, a click in the page does nothing there and comes to who subscribes to the view, as a
    /// [`Pick`]. Where the page is then: [`Self::at`].
    pub fn pick(&mut self, on: bool, cx: &mut Context<Self>) {
        self.picking = on;
        if let Shown::Opening(host) | Shown::Open(host) = &self.shown {
            host.pick(on);
        }
        cx.notify();
    }

    #[must_use]
    pub fn picking(&self) -> bool {
        self.picking
    }

    /// Whether the page cannot be shown here.
    #[must_use]
    pub fn stopped(&self) -> bool {
        matches!(self.shown, Shown::Failed(_))
    }

    /// Closes the page when nobody looks at it; else the file to look at.
    fn rest(&mut self, cx: &App) -> Option<PathBuf> {
        if (self.here)(cx) {
            self.seen = Instant::now();
            return Some(self.file.clone());
        }
        if self.seen.elapsed() > KEEP {
            self.close();
        }
        None
    }

    fn close(&mut self) {
        self.shown = Shown::Closed;
        self.events = Task::ready(());
    }

    fn changed(&mut self, now: Option<Stamp>, cx: &mut Context<Self>) {
        // Gone for a moment while it is written again: the page stays.
        if now.is_none() || now == self.stamp {
            return;
        }
        self.stamp = now;
        match &self.shown {
            Shown::Opening(host) | Shown::Open(host) => host.reload(),
            Shown::Closed => {}
            Shown::Failed(_) => self.again(cx),
        }
    }

    fn again(&mut self, cx: &mut Context<Self>) {
        self.close();
        cx.notify();
    }

    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.seen = Instant::now();
        let (host, events) = match Host::open(&self.file, window, cx) {
            Ok(opened) => opened,
            Err(why) => {
                self.shown = Shown::Failed(why);
                return;
            }
        };
        if let Some(width) = self.width {
            host.width(width);
        }
        host.pick(self.picking);
        if !self.at.is_empty() {
            host.go(&self.at);
        }
        self.shown = Shown::Opening(host);
        self.events = cx.spawn(async move |this, cx| {
            while let Ok(event) = events.recv().await {
                if this.update(cx, |this, cx| this.hear(event, cx)).is_err() {
                    return;
                }
            }
        });
    }

    fn hear(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::Shown => {
                self.shown = match std::mem::replace(&mut self.shown, Shown::Closed) {
                    Shown::Opening(host) => Shown::Open(host),
                    other => other,
                };
            }
            // It has shown since its first part was there.
            Event::Loaded => return,
            Event::At(place) => self.at = place,
            Event::Link(url) => cx.open_url(&url),
            Event::Picked(pick) => {
                // One that was on its way when picking ended.
                if self.picking {
                    cx.emit(pick);
                }
            }
            Event::Failed(why) => self.shown = Shown::Failed(why),
        }
        cx.notify();
    }

    fn failed(why: &str, cx: &mut Context<Self>) -> AnyElement {
        let text = if why.is_empty() {
            t!("这个页面自己停掉了。", "The page stopped by itself.").to_owned()
        } else {
            tf!("这里显示不了：{why}", "Can't show it here: {why}")
        };
        let text = SharedString::from(text);
        v_flex()
            .p_6()
            .gap_3()
            .child(
                div()
                    .id("web-failed")
                    .test_support()
                    .aria_label(text.clone())
                    .text_color(Tone::Muted.hsla(cx))
                    .child(text),
            )
            .child(
                h_flex().child(
                    parts::secondary("web-again", t!("再试一次", "Try again"), cx)
                        .on_click(cx.listener(|this, _, _, cx| this.again(cx))),
                ),
            )
            .into_any_element()
    }
}

impl EventEmitter<Pick> for WebView {}

/// The way out, for what the page may not do here: downloads, a server on this machine.
pub fn browser(file: PathBuf, cx: &App) -> impl IntoElement + use<> {
    parts::secondary("web-browser", t!("在浏览器打开", "Open in browser"), cx)
        .on_click(move |_, _, cx| cx.open_with_system(&file))
}

impl Render for WebView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if matches!(self.shown, Shown::Closed) {
            self.open(window, cx);
        }
        let body = match &self.shown {
            Shown::Open(host) => host.draw(cx),
            // White until it has something to show, which hurts in the dark: nothing is drawn yet.
            Shown::Closed | Shown::Opening(_) => div()
                .p_6()
                .text_color(Tone::Muted.hsla(cx))
                .child(t!("读取中…", "Loading…"))
                .into_any_element(),
            Shown::Failed(why) => Self::failed(&why.clone(), cx),
        };
        div()
            .id("web-view")
            .test_support()
            .key_context(PAGE)
            .size_full()
            .child(body)
    }
}
