//! The app shell: routes and navigation ([`routes`], `nav`), the window frame (`frame`) and the
//! page registration list (`pages`). `captain-desktop --panes [RUN_ID…]` keeps G0's terminal-grid
//! window as a debugging entry.

pub mod args;
pub mod routes;

pub mod closed;
pub mod dock;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod frame;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod main_window;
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
pub mod permission;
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
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod window_keys;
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
    let app = gpui_kit::application().with_assets(gpui_kit::assets::Assets);
    app.on_reopen(main_window::show);
    app.run(|cx| {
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
        cx.set_global(crate::views::home::beside_width::File(
            crate::views::home::beside_width::path(&env.captain_home()),
        ));
        cx.set_global(crate::views::plan::split::Split::kept_in(
            &env.captain_home(),
        ));
        cx.set_global(crate::views::code::review::Drafts::load(
            crate::views::code::review::Drafts::path(&env.captain_home()),
        ));
        let side = crate::views::task::side_width::path(&env.captain_home());
        cx.set_global(crate::views::task::side_width::File(side));
        crate::views::problems::shelf::install(&env.captain_home(), cx);
        crate::ui::draft::install(&env.captain_home(), cx);
        crate::views::code::half::take_in(cx);
        let list = crate::views::code::test_files::path(&env.captain_home());
        cx.set_global(crate::views::code::test_files::HideTests::kept_in(list));
        let split = crate::views::code::list_size::path(&env.captain_home());
        cx.set_global(crate::views::code::list_edge::ListSize::kept_in(split));
        cx.set_global(closed::File(closed::path(&env.captain_home())));
        nav::install(|cx| crate::store::Store::live(env, cx), cx);
        shell::install(cx);
        notify::start(cx);
        main_window::install(place_file, cx);
    });
}
