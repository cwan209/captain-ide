//! Keeps [`Data::between`]: the tasks that nobody has been at for only a moment. A check ends and
//! its worker is not started yet, a part is done and its leader has not heard of it: for up to 25
//! seconds the sidebar said "Not running" or "Say what is missing" and was wrong (a round with real
//! Claude, 12/25). Until it has lasted, such a task still counts as in work.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use gpui_kit::{Context, Entity, Subscription, Task};

use crate::store::Store;
use crate::store::model::{Data, Run};
use crate::views::sidebar::rollup::awaits_word;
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
            // The daemon calls a part "todo" while the last of its own parts is handed to its check,
            // and it read "Not running" for two seconds, four times in an hour (real Claude, 12/25).
            let part = n.child_count > 0;
            match Status::now(d, n) {
                is if is == Status::Idle || (is == Status::Todo && part) => {
                    let began = since.get(&n.id).copied().or_else(|| {
                        // Its agent is gone: somebody stopped it, and that shows at once. The one
                        // above parts that are all done has only finished: until the check of the
                        // whole began, it asked "Say what is missing" (real Claude, 12/25).
                        let finished =
                            awaits_word(d, n) && !d.run_of(n).is_some_and(Run::stopped_by_person);
                        let stopped = *was.get(&n.id)? && !runs && !finished;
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

#[derive(Debug)]
pub struct Between {
    store: Entity<Store>,
    steps: Steps,
    again: Option<Task<()>>,
    _changes: Subscription,
}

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
    use crate::store::model::Node;
    use crate::views::sidebar::rollup::Rollup;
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
    fn a_part_between_two_of_its_own_parts_is_still_work() {
        // `t_1` holds the part with the worker, and has no agent of its own.
        let above = |worker_is: &str, part: &str| {
            let mut d = worker(worker_is, part);
            set(&mut d, "t_1", |n| {
                n.display_state = if part == "running" { "running" } else { "todo" }.into();
                n.child_count = 2;
                n.current_run_id = None;
                n.leader_run_id = None;
            });
            set(&mut d, "t_2", |n| n.display_state = "todo".into());
            d
        };
        let status = |d: &Data| Rollup::new(d).status(d, get(d, "t_1"));
        let (mut steps, now) = (Steps::default(), Instant::now());
        let busy = above("working", "running");
        steps.look(&busy, now);
        assert_eq!(status(&busy), Status::Running);
        let mut handed = above("idle", "verify");
        assert_eq!(status(&handed), Status::Idle);
        handed.between = steps.look(&handed, now + Duration::from_secs(2));
        assert_eq!(status(&handed), Status::Running);
        handed.between = steps.look(&handed, now + Duration::from_secs(40));
        assert_eq!(status(&handed), Status::Idle);
    }

    #[test]
    fn a_whole_task_whose_last_part_is_done_is_about_to_be_checked() {
        let top = |part: &str| {
            let mut d = worker("exited", part);
            d.nodes.retain(|n| n.id == "t_1" || n.id == "t_3");
            set(&mut d, "t_3", |n| n.parent_id = Some("t_1".into()));
            set(&mut d, "t_1", |n| {
                n.display_state = "todo".into();
                n.child_count = 1;
                n.badges.total = 1;
                n.current_run_id = None;
                n.leader_run_id = Some("r_l".into());
            });
            let mut above = d.runs["r_1"].clone();
            (above.id, above.task_id, above.role) =
                ("r_l".into(), Some("t_1".into()), "leader".into());
            d.runs.insert("r_l".into(), above);
            if part == "running" {
                d.runs.get_mut("r_1").unwrap().state = "working".into();
                d.runs.get_mut("r_l").unwrap().state = "idle".into();
            }
            d
        };
        let status = |d: &Data| Rollup::new(d).status(d, get(d, "t_1"));
        let (mut steps, now) = (Steps::default(), Instant::now());
        steps.look(&top("running"), now);
        let mut done = top("done");
        assert_eq!(status(&done), Status::Idle);
        done.between = steps.look(&done, now + Duration::from_secs(5));
        assert_eq!(status(&done), Status::Running);
        done.between = steps.look(&done, now + Duration::from_secs(36));
        assert_eq!(
            status(&done),
            Status::Idle,
            "taken up again: what is missing?"
        );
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
