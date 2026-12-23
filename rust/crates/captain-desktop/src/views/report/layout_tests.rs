use serde_json::{Value, json};

use super::fmt::epoch_ms;
use super::model::{Kind, Report};
use super::summary::{Go, detail, headline, hints, shares};
use super::timeline::{layout, ticks};

fn seg(kind: &str, start: &str, end: &str, ms: u64, label: &str) -> Value {
    json!({"kind": kind, "start": start, "end": end, "ms": ms, "label": label,
           "ok": if label == "pnpm test" { Some(false) } else { None },
           "tokens": if kind == "llm" { Some(json!({"input": 300, "output": 2100, "cacheRead": 310_000})) } else { None },
           "costUsd": if kind == "llm" { Some(0.12) } else { None },
           "model": if kind == "llm" { Some("opus") } else { None }})
}

/// A leader that is still going (from 07:40:00) and a worker of its child (07:44:00–07:46:00).
fn report() -> Value {
    json!({
        "rootId": "t_a", "generatedAt": "2026-12-19T08:00:00.000Z",
        "tasks": [
            {"id": "t_a", "depth": 0, "title": "暗色模式",
             "subtree": {"wallMs": 360_000, "llmMs": 60_000, "toolMs": 30_000, "waitPersonMs": 30_000,
                         "tokens": {"input": 1000, "output": 2000}, "costUsd": 0.5, "costIsEstimate": true, "runs": 2}},
            {"id": "t_b", "parentId": "t_a", "depth": 1, "title": "改 CSS"}
        ],
        "runs": [
            {"runId": "r_w", "taskId": "t_b", "role": "worker", "model": "sonnet", "state": "exited",
             "createdAt": "2026-12-19T07:44:00.000Z", "endedAt": "2026-12-19T07:46:00.000Z",
             "segments": [seg("tool", "2026-12-19T07:44:00.000Z", "2026-12-19T07:45:00.000Z", 60_000, "pnpm test")]},
            {"runId": "r_l", "taskId": "t_a", "role": "leader", "model": "opus", "state": "working",
             "createdAt": "2026-12-19T07:40:00.000Z",
             "segments": [
                seg("llm", "2026-12-19T07:40:00.000Z", "2026-12-19T07:41:00.000Z", 60_000, "→ Read, Bash"),
                seg("someday", "2026-12-19T07:41:00.000Z", "2026-12-19T07:42:00.000Z", 60_000, "?")
             ]}
        ],
        "hints": [
            {"rule": "repeated_command", "severity": "warn", "message": "pnpm test 跑了 6 次",
             "taskId": "t_b", "savingMs": 380_000},
            {"rule": "slow_person", "severity": "info", "message": "等你用了 2 分钟", "taskId": "t_a"}
        ]
    })
}

fn parsed() -> Report {
    Report::parse(&report()).unwrap_or_default()
}

#[test]
fn lanes_follow_the_tree_and_share_one_axis() {
    let r = parsed();
    let now = epoch_ms("2026-12-19T07:50:00.000Z").unwrap_or(0);
    let t = layout(&r, now);
    // Parent's leader first although the worker is listed first; ids are never captions.
    let captions: Vec<_> = t.lanes.iter().map(|l| l.caption.as_str()).collect();
    assert_eq!(captions, ["负责人 · opus", "执行 · sonnet"]);
    assert_eq!(t.span_ms, 600_000);
    let (l, w) = (&t.lanes[0], &t.lanes[1]);
    assert!(l.live && !w.live);
    assert!((l.from - 0.0).abs() < 1e-9 && (l.to - 1.0).abs() < 1e-9);
    assert!((w.from - 0.4).abs() < 1e-9 && (w.to - 0.6).abs() < 1e-9);
    assert_eq!(w.depth, 1);
    assert_eq!(w.task_title, "改 CSS");
    let bar = &w.bars[0];
    assert_eq!(bar.kind, Some(Kind::Tool));
    assert!(bar.failed);
    assert!((bar.from - 0.4).abs() < 1e-9 && (bar.to - 0.5).abs() < 1e-9);
    // A kind this build does not know still gets a bar.
    assert_eq!(l.bars[1].kind, None);
}

#[test]
fn a_live_run_never_ends_before_its_last_stretch() {
    let r = parsed();
    // `now` earlier than the leader's last segment end (clock skew): the lane still covers it.
    let now = epoch_ms("2026-12-19T07:41:30.000Z").unwrap_or(0);
    let t = layout(&r, now);
    let end = t.start_ms + i64::try_from(t.span_ms).unwrap_or(0);
    assert_eq!(end, epoch_ms("2026-12-19T07:46:00.000Z").unwrap_or(0));
}

#[test]
fn an_empty_report_has_no_lanes() {
    let t = layout(&Report::default(), 0);
    assert!(t.lanes.is_empty());
    assert!(t.ticks.is_empty());
}

#[test]
fn ticks_use_readable_steps_and_never_crowd() {
    let t = ticks(600_000);
    let labels: Vec<_> = t.iter().map(|x| x.label.as_str()).collect();
    assert_eq!(
        labels,
        ["+00:00", "+02:00", "+04:00", "+06:00", "+08:00", "+10:00"]
    );
    for span in [1, 999, 61_000, 3_600_000, 50_000_000, 900_000_000] {
        let n = ticks(span).len();
        assert!((1..=7).contains(&n), "{span}: {n} ticks");
    }
}

#[test]
fn shares_and_headline() {
    let r = parsed();
    let t = &r.tasks[0].subtree;
    let s = shares(t);
    let kinds: Vec<_> = s.iter().map(|x| (x.kind, x.pct)).collect();
    assert_eq!(
        kinds,
        [(Kind::Llm, 50), (Kind::Tool, 25), (Kind::WaitPerson, 25)]
    );
    assert_eq!(
        headline(t),
        [
            "总时长 6m00s",
            "agent 2m00s",
            "2 个运行",
            "1.0k→2.0k tokens",
            "~$0.50"
        ]
    );
}

#[test]
fn detail_reads_without_colour() {
    let r = parsed();
    let llm = &r.runs[1].segments[0];
    assert_eq!(
        detail(llm),
        [
            "🧠 LLM · 1m00s",
            "调用 Read, Bash",
            "opus · 310k→2.1k tokens · ~$0.12"
        ]
    );
    let tool = &r.runs[0].segments[0];
    assert!(detail(tool).contains(&"✗ 这一步失败了".to_owned()));
}

#[test]
fn hints_name_the_subtask_not_the_root() {
    let h = hints(&parsed());
    assert_eq!(h[0].text, "［改 CSS］pnpm test 跑了 6 次");
    assert!(h[0].warn);
    assert_eq!(h[0].saving.as_deref(), Some("约可省 6m20s"));
    assert_eq!(h[1].text, "等你用了 2 分钟");
    assert_eq!(h[1].saving, None);
    assert_eq!((h[0].lead, h[1].lead), ("可以更快：", "留意："));
    // The button leads to the run of the task it is about.
    assert_eq!(h[0].go, Some(Go::Run("r_w".into())));
    // A message that names the task itself is not given the name again.
    let mut r = parsed();
    r.hints[0].message = "「改 CSS」先后跑了 2 个 agent".into();
    assert_eq!(hints(&r)[0].text, "「改 CSS」先后跑了 2 个 agent");
}

#[test]
fn context_nobody_used_is_a_hint_once_it_costs_enough() {
    let with = |unused: f64| {
        let mut v = report();
        v["runs"][0]["totals"] = json!({"costUsd": 1.0});
        v["runs"][0]["context"] = json!({"tokens": 9, "unusedUsd": unused});
        hints(&Report::parse(&v).unwrap())
    };
    assert_eq!(with(0.01).len(), 2);
    let h = with(0.2);
    // After the daemon's warning, before its note.
    assert_eq!(h[1].go, Some(Go::Costs));
    assert_eq!(
        h[1].text,
        "启动时带上、后来没用到的内容花了 ~$0.20，占 20%。"
    );
}

#[test]
fn a_run_without_a_model_is_named_by_its_llm_calls() {
    let mut v = report();
    v["runs"][1]["model"] = json!("");
    let r = Report::parse(&v).unwrap_or_default();
    let t = layout(&r, epoch_ms("2026-12-19T08:00:00.000Z").unwrap_or(0));
    let captions: Vec<_> = t.lanes.iter().map(|l| l.caption.as_str()).collect();
    assert_eq!(captions, ["负责人 · opus", "执行 · sonnet"]);
}
