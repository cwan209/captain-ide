//! The pages of a mockup as small pictures on its card: the person sees the look before they open
//! anything. Until a picture is there, or where there is none, the page is a button with its name.

use std::path::PathBuf;
use std::sync::Arc;

use captain_client::CallOptions;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Image, ObjectFit, SharedString, Task, TestSupportExt as _, img, px,
};
use serde_json::json;

use super::mockup::{Page, shown};
use super::page::PlanPage;
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::views::web::view::picture;

/// The first screen of a page on a computer, and how large the card shows it.
const SCREEN: (u32, u32) = (1280, 800);
const WIDE: u32 = 240;
const HIGH: u32 = 150;

/// The pictures of one mockup.
#[derive(Default)]
#[allow(missing_debug_implementations)] // holds a task
pub(super) struct Small {
    /// The hash of its file.
    of: Option<String>,
    /// By the page's address.
    pictures: Vec<(String, Arc<Image>)>,
    /// Takes them one after the other: each opens a page of its own.
    work: Option<Task<()>>,
}

impl PlanPage {
    /// Pictures of the mockup that the plan has now.
    pub(super) fn take_pictures(&mut self, cx: &mut Context<Self>) {
        let Some(m) = shown(&self.data) else { return };
        if self.small.of == m.hash {
            return;
        }
        let pages: Vec<String> = m.pages.iter().map(|p| p.at.clone()).collect();
        let params = json!({"id": self.data.root_id, "hash": m.hash});
        self.small = Small {
            of: m.hash.clone(),
            ..Small::default()
        };
        let store = self.store.read(cx);
        let reply = store.call("plan.mockupFile", &params, &CallOptions::default(), cx);
        self.small.work = Some(cx.spawn(async move |this, cx| {
            // Without the file the names stay; a click on one says what is wrong.
            let Ok(answer) = reply.await else { return };
            let Some(file) = answer["path"].as_str().map(PathBuf::from) else {
                return;
            };
            for at in pages {
                let taken = cx.update(|cx| picture(file.clone(), at.clone(), SCREEN, WIDE, cx));
                let Some(image) = taken.await else { continue };
                if this
                    .update(cx, |p, cx| p.keep_picture(at, image, cx))
                    .is_err()
                {
                    return;
                }
            }
        }));
    }

    pub(super) fn keep_picture(&mut self, at: String, image: Arc<Image>, cx: &mut Context<Self>) {
        self.small.pictures.push((at, image));
        cx.notify();
    }

    /// The pages side by side; a click opens one.
    pub(super) fn mockup_pages(&self, pages: Vec<Page>, cx: &mut Context<Self>) -> AnyElement {
        let pages: Vec<_> = (pages.into_iter().enumerate())
            .map(|(i, page)| self.mockup_page(i, page, cx))
            .collect();
        h_flex()
            .flex_wrap()
            .items_end()
            .gap_3()
            .children(pages)
            .into_any_element()
    }

    fn mockup_page(&self, i: usize, page: Page, cx: &mut Context<Self>) -> AnyElement {
        let id = SharedString::from(format!("plan-mockup-{i}"));
        let Page { title, at } = page;
        let picture = self.small.pictures.iter().find(|(of, _)| *of == at);
        let Some((_, picture)) = picture else {
            return parts::secondary(id, title, cx)
                .on_click(cx.listener(move |p, _, _, cx| p.look_at(&at, cx)))
                .into_any_element();
        };
        #[allow(clippy::cast_precision_loss)] // 240 and 150
        let image = img(picture.clone())
            .w(px(WIDE as f32))
            .h(px(HIGH as f32))
            .object_fit(ObjectFit::Cover);
        v_flex()
            .id(id)
            .test_support()
            .gap_1()
            .cursor_pointer()
            .child(
                v_flex()
                    .id(SharedString::from(format!("plan-mockup-picture-{i}")))
                    .test_support()
                    .rounded_md()
                    .overflow_hidden()
                    .border_1()
                    .border_color(Tone::Border.hsla(cx))
                    .hover(|s| s.opacity(0.85))
                    .child(image),
            )
            .child(v_flex().text_sm().child(title))
            .on_click(cx.listener(move |p, _, _, cx| p.look_at(&at, cx)))
            .into_any_element()
    }
}
