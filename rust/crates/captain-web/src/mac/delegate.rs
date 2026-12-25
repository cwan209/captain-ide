//! What `WebKit` asks while a page is shown: its files, and where it may go.

use std::cell::OnceCell;

use async_channel::Sender;
use block2::DynBlock;
use objc2::rc::{Retained, Weak};
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{
    AnyThread as _, DefinedClass as _, MainThreadMarker, MainThreadOnly, define_class, msg_send,
};
use objc2_foundation::{
    NSData, NSDictionary, NSError, NSHTTPURLResponse, NSString, NSURLErrorCancelled,
    NSURLErrorDomain, NSURLErrorFileDoesNotExist, NSURLRequest,
};
use objc2_web_kit::{
    WKNavigation, WKNavigationAction, WKNavigationActionPolicy, WKNavigationDelegate,
    WKNavigationType, WKScriptMessage, WKScriptMessageHandler, WKURLSchemeHandler, WKURLSchemeTask,
    WKUserContentController, WKWebView,
};

use super::view::PageView;
use crate::Event;
use crate::fence::{POLICY, is_link, is_own};
use crate::folder::Folder;
use crate::pick::Pick;

#[derive(Debug)]
pub struct State {
    folder: Folder,
    tell: Sender<Event>,
    view: OnceCell<Weak<PageView>>,
}

define_class!(
    // SAFETY: `NSObject` asks nothing of its subclasses.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "QuollPageDelegate"]
    #[ivars = State]
    #[derive(Debug)]
    pub struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl WKURLSchemeHandler for Delegate {
        #[unsafe(method(webView:startURLSchemeTask:))]
        fn start(&self, _: &WKWebView, task: &ProtocolObject<dyn WKURLSchemeTask>) {
            // SAFETY: answered at once, so the task was not stopped before.
            unsafe { self.answer(task) }
        }

        #[unsafe(method(webView:stopURLSchemeTask:))]
        fn stop(&self, _: &WKWebView, _: &ProtocolObject<dyn WKURLSchemeTask>) {}
    }

    unsafe impl WKScriptMessageHandler for Delegate {
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        fn heard(&self, _: &WKUserContentController, message: &WKScriptMessage) {
            // SAFETY: a plain getter of an object `WebKit` just passed.
            let said = unsafe { message.body() }.downcast::<NSString>();
            let picking = self.view().is_some_and(|v| v.picking());
            // The press is used up: the page may not open a link with it.
            if picking
                && self.pressed()
                && let Some(pick) = said.ok().and_then(|s| Pick::read(&s.to_string()))
            {
                self.tell(Event::Picked(pick));
            }
        }
    }

    unsafe impl WKNavigationDelegate for Delegate {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn decide(
            &self,
            _: &WKWebView,
            action: &WKNavigationAction,
            answer: &DynBlock<dyn Fn(WKNavigationActionPolicy)>,
        ) {
            answer.call((if self.may_go(action) {
                WKNavigationActionPolicy::Allow
            } else {
                WKNavigationActionPolicy::Cancel
            },));
        }

        #[unsafe(method(webView:didCommitNavigation:))]
        fn began(&self, _: &WKWebView, _: Option<&WKNavigation>) {
            self.tell(Event::Shown);
            if let Some(view) = self.view() {
                view.keep_picking();
            }
        }

        #[unsafe(method(webView:didFinishNavigation:))]
        fn finished(&self, _: &WKWebView, _: Option<&WKNavigation>) {
            self.tell(Event::Loaded);
        }

        #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
        fn never_came(&self, _: &WKWebView, _: Option<&WKNavigation>, error: &NSError) {
            self.failed(error);
        }

        #[unsafe(method(webView:didFailNavigation:withError:))]
        fn broke_off(&self, _: &WKWebView, _: Option<&WKNavigation>, error: &NSError) {
            self.failed(error);
        }

        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn died(&self, _: &WKWebView) {
            self.tell(Event::Failed(String::new()));
        }
    }
);

impl Delegate {
    pub fn new(folder: Folder, tell: Sender<Event>, mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(State {
            folder,
            tell,
            view: OnceCell::new(),
        });
        // SAFETY: `NSObject`'s initializer.
        unsafe { msg_send![super(this), init] }
    }

    /// The view whose links it judges.
    pub fn watch(&self, view: &Retained<PageView>) {
        let _ = self.ivars().view.set(Weak::from_retained(view));
    }

    pub fn tell(&self, event: Event) {
        // Nobody listens any more once the page is closed.
        let _ = self.ivars().tell.try_send(event);
    }

    fn failed(&self, error: &NSError) {
        // Going elsewhere before the page was there, or a link we did not follow.
        if error.code() != NSURLErrorCancelled {
            self.tell(Event::Failed(error.localizedDescription().to_string()));
        }
    }

    /// The page goes only to its own files; a link that leads elsewhere is told to the app. Frames in
    /// the page are held by the policy and the content rules.
    fn may_go(&self, action: &WKNavigationAction) -> bool {
        // SAFETY: plain getters of an object `WebKit` just passed.
        let (url, kind, frame, download) = unsafe {
            (
                address_of(&action.request()),
                action.navigationType(),
                action.targetFrame(),
                action.shouldPerformDownload(),
            )
        };
        if download {
            return false;
        }
        // No frame: a link meant for a new window.
        // SAFETY: as above.
        let main = frame.as_ref().is_none_or(|f| unsafe { f.isMainFrame() });
        if frame.is_some() && (!main || is_own(&url)) {
            return true;
        }
        let clicked = kind == WKNavigationType::LinkActivated;
        if clicked && is_link(&url) && self.pressed() {
            self.tell(Event::Link(url));
        }
        false
    }

    fn view(&self) -> Option<Retained<PageView>> {
        self.ivars().view.get().and_then(Weak::load)
    }

    fn pressed(&self) -> bool {
        self.view().is_some_and(|v| v.take_press())
    }

    /// # Safety
    ///
    /// The task must not have been stopped.
    unsafe fn answer(&self, task: &ProtocolObject<dyn WKURLSchemeTask>) {
        // SAFETY: the caller's promise; the calls come in the order `WebKit` asks for.
        unsafe {
            let request = task.request();
            let url = request.URL();
            let path = url.as_ref().and_then(|u| u.path());
            let own = is_own(&address_of(&request));
            let served = path
                .filter(|_| own)
                .and_then(|p| self.ivars().folder.serve(&p.to_string()));
            let response = served.as_ref().zip(url).and_then(|(served, url)| {
                NSHTTPURLResponse::initWithURL_statusCode_HTTPVersion_headerFields(
                    NSHTTPURLResponse::alloc(),
                    &url,
                    200,
                    Some(&NSString::from_str("HTTP/1.1")),
                    Some(&headers(served.kind, served.bytes.len())),
                )
            });
            match served.zip(response) {
                Some((served, response)) => {
                    task.didReceiveResponse(&response);
                    task.didReceiveData(&NSData::with_bytes(&served.bytes));
                    task.didFinish();
                }
                None => task
                    .didFailWithError(&NSError::new(NSURLErrorFileDoesNotExist, NSURLErrorDomain)),
            }
        }
    }
}

fn address_of(request: &NSURLRequest) -> String {
    let text = request.URL().and_then(|u| u.absoluteString());
    text.map_or_else(String::new, |t| t.to_string())
}

fn headers(kind: &str, length: usize) -> Retained<NSDictionary<NSString, NSString>> {
    let kind = if kind.starts_with("text/") {
        format!("{kind}; charset=utf-8")
    } else {
        kind.to_owned()
    };
    let length = length.to_string();
    let pairs = [
        ("Content-Type", kind.as_str()),
        ("Content-Length", &length),
        ("Content-Security-Policy", POLICY),
        ("X-Content-Type-Options", "nosniff"),
        ("Referrer-Policy", "no-referrer"),
        ("Cache-Control", "no-store"),
    ];
    let names = pairs.map(|(name, _)| NSString::from_str(name));
    let values = pairs.map(|(_, value)| NSString::from_str(value));
    NSDictionary::from_retained_objects(&names.each_ref().map(|n| &**n), &values)
}
