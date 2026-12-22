#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use captain_core::domains::asks::AnswerParams;
use captain_core::{Ask, AskKind, AskListParams, CreateAskParams, RunRole};
use captain_protocol::Role;
use serde_json::json;

use super::super::{Browser, BrowserOptions, OpenParams};
use super::{body, host_of, refused_host};
use crate::caller::{Caller, CallerRun};
use crate::domain::Domain;
use crate::store::Store;
use crate::testkit::{self, FakeRuns, RunCall};

struct World {
    _dir: tempfile::TempDir,
    store: Arc<Store>,
    runs: Arc<FakeRuns>,
    browser: Arc<Browser>,
    root: String,
    agent: crate::domain::Call,
}

async fn world() -> World {
    let dir = tempfile::tempdir().unwrap();
    let rt = testkit::runtime_at(dir.path());
    let store = testkit::store(&rt);
    let runs = FakeRuns::new(&store);
    rt.plug_run_control(Arc::clone(&runs) as _).unwrap();
    let browser = Browser::new(
        Arc::clone(&rt),
        Arc::clone(&store),
        BrowserOptions::from_config(&rt.config),
    );
    Arc::clone(&browser).start().await.unwrap();
    let root = testkit::create(&store, json!({ "title": "Web app" }));
    let leaf = testkit::create(&store, json!({ "title": "Login", "parentId": root.id }));
    let run = testkit::live_run(&store, Some(&leaf.id), RunRole::Worker);
    let agent = testkit::call(
        &rt,
        Caller {
            token: None,
            actor: format!("run:{}", run.id),
            kind: Role::Worker,
            run: Some(CallerRun {
                id: run.id,
                role: Role::Worker,
                task_id: Some(leaf.id),
                trial_id: None,
            }),
        },
    );
    World {
        _dir: dir,
        store,
        runs,
        browser,
        root: root.id,
        agent,
    }
}

impl World {
    /// An agent's `browser open` of a host it may not act on: refused before any Chrome starts.
    async fn refused(&self, url: &str) -> String {
        let p = OpenParams {
            url: url.to_owned(),
            task_id: None,
        };
        let e = self.browser.open(p, &self.agent).await.unwrap_err();
        assert!(e.body.message.contains("allowed hosts"), "{e}");
        let hint = e.body.hint.unwrap_or_default();
        assert!(hint.contains("Needs you"), "{hint}");
        hint
    }

    fn open_asks(&self) -> Vec<Ask> {
        let p = AskListParams {
            task_id: Some(self.root.clone()),
            ..AskListParams::default()
        };
        let mut items = self.store.query(|c| c.ask_list(&p)).unwrap().items;
        items.retain(|a| a.state == captain_core::AskState::Open);
        items
    }

    async fn answer(&self, id: &str, text: &str) {
        let p = AnswerParams {
            id: id.to_owned(),
            text: text.to_owned(),
        };
        self.store
            .command_as("user", |c, ctx| c.ask_answer(ctx, &p))
            .unwrap();
        // The answer is acted on in a spawned task.
        for _ in 0..50 {
            testkit::settle().await;
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    }
}

#[tokio::test]
async fn a_refused_host_asks_the_person_once_per_host() {
    let w = world().await;
    let first = w.refused("https://Example.com/login").await;
    let again = w.refused("https://example.com/other").await;
    let asks = w.open_asks();
    assert_eq!(asks.len(), 1);
    let a = &asks[0];
    // Either refusal names the ask to wait on, and the card has buttons.
    let wait = format!("capi wait --any {}:answered", a.id);
    assert!(first.contains(&wait) && again.contains(&wait), "{first}");
    assert_eq!(a.options, ["Allow", "Don't allow"]);
    assert_eq!(a.route_to, "user");
    assert_eq!(a.task_id.as_deref(), Some(w.root.as_str()));
    assert_eq!(a.run_id, w.agent.caller.run.as_ref().map(|r| r.id.clone()));
    assert_eq!(host_of(a), Some("example.com"));
    assert!(a.body.contains("for this task tree?"), "{}", a.body);

    w.refused("https://api.example.org/").await;
    assert_eq!(w.open_asks().len(), 2);
}

#[tokio::test]
async fn yes_allows_the_host_for_the_tree_and_tells_the_agent() {
    let w = world().await;
    w.refused("https://example.com/").await;
    let ask = w.open_asks().remove(0);
    w.answer(&ask.id, "Allow").await;
    assert_eq!(
        w.browser.load_allow(&w.root),
        vec!["example.com".to_owned()]
    );
    let run = w.agent.caller.run.as_ref().unwrap().id.clone();
    assert!(
        w.runs.calls().iter().any(
            |c| matches!(c, RunCall::Send(r, t) if *r == run && t.contains("allowed example.com"))
        ),
        "{:?}",
        w.runs.calls()
    );
    assert!(w.open_asks().is_empty());
}

#[tokio::test]
async fn anything_else_declines_and_a_new_refusal_asks_again() {
    let w = world().await;
    w.refused("https://example.com/").await;
    let ask = w.open_asks().remove(0);
    w.answer(&ask.id, "no, not that site").await;
    assert!(w.browser.load_allow(&w.root).is_empty());
    w.refused("https://example.com/").await;
    assert_eq!(w.open_asks().len(), 1);
}

#[tokio::test]
async fn an_agent_cannot_word_its_own_allow_host_ask() {
    let w = world().await;
    let actor = w.agent.caller.actor.clone();
    let p = CreateAskParams {
        options: Vec::new(),
        body: body(&w.root, "evil.example"),
        task_id: Some(w.root.clone()),
        run_id: None,
        kind: Some(AskKind::Question),
        route_to: Some("user".into()),
        request_id: None,
    };
    let ask = w
        .store
        .command_as(&actor, |c, ctx| c.ask_create(ctx, &p))
        .unwrap()
        .ask;
    w.answer(&ask.id, "yes").await;
    assert!(w.browser.load_allow(&w.root).is_empty());
}

#[test]
fn refused_host_is_stored_form() {
    assert_eq!(
        refused_host("https://Example.COM.:8443/x").as_deref(),
        Some("example.com")
    );
    assert_eq!(refused_host("not a url"), None);
}
