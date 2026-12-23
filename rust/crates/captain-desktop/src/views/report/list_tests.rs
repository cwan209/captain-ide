use serde_json::{Value, json};

use super::costs::Part;
use super::list::{Bar, Item, List, Mode, Place, View, What, build, legend, part_of};
use super::model::{Kind, Report, Run};

pub(super) const LINE: Mode = Mode {
    view: View::Line,
    idle: false,
};
pub(super) const TIME: Mode = Mode {
    view: View::Time,
    idle: false,
};
pub(super) const COST: Mode = Mode {
    view: View::Cost,
    idle: false,
};

fn seg(kind: &str, from: u32, to: u32, label: &str) -> Value {
    let at = |m: u32| format!("2026-12-21T07:{m:02}:00.000Z");
    json!({"kind": kind, "start": at(from), "end": at(to), "ms": (to - from) * 60_000, "label": label,
           "ok": if label == "pytest" { Some(false) } else { None }})
}

/// A leader (07:00–07:10: 2 min of work, then waiting) and a worker (07:02–07:08) with a
/// failing test, and a run nobody kept the steps of.
pub(super) fn report() -> Report {
    Report::parse(&json!({
        "rootId": "t_a", "generatedAt": "2026-12-21T07:10:00.000Z",
        "tasks": [
            {"id": "t_a", "title": "根",
             "subtree": {"wallMs": 600_000, "llmMs": 300_000, "toolMs": 240_000, "idleMs": 480_000, "costUsd": 0.5}},
            {"id": "t_b", "parentId": "t_a", "depth": 1, "title": "子"}],
        "runs": [
            {"runId": "r_w", "taskId": "t_b", "role": "worker", "createdAt": "2026-12-21T07:02:00.000Z",
             "endedAt": "2026-12-21T07:08:00.000Z", "totals": {"llmMs": 120_000, "toolMs": 240_000, "costUsd": 0.4},
             "startup": {"costUsd": 0.1}, "rewarm": {"calls": 1, "tokens": 9, "costUsd": 0.05},
             "segments": [seg("llm", 2, 4, "→ Read"), seg("tool", 4, 8, "pytest")]},
            {"runId": "r_l", "taskId": "t_a", "role": "leader", "createdAt": "2026-12-21T07:00:00.000Z",
             "endedAt": "2026-12-21T07:10:00.000Z", "totals": {"llmMs": 120_000, "idleMs": 480_000, "costUsd": 0.1},
             "segments": [seg("llm", 0, 2, "想"), seg("idle", 2, 10, "waiting for subtasks")]},
            {"runId": "r_v", "taskId": "t_b", "role": "verifier", "createdAt": "2026-12-21T07:08:00.000Z",
             "endedAt": "2026-12-21T07:09:00.000Z",
             "totals": {"llmMs": 60_000, "costUsd": 0.0, "costIsEstimate": true}, "segments": []}],
        "planning": {"llmMs": 30_000, "costUsd": 0.2}
    }))
    .unwrap()
}

pub(super) fn list() -> List {
    build(&report(), 0)
}

pub(super) fn bar(item: &Item, what: impl Fn(What) -> bool) -> &Bar {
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
    let gone = tests.place(COST);
    assert!(gone.alpha <= 0.0 && gone.width <= 0.0);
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
fn money_fills_a_row_up_to_what_the_run_cost() {
    let l = list();
    let parts: Vec<_> = l.items[1]
        .bars
        .iter()
        .filter_map(|b| match b.what {
            What::Money(p, _) => Some((p, b.place(COST))),
            _ => None,
        })
        .collect();
    let names: Vec<_> = parts.iter().map(|x| x.0).collect();
    assert_eq!(names, [Part::Startup, Part::Rewarm, Part::Work]);
    // The worker is the dearest run, so its parts fill the row.
    near(parts[0].1, 0.0, 0.25);
    near(parts[2].1, 0.375, 0.625);
    let checks = bar(&l.items[3], |w| {
        matches!(w, What::Money(Part::PlanCheck, _))
    });
    near(checks.place(COST), 0.0, 0.5);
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
fn a_bar_slides_between_two_places() {
    let from = Place {
        left: 0.0,
        width: 0.2,
        alpha: 1.0,
        tall: 0.0,
    };
    let to = Place {
        left: 0.5,
        width: 0.4,
        alpha: 0.0,
        tall: 1.0,
    };
    assert_eq!(from.towards(to, 0.0), from);
    near(from.towards(to, 0.5), 0.25, 0.3);
    assert!((from.towards(to, 1.0).alpha).abs() < 1e-9);
}

#[test]
fn the_legend_adds_up_in_each_view() {
    let l = list();
    let texts = |m: Mode| -> Vec<String> {
        legend(&l, m)
            .into_iter()
            .map(|(_, name, v)| format!("{name} {v}"))
            .collect()
    };
    let work = ["模型在想 5m00s · 56%", "在跑命令 4m00s · 44%"];
    assert_eq!(texts(LINE), work);
    assert_eq!(texts(TIME), work);
    assert_eq!(
        texts(Mode { idle: true, ..TIME }),
        [
            "模型在想 5m00s · 29%",
            "在跑命令 4m00s · 24%",
            "空闲 8m00s · 47%"
        ]
    );
    // 0.5 of runs and 0.2 of plan checks.
    let cost = texts(COST);
    assert_eq!(cost[0], "启动会话 ~$0.10 · 14%");
    assert!(
        cost.contains(&"计划检查 ~$0.20 · 29%".to_owned()),
        "{cost:?}"
    );
}

#[test]
fn an_empty_report_has_no_rows() {
    let l = build(&Report::default(), 0);
    assert!(l.items.is_empty() && l.total.is_empty());
}

/// Two tools side by side, and a tool that asks: a question from 07:06 to 07:08.
fn overlapping() -> List {
    let mut r = report();
    let run = &mut r.runs[0];
    let segments = json!([
        seg("tool", 2, 4, "cat a"),
        seg("tool", 2, 5, "cat b"),
        seg("tool", 5, 8, "ask"),
        seg("wait_person", 6, 8, "which one?")
    ]);
    run.segments = serde_json::from_value(segments).unwrap();
    run.totals.llm_ms = 0;
    run.totals.tool_ms = 240_000;
    run.totals.wait_person_ms = 120_000;
    build(&r, 0)
}

#[test]
fn steps_side_by_side_count_once() {
    let l = overlapping();
    let run = &l.items[1];
    assert_eq!(run.ms(TIME), 360_000);
    let wide = |i: usize| bar(run, |w| matches!(w, What::Stretch(_, n) if n == i)).place(TIME);
    near(wide(0), 0.0, 2.0 / 6.0);
    near(wide(1), 2.0 / 6.0, 1.0 / 6.0);
    near(wide(2), 3.0 / 6.0, 1.0 / 6.0);
    near(wide(3), 4.0 / 6.0, 2.0 / 6.0);
}

#[test]
fn a_wait_lies_over_the_tool_that_asked() {
    let l = overlapping();
    let run = &l.items[1];
    // 07:07 on the ten-minute axis.
    let i = run.hit(LINE, 0.7, 1000.0).unwrap();
    assert_eq!(run.bars[i].what, What::Stretch(Some(Kind::WaitPerson), 3));
}

#[test]
fn a_short_command_shows_on_the_turn_it_ran_in() {
    let mut r = report();
    let segments = json!([seg("llm", 2, 8, "想"), seg("tool", 4, 5, "ls")]);
    r.runs[0].segments = serde_json::from_value(segments).unwrap();
    let l = build(&r, 0);
    let run = &l.items[1];
    let i = run.hit(LINE, 0.45, 1000.0).unwrap();
    assert_eq!(run.bars[i].what, What::Stretch(Some(Kind::Tool), 1));
}

/// An eval's runs all stood there as 「执行」 or 「验收」 of one task (12/23).
#[test]
fn an_evals_runs_say_whose_they_are() {
    let mut run = Run {
        role: "worker".into(),
        model: "opus".into(),
        ..Run::default()
    };
    assert_eq!(part_of(&run, None), "执行");
    assert_eq!(part_of(&run, Some(1)), "评测 #1 opus 执行");
    // A verifier's own model is not the version's.
    run.role = "verifier".into();
    assert_eq!(part_of(&run, Some(1)), "评测 #1 验收");
}
