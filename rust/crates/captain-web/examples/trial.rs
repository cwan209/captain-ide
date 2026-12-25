//! Trial host, not for main: a page inside a scrolling column, with things drawn over it, driven by
//! lines on stdin. Every answer is one line on stdout.
//!
//! cargo run -p captain-web --example trial -- <page.html> [root]
#![allow(unsafe_code, missing_docs, clippy::all, clippy::pedantic, clippy::unwrap_used, clippy::expect_used, clippy::print_stdout, clippy::print_stderr)]

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    mac::main();
}

#[cfg(target_os = "macos")]
mod mac {
    use captain_web::WebPage;
    use gpui_kit::*;
    use objc2::msg_send;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType, NSView};
    use objc2_foundation::{NSPoint, NSString};
    use std::io::BufRead as _;
    use std::path::PathBuf;

    actions!(trial, [ShowTab, Kept]);

    struct Host {
        page: Option<WebPage>,
        file: PathBuf,
        root: Option<PathBuf>,
        height: f32,
        menu: bool,
        shown: bool,
        full: bool,
        menu_clicks: u32,
        scroll: ScrollHandle,
        heard: Vec<String>,
        focus: FocusHandle,
    }

    impl Host {
        fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
            match WebPage::open(&self.file, self.root.as_deref(), window, cx) {
                Ok((page, events)) => {
                    page.keep_key::<ShowTab>();
                    self.page = Some(page);
                    cx.spawn(async move |_, _| {
                        while let Ok(e) = events.recv().await {
                            println!("event {e:?}");
                        }
                    })
                    .detach();
                }
                Err(e) => println!("open failed: {e}"),
            }
        }

        fn line(&mut self, line: &str, window: &mut Window, cx: &mut Context<Self>) {
            let (cmd, rest) = line.split_once(' ').unwrap_or((line, ""));
            let n: Vec<f64> = rest.split(' ').filter_map(|w| w.parse().ok()).collect();
            let on = rest == "on";
            match cmd {
                "js" => {
                    if let Some(p) = &self.page {
                        p.eval(rest, |v| println!("js {v}"));
                    }
                }
                "menu" => self.menu = on,
                "show" => self.shown = on,
                "full" => self.full = on,
                "drop" => self.page = None,
                "open" => {
                    if !rest.is_empty() {
                        self.file = rest.into();
                    }
                    self.page = None;
                    self.open(window, cx);
                }
                "reload" => self.page.as_ref().unwrap().reload(),
                "dark" => self.page.as_ref().unwrap().dark(on),
                "zoom" => self.page.as_ref().unwrap().zoom(n[0] as f32),
                "height" => self.height = n[0] as f32,
                "focus" => match rest {
                    "page" => window.focus(&self.page.as_ref().unwrap().focus_handle(cx), cx),
                    _ => window.focus(&self.focus.clone(), cx),
                },
                // x y from the window's top left, in points.
                "click" => self.click(n[0], n[1]),
                "wheel" => self.wheel(n[0], n[1], n[2]),
                "key" => self.key(rest),
                "state" => println!(
                    "state outer={:?} heard={:?} menu_clicks={} window={}",
                    self.scroll.offset(),
                    self.heard,
                    self.menu_clicks,
                    self.window_number()
                ),
                _ => println!("? {cmd}"),
            }
            cx.notify();
        }

        fn ns_window(&self) -> Retained<AnyObject> {
            let view = self.page.as_ref().unwrap().raw();
            unsafe { msg_send![view, window] }
        }

        fn window_number(&self) -> isize {
            if self.page.is_none() {
                return 0;
            }
            unsafe { msg_send![&*self.ns_window(), windowNumber] }
        }

        fn at(&self, x: f64, y: f64) -> NSPoint {
            let content: Retained<NSView> = unsafe { msg_send![&*self.ns_window(), contentView] };
            NSPoint::new(x, content.frame().size.height - y)
        }

        fn click(&self, x: f64, y: f64) {
            let (window, at, number) = (self.ns_window(), self.at(x, y), self.window_number());
            // After this update: the window calls back into the app.
            later(move || {
                for kind in [NSEventType::LeftMouseDown, NSEventType::LeftMouseUp] {
                    let ev = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                        kind, at, NSEventModifierFlags::empty(), 0., number, None, 0, 1, 1.);
                    let _: () = unsafe { msg_send![&*window, sendEvent: &*ev.unwrap()] };
                }
                println!("clicked");
            });
        }

        fn wheel(&self, x: f64, y: f64, dy: f64) {
            use objc2_core_graphics::{CGEvent, CGScrollEventUnit};
            let (window, at) = (self.ns_window(), self.at(x, y));
            later(move || {
                let cg = CGEvent::new_scroll_wheel_event2(None, CGScrollEventUnit::Pixel, 1, dy as i32, 0, 0).unwrap();
                let ev = NSEvent::eventWithCGEvent(&cg).unwrap();
                let content: Retained<NSView> = unsafe { msg_send![&*window, contentView] };
                let hit = content.hitTest(at);
                println!("wheel to {:?}", hit.as_ref().map(|v| v.class().name().to_string_lossy().into_owned()));
                if let Some(v) = hit {
                    let _: () = unsafe { msg_send![&*v, scrollWheel: &*ev] };
                }
            });
        }

        /// `key <char> <mac key code> [cmd]`
        fn key(&self, rest: &str) {
            let w: Vec<String> = rest.split(' ').map(str::to_owned).collect();
            let (window, number) = (self.ns_window(), self.window_number());
            later(move || {
                let flags = if w.get(2).is_some_and(|c| c == "cmd") { NSEventModifierFlags::Command } else { NSEventModifierFlags::empty() };
                let s = NSString::from_str(&w[0]);
                for kind in [NSEventType::KeyDown, NSEventType::KeyUp] {
                    let ev = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
                        kind, NSPoint::ZERO, flags, 0., number, None, &s, &s, false, w[1].parse().unwrap()).unwrap();
                    let taken: bool = if kind == NSEventType::KeyDown && !flags.is_empty() {
                        unsafe { msg_send![&*window, performKeyEquivalent: &*ev] }
                    } else { false };
                    if !taken {
                        let _: () = unsafe { msg_send![&*window, sendEvent: &*ev] };
                    }
                }
                println!("pressed");
            });
        }
    }

    /// Runs on the main queue, outside any GPUI update.
    fn later(f: impl FnOnce() + 'static) {
        struct Main<T>(T);
        unsafe impl<T> Send for Main<T> {}
        impl<T: FnOnce()> Main<T> {
            fn run(self) { (self.0)() }
        }
        let f = Main(f);
        block_main(move || f.run());
    }

    fn block_main(f: impl FnOnce() + Send + 'static) {
        let f = std::cell::Cell::new(Some(f));
        let block = block2::RcBlock::new(move |_: *mut AnyObject| if let Some(f) = f.take() { f() });
        unsafe {
            let _: *mut AnyObject = msg_send![objc2::class!(NSTimer), scheduledTimerWithTimeInterval: 0.01f64, repeats: false, block: &*block];
        }
    }

    impl Render for Host {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let page = self.page.as_ref().filter(|_| self.shown).map(|p| p.element());
            let row = |i: usize| div().h(px(40.)).child(format!("GPUI row {i}"));
            let height = if self.full { f32::from(window.viewport_size().height) - 80. } else { self.height };
            div()
                .size_full()
                .bg(rgb(0x20242a))
                .text_color(rgb(0xe8e8e8))
                .track_focus(&self.focus)
                .on_action(cx.listener(|t, _: &ShowTab, _, _| t.heard.push("cmd-2".into())))
                .on_action(cx.listener(|t, _: &Kept, _, _| t.heard.push("cmd-j".into())))
                .on_key_down(cx.listener(|t, e: &KeyDownEvent, _, _| t.heard.push(e.keystroke.key.clone())))
                .child(
                    div()
                        .id("column")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .px(px(40.))
                        .children((0..4).map(row))
                        .child(div().h(px(height)).w_full().rounded(px(8.)).overflow_hidden().border_1().border_color(rgb(0x606060)).children(page))
                        .children((4..40).map(row)),
                )
                .when(self.menu, |d| {
                    d.child(deferred(
                        div().id("over").absolute().top(px(120.)).left(px(20.)).w(px(260.)).p_4().rounded_lg().shadow_xl().occlude()
                            .bg(rgb(0x3e7bfa)).child("A menu half over the page")
                            .on_click(cx.listener(|t, _, _, cx| { t.menu_clicks += 1; cx.notify(); })),
                    ))
                })
        }
    }

    pub fn main() {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let file = PathBuf::from(args.first().expect("a page"));
        let root = args.get(1).map(PathBuf::from);
        gpui_kit::application().run(move |cx: &mut App| {
            cx.bind_keys([KeyBinding::new("cmd-2", ShowTab, None), KeyBinding::new("cmd-j", Kept, None)]);
            let options = WindowOptions { focus: false, ..Default::default() };
            let window = cx
                .open_window(options, |window, cx| {
                    cx.new(|cx| {
                        let mut host = Host {
                            page: None, file, root, height: 500., menu: false, shown: true, full: false, menu_clicks: 0,
                            scroll: ScrollHandle::new(), heard: Vec::new(), focus: cx.focus_handle(),
                        };
                        host.open(window, cx);
                        host
                    })
                })
                .unwrap();
            let (tx, rx) = async_channel::unbounded();
            std::thread::spawn(move || {
                for line in std::io::stdin().lock().lines() {
                    if tx.send_blocking(line.unwrap()).is_err() { break; }
                }
            });
            cx.spawn(async move |cx| {
                while let Ok(line) = rx.recv().await {
                    println!("> {line}");
                    if line == "quit" { break; }
                    window.update(cx, |h, w, cx| h.line(&line, w, cx)).ok();
                }
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    }
}
