//! `WKWebView`, which also remembers when the person last pressed something in it. `WebKit` calls a
//! click made by a script a click as well, and such a one must not open the browser.

use std::cell::Cell;
use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2::{DefinedClass as _, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::NSEvent;
use objc2_foundation::NSRect;
use objc2_web_kit::{WKWebView, WKWebViewConfiguration};

/// From the press to the page's answer to it.
const FRESH: Duration = Duration::from_secs(1);

#[derive(Debug, Default)]
pub struct Pressed(Cell<Option<Instant>>);

define_class!(
    // SAFETY: `WKWebView` may be subclassed, and every override calls the original.
    #[unsafe(super(WKWebView))]
    #[thread_kind = MainThreadOnly]
    #[name = "QuollPageView"]
    #[ivars = Pressed]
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
    }
);

impl PageView {
    pub fn new(config: &WKWebViewConfiguration, mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Pressed::default());
        // SAFETY: the designated initializer of `WKWebView`.
        unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO, configuration: config] }
    }

    fn press(&self) {
        self.ivars().0.set(Some(Instant::now()));
    }

    /// Whether the person pressed something just now. One press answers yes once.
    pub fn take_press(&self) -> bool {
        let pressed = self.ivars().0.take();
        pressed.is_some_and(|at| at.elapsed() < FRESH)
    }
}
