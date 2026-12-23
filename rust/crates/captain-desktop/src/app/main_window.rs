//! The app's one window. macOS keeps an app alive when its last window is closed; then its Dock icon,
//! ⌘N and a click on a notification bring the window back, on the page it was on. They did nothing,
//! and only quitting helped (real use, 12/23).

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::component::TitleBar;
use gpui_kit::{
    App, AppContext as _, Bounds, DisplayId, Global, PlatformDisplay, Task, TitlebarOptions,
    WindowBounds, WindowOptions, point, px, size,
};

use super::{frame, window_state};
use crate::ui::appearance;

struct Main {
    /// Where its place is kept.
    place: PathBuf,
    opening: bool,
}

impl Global for Main {}

/// Opens the window. Everything it shows is installed before.
pub fn install(place: PathBuf, cx: &mut App) {
    cx.set_global(Main {
        place,
        opening: false,
    });
    show(cx);
}

/// Opens the window again if there is none. Does nothing in a test that never ran [`install`].
pub fn show(cx: &mut App) {
    if !cx.windows().is_empty() || cx.try_global::<Main>().is_none_or(|m| m.opening) {
        return;
    }
    // It opens a moment later: a second click must not open another.
    cx.global_mut::<Main>().opening = true;
    let place_file = cx.global::<Main>().place.clone();
    let (bounds, display_id) = window_state::load(&place_file).map_or_else(
        || {
            let bounds = WindowBounds::centered(None, size(px(1280.), px(820.)), cx);
            (bounds, None)
        },
        |p| where_it_was(p, cx),
    );
    let options = WindowOptions {
        window_bounds: Some(bounds),
        display_id,
        // One title bar: the frame draws it, macOS adds only the traffic lights.
        titlebar: Some(TitlebarOptions {
            title: Some("Captain".into()),
            ..TitleBar::title_bar_options()
        }),
        ..Default::default()
    };
    let opening = gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| {
            // Saved half a second after the last move or resize, not on every frame of a drag.
            let pending: Rc<RefCell<Task<()>>> = Rc::new(RefCell::new(Task::ready(())));
            cx.observe_window_bounds(window, move |_, window, cx| {
                let b = window.bounds();
                let p = window_state::Placement {
                    x: f32::from(b.origin.x),
                    y: f32::from(b.origin.y),
                    width: f32::from(b.size.width),
                    height: f32::from(b.size.height),
                    display: window.display(cx).and_then(|d| lasting_id(&*d)),
                };
                let file = place_file.clone();
                *pending.borrow_mut() = cx.spawn(async move |_, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(500))
                        .await;
                    window_state::save(&file, &p);
                });
            })
            .detach();
            cx.observe_window_appearance(window, |_, window, cx| {
                appearance::system_changed(window, cx);
            })
            .detach();
            frame::Frame::new(window, cx)
        })
    });
    cx.spawn(async move |cx| {
        let _ = opening.await;
        cx.update(|cx| cx.global_mut::<Main>().opening = false);
    })
    .detach();
}

fn lasting_id(display: &dyn PlatformDisplay) -> Option<String> {
    display.uuid().ok().map(|id| id.to_string())
}

/// The window's kept place, on the display it was on, or on the main one if that is gone. The place
/// counts from the display's own corner: without the display, a window kept from a second monitor
/// opened on the main one, or past its edge.
fn where_it_was(p: window_state::Placement, cx: &App) -> (WindowBounds, Option<DisplayId>) {
    let was_on = cx
        .displays()
        .into_iter()
        .find(|d| p.display.is_some() && lasting_id(&**d) == p.display);
    let display = was_on.or_else(|| cx.primary_display());
    let p = match &display {
        Some(d) => {
            let room = d.visible_bounds();
            p.within(
                (f32::from(room.origin.x), f32::from(room.origin.y)),
                (f32::from(room.size.width), f32::from(room.size.height)),
            )
        }
        None => p,
    };
    let bounds = Bounds::new(point(px(p.x), px(p.y)), size(px(p.width), px(p.height)));
    (WindowBounds::Windowed(bounds), display.map(|d| d.id()))
}
