use std::collections::HashSet;

use crate::store::model::{Ask, Run};

use super::*;
use crate::ui::tone::Tone;

fn node(id: &str, state: &str, kids: u32) -> Node {
    Node {
        id: id.into(),
        display_state: state.into(),
        child_count: kids,
        current_run_id: Some(format!("r_{id}")),
        ..Node::default()
    }
}

fn run(id: &str, task: &str, role: &str, state: &str) -> (String, Run) {
    let r = Run {
        id: id.into(),
        task_id: Some(task.into()),
        role: role.into(),
        state: state.into(),
        ..Run::default()
    };
    (id.into(), r)
}

#[test]
fn asks_win_then_options_then_verifiers_then_idle_leaves() {
    let leaf = node("leaf", "running", 0);
    let parent = node("parent", "running", 2);
    let mut d = Data {
        nodes: vec![leaf.clone(), parent.clone()],
        ..Data::default()
    };
    assert_eq!(Status::of(&d, &leaf), Status::Running);
    d.runs.extend([
        run("r_leaf", "leaf", "worker", "idle"),
        run("r_parent", "parent", "leader", "idle"),
    ]);
    assert_eq!(Status::of(&d, &leaf), Status::Idle);
    // A finished turn waits on the tree, not on the person: only an ask says "needs you".
    assert_eq!(Status::Idle.label(), "没人在做");
    // A parent's leader idles while its children work: still running.
    assert_eq!(Status::of(&d, &parent), Status::Running);
    d.runs.extend([run("r_v", "leaf", "verifier", "working")]);
    assert_eq!(Status::of(&d, &leaf), Status::Verifying);
    // A verifier that has ended no longer counts.
    if let Some(v) = d.runs.get_mut("r_v") {
        v.state = "exited".into();
    }
    assert_eq!(Status::of(&d, &leaf), Status::Idle);
    let (id, mut check) = run("r_p", "leaf", "verifier", "working");
    check.purpose = Some("plan_check".into());
    d.runs.insert(id, check);
    assert_eq!(Status::of(&d, &leaf), Status::PlanCheck);
    let mut option = node("o", "todo", 0);
    option.is_option = true;
    assert_eq!(Status::of(&d, &option), Status::Option);
    d.loose_asks.push(Ask {
        task_id: Some("leaf".into()),
        ..Ask::default()
    });
    assert_eq!(Status::of(&d, &leaf), Status::NeedsYou);
    assert_eq!(Status::of(&d, &node("x", "draft", 0)), Status::Draft);
    assert_eq!(Status::of(&d, &node("x", "ready", 0)), Status::Todo);
    // #670: marked blocked (a pause) reads apart from waiting on a blocker.
    let mut paused = node("p", "blocked", 2);
    assert_eq!(Status::of(&d, &paused), Status::Blocked);
    paused.intent = "blocked".into();
    assert_eq!(Status::of(&d, &paused), Status::Paused);
}

#[test]
fn a_task_whose_check_commands_run_is_being_checked() {
    let mut leaf = node("leaf", "running", 0);
    leaf.intent = "verify".into();
    let mut d = Data {
        nodes: vec![leaf.clone()],
        ..Data::default()
    };
    d.runs.extend([run("r_leaf", "leaf", "worker", "idle")]);
    assert_eq!(Status::of(&d, &leaf), Status::Verifying);
    leaf.intent = "todo".into();
    assert_eq!(Status::of(&d, &leaf), Status::Idle);
}

#[test]
fn a_parent_is_idle_once_nothing_below_it_works() {
    let top = node("top", "running", 1);
    let mut kid = node("kid", "running", 0);
    kid.parent_id = Some("top".into());
    let mut d = Data {
        nodes: vec![top.clone(), kid],
        ..Data::default()
    };
    d.runs.extend([
        run("r_top", "top", "leader", "idle"),
        run("r_kid", "kid", "worker", "working"),
    ]);
    assert_eq!(Status::of(&d, &top), Status::Running);
    // Its leader stopped, its subtask still at work: not "to do".
    assert_eq!(Status::of(&d, &node("top", "todo", 1)), Status::Running);
    if let Some(r) = d.runs.get_mut("r_kid") {
        r.state = "idle".into();
    }
    assert_eq!(Status::of(&d, &top), Status::Idle);
    // The leader's own turn counts too.
    if let Some(r) = d.runs.get_mut("r_top") {
        r.agent_status = Some("working".into());
    }
    assert_eq!(Status::of(&d, &top), Status::Running);
}

#[test]
fn an_agent_at_work_never_reads_idle_or_draft() {
    let draft = node("d", "draft", 0);
    let leaf = node("leaf", "running", 0);
    let mut d = Data {
        nodes: vec![draft.clone(), leaf.clone()],
        ..Data::default()
    };
    d.runs.extend([
        run("r_d", "d", "leader", "idle"),
        run("r_leaf", "leaf", "worker", "idle"),
    ]);
    assert_eq!(Status::of(&d, &draft), Status::Draft);
    assert_eq!(Status::of(&d, &leaf), Status::Idle);
    for r in d.runs.values_mut() {
        r.agent_status = Some("working".into());
    }
    assert_eq!(Status::of(&d, &draft), Status::Planning);
    assert_eq!(Status::of(&d, &leaf), Status::Running);
    if let Some(r) = d.runs.get_mut("r_d") {
        (r.state, r.agent_status) = ("working".into(), None);
    }
    assert_eq!(Status::of(&d, &draft), Status::Planning);
    // It handed the plan in and stopped.
    if let Some(r) = d.runs.get_mut("r_d") {
        r.agent_status = Some("done".into());
    }
    assert_eq!(Status::of(&d, &draft), Status::Draft);
}

#[test]
fn each_colour_means_one_thing() {
    use Status::*;
    let all = [
        NeedsYou, Running, Idle, Verifying, PlanCheck, Planning, Failed, Blocked, Paused, Draft,
        Todo, Done, Cancelled, Option, Archived,
    ];
    for s in all {
        let want = match s {
            NeedsYou => Tone::Waiting,
            Done => Tone::Success,
            Failed => Tone::NeedsYou,
            Running | Verifying | PlanCheck | Planning => Tone::Running,
            _ => Tone::Text,
        };
        assert_eq!(s.tone(), want, "{s:?}");
    }
    // Two states of different colours never share a shape, so none relies on colour alone.
    for (a, b) in all.iter().flat_map(|a| all.iter().map(move |b| (a, b))) {
        assert!(
            a.shape() != b.shape() || a.tone() == b.tone(),
            "{a:?} {b:?}"
        );
    }
    let labels: HashSet<_> = all.iter().map(|s| s.label()).collect();
    assert_eq!(labels.len(), all.len());
}

/// The daemon's "todo" and "draft" stand for more than their words (12/24).
#[test]
fn not_started_is_said_only_of_what_nobody_touched_and_nothing_holds() {
    let mut d = Data {
        nodes: vec![
            node("first", "ready", 0),
            node("then", "todo", 0),
            node("above", "todo", 1),
            node("below", "todo", 0),
            node("plan", "draft", 0),
        ],
        ..Data::default()
    };
    d.nodes[3].parent_id = Some("above".into());
    let of = |d: &Data, i: usize| Status::of(d, &d.nodes[i]);
    assert_eq!(of(&d, 0), Status::Todo);
    assert_eq!(of(&d, 1), Status::Todo);
    d.deps
        .push(crate::views::task::fixtures::dep("first", "then"));
    assert_eq!(of(&d, 1), Status::Blocked, "waits for the first");
    d.nodes[2].intent = "blocked".into();
    assert_eq!(of(&d, 3), Status::Blocked, "what is above it is paused");
    let (id, mut stopped) = run("r", "first", "worker", "killed");
    d.runs.insert(id.clone(), stopped.clone());
    assert_eq!(of(&d, 0), Status::Idle, "stopped halfway");
    stopped.variant = Some(1);
    d.runs.insert(id, stopped);
    assert_eq!(of(&d, 0), Status::Todo, "an eval's version is not its work");
    d.nodes[4].intent = "cancelled".into();
    assert_eq!(of(&d, 4), Status::Cancelled);
    d.nodes[4].intent = "done".into();
    assert_eq!(of(&d, 4), Status::Done);
}
