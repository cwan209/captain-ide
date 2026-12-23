//! Compares the one rule for a task's next step (`next_step.rs`) with what the daemon does. Nothing
//! acts on the rule yet: each place that moves a task on says so just before it does
//! ([`Acting`]), and one line in the daemon's log says whether the rule would have done the same.
//! A second line says when the rule gave a step that nobody took for a while. Whether the places are
//! to ask the rule instead of deciding themselves depends on what these lines show (Luke 12/23).
//! For a start by the scheduler the two share `Scheduler::startable`, so agreement there says little.
//!
//! `grep '"next step' daemon.log`. On unless `CAPTAIN_NEXT_STEP_LOG=0`; off in test mode unless
//! `=1`.

use captain_protocol::CaptainError;

use super::Watchdog;
use super::next_step::{Look, Next};
use super::stalled::{Still, Why};
use crate::bus::{Bus, Subscription};

/// What the daemon does by itself to move a task on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    StartWorker,
    HandOver,
    Check,
}

/// The daemon is about to take this step.
#[derive(Debug)]
pub struct Acting {
    task: String,
    step: Step,
    /// Which code decided it.
    by: &'static str,
}

/// To be called right before the step, while the task is as the caller saw it, and without a lock
/// the rule needs.
pub fn acting(bus: &Bus, task: &str, step: Step, by: &'static str) {
    bus.emit(&Acting {
        task: task.to_owned(),
        step,
        by,
    });
}

fn same(rule: &Next, did: Step) -> bool {
    matches!(
        (rule, did),
        (Next::StartWorker, Step::StartWorker)
            | (Next::HandOver, Step::HandOver)
            | (Next::Check { .. }, Step::Check)
    )
}

impl Watchdog {
    pub(super) fn listen(self: &std::sync::Arc<Self>) -> Option<Subscription> {
        if !self.rt.config.flag("CAPTAIN_NEXT_STEP_LOG") {
            return None;
        }
        let me = std::sync::Arc::downgrade(self);
        Some(self.rt.bus.on(move |a: &Acting| {
            let Some(me) = me.upgrade() else { return };
            match me.rule_for(&a.task) {
                Ok(Some(rule)) => {
                    let agrees = same(&rule, a.step);
                    tracing::info!(task = a.task, did = ?a.step, by = a.by, ?rule, agrees, "next step");
                }
                // Deleted meanwhile.
                Ok(None) => {}
                Err(e) => tracing::info!(task = a.task, error = %e, "next step: could not ask the rule"),
            }
        }))
    }

    /// What the rule says is to be done with the task now.
    pub(super) fn rule_for(&self, task: &str) -> Result<Option<Next>, CaptainError> {
        // The scheduler is starting agents: that is one of the steps to compare.
        let waits = self.rt.run_control().start_waits(None);
        self.outside(waits, |c, out| {
            let look = Look::new(c, out)?;
            look.nodes.get(task).map(|n| look.next(n)).transpose()
        })
    }

    /// The rule gave a step a pass ago and nobody has taken it.
    pub(super) fn not_taken(&self, s: &Still) {
        let step = matches!(
            s.why,
            Why::NotStarted | Why::NotHandedOver | Why::NotChecked
        );
        if step && self.rt.config.flag("CAPTAIN_NEXT_STEP_LOG") {
            tracing::info!(task = s.task, rule = ?s.why, slow = s.slow, "next step: nobody took it");
        }
    }
}

#[cfg(test)]
#[path = "shadow_tests.rs"]
mod tests;
