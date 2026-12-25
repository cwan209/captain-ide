//! One diagram or picture on its own, as large as the person wants it: a drag moves it, ⌘ with the wheel or a
//! pinch zooms at the pointer (Luke 12/23). A diagram is laid
//! out anew at each size, so it stays sharp.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, AvailableSpace, Bounds, Element, ElementId, Entity, GlobalElementId,
    ImageSource, InspectorElementId, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent,
    ObjectFit, PinchEvent, Pixels, Point, ScrollEvent, SharedString, Style, TestSupportExt as _,
    Window, div, img, point, px, relative,
};

use super::fit::{Picture, scale, unit};
use super::view::Drawing;
use super::zoom::{Pair, Zoom};
use crate::t;
use crate::ui::tone::Tone;
use crate::ui::{parts, pictures};

/// A picture file larger than this is not worth the memory, and one with a longer side does not
/// fit a texture of the graphics card.
const MOST_BYTES: u64 = 20 * 1024 * 1024;
const MOST_SIDE: usize = 16_384;
const REM: f32 = 16.;
/// One click on +.
const STEP: f32 = 1.25;
/// So many px of the wheel make the picture about e times as large.
const WHEEL: f32 = 300.;

/// A picture file and its size in pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct PictureFile {
    path: PathBuf,
    size: Pair,
}

impl PictureFile {
    /// None: it is no picture the app can show, so it is for the app the system has for it.
    #[must_use]
    pub fn read(path: &Path) -> Option<Self> {
        let kind = path.extension()?.to_string_lossy().to_ascii_lowercase();
        let known = ["png", "jpg", "jpeg", "gif", "webp"].contains(&kind.as_str());
        let fits =
            known && std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() <= MOST_BYTES);
        let size = imagesize::size(path).ok().filter(|_| fits)?;
        let held = |n: usize| (1..=MOST_SIDE).contains(&n).then_some(n);
        #[allow(clippy::cast_precision_loss)] // at most MOST_SIDE
        let size = (held(size.width)? as f32, held(size.height)? as f32);
        Some(Self {
            path: path.to_owned(),
            size,
        })
    }
}

enum Shown {
    Drawing(Arc<Drawing>),
    File(PictureFile),
}

#[allow(missing_debug_implementations)] // the drawing can be long
pub struct PicturePage {
    shown: Shown,
    zoom: Zoom,
    /// Where the pointer was last while it drags.
    held: Option<Point<Pixels>>,
    /// As last laid out: where the picture's window is, and the picture at full size.
    window: Bounds<Pixels>,
    picture: Pair,
}

impl PicturePage {
    pub fn drawing(drawing: Arc<Drawing>, cx: &mut App) -> Entity<Self> {
        cx.new(|_| Self::new(Shown::Drawing(drawing), Zoom::default()))
    }

    pub fn file(file: PictureFile, cx: &mut App) -> Entity<Self> {
        let page = cx.new(|_| Self::new(Shown::File(file), Zoom::of_pixels()));
        pictures::hold(&page, cx);
        page
    }

    fn new(shown: Shown, zoom: Zoom) -> Self {
        Self {
            shown,
            zoom,
            held: None,
            window: Bounds::default(),
            picture: (1., 1.),
        }
    }

    #[must_use]
    pub fn name(&self) -> SharedString {
        match &self.shown {
            Shown::Drawing(drawing) => match **drawing {
                Drawing::Flow(_) => t!("流程图", "Flowchart").into(),
                Drawing::Sequence(_) => t!("时序图", "Sequence diagram").into(),
                Drawing::Erd(_) => t!("数据模型", "Data model").into(),
            },
            Shown::File(file) => {
                let name = file.path.file_name().unwrap_or_default();
                name.to_string_lossy().into_owned().into()
            }
        }
    }

    /// Of a picture that is a file.
    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        match &self.shown {
            Shown::Drawing(_) => None,
            Shown::File(file) => Some(&file.path),
        }
    }

    fn size(&self) -> Pair {
        let size = self.window.size;
        (f32::from(size.width), f32::from(size.height))
    }

    /// At a point of the app's window, else at the middle of the picture's.
    fn zoom(&mut self, factor: f32, at: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let at = at.unwrap_or_else(|| self.window.center()) - self.window.origin;
        let (size, picture) = (self.size(), self.picture);
        let around = (f32::from(at.x), f32::from(at.y));
        self.zoom.by(factor, around, size, picture);
        cx.notify();
    }

    fn drag(&mut self, by: Point<Pixels>, cx: &mut Context<Self>) {
        let (size, picture) = (self.size(), self.picture);
        let by = (f32::from(by.x), f32::from(by.y));
        self.zoom.drag(by, size, picture);
        cx.notify();
    }

    fn scrolled(&mut self, ev: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let by = ev.delta.pixel_delta(px(REM));
        if ev.modifiers.secondary(cx) || ev.modifiers.control {
            let factor = (f32::from(by.y) / WHEEL).exp();
            self.zoom(factor, Some(ev.position), cx);
        } else {
            self.drag(by, cx);
        }
    }

    fn moved(&mut self, ev: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(from) = self.held else {
            return;
        };
        // Let go outside the app.
        if ev.pressed_button != Some(MouseButton::Left) {
            self.held = None;
            return;
        }
        self.held = Some(ev.position);
        self.drag(ev.position - from, cx);
    }

    fn bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let hint = t!(
            "拖动移动，⌘ 滚轮或双指缩放",
            "Drag to move; ⌘ wheel or pinch to zoom"
        );
        h_flex()
            .flex_none()
            .flex_wrap()
            .w_full()
            .px_4()
            .py_2()
            .gap_2()
            .border_b_1()
            .border_color(Tone::Border.hsla(cx))
            .child(
                parts::secondary("diagram-smaller", "−", cx)
                    .tooltip(t!("缩小", "Smaller"))
                    .on_click(cx.listener(|this, _, _, cx| this.zoom(1. / STEP, None, cx))),
            )
            .child(
                parts::secondary("diagram-larger", "+", cx)
                    .tooltip(t!("放大", "Larger"))
                    .on_click(cx.listener(|this, _, _, cx| this.zoom(STEP, None, cx))),
            )
            .child(
                parts::secondary("diagram-fit", t!("适合窗口", "Fit"), cx).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.zoom.fit();
                        cx.notify();
                    },
                )),
            )
            .when_some(self.path().map(Path::to_owned), |d, path| {
                d.child(
                    parts::secondary("picture-system", t!("用系统打开", "Open in viewer"), cx)
                        .on_click(move |_, _, cx| cx.open_with_system(&path)),
                )
            })
            .child(div().text_xs().text_color(Tone::Muted.hsla(cx)).child(hint))
    }
}

impl Render for PicturePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = cx.entity();
        let what = match &self.shown {
            Shown::Drawing(drawing) => What::Drawing(drawing.picture(window, cx)),
            Shown::File(file) => {
                What::Pixels(pictures::file(page.entity_id(), &file.path, cx), file.size)
            }
        };
        let sheet = Sheet {
            page,
            what: Some(what),
        };
        let let_go = cx.listener(|this, _: &gpui_kit::MouseUpEvent, _, _| this.held = None);
        let let_go_out = cx.listener(|this, _: &gpui_kit::MouseUpEvent, _, _| this.held = None);
        v_flex().size_full().child(self.bar(cx)).child(
            div()
                .id("diagram-window")
                .test_support()
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_hidden()
                .map(|d| {
                    if self.held.is_some() {
                        d.cursor_grabbing()
                    } else {
                        d.cursor_grab()
                    }
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                        // The panel would take the keyboard, and has nothing to type in.
                        window.prevent_default();
                        this.held = Some(ev.position);
                        cx.notify();
                    }),
                )
                .on_mouse_move(cx.listener(Self::moved))
                .on_mouse_up(MouseButton::Left, let_go)
                .on_mouse_up_out(MouseButton::Left, let_go_out)
                .on_scroll(cx.listener(Self::scrolled))
                .on_pinch(cx.listener(|this, ev: &PinchEvent, _, cx| {
                    this.zoom(1. + ev.delta.max(-0.9), Some(ev.position), cx);
                }))
                .child(sheet),
        )
    }
}

/// The picture at its place in the space it gets, laid out at its size.
struct Sheet {
    page: Entity<PicturePage>,
    what: Option<What>,
}

enum What {
    Drawing(Picture),
    Pixels(ImageSource, Pair),
}

impl Element for Sheet {
    type RequestLayoutState = ();
    type PrepaintState = Option<(Pixels, AnyElement)>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let what = self.what.take()?;
        let full = scale(window);
        let size = match &what {
            What::Drawing(p) => (p.width * full, p.height * full),
            What::Pixels(_, size) => *size,
        };
        let place = self.page.update(cx, |page, _| {
            page.window = bounds;
            page.picture = size;
            page.zoom.place(page.size(), page.picture)
        });
        let rem = px(REM * full * place.scale);
        let sheet = div().id("diagram-sheet").test_support().relative();
        let mut child = match what {
            What::Drawing(p) => sheet.w(unit(p.width)).h(unit(p.height)).children(p.parts),
            What::Pixels(source, (w, h)) => {
                let (w, h) = (px(w * place.scale), px(h * place.scale));
                let gone = || {
                    let said = t!("这张图读不出来", "This picture can't be read");
                    div().text_sm().child(said).into_any_element()
                };
                let image = img(source).w(w).h(h).object_fit(ObjectFit::Contain);
                sheet.w(w).h(h).child(image.with_fallback(gone))
            }
        }
        .into_any_element();
        window.with_rem_size(Some(rem), |window| {
            child.layout_as_root(AvailableSpace::min_size(), window, cx);
            let at = point(px(place.at.0), px(place.at.1));
            child.prepaint_at(bounds.origin + at, window, cx);
        });
        Some((rem, child))
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        (): &mut (),
        child: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some((rem, child)) = child {
            window.with_rem_size(Some(*rem), |window| child.paint(window, cx));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_picture_the_graphics_card_can_hold_is_shown_here() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, w, h| {
            let path = dir.path().join(name);
            let image = image::GrayImage::new(w, h);
            image
                .save_with_format(&path, image::ImageFormat::Png)
                .unwrap();
            PictureFile::read(&path)
        };
        assert_eq!(file("a.PNG", 30, 20).map(|f| f.size), Some((30., 20.)));
        assert_eq!(file("long.png", 1, 16_385), None);
        assert_eq!(file("a.txt", 30, 20), None);
        std::fs::write(dir.path().join("b.png"), "words").unwrap();
        assert_eq!(PictureFile::read(&dir.path().join("b.png")), None);
        assert_eq!(PictureFile::read(&dir.path().join("gone.png")), None);
    }
}
