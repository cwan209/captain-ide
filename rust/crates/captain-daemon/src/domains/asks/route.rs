//! Which agent a question may name. It reaches that agent as a message, so only the leaders who
//! answer for its task qualify; any other question goes to the person, who always reads theirs.

use captain_core::RunRole;
use captain_protocol::{CaptainError, Role};

use super::Asks;
use crate::caller::Caller;

const PERSON: &str = "user";

impl Asks {
    /// `to` as asked when it can be delivered there, else the person.
    pub(super) fn reachable(
        &self,
        caller: &Caller,
        task_id: Option<&str>,
        to: String,
    ) -> Result<String, CaptainError> {
        let Some(run_id) = to.strip_prefix("leader:") else {
            return Ok(to);
        };
        // The person and Captain may message any run; the others only the leaders above them.
        let any_tree = matches!(caller.kind, Role::User | Role::Captain);
        let answers = self.store.query(|c| {
            let active = c.runs_active()?;
            let Some(leader) = active
                .iter()
                .map(|r| &r.run)
                .find(|r| r.id == run_id && r.role == RunRole::Leader && r.state.is_live())
            else {
                return Ok(false);
            };
            let (Some(leads), Some(task)) = (&leader.task_id, task_id) else {
                return Ok(any_tree);
            };
            let mut cur = Some(c.scope_task(task)?);
            while let Some(t) = cur {
                if t.id == *leads {
                    return Ok(true);
                }
                cur = t.parent_id.map(|p| c.scope_task(&p)).transpose()?;
            }
            Ok(any_tree)
        })?;
        Ok(if answers { to } else { PERSON.to_owned() })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::caller::CallerRun;
    use crate::testkit::{create, live_run, runtime, store};

    #[tokio::test]
    async fn only_a_live_leader_above_the_task_is_named() {
        let rt = runtime();
        let st = store(&rt);
        let asks = Asks::new(rt, std::sync::Arc::clone(&st));
        let root = create(&st, json!({"title": "root"}));
        let leaf = create(&st, json!({"title": "leaf", "parentId": root.id}));
        let other = create(&st, json!({"title": "other"}));
        let leader = live_run(&st, Some(&root.id), RunRole::Leader);
        let elsewhere = live_run(&st, Some(&other.id), RunRole::Leader);
        let verifier = live_run(&st, Some(&leaf.id), RunRole::Verifier);
        let worker = Caller::of_run(CallerRun {
            id: "r_w".into(),
            role: Role::Worker,
            task_id: Some(leaf.id.clone()),
            trial_id: None,
        });
        let to = |caller: &Caller, run: &str| {
            asks.reachable(caller, Some(&leaf.id), format!("leader:{run}"))
                .unwrap()
        };
        assert_eq!(to(&worker, &leader.id), format!("leader:{}", leader.id));
        let gone = format!("r_{}", "0".repeat(32));
        for run in [&elsewhere.id, &verifier.id, &gone] {
            assert_eq!(to(&worker, run), "user");
        }
        let person = Caller::user();
        assert_eq!(
            to(&person, &elsewhere.id),
            format!("leader:{}", elsewhere.id)
        );
        assert_eq!(to(&person, &gone), "user");
        for plain in ["user", "captain"] {
            let kept = asks.reachable(&worker, None, plain.into()).unwrap();
            assert_eq!(kept, plain);
        }
    }
}
