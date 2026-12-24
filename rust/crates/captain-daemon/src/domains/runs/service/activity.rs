//! What an agent works on right now (protocol 1.59), folded from its tool calls. A guess that is
//! wrong is worse than none: what does not show stays "working" (Luke 12/24).

use std::collections::HashMap;

use captain_adapters::ToolStep;
use captain_core::domains::run_activity::ActivityParams;
use captain_core::{Run, RunActivity, RunRole, RunState};

use super::{Runs, lock};

/// Agents read, build and commit between two edits: that long it is still the same work.
const HOLD_MS: i64 = 60_000;

/// What each run works on, and when a tool call last showed it.
pub(super) type Activities = HashMap<String, (RunActivity, i64)>;

/// `None`: the tools do not say.
fn after(was: Option<(RunActivity, i64)>, step: ToolStep, now: i64) -> Option<(RunActivity, i64)> {
    let held = was.filter(|(a, at)| match a {
        // Until something is changed or the tests pass.
        RunActivity::Debugging => true,
        RunActivity::Coding | RunActivity::Testing => now - at < HOLD_MS,
        RunActivity::Reading => false,
    });
    match step {
        ToolStep::Edit => Some((RunActivity::Coding, now)),
        ToolStep::TestsStart | ToolStep::TestsPass => Some((RunActivity::Testing, now)),
        ToolStep::TestsFail => Some((RunActivity::Debugging, now)),
        ToolStep::Read => held.or(Some((RunActivity::Reading, now))),
        ToolStep::Other => held,
    }
}

impl Runs {
    pub(super) fn note_step(&self, run: &Run, step: ToolStep) {
        // A verifier checks and Captain talks, whatever tools they use for it.
        if !matches!(run.role, RunRole::Worker | RunRole::Leader) {
            return;
        }
        let now = self.rt.clock.now_ms();
        let was = lock(&self.activities).get(&run.id).copied();
        self.set_activity(&run.id, after(was, step, now));
    }

    /// The turn ended.
    pub(super) fn no_activity(&self, run_id: &str) {
        self.set_activity(run_id, None);
    }

    fn set_activity(&self, run_id: &str, next: Option<(RunActivity, i64)>) {
        let was = {
            let mut all = lock(&self.activities);
            match next {
                Some(a) => all.insert(run_id.to_owned(), a),
                None => all.remove(run_id),
            }
        };
        let activity = next.map(|(a, _)| a);
        if was.map(|(a, _)| a) == activity {
            return;
        }
        let p = ActivityParams {
            id: run_id.to_owned(),
            activity,
        };
        if let Err(e) = self
            .store
            .command_as("system", |c, ctx| c.run_activity_changed(ctx, &p))
        {
            tracing::warn!(run_id, error = %e, "clients not told what the agent works on");
        }
    }

    /// `run` with what it works on, for clients.
    pub(super) fn with_activity(&self, mut run: Run) -> Run {
        if run.state == RunState::Working {
            run.activity = lock(&self.activities).get(&run.id).map(|(a, _)| *a);
        }
        run
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What it works on after each step, the steps being (seconds, step).
    fn shown(steps: &[(i64, ToolStep)]) -> Vec<Option<RunActivity>> {
        let mut now = None;
        let told = steps.iter().map(|&(at, step)| {
            now = after(now, step, at * 1000);
            now.map(|(a, _)| a)
        });
        told.collect()
    }

    #[test]
    fn a_failed_test_is_looked_into_until_something_changes() {
        use RunActivity::{Coding, Debugging, Testing};
        let steps = [
            (0, ToolStep::Edit),
            (1, ToolStep::TestsStart),
            (300, ToolStep::TestsFail),
            (301, ToolStep::Read),
            (900, ToolStep::Other),
            (901, ToolStep::Edit),
            (902, ToolStep::TestsStart),
            (903, ToolStep::TestsPass),
        ];
        let is = [
            Coding, Testing, Debugging, Debugging, Debugging, Coding, Testing, Testing,
        ];
        assert_eq!(shown(&steps), is.map(Some));
    }

    #[test]
    fn a_look_between_two_edits_is_still_writing_code() {
        use RunActivity::{Coding, Reading};
        let steps = [
            (0, ToolStep::Read),
            (5, ToolStep::Edit),
            (30, ToolStep::Read),
            (50, ToolStep::Edit),
            (100, ToolStep::Other),
            (120, ToolStep::Read),
        ];
        let is = [Reading, Coding, Coding, Coding, Coding, Reading];
        assert_eq!(shown(&steps), is.map(Some));
    }

    #[test]
    fn what_does_not_show_is_not_guessed() {
        assert_eq!(shown(&[(0, ToolStep::Other)]), [None]);
        let steps = [(0, ToolStep::Read), (1, ToolStep::Other)];
        assert_eq!(shown(&steps), [Some(RunActivity::Reading), None]);
        let steps = [(0, ToolStep::Edit), (70, ToolStep::Other)];
        assert_eq!(shown(&steps), [Some(RunActivity::Coding), None]);
    }
}
