//! `lesson.*`: what finished tasks taught. Who may do what is decided in core.

use std::sync::Arc;

use captain_core::domains::lessons::{KeepParams, LessonListParams, LessonRef};
use captain_protocol::CaptainError;

use crate::domain::{Call, Domain, Registry};
use crate::store::Store;

#[derive(Debug)]
pub struct LessonBook {
    store: Arc<Store>,
}

impl LessonBook {
    #[must_use]
    pub fn new(store: Arc<Store>) -> Arc<Self> {
        Arc::new(Self { store })
    }
}

impl Domain for LessonBook {
    fn name(&self) -> &'static str {
        "lessons"
    }

    fn register(self: Arc<Self>, reg: &mut Registry) -> Result<(), CaptainError> {
        let me = Arc::clone(&self);
        reg.sync("lesson.list", move |p: LessonListParams, _: &Call| {
            me.store.query(|c| c.lesson_list(&p))
        })?;
        let me = Arc::clone(&self);
        reg.sync("lesson.keep", move |p: KeepParams, call: &Call| {
            me.store.command(call, |c, ctx| c.lesson_keep(ctx, &p))
        })?;
        reg.sync("lesson.drop", move |p: LessonRef, call: &Call| {
            self.store.command(call, |c, ctx| c.lesson_drop(ctx, &p))
        })
    }
}
