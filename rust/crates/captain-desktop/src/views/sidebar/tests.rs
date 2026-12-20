use super::rows::Rows;
use super::shape::{Shape, Tone};
use super::unseen::Unseen;
use crate::store::model::{Ask, Data, Node, Run};

fn node(id: &str, parent: Option<&str>, state: &str) -> Node {
    Node {
        id: id.into(),
        title: id.into(),
        parent_id: parent.map(Into::into),
        display_state: state.into(),
        ..Node::default()
    }
}

/// a ─ a1 ─ a11, b ─ b1, c (archived)
fn data() -> Data {
    let mut c = node("c", None, "done");
    c.archived_at = Some("2026-12-19T00:00:00Z".into());
    Data {
        nodes: vec![
            node("a", None, "running"),
            node("a1", Some("a"), "running"),
            node("a11", Some("a1"), "todo"),
            node("b", None, "todo"),
            node("b1", Some("b"), "todo"),
            c,
        ],
        loaded: true,
        ..Data::default()
    }
}

fn shown(r: &Rows, d: &Data) -> Vec<String> {
    r.rows(d)
        .iter()
        .map(|r| format!("{}{}", " ".repeat(r.depth), r.node.id))
        .collect()
}

#[test]
fn only_the_current_main_task_is_unfolded_and_moving_away_folds_it_back() {
    let d = data();
    let mut r = Rows::default();
    // Before any pick the first main task is current and shows its children.
    assert_eq!(shown(&r, &d), ["a", " a1", "b"]);
    r.toggle(&d, "a1");
    assert_eq!(shown(&r, &d), ["a", " a1", "  a11", "b"]);
    // Another main task: everything else folds back up.
    r.select(&d, "b");
    assert_eq!(shown(&r, &d), ["a", "b", " b1"]);
    // Folded by hand while current: stays folded, still selected.
    r.toggle(&d, "b");
    assert_eq!(shown(&r, &d), ["a", "b"]);
    assert_eq!(r.selected(&d).map(|n| n.id.as_str()), Some("b"));
    r.step(&d, false);
    assert_eq!(shown(&r, &d), ["a", " a1", "b"]);
    assert_eq!(r.current_root(&d).as_deref(), Some("a"));
    let rows = r.rows(&d);
    assert!(rows[0].has_children && rows[0].open && !rows[2].open);
}

#[test]
fn shapes_put_needs_you_first_and_only_it_red_and_only_done_green() {
    let mut d = data();
    d.nodes[2].current_run_id = Some("r".into());
    d.nodes[2].display_state = "running".into();
    d.runs.insert(
        "r".into(),
        Run {
            id: "r".into(),
            state: "idle".into(),
            ..Run::default()
        },
    );
    assert_eq!(Shape::of(&d, &d.nodes[2]), Shape::Idle);
    assert_eq!(Shape::of(&d, &d.nodes[0]), Shape::Running);
    d.loose_asks.push(Ask {
        task_id: Some("a11".into()),
        ..Ask::default()
    });
    assert_eq!(Shape::of(&d, &d.nodes[2]), Shape::NeedsYou);
    assert_eq!(Shape::NeedsYou.tone(), Tone::NeedsYou);
    assert_eq!(Shape::Done.tone(), Tone::Success);
    assert_eq!(Shape::Failed.tone(), Tone::Neutral);
    assert_eq!(Shape::of(&d, &d.nodes[3]), Shape::Todo);
}

#[test]
fn a_task_done_after_the_app_opened_is_new_until_seen() {
    let mut d = data();
    d.nodes[3].display_state = "done".into();
    let mut u = Unseen::default();
    u.update(&d);
    assert!(!u.is_new("b"), "done before the app opened is not news");
    d.nodes[0].display_state = "done".into();
    u.update(&d);
    assert!(u.is_new("a"));
    u.seen("a");
    assert!(!u.is_new("a"));
    // Reopened and done again: news again.
    d.nodes[0].display_state = "running".into();
    u.update(&d);
    d.nodes[0].display_state = "done".into();
    u.update(&d);
    assert!(u.is_new("a"));
}
