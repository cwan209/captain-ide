//! `WKWebView`, which also remembers when the person last pressed something in it. `WebKit` calls a
//! click made by a script a click as well, and such a one must not open the browser. It also keeps a
//! chosen layout width while its room changes.

use std::cell::Cell;
use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2::{DefinedClass as _, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::NSEvent;
use objc2_foundation::{NSRect, NSSize};
use objc2_web_kit::{WKWebView, WKWebViewConfiguration};

/// From the press to the page's answer to it.
const FRESH: Duration = Duration::from_secs(1);

#[derive(Debug, Default)]
pub struct State {
    pressed: Cell<Option<Instant>>,
    /// How wide the page is laid out, when that is not the room it has.
    width: Cell<Option<f64>>,
}

define_class!(
    // SAFETY: `WKWebView` may be subclassed, and every override calls the original.
    #[unsafe(super(WKWebView))]
    #[thread_kind = MainThreadOnly]
    #[name = "QuollPageView"]
    #[ivars = State]
    #[derive(Debug)]
    pub struct PageView;

    impl PageView {
        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            self.press();
            // SAFETY: the signature of `NSResponder`.
            unsafe { msg_send![super(self), mouseUp: event] }
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            self.press();
            // SAFETY: the signature of `NSResponder`.
            unsafe { msg_send![super(self), keyDown: event] }
        }

        #[unsafe(method(setFrameSize:))]
        fn set_frame_size(&self, size: NSSize) {
            // SAFETY: the signature of `NSView`.
            let () = unsafe { msg_send![super(self), setFrameSize: size] };
            self.fit();
        }
    }
);

impl PageView {
    pub fn new(config: &WKWebViewConfiguration, mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(State::default());
        // SAFETY: the designated initializer of `WKWebView`.
        unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO, configuration: config] }
    }

    pub fn zoom(&self, times: f64) {
        if self.ivars().width.get().is_none() {
            self.scale(times);
        }
    }

    pub fn lay_out(&self, width: f64) {
        self.ivars().width.set(Some(width));
        self.fit();
    }

    fn fit(&self) {
        let room = self.frame().size.width;
        if let Some(width) = self.ivars().width.get()
            && width > 0.
            && room > 0.
        {
            self.scale(room / width);
        }
    }

    fn scale(&self, times: f64) {
        // SAFETY: a plain property, set on the main thread.
        unsafe {
            // Setting it lays the page out again, and every draw asks for it.
            if (self.pageZoom() - times).abs() > 1e-4 {
                self.setPageZoom(times);
            }
        }
    }

    fn press(&self) {
        self.ivars().pressed.set(Some(Instant::now()));
    }

    /// Whether the person pressed something just now. One press answers yes once.
    pub fn take_press(&self) -> bool {
        let pressed = self.ivars().pressed.take();
        pressed.is_some_and(|at| at.elapsed() < FRESH)
    }
}
