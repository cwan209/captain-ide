use serde_json::{Value, json};

use super::ledger::{Open, figures, rows, slowest, split, steps_caption, takeaway};
use super::model::{Kind, Report};

fn seg(kind: &str, ms: u64, label: &str) -> Value {
    json!({"kind": kind, "start": "2026-12-21T07:00:00.000Z", "end": "2026-12-21T07:00:01.000Z",
           "ms": ms, "label": label,
           "ok": if label.contains("exit 127") { Some(false) } else { None },
           "tool": if kind == "tool" { Some("Bash") } else { None },
           "costUsd": if kind == "llm" { Some(0.004) } else { None }})
}

/// A root whose leader mostly waits on two subtasks; one subtask's worker had a failing command.
fn report() -> Report {
    let v = json!({
        "rootId": "t_a", "generatedAt": "2026-12-21T07:10:00.000Z",
        "tasks": [
            {"id": "t_a", "depth": 0, "title": "根",
             "own": {"llmMs": 20_000, "idleMs": 200_000, "costUsd": 0.03, "toolCalls": 2},
             "subtree": {"wallMs": 292_000, "llmMs": 140_000, "toolMs": 60_000, "waitPersonMs": 30_000,
                         "idleMs": 300_000, "costUsd": 0.11, "costIsEstimate": true, "runs": 3,
                         "tokens": {"input": 3_300_000, "output": 35_600}}},
            {"id": "t_b", "parentId": "t_a", "depth": 1, "title": "子一",
             "subtree": {"llmMs": 70_000, "toolMs": 40_000, "costUsd": 0.05, "toolCalls": 9}},
            {"id": "t_c", "parentId": "t_a", "depth": 1, "title": "子二",
             "subtree": {"llmMs": 50_000, "toolMs": 20_000, "costUsd": 0.03, "toolCalls": 4}}
        ],
        "runs": [
            {"runId": "r_l", "taskId": "t_a", "role": "leader", "model": "haiku",
             "createdAt": "2026-12-21T07:00:00.000Z", "endedAt": "2026-12-21T07:05:00.000Z",
             "totals": {"llmMs": 20_000, "idleMs": 200_000, "costUsd": 0.03},
             "segments": [seg("llm", 20_000, "→ Read"), seg("idle", 200_000, "waiting for subtasks")]},
            {"runId": "r_b", "taskId": "t_b", "role": "worker", "model": "haiku",
             "createdAt": "2026-12-21T07:00:10.000Z", "endedAt": "2026-12-21T07:02:00.000Z",
             "totals": {"llmMs": 70_000, "toolMs": 40_000, "costUsd": 0.05},
             "segments": [seg("tool", 14_000, "pytest -q"), seg("llm", 11_000, "想"),
                          seg("tool", 400, "capi task tree exit 127"), seg("idle", 9_000, "")]},
            {"runId": "r_c", "taskId": "t_c", "role": "worker", "model": "haiku",
             "createdAt": "2026-12-21T07:02:00.000Z", "endedAt": "2026-12-21T07:04:00.000Z",
             "totals": {"llmMs": 50_000, "toolMs": 20_000, "costUsd": 0.03}, "segments": []}
        ],
        "hints": []
    });
    Report::parse(&v).unwrap_or_default()
}

#[test]
fn takeaway_says_time_cost_and_what_the_work_was() {
    let (head, more) = takeaway(&report()).unwrap();
    // Not "finished": a stopped task's report said so too (P45).
    assert_eq!(head, "用了 4m52s，花了 ~$0.11");
    // 200 s of work: 140 LLM, 60 tool. The 30 s of waiting for the person are apart.
    assert!(
        more.starts_with("干活的 3m20s 里，70% 是模型在想，30% 是在跑命令。另有 30s 在等你。"),
        "{more}"
    );
    // Idle (300 s) beats work and 200 s of it is the leader waiting: say it is normal.
    assert!(
        more.ends_with("负责人多数时间在等子任务，这是正常的等待。"),
        "{more}"
    );
    assert_eq!(takeaway(&Report::default()), None);
}

#[test]
fn a_running_task_says_so_far() {
    let mut r = report();
    r.runs[0].ended_at = None;
    assert_eq!(takeaway(&r).unwrap().0, "已经跑了 4m52s，花了 ~$0.11");
}

#[test]
fn figures_keep_waiting_apart_from_work() {
    let mut r = report();
    let vals: Vec<_> = figures(&r).into_iter().map(|x| x.1).collect();
    assert_eq!(vals, ["4m52s", "3m20s", "30s", "~$0.11"]);
    r.tasks[0].subtree.wait_person_ms = 0;
    assert_eq!(figures(&r)[2], ("等你回答", "没有".to_owned()));
}

#[test]
fn split_drops_idle_unless_asked() {
    let r = report();
    let t = &r.tasks[0].subtree;
    let kinds: Vec<_> = split(t, false).into_iter().map(|(k, _)| k).collect();
    assert_eq!(kinds, [Kind::Llm, Kind::Tool, Kind::WaitPerson]);
    assert_eq!(split(t, true).last().map(|x| x.0), Some(Kind::Idle));
}

#[test]
fn rows_unfold_root_first_then_on_request() {
    let r = report();
    let mut open = Open::default();
    let titles = |o: &Open| -> Vec<String> {
        rows(&r, o)
            .into_iter()
            .map(|x| format!("{}{}", "  ".repeat(x.depth), x.title))
            .collect()
    };
    // Root open by default: its own leader run, then the two subtasks, closed.
    assert_eq!(titles(&open), ["根", "  负责人", "  子一", "  子二"]);
    open.toggle("t:t_b", false);
    assert_eq!(
        titles(&open),
        ["根", "  负责人", "  子一", "    执行", "  子二"]
    );
    open.toggle("t:t_a", true);
    assert_eq!(titles(&open), ["根"]);
    let all = rows(&r, &Open::default());
    // The root sums its subtree; a subtask its own runs.
    assert_eq!(all[0].cost, "$0.11");
    assert_eq!(all[0].failed, 1);
    assert_eq!(all[0].caption, "3 个运行");
    assert!((all[2].cost_frac - 0.05 / 0.11).abs() < 1e-9);
    assert_eq!(all[2].failed, 1);
    assert_eq!(all[3].failed, 0);
    assert!((all[0].active_frac - 1.0).abs() < 1e-9);
    assert_eq!(all[1].caption, "haiku");
    assert!(all[1].run && !all[1].open);
}

#[test]
fn slowest_steps_skip_idle_and_mark_failures() {
    let r = report();
    let run = &r.runs[1];
    let s = slowest(run, 5);
    let labels: Vec<_> = s.iter().map(|x| x.label.as_str()).collect();
    assert_eq!(
        labels,
        ["Bash  pytest -q", "想", "Bash  capi task tree exit 127"]
    );
    assert!(s[2].failed && s[2].code && !s[1].code);
    assert_eq!(s[1].cost, "<$0.01");
    assert_eq!(steps_caption(run, s.len()), "最久的 3 步 · 共 3 步");
}

#[test]
fn a_run_without_a_reported_cost_says_so() {
    let mut r = report();
    if let Some(run) = r.runs.iter_mut().find(|x| x.run_id == "r_c") {
        run.totals.cost_usd = 0.0;
        run.totals.cost_is_estimate = true;
        run.totals.tokens.input = 63_300;
    }
    let mut open = Open::default();
    open.toggle("t:t_c", false);
    let row = rows(&r, &open).into_iter().find(|x| x.key == "r:r_c");
    assert_eq!(row.map(|x| x.cost), Some("未上报".to_owned()));
}

/// The table said $1.98 where every other place said $2.18 (Mac mini 12/22).
#[test]
fn plan_checks_have_a_row_and_count_in_the_root() {
    let mut r = report();
    r.planning = Some(super::model::Totals {
        cost_usd: 0.20,
        ..Default::default()
    });
    let rows = rows(&r, &Open::default());
    assert_eq!(rows[0].cost, "$0.31");
    assert_eq!(rows[1].title, "计划检查");
    assert_eq!(rows[1].cost, "$0.20");
    assert!(!rows[1].expandable);
    assert_eq!(figures(&r)[3].1, "~$0.31");
}

#[test]
fn a_tool_that_asked_the_person_is_as_long_as_its_own_work() {
    let mut r = report();
    let run = &mut r.runs[1];
    let seg = |kind: &str, from: u32, to: u32, label: &str| {
        let at = |s: u32| format!("2026-12-21T07:00:{s:02}.000Z");
        json!({"kind": kind, "start": at(from), "end": at(to), "ms": (to - from) * 1000, "label": label})
    };
    // Two questions open at once are one wait.
    run.segments = serde_json::from_value(json!([
        seg("tool", 0, 40, "ask"),
        seg("wait_person", 1, 30, "which?"),
        seg("wait_person", 10, 39, "and this?"),
        seg("tool", 40, 45, "make")
    ]))
    .unwrap();
    let steps: Vec<_> = slowest(run, 5)
        .into_iter()
        .map(|s| (s.label, s.ms))
        .collect();
    assert_eq!(steps, [("make".to_owned(), 5000), ("ask".to_owned(), 2000)]);
}
