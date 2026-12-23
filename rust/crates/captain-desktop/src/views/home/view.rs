//! Home: Captain's panel. What waits on the person stands in the tray beside it, which the frame
//! opens here by itself (`views::asks::tray`). The task list is the sidebar's alone: Home showed
//! the same tasks again (Luke 12/21, "左边和右边不是一样的吗").

use gpui_kit::prelude::*;
use gpui_kit::{AnyView, App, Entity, Window, div};

use crate::views::captain::view::CaptainPanel;

/// The page for `Route::Home`.
pub fn page(window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| Home {
        captain: cx.new(|cx| CaptainPanel::new(window, cx)),
    })
    .into()
}

#[allow(missing_debug_implementations)] // holds entities
pub struct Home {
    captain: Entity<CaptainPanel>,
}

impl Render for Home {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.captain.clone())
    }
}
