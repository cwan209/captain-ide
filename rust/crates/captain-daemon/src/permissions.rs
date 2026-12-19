//! The protocol's declarative permission rule for one call (TECH_DESIGN §10.4), ported from
//! packages/daemon/src/server/permissions.ts.
//! - `own_task`: every task the call names is the caller's own task.
//! - `subtree`: every task the call names is the caller's task or below it.
//! - `routed_to_me`: the ask the call names is routed to the caller.
//!
//! External tokens are refused until they exist: refusing is the safe direction.

use std::collections::HashSet;

use captain_protocol::{CaptainError, ErrorCode, MethodSpec, Perm, Role};
use serde_json::{Map, Value};

use crate::caller::Caller;

/// A task and its parent, as the scope walk needs them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskRef {
    pub id: String,
    pub parent_id: Option<String>,
}

/// What a scope check needs from the task store (captain-core). Each lookup resolves short ids
/// and prefixes and fails `not_found` for an unknown ref.
pub trait ScopeLookup: Send + Sync {
    fn task(&self, task_ref: &str) -> Result<TaskRef, CaptainError>;
    fn task_of_run(&self, run_ref: &str) -> Result<Option<String>, CaptainError>;
    /// `captain` or `leader:<run id>`.
    fn route_of_ask(&self, ask_ref: &str) -> Result<String, CaptainError>;
    /// `None`: a global subscription.
    fn task_of_watch(&self, watch_ref: &str) -> Result<Option<String>, CaptainError>;
    /// `None`: the thread's task was deleted.
    fn task_of_thread(&self, thread_ref: &str) -> Result<Option<String>, CaptainError>;
    /// The task a trial (§21) runs on. Unknown by default: refusing is the safe direction.
    fn task_of_trial(&self, trial_ref: &str) -> Result<String, CaptainError> {
        Err(CaptainError::new(
            ErrorCode::NotFound,
            format!("no trial {trial_ref}"),
        ))
    }
}

/// Params that name a task, per method family. Run methods name a run by `id`.
const TASK_KEYS: [&str; 6] = [
    "id",
    "parentId",
    "newParentId",
    "taskId",
    "blockerId",
    "blockedId",
];

fn forbidden(message: impl Into<String>) -> CaptainError {
    CaptainError::new(ErrorCode::Forbidden, message)
}

pub fn authorize(
    caller: &Caller,
    method: &str,
    spec: &MethodSpec,
    params: &Value,
    lookup: &dyn ScopeLookup,
) -> Result<(), CaptainError> {
    let Some(scope) = spec.perm.get(&caller.kind).copied() else {
        return Err(forbidden(format!(
            "{} may not call {method}",
            role_name(caller.kind)
        )));
    };
    let empty = Map::new();
    let p = params.as_object().unwrap_or(&empty);
    match scope {
        Perm::Any => Ok(()),
        Perm::OwnRun => {
            let Some(run) = &caller.run else {
                return Err(forbidden(format!("{method} is for agent runs only")));
            };
            // Without an id the method acts on the caller's own run.
            match p.get("id") {
                None => Ok(()),
                Some(Value::String(id)) if *id == run.id => Ok(()),
                Some(_) => Err(forbidden(format!("{method}: a run may only act on itself"))),
            }
        }
        Perm::OwnTask | Perm::Subtree => {
            let Some(root) = caller.run.as_ref().and_then(|r| r.task_id.as_deref()) else {
                return Err(forbidden(format!("{method}: the caller's run has no task")));
            };
            let targets = targets_of(method, p, lookup)?;
            // A call that names no task acts on the caller's own (ask.create) or creates a
            // top-level task (task.create), which only the user and Captain may do.
            if targets.is_empty() && method == "task.create" {
                return Err(forbidden(format!(
                    "{method}: agents create tasks under their own"
                )));
            }
            // Global subscriptions wake nobody but notify the user, so they are the user's and
            // Captain's.
            if targets.is_empty() && method == "watch.add" {
                return Err(forbidden(format!(
                    "{method}: agents subscribe a task (--task-id)"
                )));
            }
            for t in &targets {
                let ok = if scope == Perm::OwnTask {
                    t == root
                } else {
                    is_within(t, root, lookup)?
                };
                if !ok {
                    let what = if scope == Perm::OwnTask {
                        "task"
                    } else {
                        "subtree"
                    };
                    return Err(forbidden(format!(
                        "{method}: {t} is outside this run's {what}"
                    )));
                }
            }
            Ok(())
        }
        Perm::RoutedToMe => {
            let Some(Value::String(ask)) = p.get("id") else {
                return Err(forbidden(format!("{method}: names no ask")));
            };
            let route = lookup.route_of_ask(ask)?;
            let me = if caller.kind == Role::Captain {
                "captain".to_owned()
            } else {
                format!(
                    "leader:{}",
                    caller.run.as_ref().map_or("", |r| r.id.as_str())
                )
            };
            if caller.run.is_none() || route != me {
                return Err(forbidden(format!(
                    "{method}: ask {ask} is routed to {route}, not to you"
                ))
                .with_hint("only whoever an ask is routed to may answer or hand it on"));
            }
            Ok(())
        }
        Perm::Token => Err(forbidden(format!(
            "{method}: scope 'token' for {} is not enforceable yet",
            role_name(caller.kind)
        ))),
    }
}

fn targets_of(
    method: &str,
    p: &Map<String, Value>,
    lookup: &dyn ScopeLookup,
) -> Result<Vec<String>, CaptainError> {
    let s = |k: &str| p.get(k).and_then(Value::as_str);
    if method.starts_with("run.") {
        let Some(r) = s("id").or_else(|| s("taskId")) else {
            return Ok(Vec::new());
        };
        // run.start names a task; the others name a run.
        if method == "run.start" {
            return Ok(vec![lookup.task(r)?.id]);
        }
        return match lookup.task_of_run(r)? {
            Some(t) => Ok(vec![t]),
            None => Err(forbidden(format!("{method}: run {r} has no task"))),
        };
    }
    if method == "watch.remove" {
        let Some(r) = s("id") else {
            return Ok(Vec::new());
        };
        return match lookup.task_of_watch(r)? {
            Some(t) => Ok(vec![t]),
            None => Err(forbidden(format!("{method}: {r} is a global subscription"))),
        };
    }
    // trial.pick and trial.stop name a trial; its task is what a leader's subtree must hold.
    if method.starts_with("trial.")
        && let Some(trial) = s("trialId")
    {
        return Ok(vec![lookup.task_of_trial(trial)?]);
    }
    if method.starts_with("comment.")
        && let Some(thread) = s("threadId")
    {
        return match lookup.task_of_thread(thread)? {
            Some(t) => Ok(vec![t]),
            None => Err(forbidden(format!(
                "{method}: the thread's task was deleted"
            ))),
        };
    }
    TASK_KEYS
        .iter()
        .filter_map(|k| s(k))
        .map(|r| lookup.task(r).map(|t| t.id))
        .collect()
}

fn is_within(task: &str, root: &str, lookup: &dyn ScopeLookup) -> Result<bool, CaptainError> {
    let mut seen = HashSet::new();
    let mut cur = Some(task.to_owned());
    while let Some(t) = cur {
        if t == root {
            return Ok(true);
        }
        if !seen.insert(t.clone()) {
            break;
        }
        cur = lookup.task(&t)?.parent_id;
    }
    Ok(false)
}

#[must_use]
pub const fn role_name(role: Role) -> &'static str {
    match role {
        Role::User => "user",
        Role::Captain => "captain",
        Role::Leader => "leader",
        Role::Worker => "worker",
        Role::Verifier => "verifier",
        Role::External => "external",
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use captain_protocol::Api;
    use serde_json::json;

    use super::*;
    use crate::caller::CallerRun;

    /// `t_root` ← `t_child` ← `t_grand`; `t_other` is a separate top-level task.
    struct Tree;
    impl ScopeLookup for Tree {
        fn task(&self, r: &str) -> Result<TaskRef, CaptainError> {
            let parents: HashMap<&str, Option<&str>> = [
                ("t_root", None),
                ("t_child", Some("t_root")),
                ("t_grand", Some("t_child")),
                ("t_other", None),
            ]
            .into();
            parents
                .get(r)
                .map(|p| TaskRef {
                    id: r.to_owned(),
                    parent_id: p.map(str::to_owned),
                })
                .ok_or_else(|| CaptainError::new(ErrorCode::NotFound, r.to_owned()))
        }
        fn task_of_run(&self, r: &str) -> Result<Option<String>, CaptainError> {
            Ok(match r {
                "r_grand" => Some("t_grand".into()),
                "r_other" => Some("t_other".into()),
                _ => None,
            })
        }
        fn route_of_ask(&self, r: &str) -> Result<String, CaptainError> {
            Ok(if r == "a_mine" {
                "leader:r_lead"
            } else {
                "captain"
            }
            .into())
        }
        fn task_of_watch(&self, _: &str) -> Result<Option<String>, CaptainError> {
            Ok(None)
        }
        fn task_of_thread(&self, _: &str) -> Result<Option<String>, CaptainError> {
            Ok(Some("t_other".into()))
        }
        fn task_of_trial(&self, r: &str) -> Result<String, CaptainError> {
            Ok(if r == "tr_0001" { "t_grand" } else { "t_other" }.into())
        }
    }

    fn leader() -> Caller {
        Caller::of_run(CallerRun {
            id: "r_lead".into(),
            role: Role::Leader,
            task_id: Some("t_root".into()),
            trial_id: None,
        })
    }

    fn check(caller: &Caller, method: &str, params: &Value) -> Result<(), CaptainError> {
        let api = Api::get().unwrap();
        authorize(caller, method, api.method(method).unwrap(), params, &Tree)
    }

    fn scope_of(role: Role, method: &str) -> Option<Perm> {
        Api::get()
            .unwrap()
            .method(method)
            .unwrap()
            .perm
            .get(&role)
            .copied()
    }

    #[test]
    fn user_reaches_everything_it_is_listed_for() {
        assert!(check(&Caller::user(), "system.status", &json!({})).is_ok());
    }

    #[test]
    fn a_trial_is_checked_by_its_task() {
        assert_eq!(scope_of(Role::Leader, "trial.pick"), Some(Perm::Subtree));
        assert_eq!(scope_of(Role::Worker, "trial.pick"), None);
        let p = |t: &str| json!({"trialId": t, "variant": 1, "reason": "cheapest pass"});
        assert!(check(&leader(), "trial.pick", &p("tr_0001")).is_ok());
        let err = check(&leader(), "trial.pick", &p("tr_0002")).unwrap_err();
        assert!(err.body.message.contains("outside this run's subtree"));
    }

    #[test]
    fn subtree_walks_parents() {
        assert_eq!(scope_of(Role::Leader, "task.update"), Some(Perm::Subtree));
        assert!(check(&leader(), "task.update", &json!({"id": "t_grand"})).is_ok());
        let err = check(&leader(), "task.update", &json!({"id": "t_other"})).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Forbidden);
        assert!(err.body.message.contains("outside this run's subtree"));
        // run methods resolve the run's task first
        assert!(check(&leader(), "run.stop", &json!({"id": "r_grand"})).is_ok());
        assert!(check(&leader(), "run.stop", &json!({"id": "r_other"})).is_err());
        // unknown refs surface as not_found, not forbidden
        let err = check(&leader(), "task.update", &json!({"id": "t_nope"})).unwrap_err();
        assert_eq!(err.code(), ErrorCode::NotFound);
    }

    #[test]
    fn agents_cannot_create_top_level_tasks() {
        let err = check(&leader(), "task.create", &json!({"title": "x"})).unwrap_err();
        assert!(err.body.message.contains("under their own"));
        assert!(check(&leader(), "task.create", &json!({"parentId": "t_child"})).is_ok());
    }

    #[test]
    fn routed_to_me() {
        let method = "ask.answer";
        assert_eq!(scope_of(Role::Leader, method), Some(Perm::RoutedToMe));
        assert!(check(&leader(), method, &json!({"id": "a_mine"})).is_ok());
        let err = check(&leader(), method, &json!({"id": "a_capt"})).unwrap_err();
        assert!(err.body.message.contains("routed to captain"));
    }

    #[test]
    fn unlisted_role_is_refused() {
        let api = Api::get().unwrap();
        let (method, _) = api
            .methods()
            .find(|(_, m)| !m.perm.contains_key(&Role::External))
            .unwrap();
        let err = check(&Caller::external(), method, &json!({})).unwrap_err();
        assert!(err.body.message.starts_with("external may not call"));
    }
}
