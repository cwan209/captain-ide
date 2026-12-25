//! `captain_web`'s page with the app's keys, text size and colours. On Linux, where the app is only
//! built for tests, there is no web view and a page says so.

use std::path::Path;
use std::sync::Arc;

use async_channel::Receiver;
#[cfg(target_os = "macos")]
use gpui_kit::ImageFormat;
use gpui_kit::{AnyElement, App, Image, Task, Window};

pub use captain_web::Event;
pub use captain_web::pick::Pick;

#[cfg(target_os = "macos")]
pub struct Host(captain_web::WebPage);

#[cfg(target_os = "macos")]
impl Host {
    pub fn open(
        file: &Path,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<(Self, Receiver<Event>), String> {
        use crate::app::{nav, shell, tab_keys, task_keys, window_keys};
        let (page, events) = captain_web::WebPage::open(file, window, cx)?;
        // The keys that lead away from a page work in it too, whatever it does with keys.
        page.keep_key::<nav::GoHome>();
        page.keep_key::<nav::GoBack>();
        page.keep_key::<nav::GoForward>();
        page.keep_key::<tab_keys::ShowTab>();
        page.keep_key::<task_keys::TaskAbove>();
        page.keep_key::<task_keys::TaskBelow>();
        page.keep_key::<task_keys::LastTask>();
        page.keep_key::<task_keys::LastTaskBack>();
        page.keep_key::<shell::NewTask>();
        page.keep_key::<shell::Search>();
        page.keep_key::<shell::Settings>();
        page.keep_key::<shell::ToggleTerminal>();
        page.keep_key::<shell::Quit>();
        page.keep_key::<window_keys::CloseWindow>();
        page.keep_key::<window_keys::Minimize>();
        page.keep_key::<window_keys::FullScreen>();
        page.keep_key::<window_keys::HideApp>();
        page.keep_key::<window_keys::HideOthers>();
        page.keep_key::<shell::LargerText>();
        page.keep_key::<shell::SmallerText>();
        page.keep_key::<shell::NormalText>();
        Ok((Self(page), events))
    }

    /// The page as an element, in the size and colours the app has now.
    pub fn draw(&self, cx: &App) -> AnyElement {
        use gpui_kit::IntoElement as _;
        use gpui_kit::component::ActiveTheme as _;
        self.0
            .zoom(f32::from(crate::ui::text_size::current(cx)) / 100.);
        self.0.dark(cx.theme().is_dark());
        self.0.element().into_any_element()
    }

    pub fn reload(&self) {
        self.0.reload();
    }

    pub fn go(&self, at: &str) {
        self.0.go(at);
    }

    pub fn width(&self, width: u32) {
        self.0.width(width);
    }

    pub fn pick(&self, on: bool) {
        self.0.pick(on);
    }
}

#[cfg(not(target_os = "macos"))]
pub enum Host {}

#[cfg(not(target_os = "macos"))]
impl Host {
    pub fn open(_: &Path, _: &mut Window, _: &mut App) -> Result<(Self, Receiver<Event>), String> {
        Err("no web view on this system".to_owned())
    }

    pub fn draw(&self, _: &App) -> AnyElement {
        match *self {}
    }

    pub fn reload(&self) {
        match *self {}
    }

    pub fn go(&self, _: &str) {
        match *self {}
    }

    pub fn width(&self, _: u32) {
        match *self {}
    }

    pub fn pick(&self, _: bool) {
        match *self {}
    }
}

/// How long a page may take to load for a picture of it.
#[cfg(target_os = "macos")]
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(10);

/// The first screen of the page at `place` (`#home`), laid out `size` wide and high, as a picture to
/// show `shown` wide. `None` when there is none; always on Linux. Each makes a page of its own for
/// about 0.2 s: ask for one after the other and keep them.
#[cfg(target_os = "macos")]
pub fn picture(
    file: std::path::PathBuf,
    place: String,
    size: (u32, u32),
    shown: u32,
    cx: &App,
) -> Task<Option<Arc<Image>>> {
    let (tell, answer) = async_channel::bounded(2);
    let gave_up = tell.clone();
    let work = cx.spawn(async move |_| {
        let png = captain_web::picture(&file, &place, size, shown).await;
        let _ = tell.send(png.ok()).await;
    });
    let late = cx.spawn(async move |cx| {
        cx.background_executor().timer(PATIENCE).await;
        let _ = gave_up.send(None).await;
    });
    cx.spawn(async move |_| {
        let png = answer.recv().await.ok().flatten();
        // The page goes with its task.
        drop((work, late));
        Some(Arc::new(Image::from_bytes(ImageFormat::Png, png?)))
    })
}

#[cfg(not(target_os = "macos"))]
pub fn picture(
    _: std::path::PathBuf,
    _: String,
    _: (u32, u32),
    _: u32,
    _: &App,
) -> Task<Option<Arc<Image>>> {
    Task::ready(None)
}
