//! The pictures of [`super::shots`] on the 产出 page, large: what was made, before any word.

use std::path::PathBuf;
use std::time::SystemTime;

use captain_client::{CallOptions, Env};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, AsyncApp, Entity, Global, ObjectFit, SharedString, TestSupportExt as _, div,
    img, px,
};

use super::shots::{self, Shot, Shots};
use crate::store::Store;
use crate::store::model::ago;
use crate::ui::open_path;
use crate::ui::paths::{PathRef, Target};
use crate::ui::tone::Tone;
use crate::{t, tf};

/// Both stand side by side in the page's width.
const HEIGHT: f32 = 340.;

/// Another home than the app's own, in tests.
#[derive(Debug)]
pub struct Home(pub PathBuf);

impl Global for Home {}

pub async fn read(store: &Entity<Store>, task: &str, cx: &mut AsyncApp) -> Shots {
    let (home, tasks) = cx.update(|cx| {
        let home = cx.try_global::<Home>().map(|h| h.0.clone());
        let home = home.unwrap_or_else(|| Env::from_process().captain_home());
        (home, shots::tasks(store.read(cx).data(), task))
    });
    let mut runs = Vec::new();
    for task in tasks {
        let c = shots::runs_call(&task);
        let list = cx.update(|cx| {
            let store = store.read(cx);
            store.call(c.method, &c.params, &CallOptions::default(), cx)
        });
        runs.extend(list.await.map(|l| shots::runs(&l)).unwrap_or_default());
    }
    let read = async move { shots::read(&home, &runs) };
    cx.background_spawn(read).await
}

pub fn show(s: &Shots, cx: &App) -> Option<AnyElement> {
    let last = [&s.desktop, &s.phone].into_iter().flatten();
    let at = last.map(|s| s.at).max()?;
    let since = SystemTime::now().duration_since(at).unwrap_or_default();
    let when = ago(i64::try_from(since.as_secs()).unwrap_or(i64::MAX));
    let pictures = h_flex()
        .items_start()
        .gap_3()
        .children(s.desktop.as_ref().map(|s| {
            let name = t!("电脑上的样子", "On a computer");
            picture("result-shot-desktop", name, s, cx).flex_1()
        }))
        .children(s.phone.as_ref().map(|s| {
            let name = t!("手机上的样子", "On a phone");
            #[allow(clippy::cast_precision_loss)] // pixels of a picture
            let shape = s.width as f32 / s.height as f32;
            picture("result-shot-phone", name, s, cx)
                .flex_none()
                .w(px(HEIGHT * shape))
        }));
    // It is a picture, and the page may have changed since.
    let note = tf!("agent 截的图，{when}", "Pictures by the agent, {when}");
    let shown = v_flex()
        .gap_1()
        .child(pictures)
        .child(div().text_xs().text_color(Tone::Muted.hsla(cx)).child(note));
    Some(shown.into_any_element())
}

fn picture(
    id: &'static str,
    name: &'static str,
    s: &Shot,
    cx: &App,
) -> impl Styled + IntoElement + use<> {
    let path = s.file.to_string_lossy().into_owned();
    div()
        .id(id)
        .test_support()
        .aria_label(SharedString::from(name))
        .min_w_0()
        .h(px(HEIGHT))
        .rounded_md()
        .border_1()
        .border_color(Tone::Border.hsla(cx))
        .overflow_hidden()
        .cursor_pointer()
        .on_click(move |_, _, cx| {
            let path = path.clone();
            let target = Target::File(vec![PathRef { path, line: None }]);
            open_path::look(target, Vec::new(), cx).detach();
        })
        .child(img(s.file.clone()).size_full().object_fit(ObjectFit::Cover))
}
