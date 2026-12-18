//! In-process notifications between domains and to the server (TECH_DESIGN §4.4). Reverse
//! dependencies (runs → orchestration, runs → clients) go through here instead of direct calls.
//!
//! Delivery is synchronous, in the publisher's thread and in publish order, as in TS: a listener
//! sees every message and nothing is dropped. Listeners must not block; one that has real work to
//! do forwards the message into its own channel.

use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock, Weak};

type Listener = Arc<dyn Fn(&dyn Any) + Send + Sync>;
type Table = RwLock<HashMap<TypeId, Vec<(u64, Listener)>>>;

#[derive(Default)]
pub struct Bus {
    listeners: Arc<Table>,
    next_id: AtomicU64,
}

impl std::fmt::Debug for Bus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Bus").finish_non_exhaustive()
    }
}

/// Unsubscribes when dropped. Keep it for as long as the listener should hear messages.
#[must_use = "dropping the subscription unsubscribes at once"]
pub struct Subscription {
    table: Weak<Table>,
    type_id: TypeId,
    id: u64,
}

impl std::fmt::Debug for Subscription {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Subscription")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        if let Some(table) = self.table.upgrade() {
            let mut t = table
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(list) = t.get_mut(&self.type_id) {
                list.retain(|(id, _)| *id != self.id);
            }
        }
    }
}

impl Bus {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn on<T: Any + Send + Sync>(
        &self,
        listener: impl Fn(&T) + Send + Sync + 'static,
    ) -> Subscription {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let erased: Listener = Arc::new(move |msg: &dyn Any| {
            if let Some(m) = msg.downcast_ref::<T>() {
                listener(m);
            }
        });
        let type_id = TypeId::of::<T>();
        self.listeners
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(type_id)
            .or_default()
            .push((id, erased));
        Subscription {
            table: Arc::downgrade(&self.listeners),
            type_id,
            id,
        }
    }

    pub fn emit<T: Any + Send + Sync>(&self, msg: &T) {
        // Copy the list first: a listener may subscribe or unsubscribe while it runs.
        let list: Vec<Listener> = self
            .listeners
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&TypeId::of::<T>())
            .map(|l| l.iter().map(|(_, f)| Arc::clone(f)).collect())
            .unwrap_or_default();
        for f in list {
            // One failing listener must not stop the others or the emitter.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(msg)));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    #[derive(Debug, PartialEq)]
    struct Ping(u32);
    struct Other;

    #[test]
    fn delivers_by_type_in_order_until_dropped() {
        let bus = Bus::new();
        let got = Arc::new(Mutex::new(Vec::new()));
        let g = Arc::clone(&got);
        let sub = bus.on(move |p: &Ping| g.lock().unwrap().push(p.0));
        bus.emit(&Ping(1));
        bus.emit(&Other);
        bus.emit(&Ping(2));
        drop(sub);
        bus.emit(&Ping(3));
        assert_eq!(*got.lock().unwrap(), vec![1, 2]);
    }

    #[test]
    fn a_panicking_listener_does_not_stop_others() {
        let bus = Bus::new();
        let got = Arc::new(Mutex::new(0));
        #[allow(clippy::panic)]
        let _a = bus.on(|_: &Ping| panic!("boom"));
        let g = Arc::clone(&got);
        let _b = bus.on(move |_: &Ping| *g.lock().unwrap() += 1);
        bus.emit(&Ping(1));
        assert_eq!(*got.lock().unwrap(), 1);
    }
}
