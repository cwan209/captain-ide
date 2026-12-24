//! Which view shows which route. **Registration list**: each page line adds one match arm here,
//! `Route::X { .. } => crate::views::x::page(route, window, cx),`, kept in `Route` order. Every
//! route has its page now, so the match has no fallback: a new route must be registered here.
//!
//! A page is any `Render` entity. It gets the route it was built for; a task page also follows
//! tab changes by observing `nav::navigator(cx)` (all of a task's tabs share one view, see
//! `Route::slot`). Data comes from `nav::store(cx)`, calls go through `Store::call`.

use gpui_kit::prelude::*;
use gpui_kit::{AnyView, App, Window};

use super::routes::Route;

/// The view for `route`'s slot.
pub fn page(route: &Route, window: &mut Window, cx: &mut App) -> AnyView {
    match route {
        Route::Archive => crate::views::archive::page::page(route, window, cx),
        Route::Home => crate::views::home::view::page(window, cx),
        Route::Artifacts => crate::views::artifacts::view::page(route, window, cx),
        Route::Connectors => crate::views::connectors::view::page(route, window, cx),
        Route::Lessons => crate::views::lessons::view::page(window, cx),
        Route::NeedsYou => crate::views::asks::page::page(window, cx),
        Route::NewTask => crate::views::newtask::page::page(route, window, cx),
        Route::Problems => crate::views::problems::page::page(window, cx),
        Route::Reader { .. } => crate::views::reader::page::page(route, window, cx),
        Route::Task { .. } => crate::views::task::page::page(route, window, cx),
        Route::Wiki { .. } => crate::views::wiki::view::page(route, window, cx),
        Route::Settings => crate::views::settings::view::page(route, window, cx),
    }
}

/// The left column (line H).
pub fn sidebar(_window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(crate::views::sidebar::view::Sidebar::new).into()
}
