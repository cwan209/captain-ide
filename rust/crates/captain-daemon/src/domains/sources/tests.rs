#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::needless_pass_by_value
)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use captain_core::{AskListParams, Core};
use serde_json::{Value, json};

use super::service::GhFn;
use super::{GhOutput, SourcesDomain};
use crate::caller::Caller;
use crate::dispatch::Dispatcher;
use crate::domain::{CallOptions, Domain, Registry};
use crate::runtime::{Phase, Runtime};
use crate::store::Store;
use crate::testkit::{runtime, settle, store};

fn pr(extra: Value) -> Value {
    let mut base = json!({
        "number": 12, "url": "https://github.com/acme/app/pull/12", "title": "Fix it",
        "state": "OPEN", "isDraft": false, "headRefName": "feature", "headRefOid": "abcdef1234",
        "mergeable": "MERGEABLE", "reviewDecision": null, "author": {"login": "luke"},
        "repository": {"nameWithOwner": "acme/app"},
        "commits": {"nodes": [{"commit": {"statusCheckRollup": {"state": "PENDING"}}}]},
        "comments": {"nodes": []}, "reviews": {"nodes": []},
    });
    for (k, v) in extra.as_object().unwrap() {
        base[k] = v.clone();
    }
    base
}

fn answer(prs: Vec<Value>) -> GhOutput {
    GhOutput {
        code: 0,
        stdout: json!({"data": {"viewer": {"login": "luke", "pullRequests": {"nodes": prs}}}})
            .to_string(),
        stderr: String::new(),
    }
}

/// A gh that answers from a shared, changeable script and counts calls.
#[derive(Clone)]
struct FakeGh {
    next: Arc<std::sync::Mutex<GhOutput>>,
    calls: Arc<AtomicUsize>,
    delay: Duration,
}

impl FakeGh {
    fn new(first: GhOutput) -> Self {
        Self {
            next: Arc::new(std::sync::Mutex::new(first)),
            calls: Arc::new(AtomicUsize::new(0)),
            delay: Duration::ZERO,
        }
    }
    fn set(&self, out: GhOutput) {
        *self.next.lock().unwrap() = out;
    }
    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
    fn gh(&self) -> GhFn {
        let me = self.clone();
        Arc::new(move |args, input| {
            let me = me.clone();
            Box::pin(async move {
                assert_eq!(args, ["api", "graphql", "--input", "-"]);
                assert!(input.contains("query"));
                me.calls.fetch_add(1, Ordering::SeqCst);
                if !me.delay.is_zero() {
                    tokio::time::sleep(me.delay).await;
                }
                me.next.lock().unwrap().clone()
            })
        })
    }
}

struct H {
    rt: Arc<Runtime>,
    store: Arc<Store>,
    domain: Arc<SourcesDomain>,
    dispatcher: Dispatcher,
}

impl H {
    fn new(gh: &FakeGh) -> Self {
        Self::on(runtime(), gh)
    }

    fn on(rt: Arc<Runtime>, gh: &FakeGh) -> Self {
        let store = store(&rt);
        rt.plug_scope(Arc::clone(&store) as _).unwrap();
        let domain = SourcesDomain::new(&rt, &store, Some(gh.gh()));
        let mut reg = Registry::default();
        reg.begin(domain.name());
        Arc::clone(&domain).register(&mut reg).unwrap();
        rt.set_phase(Phase::Ready);
        let dispatcher = Dispatcher::new(Arc::clone(&rt), Arc::new(reg));
        Self {
            rt,
            store,
            domain,
            dispatcher,
        }
    }

    async fn call(&self, method: &str, params: Value, opts: CallOptions) -> Result<Value, String> {
        self.dispatcher
            .dispatch(
                &Caller::user(),
                method,
                params,
                opts,
                tokio_util::sync::CancellationToken::new(),
            )
            .await
            .map_err(|e| format!("{}: {}", e.code.as_str(), e.message))
    }

    async fn ok(&self, method: &str, params: Value) -> Value {
        let opts = CallOptions {
            confirmed: true,
            ..CallOptions::default()
        };
        self.call(method, params.clone(), opts)
            .await
            .unwrap_or_else(|e| panic!("{method} {params}: {e}"))
    }

    fn events(&self, kind: &str) -> Vec<Value> {
        self.store
            .query(|c: &Core| c.read_events(&captain_core::ReadEventsParams::default()))
            .unwrap()
            .into_iter()
            .map(|e| serde_json::to_value(e).unwrap())
            .filter(|e| e["type"] == kind)
            .collect()
    }
}

#[tokio::test]
async fn sources_are_managed_through_the_protocol() {
    let gh = FakeGh::new(answer(vec![]));
    let h = H::new(&gh);
    let s = h
        .ok("source.add", json!({"name": "mine", "kind": "github-pr"}))
        .await;
    assert_eq!(s["source"]["name"], "mine");
    assert_eq!(s["source"]["intervalSec"], 300);
    let bad = h
        .call(
            "source.add",
            json!({"name": "bad", "kind": "github-pr", "config": {"prs": ["acme/app"]}}),
            CallOptions::default(),
        )
        .await
        .unwrap_err();
    assert_eq!(
        bad,
        "validation: invalid github-pr config: prs: acme/app: expected owner/repo#number"
    );
    let bad = h
        .call(
            "source.set",
            json!({"source": "mine", "config": {"nope": true}}),
            CallOptions::default(),
        )
        .await
        .unwrap_err();
    assert!(bad.starts_with("validation"), "{bad}");
    let set = h
        .ok("source.set", json!({"source": "mine", "intervalSec": 600}))
        .await;
    assert_eq!(set["source"]["intervalSec"], 600);
    let list = h.ok("source.list", json!({})).await;
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    let unconfirmed = h
        .call(
            "source.remove",
            json!({"source": "mine"}),
            CallOptions::default(),
        )
        .await
        .unwrap_err();
    assert!(unconfirmed.starts_with("confirm_required"), "{unconfirmed}");
    let gone = h.ok("source.remove", json!({"source": "mine"})).await;
    assert_eq!(gone, json!({"removed": true, "subscriptionsRemoved": 0}));
}

#[tokio::test]
async fn a_poll_baselines_then_reports_only_new_facts() {
    let gh = FakeGh::new(answer(vec![pr(json!({}))]));
    let h = H::new(&gh);
    h.ok("source.add", json!({"name": "mine", "kind": "github-pr"}))
        .await;
    let first = h.ok("source.poll", json!({"source": "mine"})).await;
    assert_eq!(first, json!({"items": 1, "baseline": true, "changes": []}));
    let failed = pr(
        json!({"commits": {"nodes": [{"commit": {"statusCheckRollup": {"state": "FAILURE"}}}]}}),
    );
    gh.set(answer(vec![failed]));
    // A dry run shows what is new and commits nothing.
    let dry = h
        .call(
            "source.poll",
            json!({"source": "mine"}),
            CallOptions {
                dry_run: true,
                ..CallOptions::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(dry["changes"][0]["kind"], "pr.ci_failed");
    assert!(h.events("source.observed").is_empty());
    let second = h.ok("source.poll", json!({"source": "mine"})).await;
    let c = &second["changes"][0];
    assert_eq!(second["baseline"], false);
    assert_eq!(c["kind"], "pr.ci_failed");
    assert_eq!(c["itemKey"], "acme/app#12");
    let keys: Vec<&str> = c.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        ["kind", "observationKey", "summary", "data", "itemKey"]
    );
    let observed = h.events("source.observed");
    assert_eq!(observed.len(), 1);
    assert_eq!(
        observed[0]["actor"],
        format!("source:{}", observed[0]["entityId"].as_str().unwrap())
    );
    // Same facts again: nothing new.
    let third = h.ok("source.poll", json!({"source": "mine"})).await;
    assert_eq!(third["changes"], json!([]));
    let item = h
        .ok(
            "source.item",
            json!({"source": "mine", "key": "acme/app#12"}),
        )
        .await;
    assert_eq!(item["snapshot"]["checks"], "FAILURE");
    let seen = h
        .ok(
            "source.pr",
            json!({"pr": "https://github.com/acme/app/pull/12"}),
        )
        .await;
    assert_eq!(seen["found"], true);
    assert_eq!(seen["source"], "mine");
    // The person says "#12"; the answer has the address.
    for short in ["pr#12", "#12", "app#12"] {
        let by_number = h.ok("source.pr", json!({"pr": short})).await;
        assert_eq!(by_number, seen, "{short}");
    }
    let unseen = h.ok("source.pr", json!({"pr": "#13"})).await;
    assert_eq!(unseen["key"], "acme/app#13");
    let bad = h
        .call("source.pr", json!({"pr": "nope"}), CallOptions::default())
        .await
        .unwrap_err();
    assert!(bad.starts_with("validation: not a PR"), "{bad}");
}

#[tokio::test]
async fn a_number_in_two_repositories_is_asked_about() {
    let in_api = json!({"url": "https://github.com/acme/api/pull/12", "repository": {"nameWithOwner": "acme/api"}});
    let gh = FakeGh::new(answer(vec![pr(json!({})), pr(in_api)]));
    let h = H::new(&gh);
    h.ok("source.add", json!({"name": "mine", "kind": "github-pr"}))
        .await;
    h.ok("source.poll", json!({"source": "mine"})).await;
    let ask = async |pr: &str| {
        let params = json!({"pr": pr});
        h.call("source.pr", params, CallOptions::default()).await
    };
    let both = ask("#12").await.unwrap_err();
    assert!(
        both.contains("which one? acme/api#12, acme/app#12"),
        "{both}"
    );
    let neither = ask("#13").await.unwrap_err();
    assert!(neither.contains("Seen: acme/api, acme/app"), "{neither}");
    assert_eq!(ask("api#12").await.unwrap()["key"], "acme/api#12");
    assert!(ask("web#12").await.is_err());
}

#[tokio::test]
async fn gh_failures_fail_the_poll() {
    let gh = FakeGh::new(GhOutput {
        code: 1,
        stdout: String::new(),
        stderr: "gh: To get started with GitHub CLI, please run:  gh auth login".into(),
    });
    let h = H::new(&gh);
    h.ok("source.add", json!({"name": "mine", "kind": "github-pr"}))
        .await;
    let err = h
        .call(
            "source.poll",
            json!({"source": "mine"}),
            CallOptions::default(),
        )
        .await
        .unwrap_err();
    assert!(err.contains("gh api graphql failed (1)"), "{err}");
}

#[tokio::test(start_paused = true)]
async fn a_pr_github_refuses_for_a_while_is_not_reported_anew() {
    let gh = FakeGh::new(answer(vec![pr(json!({}))]));
    let h = H::new(&gh);
    h.ok("source.add", json!({"name": "gh", "kind": "github-pr"}))
        .await;
    h.ok("source.poll", json!({"source": "gh"})).await;
    let seen = h.ok("source.pr", json!({"pr": "acme/app#12"})).await;
    let refused = |kind: &str| GhOutput {
        code: 1,
        stdout: json!({
            "data": {"viewer": {"login": "luke", "pullRequests": {"nodes": []}}, "p0": null},
            "errors": [{"type": kind, "path": ["p0"], "message": "no"}],
        })
        .to_string(),
        stderr: "gh: no".into(),
    };
    gh.set(refused("FORBIDDEN"));
    h.ok("source.poll", json!({"source": "gh"})).await;
    // As of the poll that saw it, not of the one that could not.
    let still = h.ok("source.pr", json!({"pr": "acme/app#12"})).await;
    assert_eq!(still["status"], seen["status"]);
    assert_eq!(still["polledAt"], seen["polledAt"]);
    gh.set(answer(vec![pr(json!({}))]));
    let back = h.ok("source.poll", json!({"source": "gh"})).await;
    assert_eq!(back["changes"], json!([]));
    gh.set(refused("NOT_FOUND"));
    h.ok("source.poll", json!({"source": "gh"})).await;
    let gone = h.ok("source.pr", json!({"pr": "acme/app#12"})).await;
    assert_eq!(gone["found"], false);
}

#[tokio::test(start_paused = true)]
async fn concurrent_polls_of_one_source_share_one_fetch() {
    let mut gh = FakeGh::new(answer(vec![pr(json!({}))]));
    gh.delay = Duration::from_secs(1);
    let h = H::new(&gh);
    h.ok("source.add", json!({"name": "mine", "kind": "github-pr"}))
        .await;
    let svc = &h.domain.service;
    let (a, b) = tokio::join!(svc.poll("mine", false), svc.poll("mine", false));
    assert_eq!(a.unwrap(), b.unwrap());
    assert_eq!(gh.calls(), 1);
    svc.poll("mine", false).await.unwrap();
    assert_eq!(gh.calls(), 2);
}

#[tokio::test(start_paused = true)]
async fn the_scheduler_polls_watched_sources_and_asks_once_when_one_breaks() {
    let gh = FakeGh::new(answer(vec![]));
    let h = H::new(&gh);
    Arc::clone(&h.domain).start().await.unwrap();
    h.ok(
        "source.add",
        json!({"name": "mine", "kind": "github-pr", "intervalSec": 60}),
    )
    .await;
    settle().await;
    tokio::time::sleep(Duration::from_millis(10)).await;
    // Nobody subscribes yet: never polled.
    assert_eq!(gh.calls(), 0);
    let w: captain_core::AddWatchParams = serde_json::from_value(
        json!({"source": "mine", "match": {"kind": {"eq": "pr.ci_failed"}}, "actions": [{"do": "ask_user"}]}),
    )
    .unwrap();
    h.store
        .command_as("user", |c, ctx| c.watch_add(ctx, &w))
        .unwrap();
    settle().await;
    tokio::time::sleep(Duration::from_millis(10)).await;
    assert_eq!(gh.calls(), 1, "a never-polled source is polled at once");
    gh.set(GhOutput {
        code: 1,
        stdout: String::new(),
        stderr: "boom".into(),
    });
    for _ in 0..6 {
        tokio::time::sleep(Duration::from_secs(3600)).await;
        settle().await;
    }
    assert!(gh.calls() >= 4);
    let asks = h
        .store
        .query(|c| c.ask_list(&AskListParams::default()))
        .unwrap()
        .items;
    assert_eq!(asks.len(), 1, "one ask, not one per failure");
    assert!(
        asks[0]
            .body
            .starts_with("Source mine keeps failing to poll: gh api graphql failed (1): boom")
    );
    let src = h.store.query(|c| c.source_get("mine")).unwrap();
    assert_eq!(src.state.as_str(), "error");
    // Out of reach by now, which alone would not be worth a card yet: still the same trouble.
    gh.set(GhOutput {
        code: 1,
        stdout: String::new(),
        stderr: "error connecting to api.github.com".into(),
    });
    tokio::time::sleep(Duration::from_secs(3700)).await;
    settle().await;
    let src = h.store.query(|c| c.source_get("mine")).unwrap();
    assert_eq!(src.state.as_str(), "error");
    gh.set(answer(vec![]));
    h.ok("source.poll", json!({"source": "mine"})).await;
    let left = h
        .store
        .query(|c| c.ask_list(&AskListParams::default()))
        .unwrap()
        .items;
    assert_eq!(left[0].state.as_str(), "dismissed", "it works again");
    h.domain.clone().stop().await;
    let _ = &h.rt;
}

/// A task PR that ended drops out of "my open PRs", and the task page still says what became of it.
#[tokio::test]
async fn an_ended_pr_keeps_its_last_state_only_when_it_is_a_tasks() {
    use crate::domains::subscriptions::pr_links::record_pr;
    let mine = |n: u64, state: &str| {
        let url = format!("https://github.com/acme/app/pull/{n}");
        pr(json!({"number": n, "url": url, "state": state}))
    };
    let gh = FakeGh::new(answer(vec![mine(12, "OPEN"), mine(13, "OPEN")]));
    let h = H::new(&gh);
    let task = crate::testkit::create(&h.store, json!({"title": "Feature"}));
    record_pr(&h.store, &task.id, "https://github.com/acme/app/pull/12");
    h.ok("source.add", json!({"name": "mine", "kind": "github-pr"}))
        .await;
    h.ok("source.poll", json!({"source": "mine"})).await;
    for prs in [vec![mine(12, "MERGED"), mine(13, "MERGED")], vec![], vec![]] {
        gh.set(answer(prs));
        h.ok("source.poll", json!({"source": "mine"})).await;
    }
    let own = h.ok("source.pr", json!({"pr": "acme/app#12"})).await;
    assert_eq!(own["status"]["state"], "MERGED");
    let other = h.ok("source.pr", json!({"pr": "acme/app#13"})).await;
    assert_eq!(other["found"], false);
    assert_eq!(h.events("source.observed").len(), 2);
}

/// Real use, 12/23: Captain told the person to go and merge four PRs they had merged minutes ago.
#[tokio::test]
async fn an_agent_asking_about_an_open_pr_gets_a_fresh_answer() {
    let gh = FakeGh::new(answer(vec![pr(json!({}))]));
    let h = H::new(&gh);
    h.ok("source.add", json!({"name": "mine", "kind": "github-pr"}))
        .await;
    h.ok("source.poll", json!({"source": "mine"})).await;
    let mut captain = Caller::user();
    captain.actor = "captain".into();
    captain.kind = captain_protocol::Role::Captain;
    captain.run = Some(crate::caller::CallerRun {
        id: "r_1".into(),
        role: captain_protocol::Role::Captain,
        task_id: None,
        trial_id: None,
    });
    let state = async |who: &Caller| {
        let call = crate::testkit::call(&h.rt, who.clone());
        let seen = h.domain.service.pr_for(&call, "acme/app#12").await.unwrap();
        seen.status.unwrap().state
    };
    gh.set(answer(vec![pr(json!({"state": "MERGED"}))]));
    assert_eq!(state(&captain).await, "OPEN");
    assert_eq!(gh.calls(), 1, "seen a moment ago");
    h.rt.clock.advance(60_000);
    assert_eq!(state(&Caller::user()).await, "OPEN");
    assert_eq!(gh.calls(), 1, "the app asks often");
    assert_eq!(state(&captain).await, "MERGED");
    h.rt.clock.advance(60_000);
    assert_eq!(state(&captain).await, "MERGED");
    assert_eq!(gh.calls(), 2, "it cannot change any more");
}

/// A tree waited nearly 5 minutes for a merge that had happened (real Claude, 12/23).
#[tokio::test(start_paused = true)]
async fn a_pr_something_waits_for_is_looked_at_every_minute() {
    use crate::domains::subscriptions::pr_links::record_pr;
    let checks = |state: &str| {
        let rollup = json!({"commit": {"statusCheckRollup": {"state": state}}});
        answer(vec![pr(json!({"commits": {"nodes": [rollup]}}))])
    };
    let gh = FakeGh::new(checks("PENDING"));
    let h = H::new(&gh);
    let root = crate::testkit::create(&h.store, json!({"title": "Shop"}));
    let part = crate::testkit::create(&h.store, json!({"title": "Cart", "parentId": root.id}));
    record_pr(&h.store, &part.id, "https://github.com/acme/app/pull/12");
    Arc::clone(&h.domain).start().await.unwrap();
    h.ok("source.add", json!({"name": "mine", "kind": "github-pr"}))
        .await;
    let w: captain_core::AddWatchParams = serde_json::from_value(
        json!({"match": {"kind": {"eq": "pr.ci_failed"}}, "actions": [{"do": "ask_user"}]}),
    )
    .unwrap();
    h.store
        .command_as("user", |c, ctx| c.watch_add(ctx, &w))
        .unwrap();
    let polls = async || {
        let before = gh.calls();
        for _ in 0..60 {
            tokio::time::sleep(Duration::from_secs(20)).await;
            settle().await;
        }
        gh.calls() - before
    };
    let quick = 16..=24;
    assert!(quick.contains(&polls().await), "its checks run");
    gh.set(checks("SUCCESS"));
    polls().await;
    assert!(polls().await <= 5, "nothing waits for it");
    let done = |id: &str| {
        let v = h.store.query(|c| c.task_get(id)).unwrap().task.task.version;
        json!({"id": id, "expectVersion": v, "patch": {"intent": "done"}})
    };
    let finish = |id: &str| {
        let p = serde_json::from_value(done(id)).unwrap();
        h.store
            .command_as("user", |c, ctx| c.task_update(ctx, &p))
            .unwrap();
    };
    finish(&part.id);
    polls().await;
    assert!(
        quick.contains(&polls().await),
        "its tree waits for the merge"
    );
    // A refusal still makes the pauses longer.
    gh.set(GhOutput {
        code: 1,
        stdout: String::new(),
        stderr: "API rate limit exceeded".into(),
    });
    polls().await;
    assert!(polls().await <= 2, "it backs off");
    gh.set(checks("SUCCESS"));
    h.ok("source.poll", json!({"source": "mine"})).await;
    finish(&root.id);
    polls().await;
    polls().await;
    assert!(polls().await <= 5, "the tree is done");
    h.domain.clone().stop().await;
}

/// Four orders "#12 绿了就合" waited 2 to 4 minutes after the checks had passed (real Claude, 12/26).
#[tokio::test(start_paused = true)]
async fn a_pr_whose_checks_the_person_waits_for_is_looked_at_every_minute() {
    let gh = FakeGh::new(answer(vec![pr(json!({}))]));
    // The others share a home, and an order kept there would be for them too.
    let dir = tempfile::tempdir().unwrap();
    let h = H::on(crate::testkit::runtime_at(dir.path()), &gh);
    Arc::clone(&h.domain).start().await.unwrap();
    h.ok("source.add", json!({"name": "mine", "kind": "github-pr"}))
        .await;
    let w: captain_core::AddWatchParams = serde_json::from_value(
        json!({"match": {"kind": {"eq": "pr.ci_passed"}}, "actions": [{"do": "ask_user"}]}),
    )
    .unwrap();
    h.store
        .command_as("user", |c, ctx| c.watch_add(ctx, &w))
        .unwrap();
    let polls = async || {
        let before = gh.calls();
        for _ in 0..60 {
            tokio::time::sleep(Duration::from_secs(20)).await;
            settle().await;
        }
        gh.calls() - before
    };
    let run = crate::testkit::live_run(&h.store, None, captain_core::RunRole::Captain);
    let say = |body: &str| {
        let p = json!({"runId": run.id, "turnId": "u_1", "origin": "user", "kind": "user_text", "body": body});
        let p = serde_json::from_value(p).unwrap();
        h.store
            .command_as("user", |c, ctx| c.captain_add_message(ctx, &p))
            .unwrap();
    };
    say("#13 绿了就合");
    polls().await;
    assert!(polls().await <= 5, "it is another PR");
    // "All three", clicked on a card: no message has the number (real Claude, 12/26).
    let kept = dir.path().join("captain-merge-when-green.json");
    let at = h.rt.clock.now_ms();
    let click = json!({"https://github.com/acme/app/pull/12": {"words": "三个都合", "source": "a_1", "atMs": at, "solves": false}});
    std::fs::write(&kept, click.to_string()).unwrap();
    polls().await;
    assert!((16..=24).contains(&polls().await), "a click waits for it");
    std::fs::remove_file(&kept).unwrap();
    polls().await;
    assert!(polls().await <= 5, "it is over");
    say("#12 绿了就合");
    polls().await;
    assert!((16..=24).contains(&polls().await), "the person waits");
    gh.set(answer(vec![pr(json!({"state": "MERGED"}))]));
    polls().await;
    assert!(polls().await <= 5, "it is merged");
    h.domain.clone().stop().await;
}

/// Luke's work Mac 12/23: the task was open and its PR was not among "my open PRs", so nothing
/// ever read it and the task page said "not read yet" for good.
#[tokio::test(start_paused = true)]
async fn an_open_tasks_pr_is_read_by_name_soon_after_it_is_attached() {
    use crate::domains::subscriptions::pr_links::record_pr;
    let gh = FakeGh::new(answer(vec![]));
    let h = H::new(&gh);
    Arc::clone(&h.domain).start().await.unwrap();
    h.ok("source.add", json!({"name": "mine", "kind": "github-pr"}))
        .await;
    let w: captain_core::AddWatchParams = serde_json::from_value(
        json!({"match": {"kind": {"eq": "pr.ci_failed"}}, "actions": [{"do": "ask_user"}]}),
    )
    .unwrap();
    h.store
        .command_as("user", |c, ctx| c.watch_add(ctx, &w))
        .unwrap();
    settle().await;
    tokio::time::sleep(Duration::from_millis(10)).await;
    assert_eq!(gh.calls(), 1);

    let out = |pull: Value, errors: Value| {
        GhOutput {
        code: 1,
        stdout: json!({"data": {
            "viewer": {"login": "luke", "pullRequests": {"nodes": []}}, "p0": pull}, "errors": errors})
        .to_string(),
        stderr: "gh: it failed".into(),
    }
    };
    gh.set(out(
        Value::Null,
        json!([{"type": "FORBIDDEN", "path": ["p0"], "message": "Resource protected by organization SAML enforcement."}]),
    ));
    let task = crate::testkit::create(&h.store, json!({"title": "Feature"}));
    record_pr(&h.store, &task.id, "https://github.com/acme/app/pull/12");
    settle().await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    settle().await;
    assert_eq!(gh.calls(), 2, "it does not wait for the next interval");
    let p = h.ok("task.prs", json!({"id": task.id})).await["items"][0].clone();
    assert_eq!(
        (&p["status"], &p["sourceState"]),
        (&Value::Null, &json!("error"))
    );
    assert_eq!(
        p["sourceError"],
        "Resource protected by organization SAML enforcement. (gh is signed in as luke)"
    );

    // Whether it merged in this round of the task or an earlier one nobody saw: shown, not acted on.
    gh.set(out(
        json!({"pullRequest": pr(json!({"state": "MERGED"}))}),
        json!([]),
    ));
    h.ok("source.poll", json!({"source": "mine"})).await;
    let p = h.ok("task.prs", json!({"id": task.id})).await["items"][0].clone();
    assert_eq!(p["status"]["state"], "MERGED");
    assert_eq!(p["sourceError"], Value::Null);
    assert_eq!(h.events("source.observed").len(), 0);

    // A poll that fails as a whole says so for a PR it never got to.
    let next = crate::testkit::create(&h.store, json!({"title": "Next"}));
    record_pr(&h.store, &next.id, "https://github.com/acme/app/pull/13");
    gh.set(GhOutput {
        code: 4,
        stdout: String::new(),
        stderr: "To get started with GitHub CLI, please run:  gh auth login".into(),
    });
    let bad = h
        .call(
            "source.poll",
            json!({"source": "mine"}),
            CallOptions::default(),
        )
        .await;
    assert!(bad.is_err());
    let p = h.ok("task.prs", json!({"id": next.id})).await["items"][0].clone();
    assert!(p["sourceError"].as_str().unwrap().contains("gh auth login"));
    h.domain.clone().stop().await;
}

/// The title bar said "3 PRs to review" for 56 s after Quoll had merged the last one (real Claude,
/// 12/25).
#[tokio::test(start_paused = true)]
async fn a_pr_that_quoll_merged_is_looked_at_at_once() {
    use super::pace::PrMoved;
    let gh = FakeGh::new(answer(vec![pr(json!({}))]));
    let h = H::new(&gh);
    Arc::clone(&h.domain).start().await.unwrap();
    h.ok("source.add", json!({"name": "mine", "kind": "github-pr"}))
        .await;
    let w: captain_core::AddWatchParams = serde_json::from_value(
        json!({"match": {"kind": {"eq": "pr.merged"}}, "actions": [{"do": "ask_user"}]}),
    )
    .unwrap();
    h.store
        .command_as("user", |c, ctx| c.watch_add(ctx, &w))
        .unwrap();
    let soon = async || {
        settle().await;
        tokio::time::sleep(Duration::from_secs(2)).await;
        settle().await;
    };
    soon().await;
    assert_eq!(gh.calls(), 1);
    // Two in a row are one look.
    h.rt.bus.emit(&PrMoved);
    h.rt.bus.emit(&PrMoved);
    soon().await;
    assert_eq!(gh.calls(), 2);

    gh.set(GhOutput {
        code: 1,
        stdout: String::new(),
        stderr: "HTTP 403: API rate limit exceeded".into(),
    });
    h.rt.bus.emit(&PrMoved);
    soon().await;
    assert_eq!(gh.calls(), 3);
    h.rt.bus.emit(&PrMoved);
    soon().await;
    assert_eq!(gh.calls(), 3, "GitHub asked for a pause");
    h.domain.clone().stop().await;
}
