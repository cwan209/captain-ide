//! The app shell: routes and navigation ([`routes`], `nav`), the window frame (`frame`) and the
//! page registration list (`pages`). `captain-desktop --panes [RUN_ID…]` keeps G0's terminal-grid
//! window as a debugging entry.

pub mod routes;

pub mod dock;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod frame;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod nav;
pub mod notes;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod notify;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod pages;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod panes;

#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "--panes") {
        return panes::main(&args[1..]);
    }
    open_main_window();
    std::process::ExitCode::SUCCESS
}

#[cfg(any(target_os = "macos", captain_desktop_linux))]
fn open_main_window() {
    use gpui_kit::{AppContext as _, TitlebarOptions, WindowBounds, WindowOptions, px, size};

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);
            let env = captain_client::Env::from_process();
            nav::install(|cx| crate::store::Store::live(env, cx), cx);
            notify::start(cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::centered(None, size(px(1280.), px(820.)), cx)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Captain".into()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| frame::Frame::new(window, cx))
            })
            .detach();
        });
}
