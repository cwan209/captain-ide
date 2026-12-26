//! The protocol's declarative permission rule for one call (TECH_DESIGN §10.4).
//! - `own_task`: every task the call names is the caller's own task.
//! - `subtree`: every task the call names is the caller's task or below it.
//! - `routed_to_me`: the ask the call names is routed to the caller, or, to take it back, is a
//!   question the caller asked.
//!
//! `token`: an external caller's token allows writes, in its subtree (§22.3).

use std::collections::HashSet;

use captain_protocol::{CaptainError, ErrorCode, MethodSpec, Perm, Role};
use serde_json::{Map, Value};

use crate::caller::Caller;

/// What the chat agent is called as the author of an ask.
pub const CAPTAIN: &str = "captain";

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
    /// The run that asked this question; `None` for any other kind of ask.
    fn run_that_asked(&self, _ask_ref: &str) -> Result<Option<String>, CaptainError> {
        Ok(None)
    }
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

/// What a param's value names, and so which task the call acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Names {
    Task,
    Run,
    Watch,
    Thread,
    Trial,
}

/// The one table of params that name something with a task. A test walks the snapshot and fails on
/// a scoped method with an id param that is missing here.
fn names(method: &str, key: &str) -> Option<Names> {
    match key {
        "id" if method.starts_with("run.") => Some(Names::Run),
        "id" if method.starts_with("watch.") => Some(Names::Watch),
        "id" | "into" | "parentId" | "newParentId" | "taskId" | "blockerId" | "blockedId" => {
            Some(Names::Task)
        }
        "runId" => Some(Names::Run),
        "threadId" => Some(Names::Thread),
        "trialId" => Some(Names::Trial),
        _ => None,
    }
}

/// Whether the method has this param. Handlers read declared params only, so a check that looked at
/// any other would judge a task the call does not act on.
fn declares(spec: &MethodSpec, key: &str) -> bool {
    spec.params
        .get("properties")
        .and_then(Value::as_object)
        .is_some_and(|props| props.contains_key(key))
}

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
        let err = forbidden(format!("{} may not call {method}", role_name(caller.kind)));
        // One with an empty part in its own plan tried both, and had to find the way (12/24).
        let drops = matches!(method, "task.archive" | "task.delete");
        return Err(if drops && caller.kind == Role::Leader {
            err.with_hint(
                "to drop a subtask, cancel it: `capi task set <id> --intent cancelled --expect-version <its version>`",
            )
        } else {
            err
        });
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
            let mut targets = targets_of(method, spec, p, lookup)?;
            if method == "task.addDep" && scope == Perm::Subtree {
                // Only the task that waits changes: a tree that builds on another one's work may say
                // so. It was refused, and the leader asked the person to type it (real use, 12/23).
                let waits = p
                    .get("blockedId")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                targets = vec![task_named(method, Names::Task, waits, lookup)?];
            }
            // A call that names no task acts on the caller's own (ask.create) or creates a
            // top-level task (task.create), which only the user and Captain may do.
            if targets.is_empty() && method == "task.create" {
                return Err(
                    forbidden(format!("{method}: agents create tasks under their own"))
                        .with_hint(format!("add `--parent {root}`")),
                );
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
            // A leader saw its worker had just asked the person the same, and could not take its
            // own card back (real Claude, 12/23).
            // Quoll could not either, and told the person in the chat not to click (12/25).
            if method == "ask.dismiss"
                && let Some(run) = &caller.run
                && let Some(by) = lookup.run_that_asked(ask)?
                && (by == run.id || (by == CAPTAIN && caller.kind == Role::Captain))
            {
                return Ok(());
            }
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
        Perm::Token => token_scope(caller, method, spec, p, lookup),
    }
}

/// An external caller's write (§22.3): only with a token that allows writes, and only on tasks in
/// its scope. A call that names no task would act outside any subtree, so a scoped token may not.
fn token_scope(
    caller: &Caller,
    method: &str,
    spec: &MethodSpec,
    p: &Map<String, Value>,
    lookup: &dyn ScopeLookup,
) -> Result<(), CaptainError> {
    let Some(grant) = caller.token.as_ref().filter(|g| g.writes) else {
        return Err(forbidden(format!("{method}: this client is read-only"))
            .with_hint("the person can issue a token with writes: capi token create <label> --writes --scope <task>"));
    };
    // Captain's own run is on no task, so no token reaches it: through Captain a client would use
    // connectors and the browser, which no token gives.
    if method.starts_with("run.")
        && let Some(id) = p.get("id").and_then(Value::as_str)
    {
        task_named(method, Names::Run, id, lookup)?;
    }
    let Some(root) = grant.scope.as_deref() else {
        return Ok(());
    };
    let targets = targets_of(method, spec, p, lookup)?;
    if targets.is_empty() {
        return Err(forbidden(format!(
            "{method}: name a task under {root}, the only subtree this token may change"
        )));
    }
    for t in &targets {
        if !is_within(t, root, lookup)? {
            return Err(forbidden(format!(
                "{method}: {t} is outside this token's scope ({root})"
            )));
        }
    }
    Ok(())
}

/// Every task the call acts on: all the params that name one, never just the first found.
fn targets_of(
    method: &str,
    spec: &MethodSpec,
    p: &Map<String, Value>,
    lookup: &dyn ScopeLookup,
) -> Result<Vec<String>, CaptainError> {
    let mut out = Vec::new();
    for (key, value) in p.iter().filter(|(key, _)| declares(spec, key)) {
        let Some(what) = names(method, key) else {
            continue;
        };
        if key == "newParentId" && value.is_null() {
            return Err(forbidden(format!(
                "{method}: the top level is outside what you may change"
            ))
            .with_hint("name a new parent inside your own subtree"));
        }
        if let Some(r) = value.as_str() {
            out.push(task_named(method, what, r, lookup)?);
        }
    }
    // A subscription may name the run it wakes.
    if method == "watch.add" {
        let actions = p.get("actions").and_then(Value::as_array);
        for r in actions
            .into_iter()
            .flatten()
            .filter_map(|a| a.get("runId").and_then(Value::as_str))
        {
            out.push(task_named(method, Names::Run, r, lookup)?);
        }
    }
    Ok(out)
}

fn task_named(
    method: &str,
    what: Names,
    r: &str,
    lookup: &dyn ScopeLookup,
) -> Result<String, CaptainError> {
    let (task, why) = match what {
        Names::Task => return Ok(lookup.task(r)?.id),
        Names::Trial => return lookup.task_of_trial(r),
        Names::Run => (lookup.task_of_run(r)?, format!("run {r} has no task")),
        Names::Watch => (
            lookup.task_of_watch(r)?,
            format!("{r} is a global subscription"),
        ),
        Names::Thread => (
            lookup.task_of_thread(r)?,
            "the thread's task was deleted".to_owned(),
        ),
    };
    task.ok_or_else(|| forbidden(format!("{method}: {why}")))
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
    fn a_leaders_own_task_may_wait_for_another_tree() {
        let dep = |first: &str, then: &str| json!({"blockerId": first, "blockedId": then});
        let block = |p: &Value| check(&leader(), "task.addDep", p);
        assert!(block(&dep("t_other", "t_child")).is_ok());
        assert!(block(&dep("t_child", "t_grand")).is_ok());
        // Another tree is not made to wait, nor freed from what the person had it wait for.
        assert!(block(&dep("t_child", "t_other")).is_err());
        assert!(block(&dep("t_nope", "t_child")).is_err());
        let free = check(&leader(), "task.removeDep", &dep("t_other", "t_child"));
        assert!(free.is_err());
        let t = token(Some("t_child"), true);
        assert!(check(&t, "task.addDep", &dep("t_other", "t_grand")).is_err());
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

    fn token(scope: Option<&str>, writes: bool) -> Caller {
        Caller::of_token(crate::tokens::Grant {
            id: "tk_1".into(),
            scope: scope.map(str::to_owned),
            writes,
        })
    }

    #[test]
    fn an_external_write_needs_a_token_that_allows_writes() {
        assert_eq!(scope_of(Role::External, "task.update"), Some(Perm::Token));
        let p = json!({"id": "t_grand"});
        for caller in [Caller::external(), token(None, false)] {
            let err = check(&caller, "task.update", &p).unwrap_err();
            assert_eq!(err.code(), ErrorCode::Forbidden);
            assert!(err.body.message.contains("read-only"));
        }
        assert!(check(&token(None, true), "task.update", &p).is_ok());
        assert!(check(&token(None, true), "task.create", &json!({"title": "x"})).is_ok());
        // reads stay open to every external caller
        assert!(check(&Caller::external(), "task.get", &p).is_ok());
    }

    #[test]
    fn no_token_reaches_captains_own_run() {
        for scope in [None, Some("t_root")] {
            for method in ["run.send", "run.stop"] {
                let p = json!({"id": "r_captain", "text": "hi"});
                let err = check(&token(scope, true), method, &p).unwrap_err();
                assert_eq!(err.code(), ErrorCode::Forbidden, "{method} {scope:?}");
                let p = json!({"id": "r_grand", "text": "hi"});
                assert!(check(&token(scope, true), method, &p).is_ok(), "{method}");
            }
        }
    }

    #[test]
    fn a_scoped_token_writes_only_in_its_subtree() {
        let t = token(Some("t_child"), true);
        assert!(check(&t, "task.update", &json!({"id": "t_grand"})).is_ok());
        assert!(check(&t, "task.create", &json!({"parentId": "t_child"})).is_ok());
        assert!(check(&t, "run.stop", &json!({"id": "r_grand"})).is_ok());
        assert!(check(&t, "run.start", &json!({"taskId": "t_grand"})).is_ok());
        for (method, p) in [
            ("task.update", json!({"id": "t_root"})),
            ("task.update", json!({"id": "t_other"})),
            ("run.stop", json!({"id": "r_other"})),
            (
                "task.move",
                json!({"id": "t_grand", "newParentId": "t_other"}),
            ),
            ("task.merge", json!({"id": "t_grand", "into": "t_other"})),
        ] {
            let err = check(&t, method, &p).unwrap_err();
            assert!(
                err.body.message.contains("outside this token's scope"),
                "{method} {p}"
            );
        }
        let err = check(&t, "task.create", &json!({"title": "top"})).unwrap_err();
        assert!(
            err.body
                .message
                .contains("only subtree this token may change")
        );
    }

    #[test]
    fn the_check_and_the_handler_look_at_the_same_task() {
        let t = token(Some("t_root"), true);
        for caller in [&t, &leader()] {
            // Params the method does not have never stand in for the one it acts on.
            for extra in ["id", "parentId", "threadId", "trialId"] {
                let p = json!({"taskId": "t_other", extra: "t_grand"});
                let err = check(caller, "run.start", &p).unwrap_err();
                assert_eq!(err.code(), ErrorCode::Forbidden, "{extra}");
            }
            let p = json!({"blockerId": "t_grand", "blockedId": "t_other"});
            assert!(check(caller, "task.addDep", &p).is_err());
        }
        let add = json!({"taskId": "t_other", "threadId": "c_1", "id": "t_grand"});
        assert!(check(&leader(), "comment.add", &add).is_err());
        let add = json!({"taskId": "t_grand", "threadId": "c_1"});
        assert!(check(&leader(), "comment.add", &add).is_ok());
    }

    #[test]
    fn a_subscription_wakes_only_runs_in_scope() {
        let p =
            |run: &str| json!({"taskId": "t_grand", "actions": [{"do": "wake_run", "runId": run}]});
        assert!(check(&leader(), "watch.add", &p("r_grand")).is_ok());
        assert!(check(&leader(), "watch.add", &p("r_other")).is_err());
    }

    #[test]
    fn a_scoped_caller_cannot_move_a_task_to_the_top_level() {
        let p = json!({"id": "t_grand", "newParentId": null});
        for caller in [leader(), token(Some("t_root"), true)] {
            let err = check(&caller, "task.move", &p).unwrap_err();
            assert_eq!(err.code(), ErrorCode::Forbidden);
            assert!(err.body.message.contains("top level"));
        }
        for caller in [Caller::user(), token(None, true)] {
            assert!(check(&caller, "task.move", &p).is_ok());
        }
    }

    /// Paths of the params that hold an id, however deep in the schema.
    fn id_params(schema: &Value, at: &str, out: &mut Vec<String>) {
        match schema {
            Value::Object(o) => {
                let pattern = o.get("pattern").and_then(Value::as_str).unwrap_or("");
                if pattern.contains("_[0-9a-f]") {
                    out.push(at.to_owned());
                }
                for (k, v) in o {
                    match (k.as_str(), v) {
                        ("properties", Value::Object(props)) => {
                            for (name, s) in props {
                                id_params(s, &format!("{at}.{name}"), out);
                            }
                        }
                        _ => id_params(v, at, out),
                    }
                }
            }
            Value::Array(a) => a.iter().for_each(|v| id_params(v, at, out)),
            _ => {}
        }
    }

    #[test]
    fn every_id_a_scoped_method_takes_is_checked() {
        // Checked elsewhere: `before` must be a sibling at the target (core), `tab` belongs to a
        // tree (browser domain), `routeTo` says who answers a question, not what is changed.
        let elsewhere = [".before", ".tab", ".routeTo"];
        let mut seen = 0;
        for (method, spec) in Api::get().unwrap().methods() {
            let scoped = |p: &Perm| matches!(p, Perm::Subtree | Perm::OwnTask | Perm::Token);
            if !spec.perm.values().any(scoped) {
                continue;
            }
            let mut ids = Vec::new();
            id_params(&spec.params, "", &mut ids);
            for id in ids.iter().filter(|i| !elsewhere.contains(&i.as_str())) {
                let known = names(method, id.trim_start_matches('.')).is_some()
                    || (method, id.as_str()) == ("watch.add", ".actions.runId")
                    // What the caller read. Only compared with the tree of `id`, which is checked;
                    // a task that has left that tree must be a conflict, not a refusal.
                    || (method == "plan.approve" && id.starts_with(".seen."))
                    // The browser domain refuses a task of another tree; a worker looks at its
                    // leader's mockup, which is above its own subtree.
                    || (method, id.as_str()) == ("browser.check", ".mockup")
                    // Refused unless that task waits for `id`, in the same tree: all it can do is let
                    // it start (`git/worktrees/hand_on.rs`).
                    || (method, id.as_str()) == ("task.handOn", ".to")
                    // Says where the page shows a decision. Nothing is read from that task or
                    // done to it, and the page looks for it only in the plan's own tree.
                    || (method, id.as_str()) == ("plan.setParts", ".parts.decisions.task");
                assert!(
                    known,
                    "{method}{id} names something the scope check ignores"
                );
                seen += 1;
            }
        }
        assert!(seen > 20, "the walk found only {seen} ids");
    }

    #[test]
    fn no_token_reaches_what_only_the_person_may_do() {
        let t = token(None, true);
        for method in [
            "plan.approve",
            "ask.decide",
            "task.verify",
            "task.delete",
            "task.mergePr",
            "task.readyPr",
            "run.takeover",
        ] {
            let err = check(&t, method, &json!({"id": "t_root"})).unwrap_err();
            assert!(
                err.body.message.starts_with("external may not call"),
                "{method}"
            );
        }
    }
}
