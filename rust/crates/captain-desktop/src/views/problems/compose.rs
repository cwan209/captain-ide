//! The box a report is written in: the picture, a drag blacks out a part of it, one sentence under
//! it, ⏎ keeps it. Also opens a kept report again, to change its words or black out more.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Bounds, Entity, Focusable as _, Global, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, RenderImage, SharedString, Subscription, TestSupportExt as _,
    WeakEntity, Window, canvas, div, img, px, relative,
};
use image::{Frame, RgbaImage};

use super::shelf;
use crate::app::nav;
use crate::problems::black_out::Area;
use crate::problems::facts;
use crate::problems::store::Problem;
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::{t, tf};

/// What the box needs besides the picture: title, hints, sentence, buttons, margins.
const AROUND_H: f32 = 330.;
const MAX_W: f32 = 1000.;

/// Takes the window's picture. The app draws its own last frame again, into memory: macOS is not
/// asked for the screen, so no screen-recording permission is involved and no other window can be
/// in the picture. Tests, which have no renderer, put their own here.
pub struct Camera(pub fn(&Window) -> Result<RgbaImage, String>);

impl Global for Camera {}

impl std::fmt::Debug for Camera {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Camera")
    }
}

fn take(window: &Window, cx: &App) -> Result<RgbaImage, String> {
    match cx.try_global::<Camera>() {
        Some(c) => (c.0)(window),
        None => window.render_to_image().map_err(|e| format!("{e:#}")),
    }
}

/// Opens the box on a new picture of the window as it is now.
pub fn open(window: &mut Window, cx: &mut App) {
    let shelf = shelf::shelf(cx);
    let busy = shelf.read(cx).open.as_ref().and_then(WeakEntity::upgrade);
    if busy.is_some() {
        return;
    }
    // Before the box opens, or it would be in the picture.
    let picture = match take(window, cx) {
        Ok(p) => p,
        Err(e) => {
            let said = tf!("没能截下窗口：{}", "Could not take the picture: {}", e);
            window.push_notification(SharedString::from(said), cx);
            return;
        }
    };
    let size = window.viewport_size();
    let look = if cx.theme().mode.is_dark() {
        t!("深色", "dark")
    } else {
        t!("浅色", "light")
    };
    let problem = Problem {
        page: nav::navigator(cx).read(cx).current().kind(),
        at: facts::now(),
        about: tf!(
            "{} · {} · 窗口 {}×{} · {} · 中文界面",
            "{} · {} · window {}×{} · {} · English",
            facts::app_version(),
            facts::system(),
            f32::from(size.width),
            f32::from(size.height),
            look
        ),
        ..Problem::default()
    };
    show(problem, picture, window, cx);
}

/// Opens the box on a kept report.
pub fn reopen(problem: Problem, window: &mut Window, cx: &mut App) {
    match shelf::shelf(cx).read(cx).files.load_picture(&problem.id) {
        Ok(picture) => show(problem, picture, window, cx),
        Err(e) => {
            let said = tf!("没能打开截图：{}", "Could not open the picture: {}", e);
            window.push_notification(SharedString::from(said), cx);
        }
    }
}

fn show(problem: Problem, picture: RgbaImage, window: &mut Window, cx: &mut App) {
    let compose = cx.new(|cx| Compose::new(problem, picture, window, cx));
    let weak = compose.downgrade();
    let input = compose.read(cx).input.focus_handle(cx);
    shelf::shelf(cx).update(cx, |s, _| s.open = Some(weak));
    window.open_dialog(cx, move |dialog, window, cx| {
        let (me, leaving) = (compose.clone(), compose.clone());
        let w = fit(&compose.read(cx).picture, window).0;
        dialog
            .title(t!("报告问题", "Report a problem"))
            .w(px(w + 50.))
            .margin_top(px(24.))
            // A click beside the box must not throw the sentence away.
            .overlay_closable(false)
            // The dialog takes ⏎ too and would close at once; the box closes when it is on disk.
            .on_ok(move |_, window, cx| {
                me.update(cx, |c, cx| c.save(window, cx));
                false
            })
            // Escape and the ✕. 取消 closes at once.
            .on_cancel(move |_, _, cx| leaving.update(cx, Compose::may_leave))
            .child(compose.clone())
    });
    // Only now: closing gives the keyboard back to what had it when the box opened.
    window.focus(&input, cx);
}

#[allow(missing_debug_implementations)] // view state
pub struct Compose {
    problem: Problem,
    picture: Arc<RgbaImage>,
    small: Arc<RenderImage>,
    /// How large the picture shows.
    shown: (f32, f32),
    areas: Vec<Area>,
    /// The corner a drag started at and where the pointer is, in fractions of the picture.
    drag: Option<((f32, f32), (f32, f32))>,
    /// Where the picture was last painted.
    at: Rc<Cell<Bounds<Pixels>>>,
    input: Entity<TextareaState>,
    saving: bool,
    /// Escape was pressed once with something to lose.
    leaving: bool,
    notice: Option<String>,
    _sub: Subscription,
}

impl Compose {
    fn new(
        problem: Problem,
        picture: RgbaImage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let shown = fit(&picture, window);
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 5)
                .submit_on_enter(true)
                .default_value(problem.text.clone())
                .placeholder(t!("写一句话：哪里不对", "One sentence: what is wrong here"))
        });
        let sub = cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, window, cx| {
            match ev {
                InputEvent::PressEnter { shift: false, .. } => this.save(window, cx),
                // Going on: a later Escape asks again.
                InputEvent::Change if std::mem::take(&mut this.leaving) => {
                    this.notice = None;
                    cx.notify();
                }
                _ => {}
            }
        });
        Self {
            small: shrink(&picture, shown, window.scale_factor()),
            picture: Arc::new(picture),
            problem,
            shown,
            areas: Vec::new(),
            drag: None,
            at: Rc::default(),
            input,
            saving: false,
            leaving: false,
            notice: None,
            _sub: sub,
        }
    }

    /// Keeps the picture whole when the window changes size, or the sentence and the buttons under
    /// it leave the window.
    fn refit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown = fit(&self.picture, window);
        if shown != self.shown {
            self.shown = shown;
            let old = std::mem::replace(
                &mut self.small,
                shrink(&self.picture, shown, window.scale_factor()),
            );
            cx.drop_image(old, Some(window));
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.saving, true) {
            return;
        }
        // What shows black must be black on disk, also while the button is still down.
        self.end_drag(cx);
        (self.notice, self.leaving) = (None, false);
        let text = self.input.read(cx).value().trim().to_owned();
        if text != self.problem.text {
            // New words have not gone out, whatever the old ones did.
            self.problem.sent = false;
            self.problem.text = text;
        }
        let files = shelf::shelf(cx).read(cx).files.clone();
        let (problem, picture, areas) = (
            self.problem.clone(),
            Arc::clone(&self.picture),
            self.areas.clone(),
        );
        let task = cx.background_spawn(async move {
            if problem.id.is_empty() {
                files
                    .add(problem, Arc::unwrap_or_clone(picture), &areas)
                    .map(|_| ())
            } else {
                files.change(&problem, &areas)
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let done = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.saving = false;
                match done {
                    Ok(()) => {
                        window.close_dialog(cx);
                        shelf::shelf(cx).update(cx, |s, cx| {
                            s.open = None;
                            s.changed(cx);
                        });
                    }
                    Err(e) => this.notice = Some(tf!("没能存下：{}", "Could not keep it: {}", e)),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// One Escape threw away the sentence and a picture of a moment that is gone (exploration,
    /// 12/23): with something to lose, only the second one closes.
    fn may_leave(&mut self, cx: &mut Context<Self>) -> bool {
        let written = self.input.read(cx).value().trim() != self.problem.text;
        if self.leaving || (!written && self.areas.is_empty()) {
            return true;
        }
        self.leaving = true;
        self.notice = Some(
            t!(
                "还没存下。再按一次 Esc 就丢掉",
                "Not kept yet. Press Esc again to throw it away"
            )
            .to_owned(),
        );
        cx.notify();
        false
    }

    /// Keeps what the drag covers. Every way a drag can end comes here, or the picture would show
    /// a part black that is saved uncovered.
    fn end_drag(&mut self, cx: &mut Context<Self>) {
        if let Some((a, b)) = self.drag.take() {
            self.areas.extend(Area::between(a, b));
            cx.notify();
        }
    }

    /// A quick drag out of the box is not followed there; where it was let go still counts.
    fn release(&mut self, ev: &MouseUpEvent, cx: &mut Context<Self>) {
        let p = self.spot(ev.position);
        if let Some(d) = &mut self.drag {
            d.1 = p;
        }
        self.end_drag(cx);
    }

    /// The pointer in fractions of the picture.
    fn spot(&self, p: Point<Pixels>) -> (f32, f32) {
        let b = self.at.get();
        let part =
            |v: Pixels, from: Pixels, len: Pixels| f32::from(v - from) / f32::from(len).max(1.);
        (
            part(p.x, b.origin.x, b.size.width),
            part(p.y, b.origin.y, b.size.height),
        )
    }

    fn picture(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let at = Rc::clone(&self.at);
        let dragged = self.drag.and_then(|(a, b)| Area::between(a, b));
        div()
            .id("problem-picture")
            .test_support()
            .aria_label(SharedString::from(tf!(
                "截图，涂黑了 {} 处",
                "Picture, {} areas blacked out",
                self.areas.len()
            )))
            .relative()
            .w(px(self.shown.0))
            .h(px(self.shown.1))
            .border_1()
            .border_color(Tone::Border.hsla(cx))
            .overflow_hidden()
            .cursor_crosshair()
            .child(img(Arc::clone(&self.small)).size_full())
            .child(
                canvas(move |b, _, _| at.set(b), |_, (), _, _| {})
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
            )
            .children(self.areas.iter().copied().chain(dragged).map(|a| {
                div()
                    .absolute()
                    .left(relative(a.x))
                    .top(relative(a.y))
                    .w(relative(a.w))
                    .h(relative(a.h))
                    .bg(gpui_kit::black())
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    let p = this.spot(ev.position);
                    this.drag = Some((p, p));
                    cx.notify();
                }),
            )
    }
}

impl Render for Compose {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.refit(window, cx);
        let muted = Tone::Muted.hsla(cx);
        let small = |text: String| div().text_xs().text_color(muted).child(text);
        v_flex()
            .id("problem-box")
            .test_support()
            .gap_2()
            // On the whole box, so a drag may end beside the picture.
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                if ev.pressed_button != Some(MouseButton::Left) {
                    // Released where no event reached the box, such as outside the window.
                    this.end_drag(cx);
                    return;
                }
                let p = this.spot(ev.position);
                if let Some(d) = &mut this.drag {
                    d.1 = p;
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseUpEvent, _, cx| this.release(ev, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseUpEvent, _, cx| this.release(ev, cx)),
            )
            .child(small(
                t!(
                    "只存在这台电脑上，不会自动发出去",
                    "Kept on this computer only; nothing is sent by itself"
                )
                .to_owned(),
            ))
            .child(self.picture(cx))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        small(
                            t!(
                                "不能外传的内容，在图上拖一下就涂黑",
                                "Drag over anything that must not leave to black it out"
                            )
                            .to_owned(),
                        )
                        .flex_1(),
                    )
                    .when(!self.areas.is_empty(), |r| {
                        r.child(
                            parts::secondary("problem-undo", t!("撤销涂黑", "Undo black-out"), cx)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.areas.pop();
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(div().id("problem-text").child(Textarea::new(&self.input)))
            .children(self.notice.clone().map(|n| {
                div()
                    .id("problem-notice")
                    .test_support()
                    .aria_label(SharedString::from(n.clone()))
                    .text_sm()
                    .text_color(Tone::Caution.hsla(cx))
                    .child(n)
            }))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        small(tf!(
                            "会一起记下：{} · {} · {}",
                            "Also noted: {} · {} · {}",
                            self.problem.page,
                            self.problem.at,
                            self.problem.about
                        ))
                        .flex_1()
                        .min_w_0(),
                    )
                    .child(
                        parts::secondary("problem-cancel", t!("取消", "Cancel"), cx)
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(parts::with_keys(
                        "problem-save-keys",
                        parts::primary("problem-save", t!("存下", "Keep"))
                            .disabled(self.saving)
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                        t!("存在这台电脑上", "Keep it on this computer"),
                        parts::key("⏎"),
                    )),
            )
    }
}

/// The largest the picture can show whole beside the box's other parts.
fn fit(picture: &RgbaImage, window: &Window) -> (f32, f32) {
    let room = window.viewport_size();
    let max_w = (f32::from(room.width) - 120.).clamp(200., MAX_W);
    let max_h = (f32::from(room.height) - AROUND_H).max(150.);
    fit_in(picture, (max_w, max_h))
}

/// The largest size of the picture's shape inside `room`.
#[allow(clippy::cast_precision_loss)] // pixels of a window
pub(super) fn fit_in(picture: &RgbaImage, room: (f32, f32)) -> (f32, f32) {
    let (w, h) = (
        picture.width().max(1) as f32,
        picture.height().max(1) as f32,
    );
    let scale = (room.0 / w).min(room.1 / h);
    ((w * scale).round(), (h * scale).round())
}

/// The picture at the size it shows. gpui shrinks without averaging, which makes text ragged.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)] // positive, a few thousand pixels
pub(super) fn shrink(picture: &RgbaImage, shown: (f32, f32), scale: f32) -> Arc<RenderImage> {
    let w = ((shown.0 * scale) as u32).clamp(1, picture.width().max(1));
    let h = ((shown.1 * scale) as u32).clamp(1, picture.height().max(1));
    let mut out = image::imageops::thumbnail(picture, w, h);
    // gpui wants blue first.
    for p in out.pixels_mut() {
        p.0.swap(0, 2);
    }
    Arc::new(RenderImage::new(vec![Frame::new(out)]))
}
