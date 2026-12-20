//! Which view shows which route. **Registration list**: each page line adds one match arm here,
//! `Route::X { .. } => crate::views::x::page(route, window, cx),`, kept in `Route` order. Until a
//! line registers, its routes show a placeholder.
//!
//! A page is any `Render` entity. It gets the route it was built for; a task page also follows
//! tab changes by observing `nav::navigator(cx)` (all of a task's tabs share one view, see
//! `Route::slot`). Data comes from `nav::store(cx)`, calls go through `Store::call`.

use gpui_kit::component::h_flex;
use gpui_kit::prelude::*;
use gpui_kit::{AnyView, App, SharedString, Window, div};

use super::routes::Route;
use crate::ui::tone::Tone;

/// The view for `route`'s slot.
pub fn page(route: &Route, window: &mut Window, cx: &mut App) -> AnyView {
    match route {
        Route::Archive => crate::views::archive::page::page(route, window, cx),
        Route::Home => crate::views::home::view::page(window, cx),
        Route::Artifacts => crate::views::artifacts::view::page(route, window, cx),
        Route::Connectors => crate::views::connectors::view::page(route, window, cx),
        Route::NewTask => crate::views::newtask::page::page(route, window, cx),
        Route::Tree { .. } => crate::views::tree::page::page(route, window, cx),
        Route::Wiki { .. } => crate::views::wiki::view::page(route, window, cx),
        Route::Settings => crate::views::settings::view::page(route, window, cx),
        // Line P replaces this with the task page.
        Route::Task { .. } => cx.new(|_| Placeholder(title(route).into())).into(),
    }
}

/// The left column (line H).
pub fn sidebar(_window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(crate::views::sidebar::view::Sidebar::new).into()
}

fn title(route: &Route) -> &'static str {
    match route {
        Route::Home => "主页",
        Route::Archive => "归档",
        Route::Artifacts => "Artifacts",
        Route::Connectors => "连接器",
        Route::NewTask => "新任务",
        Route::Settings => "设置",
        Route::Task { .. } => "任务",
        Route::Tree { .. } => "任务树",
        Route::Wiki { .. } => "Wiki",
    }
}

/// An empty page that says what will be here.
struct Placeholder(SharedString);

impl Render for Placeholder {
    fn render(&mut self, _: &mut Window, cx: &mut gpui_kit::Context<Self>) -> impl IntoElement {
        h_flex()
            .id("placeholder")
            .size_full()
            .justify_center()
            .text_color(Tone::Muted.hsla(cx))
            .child(div().child(self.0.clone()))
    }
}
