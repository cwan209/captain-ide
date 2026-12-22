use serde_json::{Value, json};

use super::list::{Bar, Item, List, Mode, Place, View, What, build};
use super::model::{Kind, Report};

const LINE: Mode = Mode {
    view: View::Line,
    idle: false,
};
const TIME: Mode = Mode {
    view: View::Time,
    idle: false,
};
fn seg(kind: &str, from: u32, to: u32, label: &str) -> Value {
    let at = |m: u32| format!("2026-12-21T07:{m:02}:00.000Z");
    json!({"kind": kind, "start": at(from), "end": at(to), "ms": (to - from) * 60_000, "label": label,
           "ok": if label == "pytest" { Some(false) } else { None }})
}

/// A leader (07:00–07:10: 2 min of work, then waiting) and a worker (07:02–07:08) with a
/// failing test, and a run nobody kept the steps of.
fn report() -> Report {
    Report::parse(&json!({
        "rootId": "t_a", "generatedAt": "2026-12-21T07:10:00.000Z",
        "tasks": [
            {"id": "t_a", "title": "根",
             "subtree": {"wallMs": 600_000, "llmMs": 300_000, "toolMs": 240_000, "idleMs": 480_000, "costUsd": 0.5}},
            {"id": "t_b", "parentId": "t_a", "depth": 1, "title": "子"}],
        "runs": [
            {"runId": "r_w", "taskId": "t_b", "role": "worker", "createdAt": "2026-12-21T07:02:00.000Z",
             "endedAt": "2026-12-21T07:08:00.000Z", "totals": {"costUsd": 0.4},
             "startup": {"costUsd": 0.1}, "rewarm": {"calls": 1, "tokens": 9, "costUsd": 0.05},
             "segments": [seg("llm", 2, 4, "→ Read"), seg("tool", 4, 8, "pytest")]},
            {"runId": "r_l", "taskId": "t_a", "role": "leader", "createdAt": "2026-12-21T07:00:00.000Z",
             "endedAt": "2026-12-21T07:10:00.000Z", "totals": {"costUsd": 0.1},
             "segments": [seg("llm", 0, 2, "想"), seg("idle", 2, 10, "waiting for subtasks")]},
            {"runId": "r_v", "taskId": "t_b", "role": "verifier", "createdAt": "2026-12-21T07:08:00.000Z",
             "endedAt": "2026-12-21T07:09:00.000Z",
             "totals": {"llmMs": 60_000, "costUsd": 0.0, "costIsEstimate": true}, "segments": []}],
        "planning": {"llmMs": 30_000, "costUsd": 0.2}
    }))
    .unwrap()
}

fn list() -> List {
    build(&report(), 0)
}

fn bar(item: &Item, what: impl Fn(What) -> bool) -> &Bar {
    item.bars.iter().find(|b| what(b.what)).unwrap()
}

fn near(p: Place, left: f64, width: f64) {
    assert!(
        (p.left - left).abs() < 1e-9 && (p.width - width).abs() < 1e-9,
        "{p:?} is not at {left} + {width}"
    );
}

#[test]
fn a_row_per_run_in_tree_order_then_the_plan_checks() {
    let l = list();
    let rows: Vec<_> = l
        .items
        .iter()
        .map(|x| (x.run, x.title.as_str(), x.depth))
        .collect();
    assert_eq!(
        rows,
        [
            (Some(1), "根", 0),
            (Some(0), "子", 1),
            (Some(2), "子", 1),
            (None, "", 0)
        ]
    );
    assert_eq!(l.items[0].ms(TIME), 120_000);
    assert_eq!(l.items[0].ms(Mode { idle: true, ..TIME }), 600_000);
    // The timeline has no box to count idle, so a box ticked in 时长 does not change its figures.
    assert_eq!(l.items[0].ms(Mode { idle: true, ..LINE }), 120_000);
}

#[test]
fn a_stretch_knows_its_place_in_every_view() {
    let l = list();
    let tests = bar(&l.items[1], |w| w == What::Stretch(Some(Kind::Tool), 1));
    assert!(tests.failed);
    // 07:04–07:08 of ten minutes; then after 2 of the longest run's 6 working minutes.
    near(tests.place(LINE), 0.4, 0.4);
    near(tests.place(TIME), 2.0 / 6.0, 4.0 / 6.0);
    // With idle the leader's ten minutes are the longest.
    near(tests.place(Mode { idle: true, ..TIME }), 0.2, 0.4);
}

#[test]
fn idle_is_a_thin_line_and_leaves_the_time_view_unless_counted() {
    let l = list();
    let idle = bar(&l.items[0], |w| w == What::Stretch(Some(Kind::Idle), 1));
    assert!(idle.place(LINE).alpha > 0.0 && idle.place(LINE).tall <= 0.0);
    assert!(idle.place(TIME).alpha <= 0.0);
    let counted = idle.place(Mode { idle: true, ..TIME });
    assert!(counted.alpha > 0.0 && counted.tall > 0.0);
    near(counted, 0.2, 0.8);
}

#[test]
fn a_run_without_steps_shows_its_sums() {
    let l = list();
    let sum = bar(&l.items[2], |w| matches!(w, What::Sum(Kind::Llm, 60_000)));
    near(sum.place(TIME), 0.0, 1.0 / 6.0);
    assert!(sum.place(LINE).alpha <= 0.0);
    // Its line still says when it ran.
    near(bar(&l.items[2], |w| w == What::Life).place(LINE), 0.8, 0.1);
}

#[test]
fn an_empty_report_has_no_rows() {
    let l = build(&Report::default(), 0);
    assert!(l.items.is_empty());
}
