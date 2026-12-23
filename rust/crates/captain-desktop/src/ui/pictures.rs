//! The pictures of one text, read when it is first drawn and let go with it. The app's own cache
//! keeps every picture by its path until the app quits: a screenshot an agent took again showed the
//! old one, and each frame of an animation stayed in memory (1 GB for 20 seconds, 12/23).

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::{
    App, Entity, EntityId, Global, ImageSource, Resource, RetainAllImageCache, SharedUri,
};

/// What a text has read. A text view keeps asking through the source it was last drawn with, so
/// what is behind it changes, not it.
struct Pictures(Entity<RetainAllImageCache>);

#[derive(Default)]
struct Held(HashMap<EntityId, Entity<Pictures>>);

impl Global for Held {}

/// Gives `text` pictures of its own, for as long as it lives.
pub fn hold<T: 'static>(text: &Entity<T>, cx: &mut App) {
    let id = text.entity_id();
    let pictures = cx.new(|cx| Pictures(RetainAllImageCache::new(cx)));
    cx.default_global::<Held>().0.insert(id, pictures);
    cx.observe_release(text, move |_, cx| {
        cx.update_global(|held: &mut Held, _| held.0.remove(&id));
    })
    .detach();
}

/// Lets go of what a text out of sight has read: it is read again when the text is drawn next.
pub fn drop_read(text: EntityId, cx: &mut App) {
    if let Some(held) = held(text, cx) {
        held.update(cx, |held, cx| {
            if !held.0.read(cx).is_empty() {
                held.0 = RetainAllImageCache::new(cx);
            }
        });
    }
}

fn held(text: EntityId, cx: &App) -> Option<Entity<Pictures>> {
    cx.try_global::<Held>()?.0.get(&text).cloned()
}

/// `source` with its files read into what [`hold`] gave the text. Not `Div::image_cache`: a text
/// view asks for its pictures while it is measured, when no cache is set.
pub fn own(
    text: EntityId,
    source: impl Fn(&SharedUri) -> ImageSource + Send + Sync + 'static,
    cx: &App,
) -> impl Fn(&SharedUri) -> ImageSource + Send + Sync + 'static {
    let held = held(text, cx);
    move |uri| through(held.as_ref(), source(uri))
}

/// The picture at `path`, read into what [`hold`] gave the text.
#[must_use]
pub fn file(text: EntityId, path: &Path, cx: &App) -> ImageSource {
    let file = Resource::Path(path.into());
    through(held(text, cx).as_ref(), ImageSource::Resource(file))
}

fn through(held: Option<&Entity<Pictures>>, source: ImageSource) -> ImageSource {
    match (source, held.cloned()) {
        (ImageSource::Resource(file), Some(held)) => {
            ImageSource::Custom(Arc::new(move |window, cx| {
                let read = held.read(cx).0.clone();
                read.update(cx, |read, cx| read.load(&file, window, cx))
            }))
        }
        (other, _) => other,
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use gpui_kit::{Context, Empty, TestAppContext, Window};

    use super::*;

    fn draw(path: &Path, shade: u8) {
        image::GrayImage::from_pixel(2, 2, image::Luma([shade]))
            .save(path)
            .unwrap();
    }

    /// Draws the picture of a text and keeps its first byte.
    struct View {
        text: EntityId,
        path: PathBuf,
        shade: Option<u8>,
    }

    impl Render for View {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            if let ImageSource::Custom(read) = file(self.text, &self.path, cx) {
                let image = read(window, cx).map(Result::unwrap);
                self.shade = image.map(|i| i.as_bytes(0).unwrap()[0]);
            }
            Empty
        }
    }

    fn shade(text: EntityId, path: &Path, cx: &mut TestAppContext) -> Option<u8> {
        let path = path.to_owned();
        let shade = None;
        let (view, cx) = cx.add_window_view(|_, _| View { text, path, shade });
        for _ in 0..2 {
            cx.run_until_parked();
            view.update(cx, |_, cx| cx.notify());
        }
        cx.run_until_parked();
        view.read_with(cx, |v, _| v.shade)
    }

    #[gpui_kit::test]
    fn a_picture_drawn_again_shows_in_the_next_text_and_after_a_rest(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shot.png");
        let text = |cx: &mut TestAppContext| {
            cx.update(|cx| {
                let text = cx.new(|_| ());
                hold(&text, cx);
                text
            })
        };
        draw(&path, 10);
        let old = text(cx);
        assert_eq!(shade(old.entity_id(), &path, cx), Some(10));
        draw(&path, 200);
        let new = text(cx);
        assert_eq!(shade(new.entity_id(), &path, cx), Some(200));
        assert_eq!(
            shade(old.entity_id(), &path, cx),
            Some(10),
            "as it was then"
        );
        cx.update(|cx| drop_read(old.entity_id(), cx));
        assert_eq!(shade(old.entity_id(), &path, cx), Some(200));
        let id = new.entity_id();
        cx.update(|_| drop(new));
        cx.run_until_parked();
        assert!(cx.update(|cx| held(id, cx)).is_none());
    }
}
