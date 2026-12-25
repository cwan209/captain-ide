//! `lesson.*`: what finished tasks taught. Who may do what is decided in core; [`reading`] reads
//! finished trees in the background, unless the person turned that off.

use std::sync::Arc;

use captain_core::domains::lessons::{KeepParams, LessonListParams, LessonRef};
use captain_protocol::{CaptainError, Role};

use super::git::worktrees::Worktrees;
use super::report::Report;
use crate::domain::{BoxFuture, Call, Domain, Registry};
use crate::runtime::Runtime;
use crate::store::Store;

pub(in crate::domains) mod asking;
mod distil;
pub mod giving;
mod picking;
mod reading;
mod scripts;
mod tidy;

use reading::Reading;

/// For tests: no model is there to pick lessons, so none is paid.
#[cfg(test)]
pub(crate) const LESSONS_WITHOUT_A_MODEL: [(&str, &str); 2] = [
    ("CAPTAIN_LESSONS", "1"),
    ("CAPTAIN_CLAUDE_PATH", "/nonexistent/claude"),
];

/// Whether this daemon has anything to do with lessons at all: test runs do not, unless they ask.
fn here(rt: &Runtime) -> bool {
    rt.config.flag("CAPTAIN_LESSONS")
}

#[derive(Debug)]
pub struct LessonBook {
    rt: Arc<Runtime>,
    store: Arc<Store>,
    worktrees: Arc<Worktrees>,
    report: Arc<Report>,
}

impl LessonBook {
    #[must_use]
    pub fn new(
        rt: &Arc<Runtime>,
        store: &Arc<Store>,
        worktrees: &Arc<Worktrees>,
        report: &Arc<Report>,
    ) -> Arc<Self> {
        Arc::new(Self {
            rt: Arc::clone(rt),
            store: Arc::clone(store),
            worktrees: Arc::clone(worktrees),
            report: Arc::clone(report),
        })
    }
}

impl Domain for LessonBook {
    fn name(&self) -> &'static str {
        "lessons"
    }

    fn register(self: Arc<Self>, reg: &mut Registry) -> Result<(), CaptainError> {
        let me = Arc::clone(&self);
        reg.sync("lesson.list", move |p: LessonListParams, call: &Call| {
            let mut found = me.store.query(|c| c.lesson_list(&p))?;
            // A possible script is for the person and Captain: a worker that read of one took it
            // for a rule of the repository (Mac mini 12/25).
            if (call.caller.run.as_ref()).is_some_and(|r| r.role != Role::Captain) {
                found.items.retain(|l| l.kind != "script");
            }
            Ok::<_, CaptainError>(found)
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
        if here(&self.rt) {
            let reading = Reading {
                rt: Arc::clone(&self.rt),
                store: Arc::clone(&self.store),
                worktrees: Arc::clone(&self.worktrees),
                report: Arc::clone(&self.report),
            };
            tokio::spawn(reading.run());
        }
        Box::pin(async { Ok(()) })
    }
}
