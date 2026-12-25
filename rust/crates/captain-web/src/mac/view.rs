//! `WKWebView`, which also remembers when the person last pressed something in it. `WebKit` calls a
//! click made by a script a click as well, and such a one must not open the browser. It also keeps a
//! chosen layout width while its room changes, and tells where in the page it is.

use std::cell::{Cell, OnceCell};
use std::ffi::c_void;
use std::ptr;
use std::time::{Duration, Instant};

use async_channel::Sender;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{DefinedClass as _, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::NSEvent;
use objc2_foundation::{NSRect, NSSize, NSString};
use objc2_web_kit::{WKWebView, WKWebViewConfiguration};

use super::own_world;
use crate::Event;
use crate::pick::switch;

/// The property of `WKWebView` that changes with every place in the page.
const ADDRESS: &str = "URL";
/// From the press to the page's answer to it.
const FRESH: Duration = Duration::from_secs(1);

#[derive(Debug, Default)]
pub struct State {
    pressed: Cell<Option<Instant>>,
    /// How wide the page is laid out, when that is not the room it has.
    width: Cell<Option<f64>>,
    tell: OnceCell<Sender<Event>>,
    picking: Cell<bool>,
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

        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn changed(
            &self,
            key: Option<&NSString>,
            of: Option<&AnyObject>,
            change: Option<&AnyObject>,
            context: *mut c_void,
        ) {
            if key.is_some_and(|k| k.to_string() == ADDRESS) {
                self.tell_place();
                return;
            }
            // SAFETY: the signature of `NSObject`; what else is observed is `WebKit`'s own.
            unsafe {
                let () = msg_send![super(self), observeValueForKeyPath: key, ofObject: of, change: change,
                    context: context];
            }
        }
    }
);

impl PageView {
    pub fn new(config: &WKWebViewConfiguration, mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(State::default());
        // SAFETY: the designated initializer of `WKWebView`.
        unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO, configuration: config] }
    }

    /// Tells `tell` each time the page is at another place. Once per view: it observes itself, so the
    /// observing ends with it.
    pub fn listen(&self, tell: Sender<Event>) {
        if self.ivars().tell.set(tell).is_err() {
            return;
        }
        // SAFETY: the signature of `NSObject`; no options, and the context is not used.
        unsafe {
            let () = msg_send![self, addObserver: self, forKeyPath: &*NSString::from_str(ADDRESS),
                options: 0usize, context: ptr::null_mut::<c_void>()];
        }
    }

    fn tell_place(&self) {
        // SAFETY: a plain property, read on the main thread.
        let Some(url) = (unsafe { self.URL() }) else {
            return;
        };
        let place = url.fragment().filter(|f| !f.is_empty()).map(|f| {
            let plain = f.stringByRemovingPercentEncoding();
            format!("#{}", plain.unwrap_or(f))
        });
        if let Some(tell) = self.ivars().tell.get() {
            // Nobody listens any more once the page is closed.
            let _ = tell.try_send(Event::At(place.unwrap_or_default()));
        }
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

    pub fn pick(&self, on: bool) {
        self.ivars().picking.set(on);
        self.keep_picking();
    }

    pub fn picking(&self) -> bool {
        self.ivars().picking.get()
    }

    /// Tells the page as it is now. A page read again begins with picking off.
    pub fn keep_picking(&self) {
        let script = NSString::from_str(&switch(self.picking()));
        // SAFETY: a script of ours in the world of ours; no answer is wanted.
        unsafe {
            self.evaluateJavaScript_inFrame_inContentWorld_completionHandler(
                &script,
                None,
                &own_world(self.mtm()),
                None,
            );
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
