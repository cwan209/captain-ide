//! Keeps [`Data::between`]: the tasks that nobody has been at for only a moment. A check ends and
//! its worker is not started yet, a part is done and its leader has not heard of it: for up to 25
//! seconds the sidebar said "Not running" or "Say what is missing" and was wrong (a round with real
//! Claude, 12/25). Until it has lasted, such a task still counts as in work.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

#[cfg(any(target_os = "macos", captain_desktop_linux))]
use gpui_kit::{Context, Entity, Subscription, Task};

#[cfg(any(target_os = "macos", captain_desktop_linux))]
use crate::store::Store;
use crate::store::model::Data;
use crate::views::status::{Status, live};

const MOMENT: Duration = Duration::from_secs(30);

#[derive(Debug, Default)]
struct Steps {
    /// The tasks in work at the last look, and whether an agent of their own ran.
    at_work: HashMap<String, bool>,
    /// Since when nobody is at them.
    since: HashMap<String, Instant>,
}

impl Steps {
    fn look(&mut self, d: &Data, now: Instant) -> HashSet<String> {
        let was = std::mem::take(&mut self.at_work);
        let since = std::mem::take(&mut self.since);
        for n in &d.nodes {
            if !matches!(n.display_state.as_str(), "running" | "todo" | "verify") {
                continue;
            }
            let runs = d.run_of(n).is_some_and(live);
            match Status::now(d, n) {
                Status::Idle => {
                    let began = since.get(&n.id).copied().or_else(|| {
                        // Its agent is gone: somebody stopped it, and that shows at once.
                        let stopped = *was.get(&n.id)? && !runs;
                        (!stopped).then_some(now)
                    });
                    if let Some(at) = began.filter(|at| now.duration_since(*at) < MOMENT) {
                        self.since.insert(n.id.clone(), at);
                    }
                }
                Status::Running | Status::Verifying => {
                    self.at_work.insert(n.id.clone(), runs);
                }
                _ => {}
            }
        }
        self.since.keys().cloned().collect()
    }

    /// When the first of them has lasted.
    fn next(&self, now: Instant) -> Option<Duration> {
        let first = self.since.values().min()?;
        Some((*first + MOMENT).saturating_duration_since(now))
    }
}

#[cfg(any(target_os = "macos", captain_desktop_linux))]
#[derive(Debug)]
pub struct Between {
    store: Entity<Store>,
    steps: Steps,
    again: Option<Task<()>>,
    _changes: Subscription,
}

#[cfg(any(target_os = "macos", captain_desktop_linux))]
impl Between {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        let changes = cx.observe(&store, |this, _, cx| this.look(cx));
        Self {
            store,
            steps: Steps::default(),
            again: None,
            _changes: changes,
        }
    }

    fn look(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let between = self.steps.look(self.store.read(cx).data(), now);
        self.again = self.steps.next(now).map(|wait| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, Self::look);
            })
        });
        self.store.update(cx, |s, cx| s.set_between(between, cx));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::model::{Node, Run};
    use crate::views::task::fixtures::{get, tree};

    fn set(d: &mut Data, id: &str, f: impl Fn(&mut Node)) {
        d.nodes.iter_mut().filter(|n| n.id == id).for_each(f);
    }

    /// `t_3` with a worker that is in `state`, and what the daemon says of the task.
    fn worker(state: &str, task: &str) -> Data {
        let mut d = tree();
        d.runs.clear();
        let run = Run {
            id: "r_1".into(),
            task_id: Some("t_3".into()),
            role: "worker".into(),
            state: state.into(),
            ..Run::default()
        };
        d.runs.insert("r_1".into(), run);
        set(&mut d, "t_3", |n| {
            n.display_state = task.into();
            n.current_run_id = Some("r_1".into());
        });
        d
    }

    #[test]
    fn a_moment_between_two_steps_is_still_work() {
        let (mut steps, start) = (Steps::default(), Instant::now());
        let at = |s| start + Duration::from_secs(s);
        assert!(steps.look(&worker("working", "running"), at(0)).is_empty());
        let mut idle = worker("idle", "running");
        idle.between = steps.look(&idle, at(10));
        assert!(idle.between.contains("t_3"));
        assert_eq!(Status::of(&idle, get(&idle, "t_3")), Status::Running);
        assert_eq!(steps.next(at(20)), Some(Duration::from_secs(20)));
        assert!(steps.look(&idle, at(39)).contains("t_3"));
        idle.between = steps.look(&idle, at(40));
        assert_eq!(Status::of(&idle, get(&idle, "t_3")), Status::Idle);
        // News of something else does not start it over.
        assert!(steps.look(&idle, at(41)).is_empty());
        assert_eq!(steps.next(at(41)), None);
    }

    #[test]
    fn what_was_idle_before_or_was_stopped_shows_at_once() {
        let now = Instant::now();
        // The app has just started: nobody knows how long.
        let idle = worker("idle", "running");
        assert!(Steps::default().look(&idle, now).is_empty());
        let mut steps = Steps::default();
        steps.look(&worker("working", "running"), now);
        assert!(steps.look(&worker("killed", "todo"), now).is_empty());
    }
}
