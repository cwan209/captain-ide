#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Two versions of one eval are told opposite things: only the picked one's answer is a decision of
//! the task (real eval, 12/23).

use captain_core::domains::asks::AnswerParams;
use captain_core::domains::runs::{CreateRunParams, RunTrial};
use captain_core::domains::tasks::TaskCreateParams;
use captain_core::domains::trials::{
    CreateTrialParams, NewTrialVariant, PickParams, StopTrialParams, VariantRunParams,
};
use captain_core::{Ask, AskKind, Core, CreateAskParams, Ctx, ReadEventsParams, RunRole};

fn at(actor: &str) -> Ctx {
    Ctx::new(actor, "2026-12-23T08:00:00.000Z")
}

struct Eval {
    core: Core,
    task: String,
    trial: String,
    runs: Vec<String>,
}

impl Eval {
    fn new() -> Self {
        let mut core = Core::open_in_memory().unwrap();
        let p = TaskCreateParams {
            title: "Greeting".into(),
            ..TaskCreateParams::default()
        };
        let task = core.task_create(&at("user"), &p).unwrap().result.task.id;
        let p = CreateTrialParams {
            task_id: task.clone(),
            brief_snapshot: "do it".into(),
            brief_hash: "h".into(),
            base_sha: "abc".into(),
            budget_usd: 4.0,
            verifier_model: "sonnet".into(),
            variants: (1..=2)
                .map(|k| NewTrialVariant {
                    model: "opus".into(),
                    effort: None,
                    branch: format!("b{k}"),
                    worktree_path: format!("/wt/{k}"),
                })
                .collect(),
            id: None,
        };
        let out = core.trial_create(&at("user"), &p).unwrap().result;
        let trial = out.trial.trial.id;
        let runs = (1..=2)
            .map(|k| run(&mut core, &task, Some((&trial, k))))
            .collect();
        Self {
            core,
            task,
            trial,
            runs,
        }
    }

    fn answered(&mut self, k: usize, text: &str) -> Ask {
        let id = ask(&mut self.core, &self.task, &self.runs[k - 1]);
        answer(&mut self.core, &id, text)
    }

    fn stop(&mut self) {
        let p = StopTrialParams {
            trial_id: self.trial.clone(),
            ..StopTrialParams::default()
        };
        self.core.trial_stop(&at("user"), &p).unwrap();
    }

    fn pick(&mut self, actor: &str, k: i64) {
        let p = PickParams {
            trial_id: self.trial.clone(),
            variant: k,
            reason: "better".into(),
        };
        self.core.trial_pick(&at(actor), &p).unwrap();
    }

    fn brief(&self) -> String {
        self.core.task_brief(&self.task).unwrap().brief
    }

    fn page_of(&self, ask: &Ask) -> Option<String> {
        self.core.ask_get(&ask.id).unwrap().ask.decision_wiki_id
    }
}

fn run(core: &mut Core, task: &str, trial: Option<(&str, i64)>) -> String {
    let p = CreateRunParams {
        task_id: Some(task.into()),
        role: RunRole::Worker,
        purpose: None,
        adapter: "claude-code".into(),
        model: "opus".into(),
        effort: None,
        cwd: "/wt".into(),
        session_ref: None,
        resumed_from: None,
        run_token: format!("0123456789abcdef-{trial:?}"),
        log_path: "/l".into(),
        id: None,
        trial: trial.map(|(id, variant)| RunTrial {
            trial_id: id.into(),
            variant,
        }),
    };
    let id = core.run_create(&at("user"), &p).unwrap().result.run.run.id;
    if let Some((trial, variant)) = trial {
        let p = VariantRunParams {
            trial_id: trial.into(),
            variant,
            run_id: id.clone(),
        };
        core.trial_variant_set_run(&at("user"), &p).unwrap();
    }
    id
}

fn ask(core: &mut Core, task: &str, run: &str) -> String {
    let p = CreateAskParams {
        body: "[trial tr_0123abcd] Which language?".into(),
        task_id: Some(task.into()),
        run_id: Some(run.into()),
        kind: Some(AskKind::Question),
        route_to: Some("user".into()),
        ..CreateAskParams::default()
    };
    let by = at(&format!("run:{run}"));
    core.ask_create(&by, &p).unwrap().result.ask.id
}

fn answer(core: &mut Core, id: &str, text: &str) -> Ask {
    let p = AnswerParams {
        id: id.into(),
        text: text.into(),
    };
    let out = core.ask_answer_recording(&at("user"), &p).unwrap();
    out.result.ask
}

#[test]
fn only_the_picked_versions_answer_is_a_decision_and_a_new_pick_changes_it() {
    let mut e = Eval::new();
    let one = e.answered(1, "Chinese");
    let two = e.answered(2, "English");
    assert_eq!(
        (&one.decision_wiki_id, &two.decision_wiki_id),
        (&None, &None)
    );
    e.stop();
    assert!(!e.brief().contains("## Wiki"), "{}", e.brief());
    assert_eq!(
        e.core.runs_of_versions_not_picked(&e.task).unwrap().len(),
        2
    );

    // Captain may pick; the words stay the person's.
    e.pick("captain", 2);
    let page = e.page_of(&two).expect("a decision page");
    let shown = e.core.wiki_show(&page).unwrap().page;
    assert_eq!(shown.title, "Which language? · English");
    assert_eq!((&*shown.author, &*shown.kind), ("user", "decision"));
    assert!(!shown.body.contains("[trial"), "{}", shown.body);
    assert_eq!(e.page_of(&one), None);
    assert!(e.brief().contains("English") && !e.brief().contains("Chinese"));
    let left = e.core.runs_of_versions_not_picked(&e.task).unwrap();
    assert_eq!(left, [e.runs[0].clone()]);

    e.pick("user", 1);
    assert!(e.brief().contains("Chinese") && !e.brief().contains("English"));
    assert_eq!(e.core.wiki_show(&page).unwrap().page.state, "superseded");

    // Back again: the same page, no second one.
    e.pick("user", 2);
    assert_eq!(e.page_of(&two).as_ref(), Some(&page));
    assert!(e.brief().contains("English") && !e.brief().contains("Chinese"));

    // A question the picked version asked and nobody had answered yet.
    let late = e.answered(2, "British English");
    assert!(late.decision_wiki_id.is_some());

    let all = ReadEventsParams {
        limit: Some(1000),
        ..ReadEventsParams::default()
    };
    let events = e.core.read_events(&all).unwrap();
    let mut fresh = Core::open_in_memory().unwrap();
    fresh.replay(&events).unwrap();
    let (a, b) = (e.core.dump_tables().unwrap(), fresh.dump_tables().unwrap());
    for table in ["asks", "wiki_pages", "links"] {
        assert_eq!(a[table], b[table], "{table}");
    }
}

#[test]
fn an_ordinary_workers_answer_is_a_decision_at_once() {
    let mut e = Eval::new();
    let worker = run(&mut e.core, &e.task, None);
    let id = ask(&mut e.core, &e.task, &worker);
    assert!(answer(&mut e.core, &id, "8080").decision_wiki_id.is_some());
    assert!(e.brief().contains("8080"));
}
