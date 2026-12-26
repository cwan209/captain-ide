// Test helpers outside #[test] fns are not covered by clippy.toml's allow-*-in-tests.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! Replays recorded commands against the core and compares every result, error and event, and every
//! table at the end. The recordings in `parity/` come from the TS core this one replaced (removed
//! 12/23): they can't be recorded again, so a deliberate change of behaviour edits them by hand. Ids
//! and clocks are deterministic, so the two must agree exactly, apart from the few normalisations in
//! `same`.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use captain_core::domains::{
    asks, captain, cleanup, comments, plans, runs, sources, tasks, verdicts, worktrees,
};
use captain_core::{CommandOutput, Core, Ctx, ReadEventsParams, TailParams};
use captain_protocol::{CaptainError, IdKind};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/parity")
}

fn core() -> Core {
    let mut n: u64 = 0x1000;
    let mut cmd: u64 = 0;
    Core::open_in_memory().unwrap().with_ids(
        move |kind: IdKind| {
            let id = format!("{}_{n:032x}", kind.prefix());
            n += 1;
            id
        },
        move || {
            cmd += 1;
            format!("cmd-{cmd}")
        },
    )
}

fn err_json(e: &CaptainError) -> Value {
    serde_json::to_value(&e.body).unwrap()
}

fn p<T: DeserializeOwned>(v: &Value) -> T {
    serde_json::from_value(v.clone()).unwrap_or_else(|e| panic!("params {v}: {e}"))
}

fn arg(args: &Value, i: usize) -> &Value {
    &args[i]
}

fn s(v: &Value) -> &str {
    v.as_str()
        .unwrap_or_else(|| panic!("expected a string, got {v}"))
}

fn out<R: Serialize>(r: captain_core::Result<CommandOutput<R>>) -> Value {
    out_map(r, |v| serde_json::to_value(v).unwrap())
}

fn out_map<R>(r: captain_core::Result<CommandOutput<R>>, f: impl FnOnce(&R) -> Value) -> Value {
    match r {
        Ok(o) => json!({ "ok": f(&o.result), "events": o.events, "replayed": o.replayed }),
        Err(e) => json!({ "err": err_json(&e) }),
    }
}

fn q<R: Serialize>(r: captain_core::Result<R>) -> Value {
    match r {
        Ok(v) => json!({ "ok": v }),
        Err(e) => json!({ "err": err_json(&e) }),
    }
}

#[allow(clippy::too_many_lines)]
fn command(c: &mut Core, op: &str, ctx: &Ctx, v: &Value) -> Value {
    match op {
        "tasks.create" => out(c.task_create(ctx, &p(v))),
        "tasks.update" => out(c.task_update(ctx, &p(v))),
        "tasks.move" => out(c.task_move(ctx, &p(v))),
        "tasks.addDep" => out(c.task_add_dep(ctx, &p(v))),
        "tasks.removeDep" => out(c.task_remove_dep(ctx, &p(v))),
        "tasks.setLeader" => out(c.task_set_leader(ctx, &p(v))),
        "tasks.log" => out(c.task_log(ctx, &p(v))),
        "tasks.archive" => out(c.task_archive(ctx, &p(v))),
        "tasks.unarchive" => out(c.task_unarchive(ctx, &p(v))),
        "tasks.delete" => out(c.task_delete(ctx, &p(v))),
        "plans.approve" => out(c.plan_approve(ctx, &p(v))),
        "plans.pick" => out(c.plan_pick(ctx, &p(v))),
        "plans.setProse" => out(c.plan_set_prose(ctx, &p::<plans::SetProseParams>(v))),
        "comments.add" => out(c.comment_add(ctx, &p(v))),
        "comments.reply" => out(c.comment_reply(ctx, &p::<comments::ReplyParams>(v))),
        "comments.resolve" => out(c.comment_resolve(ctx, &p::<comments::ThreadIdParams>(v))),
        "comments.reopen" => out(c.comment_reopen(ctx, &p::<comments::ThreadIdParams>(v))),
        "verdicts.record" => out(c.verdict_record(ctx, &p::<verdicts::RecordVerdictParams>(v))),
        "cleanup.report" => out(c.cleanup_report(ctx, &p::<cleanup::ReportParams>(v))),
        "worktrees.record" => out(c.worktree_record(ctx, &p::<worktrees::RecordWorktreeParams>(v))),
        "worktrees.markRemoved" => out_map(
            c.worktree_removed(ctx, s(&v["taskId"])),
            |b| json!({ "removed": b }),
        ),
        "worktrees.markMerged" => {
            out_map(c.worktree_merged(ctx, &p(v)), |b| json!({ "merged": b }))
        }
        "worktrees.recordCommits" => out(c.task_commits_scanned(ctx, &p(v))),
        "runs.create" => out(c.run_create(ctx, &p::<runs::CreateRunParams>(v))),
        "runs.started" => out(c.run_started(ctx, &p::<runs::StartedParams>(v))),
        "runs.transition" => out(c.run_transition(ctx, &p::<runs::TransitionParams>(v))),
        "runs.usage" => out(c.run_usage(ctx, &p::<runs::UsageParams>(v))),
        "runs.update" => out(c.run_update(ctx, &p::<runs::UpdateRunParams>(v))),
        "runs.touch" => out(c.run_touch(ctx, &p::<runs::TouchParams>(v))),
        "asks.create" => out(c.ask_create(ctx, &p::<asks::CreateAskParams>(v))),
        "asks.answer" => out(c.ask_answer(ctx, &p::<asks::AnswerParams>(v))),
        "asks.decide" => out(c.ask_decide(ctx, &p::<asks::DecideParams>(v))),
        "asks.route" => out(c.ask_route(ctx, &p::<asks::RouteParams>(v))),
        "asks.reroute" => out(c.ask_reroute(ctx, &p::<asks::RerouteParams>(v))),
        "asks.dismiss" => out(c.ask_dismiss(ctx, &p::<asks::DismissParams>(v))),
        "captain.addMessage" => out(c.captain_add_message(ctx, &p::<captain::AddMessageParams>(v))),
        "captain.checkpoint" => out(c.captain_checkpoint(ctx, &p::<captain::CheckpointParams>(v))),
        "sources.add" => out(c.source_add(ctx, &p::<sources::AddSourceParams>(v))),
        "sources.set" => out(c.source_set(ctx, &p::<sources::SetSourceParams>(v))),
        "sources.remove" => out(c.source_remove(ctx, &p::<sources::SourceRef>(v))),
        "sources.pollFailed" => out(c.source_poll_failed(ctx, &p::<sources::PollFailedParams>(v))),
        "sources.observe" => out(c.source_observe(ctx, &p::<sources::ObserveParams>(v))),
        "sources.addWatch" => out(c.watch_add(ctx, &p::<sources::AddWatchParams>(v))),
        "sources.removeWatch" => out(c.watch_remove(ctx, &p::<tasks::IdParams>(v))),
        "sources.fired" => out(c.subscription_fired(ctx, &p::<sources::FiredParams>(v))),
        "meta.startDaemon" => out(c.daemon_start(ctx, s(&v["version"]))),
        "meta.cleanExit" => out(c.daemon_clean_exit(ctx, v["epoch"].as_i64().unwrap())),
        "meta.pruneIdempotency" => out(c.prune_idempotency(ctx, s(&v["olderThan"]))),
        _ => panic!("no Rust mapping for cmd:{op}"),
    }
}

fn opt_str(v: &Value) -> Option<&str> {
    v.as_str()
}

#[allow(clippy::too_many_lines)]
fn query(c: &Core, op: &str, a: &Value) -> Value {
    let a0 = arg(a, 0);
    match op {
        "tasks.get" => q(c.task_get(s(&a0["id"]))),
        "tasks.tree" => q(c.task_tree(&p(a0))),
        "tasks.history" => q(c.task_history(&p(a0))),
        "tasks.brief" => q(c.task_brief(s(&a0["id"]))),
        "tasks.nodes" => q(c.task_nodes().map(|n| (*n).clone())),
        "tasks.depth" => q(c.task_depth(s(a0))),
        "runs.get" => q(c.run_get(s(&a0["id"]))),
        "runs.list" => q(c.run_list(&p(a0))),
        "runs.cost" => q(c.run_cost(opt_str(&a0["taskId"]))),
        "runs.active" => q(c.runs_active()),
        "runs.byToken" => q(c.run_by_token(s(a0))),
        "runs.record" => q(c.run_record(s(a0))),
        "asks.get" => q(c.ask_get(s(a0))),
        "asks.list" => q(c.ask_list(&p(a0))),
        "asks.trees" => q(c.ask_trees(opt_str(&a0["routeTo"]))),
        "asks.openPermission" => q(c.ask_open_permission(s(&a0["runId"]), s(&a0["requestId"]))),
        "asks.openPermissionsOfRun" => q(c.ask_open_permissions_of_run(s(a0))),
        "asks.openStuckOfRun" => q(c.ask_open_stuck_of_run(s(a0))),
        "asks.openOfRun" => q(c.ask_open_of_run(s(a0))),
        "captain.history" => q(c.captain_history(&p(a0))),
        "captain.latestRun" => q(c.captain_latest_run()),
        "captain.resumableRun" => q(c.captain_resumable_run()),
        "captain.latestCheckpoint" => q(c.captain_latest_checkpoint()),
        "sources.list" => q(c.source_list().map(|items| json!({ "items": items }))),
        "sources.get" => q(c.source_get(s(a0))),
        "sources.items" => q(c.source_items(s(a0))),
        "sources.item" => q(c.source_item(s(&a0["source"]), s(&a0["key"]))),
        "sources.watches" => q(c
            .watch_list(opt_str(&a0["taskId"]))
            .map(|items| json!({ "items": items }))),
        "sources.watch" => q(c.watch_get(s(a0))),
        "cleanup.pending" => q(c.cleanup_pending()),
        "verdicts.list" => q(c.verdict_list(s(a0))),
        "plans.get" => q(c.plan_get(s(&a0["id"]))),
        "comments.list" => q(c.comment_list(&p(a0))),
        "comments.get" => q(c.comment_get(s(a0))),
        "comments.taskOfThread" => q(c.comment_task_of_thread(s(a0))),
        "worktrees.forTask" => q(c.worktree_for_task(s(a0))),
        "worktrees.inSubtree" => q(c.worktrees_in_subtree(s(a0))),
        "worktrees.all" => q(c.worktrees_all()),
        "worktrees.commits" => q(c.task_commits(s(a0))),
        "events.tail" => q(c.events_tail(&p::<TailParams>(a0))),
        "events.read" => q(c.read_events(&ReadEventsParams {
            since: a0["since"].as_i64().unwrap_or(0),
            limit: a0["limit"].as_i64(),
            actor: a0["actor"].as_str().map(str::to_owned),
            entity: a0["entity"].as_str().map(str::to_owned),
            entity_id: a0["entityId"].as_str().map(str::to_owned),
        })),
        "events.lastSeq" => q(c.last_seq()),
        "events.creatorOf" => q(c.creator_of(s(a0), s(arg(a, 1)))),
        "events.countBy" => q(c.count_events_by(s(a0), s(arg(a, 1)))),
        "events.approvedFromDraft" => q(c.approved_from_draft(s(a0))),
        "events.countApprovedCreatedSince" => {
            q(c.count_approved_created_since(s(a0), s(arg(a, 1))))
        }
        _ => panic!("no Rust mapping for q:{op}"),
    }
}

/// Numbers compare as f64 (JS has one number type); JSON kept as text in a column compares as
/// the value it holds; an internal error compares by its code only (its message is the driver's).
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(a, b)| same(a, b))
        }
        (Value::Object(x), Value::Object(y)) => {
            if x.get("code") == Some(&json!("internal"))
                && y.get("code") == Some(&json!("internal"))
            {
                return true;
            }
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same(v, w)))
        }
        (Value::String(x), Value::String(y)) if x != y => match (
            serde_json::from_str::<Value>(x),
            serde_json::from_str::<Value>(y),
        ) {
            (Ok(px @ (Value::Object(_) | Value::Array(_))), Ok(py)) => same(&px, &py),
            _ => false,
        },
        _ => a == b,
    }
}

/// The first place two values differ, as a path, for the failure message.
fn first_diff(path: &str, a: &Value, b: &Value) -> Option<String> {
    if same(a, b) {
        return None;
    }
    match (a, b) {
        (Value::Array(x), Value::Array(y)) if x.len() == y.len() => x
            .iter()
            .zip(y)
            .enumerate()
            .find_map(|(i, (a, b))| first_diff(&format!("{path}[{i}]"), a, b)),
        (Value::Object(x), Value::Object(y)) => {
            let mut keys: Vec<&String> = x.keys().chain(y.keys()).collect();
            keys.sort();
            keys.dedup();
            let absent = json!("<absent>");
            keys.into_iter().find_map(|k| {
                first_diff(
                    &format!("{path}.{k}"),
                    x.get(k).unwrap_or(&absent),
                    y.get(k).unwrap_or(&absent),
                )
            })
        }
        _ => Some(format!("{path}: TS {a} vs Rust {b}")),
    }
}

/// Where Rust differs on purpose: the whole message, so any other difference at the same step still
/// fails. The recordings stay what TS did.
const MEANT: [&str; 2] = [
    // An archived blocker holds nothing back (exploratory W2, 12/22): `archived_blocker.rs`.
    r#"fuzz-3.json: step 117 q:tasks.tree [{}]: .ok.nodes[5].displayState: TS "todo" vs Rust "ready""#,
    r#"fuzz-3.json: step 134 q:tasks.get [{"id":"t_0000000000000000000000000000101a"}]: .ok.task.displayState: TS "todo" vs Rust "ready""#,
];

fn replay(file: &Path) -> Vec<String> {
    let golden: Value = serde_json::from_str(&fs::read_to_string(file).unwrap()).unwrap();
    let mut c = core();
    let mut fails = Vec::new();
    for (i, step) in golden["steps"].as_array().unwrap().iter().enumerate() {
        let full = s(&step["op"]);
        let (kind, op) = full.split_once(':').unwrap();
        let got = if kind == "cmd" {
            let cx = &step["ctx"];
            let mut ctx = Ctx::new(s(&cx["actor"]), s(&cx["now"]));
            ctx.dry_run = cx["dryRun"].as_bool().unwrap_or(false);
            ctx.idempotency_key = cx["idempotencyKey"].as_str().map(str::to_owned);
            command(&mut c, op, &ctx, &step["params"])
        } else {
            query(&c, op, &step["params"])
        };
        if let Some(d) = first_diff("", &step["expect"], &got) {
            fails.push(format!("step {i} {full} {}: {d}", step["params"]));
        }
    }
    // v17+ is Rust only (trials, wiki): the TS goldens have neither those tables nor those run
    // columns.
    let rust_only = |k: &str| {
        k.starts_with("trial")
            || k.starts_with("lesson")
            || ["wiki_pages", "artifacts", "links"].contains(&k)
    };
    let tables = Value::Object(
        c.dump_tables()
            .unwrap()
            .into_iter()
            .filter(|(k, _)| !rust_only(k))
            .map(|(k, rows)| {
                let rows = rows
                    .into_iter()
                    .map(|mut r| {
                        if k == "runs" {
                            r.remove("trial_id");
                            r.remove("variant");
                            r.remove("agent_status");
                            r.remove("agent_status_kind");
                        }
                        if k == "tasks" {
                            r.remove("pr_per_subtask");
                            r.remove("verify");
                            r.remove("reshaped");
                        }
                        if k == "asks" {
                            r.remove("options");
                            // 1.50: neither do reasons.
                            r.remove("reason");
                            // 1.71: nor what is gone on with.
                            r.remove("goes_on_with");
                        }
                        if k == "comment_threads" {
                            r.remove("code");
                            r.remove("spot");
                        }
                        if k == "task_deps" {
                            // 1.58: neither do waits for a merge.
                            r.remove("until_merged");
                            // 1.93: nor work handed on early.
                            r.remove("handed_on");
                        }
                        if k == "plans" {
                            r.remove("parts");
                            r.remove("mockup");
                        }
                        Value::Object(r)
                    })
                    .collect();
                (k, Value::Array(rows))
            })
            .collect::<Map<_, _>>(),
    );
    if let Some(d) = first_diff("tables", &golden["tables"], &tables) {
        fails.push(d);
    }
    fails
}

#[test]
fn rust_core_matches_ts_core() {
    let mut files: Vec<PathBuf> = fs::read_dir(dir())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.file_name().is_some_and(|n| n != "migrations.json"))
        .collect();
    files.sort();
    assert!(files.len() >= 8, "parity goldens missing from tests/parity");
    let mut report = String::new();
    let mut total = 0;
    for f in &files {
        let name = f.file_name().unwrap().to_string_lossy();
        let mut fails = replay(f);
        fails.retain(|line| !MEANT.contains(&format!("{name}: {line}").as_str()));
        total += fails.len();
        for line in fails.iter().take(15) {
            let _ = writeln!(report, "{name}: {line}");
        }
        if fails.len() > 15 {
            let _ = writeln!(report, "  … and {} more", fails.len() - 15);
        }
    }
    assert!(
        total == 0,
        "{total} differences from the TS core:\n{report}"
    );
}
