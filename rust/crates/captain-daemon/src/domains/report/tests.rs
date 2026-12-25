use captain_adapters::{Adapter, ClaudeCode, SessionStep, StepKind, StepTokens};
use captain_core::{Ask, Run, Task};
use serde_json::json;

use super::build::{
    RunInput, Seg, TaskInput, build_run, build_tasks, merge_down, segments_per_run, split_time,
};
use super::hints::{Lang, RunView, hints};
use super::model::{SegmentKind, Source};
use crate::clock::ms_from_iso;

const T0: &str = "2026-12-19T08:00:00.000Z";

fn at(s: i64) -> String {
    crate::clock::iso_from_ms(ms(T0) + s * 1000)
}

fn ms(t: &str) -> i64 {
    ms_from_iso(t).unwrap_or_default()
}

pub(super) fn run(
    id: &str,
    task: &str,
    created: i64,
    started: i64,
    ended: Option<i64>,
    cost: f64,
) -> Run {
    serde_json::from_value(json!({
        "id": id, "taskId": task, "role": "worker", "adapter": "claude-code", "model": "opus",
        "effort": null, "cwd": "/w", "sessionRef": "s1", "resumedFrom": null,
        "state": if ended.is_some() { "exited" } else { "working" }, "confidence": "certain",
        "takenOver": false, "lastSignal": null, "lastSignalAt": null, "tokensIn": 0, "tokensOut": 0,
        "costUsd": cost, "costIsEstimate": false, "ctxTokens": null, "ctxWindow": null, "ctxPct": null,
        "diffStat": null, "exitCode": null, "createdAt": at(created), "startedAt": at(started),
        "endedAt": ended.map(at),
    }))
    .unwrap_or_else(|e| panic!("run fixture: {e}"))
}

fn task(id: &str, parent: Option<&str>) -> Task {
    serde_json::from_value(json!({
        "id": id, "parentId": parent, "ord": 1, "title": id, "brief": "", "acceptance": "",
        "phase": "approved", "intent": "todo", "archivedAt": null, "model": null, "effort": null,
        "size": null, "leaderRunId": null, "pickedRunId": null, "version": 0,
        "createdAt": T0, "updatedAt": T0,
    }))
    .unwrap_or_else(|e| panic!("task fixture: {e}"))
}

fn ask(run: &str, created: i64, answered: Option<i64>, to: &str) -> Ask {
    serde_json::from_value(json!({
        "id": "a_1", "taskId": "t_a", "runId": run, "kind": "permission", "routeTo": to,
        "author": "agent", "body": "Run rm -rf build?\nmore", "answer": null, "decisionWikiId": null,
        "state": if answered.is_some() { "answered" } else { "open" },
        "createdAt": at(created), "answeredAt": answered.map(at),
    }))
    .unwrap_or_else(|e| panic!("ask fixture: {e}"))
}

fn step(kind: StepKind, a: i64, b: i64, label: &str, tokens: Option<(u64, u64)>) -> SessionStep {
    SessionStep {
        kind,
        start: at(a),
        end: at(b),
        label: label.to_owned(),
        tool: (kind == StepKind::Tool).then(|| "Bash".to_owned()),
        model: (kind == StepKind::Llm).then(|| "claude-opus".to_owned()),
        tokens: tokens.map(|(i, o)| StepTokens {
            input: i,
            output: o,
            cache_read: 0,
            cache_write: 0,
            cache_write_1h: 0,
        }),
        ok: (kind == StepKind::Tool).then_some(true),
        key: (kind == StepKind::Tool).then(|| label.to_owned()),
    }
}

fn seg(kind: SegmentKind, a: i64, b: i64) -> Seg {
    Seg::new(kind, a * 1000, b * 1000, "x")
}

#[test]
fn overlapping_time_counts_once_by_precedence_and_gaps_are_idle() {
    // 0–10 llm, 5–20 tool, 8–12 waiting on the person, 20–30 nothing.
    let segs = [
        seg(SegmentKind::Llm, 0, 10),
        seg(SegmentKind::Tool, 5, 20),
        seg(SegmentKind::WaitPerson, 8, 12),
    ];
    let t = split_time(&segs, 0, 30_000);
    assert_eq!(t.wall_ms, 30_000);
    assert_eq!(t.wait_person_ms, 4_000);
    assert_eq!(t.llm_ms, 8_000);
    assert_eq!(t.tool_ms, 8_000);
    assert_eq!(t.idle_ms, 10_000);
    assert_eq!(t.agent_ms(), t.wall_ms);
}

#[test]
fn a_run_gets_start_up_steps_in_its_window_asks_for_the_person_and_shared_cost() {
    let input = RunInput {
        run: run("r_1", "t_a", 0, 5, Some(100), 1.0),
        steps: Some(vec![
            // An earlier run of the same resumed session: not this run's.
            step(StepKind::Llm, -500, -490, "old", Some((1000, 1000))),
            step(StepKind::Llm, 5, 15, "plan", Some((1000, 100))),
            step(StepKind::Tool, 15, 75, "cargo test", None),
            step(StepKind::Llm, 75, 80, "done", Some((1000, 100))),
        ]),
        asks: vec![
            ask("r_1", 20, Some(50), "user"),
            ask("r_1", 60, Some(70), "leader:r_9"),
        ],
    };
    let (r, segs) = build_run(&input, ms(&at(1000)), 400);
    assert_eq!(r.source, Source::Transcript);
    let kinds: Vec<_> = segs.iter().map(|s| s.kind).collect();
    assert_eq!(
        kinds,
        [
            SegmentKind::Captain,
            SegmentKind::Llm,
            SegmentKind::Tool,
            SegmentKind::WaitPerson,
            SegmentKind::Llm,
            SegmentKind::Idle
        ]
    );
    // The tail nothing covers is a line of its own, so the rows add up to the span.
    let tail = segs.last().map(|s| (s.ms(), s.label.as_str()));
    assert_eq!(tail, Some((20_000, "做完了，等结束（验收、下一条消息）")));
    assert_eq!(r.totals.captain_ms, 5_000);
    assert_eq!(r.totals.wait_person_ms, 30_000);
    assert_eq!(
        r.totals.tool_ms, 30_000,
        "60 s of tool minus the 30 s spent waiting"
    );
    assert_eq!(r.totals.llm_ms, 15_000);
    assert_eq!(r.totals.idle_ms, 20_000);
    assert_eq!(r.totals.tokens.input, 2000);
    assert_eq!(r.totals.llm_calls, 2);
    assert_eq!(r.totals.tool_calls, 1);
    let costs: f64 = r.segments.iter().filter_map(|s| s.cost_usd).sum();
    assert!(
        (costs - 1.0).abs() < 1e-6,
        "segment costs add up to the run's: {costs}"
    );
    assert!(r.segments[3].label.starts_with("等人：Run rm -rf build?"));
}

#[test]
fn without_a_session_log_the_run_is_one_unsplit_working_stretch() {
    let input = RunInput {
        run: run("r_1", "t_a", 0, 2, Some(12), 0.5),
        steps: None,
        asks: vec![],
    };
    let (r, _) = build_run(&input, 0, 400);
    assert_eq!(r.source, Source::Events);
    assert_eq!(r.totals.llm_ms, 10_000);
    assert_eq!(r.totals.captain_ms, 2_000);
    let views = [RunView {
        run: &r,
        segs: &[],
        task: None,
        trial: false,
        lang: Lang::Zh,
    }];
    assert!(
        hints(&views, None, Lang::Zh)
            .iter()
            .any(|h| h.rule == "no_session_log")
    );
}

#[test]
fn many_short_neighbours_merge_but_long_ones_and_waits_stay() {
    let mut segs: Vec<Seg> = (0..50)
        .map(|i| {
            let mut s = seg(SegmentKind::Tool, i, i + 1);
            s.tool = Some("Read".to_owned());
            s
        })
        .collect();
    segs.push(seg(SegmentKind::WaitPerson, 50, 51));
    segs.push(seg(SegmentKind::Tool, 51, 400));
    let merged = merge_down(&mut segs, 10);
    assert_eq!(segs.len(), 10);
    assert_eq!(merged + segs.len() as u64, 52);
    assert!(segs[0].label.ends_with(" 次Read（合并）"));
    assert!(segs.iter().any(|s| s.kind == SegmentKind::WaitPerson));
    assert_eq!(segs.last().map(Seg::ms), Some(349_000));
}

/// 12/22: turns and calls alternate, so nothing merged and 6000 steps came back as 12000 segments.
#[test]
fn a_long_run_of_turns_and_calls_keeps_to_the_cap() {
    let mut segs = Vec::new();
    for i in 0..6000 {
        segs.push(seg(SegmentKind::Llm, i * 10, i * 10 + 4));
        segs.push(seg(SegmentKind::Tool, i * 10 + 4, i * 10 + 10));
    }
    // One long step, one failure and one wait, in the middle of it.
    let far = 60_000;
    segs[6001] = seg(SegmentKind::Tool, 30_004, 30_010);
    segs[6001].ok = Some(false);
    segs[8000] = seg(SegmentKind::WaitPerson, 40_000, 40_004);
    segs.push(seg(SegmentKind::Tool, far, far + 900));
    let merged = merge_down(&mut segs, 400);
    assert_eq!(segs.len(), 400);
    assert_eq!(merged, 12_001 - 400);
    assert_eq!(segs.iter().map(|s| s.merged).sum::<u64>(), 12_001);
    assert_eq!(segs.last().map(Seg::ms), Some(900_000));
    assert!(segs.windows(2).all(|w| w[0].end <= w[1].start));
    let alone = |f: fn(&Seg) -> bool| segs.iter().any(|s| s.merged == 1 && f(s));
    assert!(alone(|s| s.ok == Some(false)));
    assert!(alone(|s| s.kind == SegmentKind::WaitPerson));
    assert_eq!(segs[0].kind, SegmentKind::Tool);
    assert!(segs[0].label.ends_with("次模型回复和工具调用（合并）"));
    // Spread over the run, not one lump and the rest in detail.
    assert!(segs.iter().all(|s| s.merged < 200));
}

#[test]
fn a_report_of_many_runs_shows_less_of_each() {
    assert_eq!(segments_per_run(400, 1), 400);
    assert_eq!(segments_per_run(400, 200), 100);
    assert_eq!(segments_per_run(5000, 0), 5000);
}

#[test]
fn a_parent_adds_up_every_descendant_and_spans_them() {
    let tasks = [
        TaskInput {
            task: task("t_root", None),
            depth: 0,
        },
        TaskInput {
            task: task("t_a", Some("t_root")),
            depth: 1,
        },
        TaskInput {
            task: task("t_b", Some("t_a")),
            depth: 2,
        },
    ];
    let now = ms(&at(10_000));
    let inputs = [
        run("r_root", "t_root", 0, 1, Some(100), 1.0),
        run("r_a", "t_a", 10, 11, Some(50), 2.0),
        run("r_b", "t_b", 20, 21, Some(300), 4.0),
    ];
    let runs: Vec<_> = inputs
        .iter()
        .map(|r| {
            build_run(
                &RunInput {
                    run: r.clone(),
                    steps: Some(vec![]),
                    asks: vec![],
                },
                now,
                400,
            )
            .0
        })
        .collect();
    let out = build_tasks(&tasks, &runs, now);
    assert!((out[0].own.cost_usd - 1.0).abs() < 1e-9);
    assert!((out[0].subtree.cost_usd - 7.0).abs() < 1e-9);
    assert!((out[1].subtree.cost_usd - 6.0).abs() < 1e-9);
    assert_eq!(out[0].subtree.runs, 3);
    assert_eq!(out[0].subtree.wall_ms, 300_000);
    assert_eq!(out[0].end.as_deref(), Some(at(300).as_str()));
    assert_eq!(out[2].depth, 2);
}

#[test]
fn hints_point_at_repeats_and_model_turns_that_only_run_the_next_command() {
    let mut steps = Vec::new();
    let mut t = 0;
    for i in 0..6 {
        steps.push(step(StepKind::Llm, t, t + 3, "next", Some((100, 40))));
        let cmd = if i % 2 == 0 {
            "cargo test"
        } else {
            "git status"
        };
        steps.push(step(StepKind::Tool, t + 3, t + 63, cmd, None));
        t += 63;
    }
    steps.push(step(
        StepKind::Llm,
        t,
        t + 30,
        "summary",
        Some((5000, 2000)),
    ));
    let input = RunInput {
        run: run("r_1", "t_a", 0, 0, Some(t + 30), 2.0),
        steps: Some(steps),
        asks: vec![],
    };
    let (r, segs) = build_run(&input, 0, 400);
    let views = [RunView {
        run: &r,
        segs: &segs,
        task: None,
        trial: false,
        lang: Lang::Zh,
    }];
    let hs = hints(&views, None, Lang::Zh);
    let rules: Vec<_> = hs.iter().map(|h| h.rule).collect();
    assert!(rules.contains(&"repeated_command"), "{rules:?}");
    assert!(rules.contains(&"llm_runs_script"), "{rules:?}");
    let rep = hs.iter().find(|h| h.rule == "repeated_command");
    assert_eq!(rep.and_then(|h| h.saving_ms), Some(120_000));
    // English for an English desktop app (Luke 12/21: hints stayed Chinese in English mode).
    let en = [RunView {
        lang: Lang::En,
        ..views[0]
    }];
    let hs = hints(&en, None, Lang::En);
    let cjk = |c: char| ('\u{4e00}'..='\u{9fff}').contains(&c);
    assert!(hs.iter().all(|h| !h.message.chars().any(cjk)), "{hs:?}");
    assert!(
        hs.iter()
            .any(|h| h.message.starts_with("The same command ran"))
    );
}

#[tokio::test]
async fn the_method_reports_a_tree_depth_first_with_every_descendant() {
    let h = crate::testkit::Harness::new(false).await;
    let root = h
        .ok("task.create", json!({"title": "root", "noRepo": true}))
        .await["task"]["id"]
        .clone();
    let a = h
        .ok("task.create", json!({"title": "a", "parentId": root}))
        .await["task"]["id"]
        .clone();
    h.ok("task.create", json!({"title": "a1", "parentId": a}))
        .await;
    h.ok("task.create", json!({"title": "b", "parentId": root}))
        .await;
    let r = h.ok("task.report", json!({"id": root, "lang": "en"})).await;
    let titles: Vec<_> = r["tasks"]
        .as_array()
        .map(|t| t.iter().map(|t| t["title"].clone()).collect())
        .unwrap_or_default();
    assert_eq!(titles, [json!("root"), json!("a"), json!("a1"), json!("b")]);
    assert_eq!(r["tasks"][2]["depth"], json!(2));
    assert_eq!(r["rootId"], root);
    assert_eq!(r["runs"], json!([]));
    assert_eq!(r["tasks"][0]["subtree"]["runs"], json!(0));
}

#[test]
fn a_task_with_a_second_worker_run_is_flagged_as_rework() {
    let first = run("r_1", "t_a", 0, 1, Some(60), 0.10);
    let second = run("r_2", "t_a", 70, 71, Some(100), 0.04);
    let built: Vec<_> = [first, second]
        .into_iter()
        .map(|r| {
            build_run(
                &RunInput {
                    run: r,
                    steps: Some(vec![]),
                    asks: vec![],
                },
                0,
                400,
            )
        })
        .collect();
    let t = task("t_a", None);
    let views: Vec<_> = built
        .iter()
        .map(|(r, segs)| RunView {
            run: r,
            segs,
            task: Some(&t),
            trial: false,
            lang: Lang::Zh,
        })
        .collect();
    let hs = hints(&views, None, Lang::Zh);
    let h = hs.iter().find(|h| h.rule == "rework");
    assert_eq!(h.and_then(|h| h.run_id.as_deref()), Some("r_2"));
    // The reason is unknown (the person may have stopped the first), so nothing is promised.
    assert_eq!(h.and_then(|h| h.saving_ms), None);
    assert!(h.is_some_and(|h| h.message.contains("先后跑了 2 个 agent")));
}

#[test]
fn a_leader_between_turns_waits_for_its_subtasks() {
    let mut r = run("r_1", "t_a", 0, 0, Some(10), 0.0);
    r.role = captain_core::RunRole::Leader;
    let input = RunInput {
        run: r,
        steps: Some(vec![step(StepKind::Idle, 1, 9, "waiting for input", None)]),
        asks: vec![],
    };
    let (out, _) = build_run(&input, 0, 400);
    let idle: Vec<_> = out.segments.iter().map(|s| s.label.as_str()).collect();
    assert_eq!(idle, ["waiting for subtasks"]);
}

#[test]
fn a_trial_s_variants_are_not_rework() {
    let built: Vec<_> = [
        run("r_1", "t_a", 0, 1, Some(60), 0.01),
        run("r_2", "t_a", 0, 1, Some(50), 0.08),
    ]
    .into_iter()
    .map(|r| {
        build_run(
            &RunInput {
                run: r,
                steps: Some(vec![]),
                asks: vec![],
            },
            0,
            400,
        )
    })
    .collect();
    let t = task("t_a", None);
    let views: Vec<_> = built
        .iter()
        .map(|(r, segs)| RunView {
            run: r,
            segs,
            task: Some(&t),
            trial: true,
            lang: Lang::Zh,
        })
        .collect();
    assert!(
        hints(&views, None, Lang::Zh)
            .iter()
            .all(|h| h.rule != "rework")
    );
}

#[test]
fn an_eval_of_opus_is_no_waste_to_save() {
    let mut r = run("r_1", "t_a", 0, 1, Some(60), 0.62);
    r.model = "opus".into();
    let input = RunInput {
        run: r,
        steps: Some(vec![step(StepKind::Llm, 2, 9, "done", Some((1000, 100)))]),
        asks: vec![],
    };
    let (run, segs) = build_run(&input, 0, 400);
    let t = task("t_a", None);
    let told = |trial| {
        let view = RunView {
            run: &run,
            segs: &segs,
            task: Some(&t),
            trial,
            lang: Lang::Zh,
        };
        hints(&[view], None, Lang::Zh)
            .iter()
            .any(|h| h.rule == "big_model_small_task")
    };
    assert!(told(false));
    assert!(!told(true));
}

#[test]
fn fixed_segment_labels_read_in_english() {
    use super::english::label;
    assert_eq!(label("启动 agent"), "Starting the agent");
    assert_eq!(label("等人：要合并吗？"), "Waiting on a person: 要合并吗？");
    assert_eq!(label("3 次模型回复（合并）"), "3 × model turns (merged)");
    assert_eq!(
        label("9 次模型回复和工具调用（合并）"),
        "9 × model turns and tool calls (merged)"
    );
    assert_eq!(label("4 次Bash（合并）"), "4 × Bash (merged)");
    assert_eq!(label("cargo test"), "cargo test");
}

#[test]
fn a_wait_for_the_person_is_no_command_to_save() {
    let tool = |a, b, cmd| step(StepKind::Tool, a, b, cmd, None);
    let mut input = RunInput {
        run: run("r_1", "t_a", 0, 0, Some(1000), 1.0),
        steps: Some(vec![
            // Three questions, two of them open at once.
            tool(0, 200, "capi ask"),
            tool(0, 210, "capi ask"),
            tool(300, 460, "capi ask"),
            // A test run three times; the first one waited for a permission.
            tool(500, 620, "cargo test"),
            tool(700, 780, "cargo test"),
            tool(800, 880, "cargo test"),
        ]),
        asks: vec![
            ask("r_1", 1, Some(199), "user"),
            ask("r_1", 1, Some(209), "user"),
            ask("r_1", 301, Some(459), "user"),
            ask("r_1", 500, Some(540), "user"),
        ],
    };
    let rules = |input: &RunInput| {
        let (r, segs) = build_run(input, ms(&at(1000)), 400);
        let view = RunView {
            run: &r,
            segs: &segs,
            task: None,
            trial: false,
            lang: Lang::Zh,
        };
        hints(&[view], None, Lang::Zh)
            .into_iter()
            .map(|h| (h.rule, h.saving_ms))
            .collect::<Vec<_>>()
    };
    let found = rules(&input);
    let repeated: Vec<_> = found.iter().filter(|h| h.0 == "repeated_command").collect();
    assert_eq!(repeated, [&("repeated_command", Some(160_000))]);
    // Many runs of a quick one leave nothing to save (exploratory TQ42).
    let quick = RunInput {
        steps: Some(
            (0..8)
                .map(|i| tool(i * 10, i * 10 + 1, "git status"))
                .collect(),
        ),
        asks: vec![],
        ..input.clone()
    };
    let found = rules(&quick);
    assert!(
        !found.iter().any(|h| h.0 == "repeated_command"),
        "{found:?}"
    );
    assert!(!found.iter().any(|h| h.0 == "slow_tool"), "{found:?}");

    // No log yet: a run that has just started is no gap in the record.
    input.steps = None;
    input.run.ended_at = None;
    assert!(!rules(&input).iter().any(|h| h.0 == "no_session_log"));
}

#[test]
fn a_damaged_byte_in_the_session_log_costs_one_line() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("s1.jsonl");
    let reply = |id: &str| {
        format!(
            r#"{{"type":"assistant","timestamp":"{}","message":{{"id":"{id}"}}}}"#,
            at(1)
        )
    };
    let mut log = format!("{}\n", reply("a")).into_bytes();
    log.extend(b"{\"type\":\"user\",\"x\":\"\xff\n");
    log.extend(format!("{}\n", reply("b")).bytes());
    // The agent was stopped in the middle of a character.
    log.extend(b"{\"type\":\"user\",\"x\":\"\xe4\xb8");
    std::fs::write(&path, log).unwrap();
    let text = super::read_log(&[dir.path().join("absent"), path]).unwrap();
    assert_eq!(ClaudeCode::new().session_steps(&text).len(), 2);
}

/// Each instant looked up on its own, as the one pass through the edges must have it.
#[test]
fn time_is_split_the_same_as_by_looking_at_each_instant() {
    use SegmentKind::{Captain, Idle, Llm, Subagent, Tool, WaitPerson};
    let kinds = [WaitPerson, Llm, Subagent, Tool, Captain, Idle];
    let mut n = 7_u64;
    let mut next = |max: u64| {
        n = n.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(11);
        (n >> 33) % max
    };
    for _ in 0..200 {
        let segs: Vec<Seg> = (0..next(12))
            .map(|_| {
                let a = i64::try_from(next(50)).unwrap() - 5;
                let kind = kinds[usize::try_from(next(6)).unwrap()];
                seg(kind, a, a + i64::try_from(next(15)).unwrap())
            })
            .collect();
        let mut want = super::model::Totals::default();
        for s in 0..40 {
            let here = |g: &&Seg| g.start <= s * 1000 && g.end > s * 1000;
            let kind = segs.iter().filter(here).map(|g| g.kind).min();
            want.add_kind(kind.unwrap_or(Idle), 1000);
        }
        want.wall_ms = 40_000;
        assert_eq!(split_time(&segs, 0, 40_000), want, "{segs:?}");
    }
}
