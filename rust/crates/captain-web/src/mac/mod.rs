//! The page as a view of the system's `WebKit`, placed among the window's elements by GPUI.
//!
//! Every `unsafe` of the crate is below here. All of it runs on the main thread, which the types make
//! sure of (`MainThreadMarker`); the calls are plain Objective-C messages with the arguments their
//! declarations ask for.
#![allow(unsafe_code)]

mod delegate;
mod view;

use std::fmt::Write as _;
use std::path::Path;
use std::ptr::NonNull;

use async_channel::Receiver;
use block2::RcBlock;
use gpui_kit::{Action, App, FocusHandle, Focusable as _, NativeView, Window};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{MainThreadMarker, MainThreadOnly as _, msg_send, sel};
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization as _, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
};
use objc2_foundation::{NSError, NSString, NSURL, NSURLRequest};
use objc2_web_kit::{
    WKAudiovisualMediaTypes, WKContentRuleList, WKContentRuleListStore, WKUserScript,
    WKUserScriptInjectionTime, WKWebViewConfiguration, WKWebsiteDataStore,
};

use crate::Event;
use crate::fence::{HOST, SCHEME, rules};
use crate::folder::Folder;
use delegate::Delegate;
use view::PageView;

/// A page in a window. Gone from the window, and its process with it, when dropped.
pub struct WebPage {
    native: NativeView,
    view: Retained<PageView>,
    /// The view holds it weakly.
    delegate: Retained<Delegate>,
    url: Retained<NSURL>,
}

impl std::fmt::Debug for WebPage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebPage").finish_non_exhaustive()
    }
}

impl WebPage {
    /// Shows `file`. Its folder is all it may read.
    ///
    /// # Errors
    ///
    /// Why there is no view, to tell the person.
    pub fn open(
        file: &Path,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<(Self, Receiver<Event>), String> {
        let mtm = MainThreadMarker::new().ok_or("not on the main thread")?;
        let (folder, name) = Folder::of(file).ok_or("no such file")?;
        let url = address(&name).ok_or("the file's name makes no address")?;
        let (tell, events) = async_channel::unbounded();
        let delegate = Delegate::new(folder, tell, mtm);
        let view = make_view(&delegate, mtm)?;
        let ptr = NonNull::from(&*view).cast();
        // SAFETY: a live view that is in no window; only GPUI moves it from here on.
        let native = unsafe { NativeView::new(ptr, window, cx) }.map_err(|e| format!("{e:#}"))?;
        let page = Self {
            native,
            view,
            delegate,
            url,
        };
        page.fence_then_load(mtm)?;
        Ok((page, events))
    }

    /// The element that shows it.
    #[must_use]
    pub fn element(&self) -> NativeView {
        self.native.clone()
    }

    #[must_use]
    pub fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.native.focus_handle(cx)
    }

    /// The app's key for `A` works while the page has the keyboard, whatever the page does with it.
    pub fn keep_key<A: Action>(&self) {
        self.native.reserve_action::<A>();
    }

    /// Text and all else this many times its size.
    pub fn zoom(&self, times: f32) {
        // SAFETY: see the module's comment.
        unsafe { self.view.setPageZoom(times.into()) };
    }

    /// Whether a page that has dark colours of its own shows them.
    pub fn dark(&self, dark: bool) {
        // SAFETY: both names are constants of `AppKit`.
        let name = unsafe {
            if dark {
                NSAppearanceNameDarkAqua
            } else {
                NSAppearanceNameAqua
            }
        };
        self.view
            .setAppearance(NSAppearance::appearanceNamed(name).as_deref());
    }

    /// Reads the file again.
    pub fn reload(&self) {
        load(&self.view, &self.url);
    }

    /// Nothing is loaded before the content rules stand: without them the page could reach this
    /// machine.
    fn fence_then_load(&self, mtm: MainThreadMarker) -> Result<(), String> {
        // SAFETY: see the module's comment.
        let store = unsafe { WKContentRuleListStore::defaultStore(mtm) }
            .ok_or("no place for the content rules")?;
        let (view, url) = (self.view.clone(), self.url.clone());
        let delegate = self.delegate.clone();
        let ready = RcBlock::new(move |list: *mut WKContentRuleList, error: *mut NSError| {
            // SAFETY: `WebKit` passes live objects or null, on the main thread.
            let (list, error) = unsafe { (list.as_ref(), error.as_ref()) };
            let Some(list) = list else {
                let why = error.map_or_else(String::new, |e| e.localizedDescription().to_string());
                delegate.tell(Event::Failed(why));
                return;
            };
            // SAFETY: see the module's comment.
            unsafe {
                let controller = view.configuration().userContentController();
                controller.addContentRuleList(list);
            }
            load(&view, &url);
        });
        // SAFETY: the block takes what this method hands over, and the store keeps it.
        unsafe {
            store.compileContentRuleListForIdentifier_encodedContentRuleList_completionHandler(
                Some(&NSString::from_str("quoll-page")),
                Some(&NSString::from_str(&rules())),
                Some(&ready),
            );
        }
        Ok(())
    }
}

/// The second lock on WebRTC, in every frame before the page's own scripts.
const NO_PEERS: &str = "for (const name of ['RTCPeerConnection', 'webkitRTCPeerConnection'])
  Object.defineProperty(globalThis, name, {value: undefined, writable: false, configurable: false});";

/// Turns WebRTC off: neither the content rules nor the policy cover it, and it reaches any port of
/// this machine (tried 12/25). The switch is not in the public headers, so a system without it shows
/// no page.
fn no_peers(config: &WKWebViewConfiguration, mtm: MainThreadMarker) -> Result<(), String> {
    // SAFETY: the setter is called only when it is there, and takes one BOOL.
    unsafe {
        let preferences = config.preferences();
        let there: bool =
            msg_send![&*preferences, respondsToSelector: sel!(_setPeerConnectionEnabled:)];
        if !there {
            return Err("WebRTC cannot be turned off here".to_owned());
        }
        let () = msg_send![&*preferences, _setPeerConnectionEnabled: false];
        let script = WKUserScript::initWithSource_injectionTime_forMainFrameOnly(
            WKUserScript::alloc(mtm),
            &NSString::from_str(NO_PEERS),
            WKUserScriptInjectionTime::AtDocumentStart,
            false,
        );
        config.userContentController().addUserScript(&script);
    }
    Ok(())
}

fn make_view(
    delegate: &Retained<Delegate>,
    mtm: MainThreadMarker,
) -> Result<Retained<PageView>, String> {
    // SAFETY: see the module's comment.
    unsafe {
        let config = WKWebViewConfiguration::new(mtm);
        config.setWebsiteDataStore(&WKWebsiteDataStore::nonPersistentDataStore(mtm));
        config.setMediaTypesRequiringUserActionForPlayback(WKAudiovisualMediaTypes::All);
        config.setAllowsAirPlayForMediaPlayback(false);
        let files = ProtocolObject::from_ref(&**delegate);
        config.setURLSchemeHandler_forURLScheme(Some(files), &NSString::from_str(SCHEME));
        no_peers(&config, mtm)?;
        let view = PageView::new(&config, mtm);
        view.setNavigationDelegate(Some(ProtocolObject::from_ref(&**delegate)));
        view.setAllowsLinkPreview(false);
        delegate.watch(&view);
        Ok(view)
    }
}

fn load(view: &PageView, url: &NSURL) {
    // SAFETY: see the module's comment.
    unsafe {
        view.loadRequest(&NSURLRequest::requestWithURL(url));
    }
}

/// The page's address, its name encoded.
fn address(name: &str) -> Option<Retained<NSURL>> {
    let mut url = format!("{SCHEME}://{HOST}/");
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() || b"/-_.~".contains(&byte) {
            url.push(byte.into());
        } else {
            // Writing to a string never fails.
            let _ = write!(url, "%{byte:02X}");
        }
    }
    NSURL::URLWithString(&NSString::from_str(&url))
}
