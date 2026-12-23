//! The app shell: routes and navigation ([`routes`], `nav`), the window frame (`frame`) and the
//! page registration list (`pages`). `captain-desktop --panes [RUN_ID…]` keeps G0's terminal-grid
//! window as a debugging entry.

pub mod args;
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
pub mod palette;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod panes;
pub mod recent;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod safe_mode;
pub mod search;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod shell;
pub mod sidebar_width;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod strip;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod tab_keys;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod task_keys;
pub mod window_state;

#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub fn main(args: &[String]) -> std::process::ExitCode {
    if let args::Launch::Panes(rest) = args::parse(args) {
        return panes::main(&rest);
    }
    open_main_window();
    std::process::ExitCode::SUCCESS
}

#[cfg(any(target_os = "macos", captain_desktop_linux))]
fn open_main_window() {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::Duration;

    use gpui_kit::component::TitleBar;
    use gpui_kit::{
        AppContext as _, Bounds, Task, TitlebarOptions, WindowBounds, WindowOptions, point, px,
        size,
    };

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);
            crate::ui::launch::install(cx);
            let env = captain_client::Env::from_process();
            let place_file = window_state::path(&env.captain_home());
            crate::ui::appearance::install(crate::ui::appearance::path(&env.captain_home()), cx);
            crate::ui::text_size::install(crate::ui::text_size::path(&env.captain_home()), cx);
            crate::ui::language::install(crate::ui::language::path(&env.captain_home()), cx);
            crate::ui::markdown::install(cx);
            cx.set_global(sidebar_width::File(sidebar_width::path(
                &env.captain_home(),
            )));
            cx.set_global(crate::views::home::shell_place::File(
                crate::views::home::shell_place::path(&env.captain_home()),
            ));
            cx.set_global(crate::views::code::review::Drafts::load(
                crate::views::code::review::Drafts::path(&env.captain_home()),
            ));
            crate::views::problems::shelf::install(&env.captain_home(), cx);
            crate::ui::draft::install(&env.captain_home(), cx);
            crate::views::code::half::take_in(cx);
            nav::install(|cx| crate::store::Store::live(env, cx), cx);
            shell::install(cx);
            notify::start(cx);
            let bounds = window_state::load(&place_file).map_or_else(
                || WindowBounds::centered(None, size(px(1280.), px(820.)), cx),
                |p| {
                    WindowBounds::Windowed(Bounds::new(
                        point(px(p.x), px(p.y)),
                        size(px(p.width), px(p.height)),
                    ))
                },
            );
            let options = WindowOptions {
                window_bounds: Some(bounds),
                // One title bar: the frame draws it, macOS adds only the traffic lights.
                titlebar: Some(TitlebarOptions {
                    title: Some("Captain".into()),
                    ..TitleBar::title_bar_options()
                }),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| {
                    // Saved half a second after the last move or resize, not on every frame of a drag.
                    let pending: Rc<RefCell<Task<()>>> = Rc::new(RefCell::new(Task::ready(())));
                    cx.observe_window_bounds(window, move |_, window, cx| {
                        let b = window.bounds();
                        let p = window_state::Placement {
                            x: f32::from(b.origin.x),
                            y: f32::from(b.origin.y),
                            width: f32::from(b.size.width),
                            height: f32::from(b.size.height),
                        };
                        let file = place_file.clone();
                        *pending.borrow_mut() = cx.spawn(async move |_, cx| {
                            cx.background_executor()
                                .timer(Duration::from_millis(500))
                                .await;
                            window_state::save(&file, p);
                        });
                    })
                    .detach();
                    cx.observe_window_appearance(window, |_, window, cx| {
                        crate::ui::appearance::system_changed(window, cx);
                    })
                    .detach();
                    frame::Frame::new(window, cx)
                })
            })
            .detach();
        });
}
