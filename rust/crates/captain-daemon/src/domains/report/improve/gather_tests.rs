use captain_core::domains::runs::TransitionParams;
use captain_core::{Confidence, RunRole, RunState};
use serde_json::{Value, json};

use super::super::Report;
use super::facts::{FactKind, Facts};
use crate::domain::CallOptions;
use crate::testkit::Harness;

/// The harness's clock at its start.
const T0: i64 = 1_797_000_000_000;

pub(in crate::domains) struct Kept {
    steps: Vec<Value>,
    commands: Vec<Value>,
}

/// One reply, and the command it ran.
pub(super) fn turn(second: i64, output: u64, command: Option<&str>) -> Kept {
    taking(second, output, command, 2)
}

/// The same, with a command that takes `seconds`.
pub(in crate::domains) fn taking(
    second: i64,
    output: u64,
    command: Option<&str>,
    seconds: i64,
) -> Kept {
    let at = |s: i64| crate::clock::iso_from_ms(T0 + s * 1000);
    let mut steps = vec![json!({
        "kind": "llm", "start": at(second), "end": at(second + 1), "label": "reply: nothing to do",
        "tool": null, "model": "opus", "ok": null, "key": null,
        "tokens": {"input": 0, "output": output, "cacheRead": 0, "cacheWrite": 0, "cacheWrite1h": 0},
    })];
    let mut commands = Vec::new();
    if let Some(c) = command {
        steps.push(json!({
            "kind": "tool", "start": at(second + 1), "end": at(second + 1 + seconds), "label": c,
            "tool": "Bash", "model": null, "tokens": null, "ok": true, "key": null,
        }));
        commands.push(
            json!({"start": at(second + 1), "end": at(second + 1 + seconds), "command": c, "ok": true}),
        );
    }
    Kept { steps, commands }
}

/// A run that ended after ten minutes, with these turns, as they are kept of it.
pub(in crate::domains) fn ran(h: &Harness, task: &str, role: RunRole, turns: &[Kept]) {
    let id = h.agent(role, Some(task)).run.unwrap().id;
    let p = TransitionParams {
        id: id.clone(),
        to: RunState::Exited,
        confidence: Confidence::Certain,
        signal: None,
        exit_code: Some(Some(0)),
    };
    h.rt.clock.advance(600_000);
    h.store
        .command_as("system", |c, ctx| c.run_transition(ctx, &p))
        .unwrap();
    // Every run begins at `T0`.
    h.rt.clock.advance(-600_000);
    let dir = h.rt.config.runs_dir.join(&id);
    std::fs::create_dir_all(&dir).unwrap();
    let steps: Vec<_> = turns.iter().flat_map(|t| &t.steps).collect();
    let commands: Vec<_> = turns.iter().flat_map(|t| &t.commands).collect();
    std::fs::write(dir.join("steps.json"), json!(steps).to_string()).unwrap();
    std::fs::write(dir.join("commands.json"), json!(commands).to_string()).unwrap();
}

pub(super) async fn task(h: &Harness, title: &str) -> String {
    let made = h
        .ok("task.create", json!({"title": title, "phase": "approved"}))
        .await;
    made["task"]["id"].as_str().unwrap().to_owned()
}

fn of(f: &Facts, kind: FactKind) -> Vec<String> {
    let of_kind = f.facts.iter().filter(|x| x.kind == kind);
    of_kind.map(|x| x.text.clone()).collect()
}

#[tokio::test]
async fn it_counts_calls_back_and_what_several_runs_did_alike() {
    let h = Harness::new(true).await;
    let mut ids = Vec::new();
    for i in 0..3 {
        let id = task(&h, &format!("Page {i}")).await;
        let seed = format!("cd /w/{i} && npm run seed");
        ran(
            &h,
            &id,
            RunRole::Worker,
            &[
                turn(0, 50, Some("cat README.md")),
                turn(10, 50, Some(&seed)),
            ],
        );
        ids.push(id);
    }
    // At rest after its first reply, it is woken once for nothing and once for a command.
    ran(
        &h,
        &ids[0],
        RunRole::Leader,
        &[
            turn(0, 900, None),
            turn(10, 20, None),
            turn(20, 20, Some("capi task tree")),
        ],
    );
    h.rt.clock.advance(1000);
    let worker = h.agent(RunRole::Worker, Some(&ids[1]));
    let ask = |body: &'static str, to: &'static str| {
        let p = json!({"body": body, "taskId": ids[1], "routeTo": to});
        h.call_as(&worker, "ask.create", p, CallOptions::default())
    };
    let first = ask("Stop my server?\nIt is on 4171.", "user")
        .await
        .unwrap();
    ask("Which name?", "captain").await.unwrap();
    h.rt.clock.advance(180_000);
    h.ok(
        "ask.answer",
        json!({"id": first["ask"]["id"], "text": "yes"}),
    )
    .await;

    let report = Report::new(h.rt.clone(), h.store.clone());
    let f = report.facts(&ids[2]).unwrap();
    assert_eq!(f.tasks.len(), 3, "{f:?}");
    assert_eq!((f.called_back, f.closed_by_themselves), (1, 0));
    let calls = of(&f, FactKind::CalledBack);
    assert_eq!(
        calls,
        [
            "[question] in \"Page 1\": \"Stop my server? It is on 4171.\" → the person said \"yes\" after 3 min"
        ]
    );
    let repeated = of(&f, FactKind::Repeated);
    assert_eq!(repeated.len(), 1, "{repeated:?}");
    assert!(
        repeated[0].starts_with("`npm run seed` in 3 runs: 3 turns, 9 s"),
        "{repeated:?}"
    );
    assert!(repeated[0].contains("\n     $ cd /w/2 && npm run seed"));
    assert!(of(&f, FactKind::Woken)[0].starts_with("1 turns, 1 s"));
    assert!(f.text().contains("\nC1. [question]"), "{}", f.text());
}
