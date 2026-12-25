//! The page as a view of the system's `WebKit`, placed among the window's elements by GPUI.
//!
//! Every `unsafe` of the crate is below here. All of it runs on the main thread, which the types make
//! sure of (`MainThreadMarker`); the calls are plain Objective-C messages with the arguments their
//! declarations ask for.
#![allow(unsafe_code)]

mod delegate;
mod picture;
mod view;

use std::cell::RefCell;
use std::fmt::Write as _;
use std::path::Path;
use std::ptr::NonNull;
use std::rc::Rc;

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
    WKAudiovisualMediaTypes, WKContentRuleList, WKContentRuleListStore, WKContentWorld,
    WKUserScript, WKUserScriptInjectionTime, WKWebViewConfiguration, WKWebsiteDataStore,
};

use crate::Event;
use crate::fence::{HOST, SCHEME, rules};
use crate::folder::Folder;
use crate::pick;
use delegate::Delegate;
pub use picture::picture;
use view::PageView;

/// A page in a window. Gone from the window, and its process with it, when dropped.
pub struct WebPage {
    native: NativeView,
    sheet: Sheet,
}

const SIGKILL: i32 = 9;

unsafe extern "C" {
    fn kill(process: i32, signal: i32) -> i32;
}

/// The page itself, wherever it is shown.
struct Sheet {
    view: Retained<PageView>,
    /// The view holds it weakly.
    delegate: Retained<Delegate>,
    at: Rc<RefCell<At>>,
}

/// Where the page is, or will be once the content rules stand.
struct At {
    /// Its address without a place in it.
    file: String,
    url: Retained<NSURL>,
    loading: bool,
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
        let (sheet, events) = Sheet::open(file, mtm)?;
        let ptr = NonNull::from(&*sheet.view).cast();
        // SAFETY: a live view that is in no window; only GPUI moves it from here on.
        let native = unsafe { NativeView::new(ptr, window, cx) }.map_err(|e| format!("{e:#}"))?;
        Ok((Self { native, sheet }, events))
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
        self.sheet.view.zoom(times.into());
    }

    /// Lays the page out `width` points wide, whatever room it has, and scales it to fit. It then
    /// takes no size from [`Self::zoom`].
    pub fn width(&self, width: u32) {
        self.sheet.view.lay_out(width.into());
    }

    /// While on, a click says which element it is on ([`Event::Picked`]) and does nothing in the page.
    pub fn pick(&self, on: bool) {
        self.sheet.view.pick(on);
    }

    /// Goes to `place` in the page (`#home`), without reading the file again.
    pub fn go(&self, place: &str) {
        self.sheet.go(place);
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
        self.sheet
            .view
            .setAppearance(NSAppearance::appearanceNamed(name).as_deref());
    }

    /// Reads the file again.
    pub fn reload(&self) {
        // Loading the address again would only go to its place in the page as it is. Before the first
        // load there is nothing to do.
        // SAFETY: see the module's comment.
        unsafe { self.sheet.view.reload() };
    }
}

impl Drop for Sheet {
    /// `WebKit` asks a page's process to end, and a script that never returns does not hear it: the
    /// process would keep a processor busy until the app quits (seen 12/26).
    fn drop(&mut self) {
        // SAFETY: the getter is called only when it is there, and returns a `pid_t`. Each page has a
        // process of its own; 0 before it has one.
        unsafe {
            let there: bool =
                msg_send![&*self.view, respondsToSelector: sel!(_webProcessIdentifier)];
            let process: i32 = if there {
                msg_send![&*self.view, _webProcessIdentifier]
            } else {
                0
            };
            if process > 0 {
                kill(process, SIGKILL);
            }
        }
    }
}

impl Sheet {
    /// It begins to load by itself once the content rules stand.
    fn open(file: &Path, mtm: MainThreadMarker) -> Result<(Self, Receiver<Event>), String> {
        let (folder, name) = Folder::of(file).ok_or("no such file")?;
        let file = address(&name);
        let url = parsed(&file).ok_or("the file's name makes no address")?;
        let (tell, events) = async_channel::unbounded();
        let delegate = Delegate::new(folder, tell.clone(), mtm);
        let view = make_view(&delegate, mtm)?;
        view.listen(tell);
        let at = Rc::new(RefCell::new(At {
            file,
            url,
            loading: false,
        }));
        let sheet = Self { view, delegate, at };
        sheet.fence_then_load(mtm)?;
        Ok((sheet, events))
    }

    fn go(&self, place: &str) {
        let mut at = self.at.borrow_mut();
        let Some(url) = parsed(&format!("{}{}", at.file, fragment(place))) else {
            return;
        };
        at.url = url.clone();
        // The page may have gone elsewhere by itself, so only `WebKit` knows where it is.
        // SAFETY: see the module's comment.
        let loading = at.loading && unsafe { self.view.URL() }.as_deref() != Some(&*url);
        // `WebKit` may ask the delegate at once.
        drop(at);
        if loading {
            load(&self.view, &url);
        }
    }

    /// Nothing is loaded before the content rules stand: without them the page could reach this
    /// machine.
    fn fence_then_load(&self, mtm: MainThreadMarker) -> Result<(), String> {
        // SAFETY: see the module's comment.
        let store = unsafe { WKContentRuleListStore::defaultStore(mtm) }
            .ok_or("no place for the content rules")?;
        let (view, at) = (self.view.clone(), self.at.clone());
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
            let url = {
                let mut at = at.borrow_mut();
                at.loading = true;
                at.url.clone()
            };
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

/// The world of [`pick::SCRIPT`]. `WebKit` gives the same one for the same name.
fn own_world(mtm: MainThreadMarker) -> Retained<WKContentWorld> {
    // SAFETY: see the module's comment.
    unsafe { WKContentWorld::worldWithName(&NSString::from_str(pick::NAME), mtm) }
}

/// Lets [`pick::SCRIPT`] tell the delegate about a click.
fn hear_picks(config: &WKWebViewConfiguration, delegate: &Delegate, mtm: MainThreadMarker) {
    let world = own_world(mtm);
    // SAFETY: see the module's comment.
    unsafe {
        let script = WKUserScript::initWithSource_injectionTime_forMainFrameOnly_inContentWorld(
            WKUserScript::alloc(mtm),
            &NSString::from_str(pick::SCRIPT),
            WKUserScriptInjectionTime::AtDocumentStart,
            true,
            &world,
        );
        let controller = config.userContentController();
        controller.addUserScript(&script);
        controller.addScriptMessageHandler_contentWorld_name(
            ProtocolObject::from_ref(delegate),
            &world,
            &NSString::from_str(pick::NAME),
        );
    }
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
        hear_picks(&config, delegate, mtm);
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
fn address(name: &str) -> String {
    format!("{SCHEME}://{HOST}/{}", encoded(name, b"/-_.~"))
}

/// `#home` or `home` as the end of an address. What is encoded already stays as it is.
fn fragment(place: &str) -> String {
    match place.strip_prefix('#').unwrap_or(place) {
        // Without the `#` the file would be read again.
        "" => "#".to_owned(),
        place => format!("#{}", encoded(place, b"/-_.~?=&!:,;+%")),
    }
}

fn encoded(text: &str, kept: &[u8]) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || kept.contains(&byte) {
            out.push(byte.into());
        } else {
            // Writing to a string never fails.
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn parsed(url: &str) -> Option<Retained<NSURL>> {
    NSURL::URLWithString(&NSString::from_str(url))
}
