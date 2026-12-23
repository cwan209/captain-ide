//! Hand-built reports (the daemon side lands in parallel), shaped like the 1.19.0 schema.

use serde_json::{Value, json};

fn totals(llm: u64, tool: u64, sub: u64, wait: u64, idle: u64, cap: u64, cost: f64) -> Value {
    json!({
        "wallMs": llm + tool + sub + wait + idle + cap,
        "llmMs": llm, "toolMs": tool, "subagentMs": sub, "waitPersonMs": wait,
        "idleMs": idle, "captainMs": cap,
        "tokens": {"input": 1200, "output": 8400, "cacheRead": 1_250_000, "cacheWrite": 42_000},
        "costUsd": cost, "costIsEstimate": false, "runs": 1, "llmCalls": 14, "toolCalls": 23
    })
}

fn seg(kind: &str, start: &str, ms: u64, label: &str, tool: Option<&str>) -> Value {
    json!({
        "kind": kind, "start": start, "end": start, "ms": ms, "label": label, "tool": tool,
        "model": if kind == "llm" { Some("claude-opus-5-5") } else { None },
        "tokens": if kind == "llm" {
            Some(json!({"input": 300, "output": 2100, "cacheRead": 310_000, "cacheWrite": 9000}))
        } else { None },
        "costUsd": if kind == "llm" { Some(0.12) } else { None },
        "ok": if kind == "tool" { Some(label != "pnpm test") } else { None },
    })
}

#[must_use]
pub fn report() -> Value {
    let mut parent = totals(600_000, 300_000, 60_000, 120_000, 30_000, 10_000, 1.84);
    parent["wallMs"] = json!(900_000);
    parent["runs"] = json!(3);
    json!({
        "rootId": "t_00000000000000000000000000000a01",
        "generatedAt": "2026-12-19T08:00:00.000Z",
        "tasks": [
            {"id": "t_00000000000000000000000000000a01", "parentId": null, "depth": 0, "title": "给首页加暗色模式",
             "intent": "todo", "start": "2026-12-19T07:40:00.000Z", "end": null,
             "own": totals(120_000, 20_000, 0, 120_000, 30_000, 5000, 0.40),
             "subtree": parent, "runIds": ["r_000000000000000000000000aaaa1111"]},
            {"id": "t_00000000000000000000000000000a02", "parentId": "t_00000000000000000000000000000a01", "depth": 1, "title": "改 CSS 变量",
             "intent": "todo", "start": null, "end": null,
             "own": totals(300_000, 200_000, 60_000, 0, 0, 3000, 0.98),
             "subtree": totals(300_000, 200_000, 60_000, 0, 0, 3000, 0.98),
             "runIds": ["r_000000000000000000000000cccc2222"]},
            {"id": "t_00000000000000000000000000000a03", "parentId": "t_00000000000000000000000000000a01", "depth": 1, "title": "写测试",
             "intent": "todo", "start": null, "end": null,
             "own": totals(180_000, 80_000, 0, 0, 0, 2000, 0.46),
             "subtree": totals(180_000, 80_000, 0, 0, 0, 2000, 0.46),
             "runIds": []}
        ],
        "runs": [
            {"runId": "r_000000000000000000000000aaaa1111", "taskId": "t_00000000000000000000000000000a01", "role": "leader",
             "model": "claude-opus-5-5", "state": "working",
             "createdAt": "2026-12-19T07:40:00.000Z", "startedAt": "2026-12-19T07:40:02.000Z",
             "endedAt": null, "source": "transcript",
             "totals": totals(120_000, 20_000, 0, 120_000, 30_000, 5000, 0.40),
             "segments": [
                seg("captain", "2026-12-19T07:40:00.000Z", 2000, "排队、启动", None),
                seg("llm", "2026-12-19T07:40:02.000Z", 45_000, "claude-opus-5-5", None),
                seg("tool", "2026-12-19T07:40:47.000Z", 1200, "src/theme.css", Some("Read")),
                seg("wait_person", "2026-12-19T07:41:00.000Z", 120_000, "问：用哪套配色？", None),
                seg("idle", "2026-12-19T07:43:00.000Z", 30_000, "等子任务", None)
             ],
             "segmentsMerged": 4},
            {"runId": "r_000000000000000000000000cccc2222", "taskId": "t_00000000000000000000000000000a02", "role": "worker",
             "model": "claude-sonnet-5-5", "state": "exited",
             "createdAt": "2026-12-19T07:44:00.000Z", "startedAt": "2026-12-19T07:44:01.000Z",
             "endedAt": "2026-12-19T07:53:00.000Z", "source": "events",
             "totals": totals(300_000, 200_000, 60_000, 0, 0, 3000, 0.98),
             "segments": [
                seg("tool", "2026-12-19T07:45:00.000Z", 95_000, "pnpm test", Some("Bash")),
                seg("subagent", "2026-12-19T07:47:00.000Z", 60_000, "找出所有颜色变量", Some("Task"))
             ],
             "segmentsMerged": 0}
        ],
        "hints": [
            {"rule": "repeated_command", "severity": "warn",
             "message": "pnpm test 跑了 6 次，每次 95s：先只跑改过的包", "taskId": "t_00000000000000000000000000000a02",
             "runId": "r_000000000000000000000000cccc2222", "savingMs": 380_000, "savingUsd": null},
            {"rule": "slow_person", "severity": "info", "message": "等你回答用了 2 分钟",
             "taskId": "t_00000000000000000000000000000a01", "runId": null, "savingMs": null, "savingUsd": null}
        ]
    })
}
