//! `lesson.*`: what finished tasks taught. Who may do what is decided in core; [`reading`] reads
//! finished trees in the background, once the person turned that on.

use std::sync::Arc;

use captain_core::domains::lessons::{KeepParams, LessonListParams, LessonRef};
use captain_protocol::CaptainError;

use super::git::worktrees::Worktrees;
use crate::domain::{BoxFuture, Call, Domain, Registry};
use crate::runtime::Runtime;
use crate::store::Store;

mod distil;
pub mod giving;
mod reading;

use reading::Reading;

#[derive(Debug)]
pub struct LessonBook {
    rt: Arc<Runtime>,
    store: Arc<Store>,
    worktrees: Arc<Worktrees>,
}

impl LessonBook {
    #[must_use]
    pub fn new(rt: &Arc<Runtime>, store: &Arc<Store>, worktrees: &Arc<Worktrees>) -> Arc<Self> {
        Arc::new(Self {
            rt: Arc::clone(rt),
            store: Arc::clone(store),
            worktrees: Arc::clone(worktrees),
        })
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

    fn start(self: Arc<Self>) -> BoxFuture<'static, Result<(), CaptainError>> {
        if self.rt.config.flag("CAPTAIN_LESSONS") {
            let (rt, store) = (Arc::clone(&self.rt), Arc::clone(&self.store));
            tokio::spawn(Reading::new(rt, store, Arc::clone(&self.worktrees)).run());
        }
        Box::pin(async { Ok(()) })
    }
}
