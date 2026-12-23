//! Posts what `notes` finds as system notifications, follows a click on one, and keeps the Dock
//! badge at the needs-you count, from the store's pushes (nothing polls).

use gpui_kit::{
    App, AppContext as _, Context, Entity, Global, SharedString, Subscription, SystemNotification,
};

use super::{dock, nav, notes};
use crate::store::model::Data;

pub struct Notifier {
    seen: Data,
    badge: Option<String>,
    _sub: Subscription,
}

impl std::fmt::Debug for Notifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Notifier")
            .field("badge", &self.badge)
            .finish_non_exhaustive()
    }
}

impl Notifier {
    fn update(&mut self, cx: &mut Context<Self>) {
        let now = nav::store(cx).read(cx).data().clone();
        if !self.seen.loaded && now.loaded {
            if let Some(file) = cx.try_global::<super::closed::File>() {
                file.write();
            }
            super::permission::look(cx);
            // Told while the app was closed; from here on the app shows them.
            for tag in notes::told_while_closed(&now) {
                cx.dismiss_system_notification(&tag).detach();
            }
        }
        for note in notes::changes(&self.seen, &now) {
            cx.show_system_notification(SystemNotification {
                tag: SharedString::from(note.tag),
                title: SharedString::from(note.title),
                body: SharedString::from(note.body),
                actions: Vec::new(),
            });
        }
        for tag in notes::settled(&self.seen, &now) {
            cx.dismiss_system_notification(&tag).detach();
        }
        let badge = notes::badge(&now);
        if badge != self.badge {
            dock::set_badge(badge.as_deref());
            self.badge = badge;
        }
        self.seen = now;
    }
}

/// Held as a global so the notifier lives as long as the app.
struct Running {
    _notifier: Entity<Notifier>,
}

impl Global for Running {}

/// Starts watching the store. Call after `nav::install`.
pub fn start(cx: &mut App) -> Entity<Notifier> {
    let store = nav::store(cx);
    cx.on_system_notification_response(|r, cx| {
        // Spawned: gpui calls this outside an update, so what it changes would show only with the
        // next event.
        cx.spawn(async move |cx| {
            cx.update(|cx| {
                cx.activate(true);
                let to = notes::target(&r.tag, nav::store(cx).read(cx).data());
                nav::unless_asking(cx, move |cx| nav::go(to, cx));
            });
        })
        .detach();
    });
    let notifier = cx.new(|cx| Notifier {
        seen: Data::default(),
        badge: None,
        _sub: cx.observe(&store, |this: &mut Notifier, _, cx| this.update(cx)),
    });
    cx.set_global(Running {
        _notifier: notifier.clone(),
    });
    notifier
}
