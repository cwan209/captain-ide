use super::rows::Rows;
use super::unseen::Unseen;
use crate::store::model::{Data, Node};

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
    let beside = |r: &Rows, id: &str, down| r.beside(&d, id, down).map(|n| n.id.clone());
    assert_eq!(beside(&r, "b", false).as_deref(), Some("a"));
    assert_eq!(beside(&r, "b", true), None);
    // Its row is folded away: up is the task it is folded into.
    assert_eq!(beside(&r, "b1", false).as_deref(), Some("b"));
    r.select(&d, "a");
    assert_eq!(beside(&r, "a", false), None);
    assert_eq!(beside(&r, "a", true).as_deref(), Some("a1"));
    assert_eq!(shown(&r, &d), ["a", " a1", "b"]);
    assert_eq!(r.current_root(&d).as_deref(), Some("a"));
    let rows = r.rows(&d);
    assert!(rows[0].has_children && rows[0].open && !rows[2].open);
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

#[test]
fn a_page_gone_to_shows_its_row_and_its_subtasks() {
    let d = data();
    let mut r = Rows::default();
    r.go(&d, "a11");
    assert_eq!(shown(&r, &d), ["a", " a1", "  a11", "b"]);
    // Folded away by hand, then gone to again from elsewhere: it is there again.
    r.toggle(&d, "a");
    assert_eq!(shown(&r, &d), ["a", "b"]);
    r.go(&d, "a11");
    assert_eq!(shown(&r, &d), ["a", " a1", "  a11", "b"]);
    // A subtask gone to opens, unless it was folded by hand.
    r.go(&d, "b");
    r.go(&d, "a1");
    assert_eq!(shown(&r, &d), ["a", " a1", "  a11", "b"]);
    r.toggle(&d, "a1");
    r.go(&d, "a1");
    assert_eq!(shown(&r, &d), ["a", " a1", "b"]);
}

#[test]
fn rows_come_out_from_under_the_edge_of_a_tree_that_opens() {
    let d = data();
    let mut r = Rows::default();
    r.toggle(&d, "a1");
    let at = |share: f32| -> Vec<(String, f32, f32)> {
        r.lines(&d, &mut |_| 10., &mut |id, open| {
            if id == "a" {
                share
            } else if open {
                1.
            } else {
                0.
            }
        })
        .iter()
        .map(|l| (l.row.node.id.clone(), l.y, l.shown))
        .collect()
    };
    let row = |id: &str, y: f32, shown: f32| (id.to_owned(), y, shown);
    let open = [
        row("a", 0., 10.),
        row("a1", 10., 10.),
        row("a11", 20., 10.),
        row("b", 30., 10.),
    ];
    assert_eq!(at(1.), open);
    // Three quarters out: the last row is cut, and what is below follows the edge.
    let partly = [
        row("a", 0., 10.),
        row("a1", 10., 10.),
        row("a11", 20., 5.),
        row("b", 25., 10.),
    ];
    assert_eq!(at(0.75), partly);
    assert_eq!(at(0.25)[1..], [row("a1", 10., 5.), row("b", 15., 10.)]);
    assert_eq!(at(0.), [row("a", 0., 10.), row("b", 10., 10.)]);
}

#[test]
fn the_triangle_of_another_main_task_opens_it_at_the_first_click() {
    let d = data();
    let mut r = Rows::default();
    assert_eq!(shown(&r, &d), ["a", " a1", "b"]);
    r.toggle(&d, "b");
    assert_eq!(shown(&r, &d), ["a", "b", " b1"]);
    r.toggle(&d, "b");
    assert_eq!(shown(&r, &d), ["a", "b"]);
    r.toggle(&d, "b");
    assert_eq!(shown(&r, &d), ["a", "b", " b1"]);
}

#[test]
fn a_finished_tree_with_more_work_unfolds_unless_the_person_is_on_another_task() {
    let mut d = data();
    d.nodes[3].display_state = "done".into();
    let mut u = Unseen::default();
    assert!(u.update(&d).is_empty());
    d.nodes[3].display_state = "running".into();
    d.nodes.push(node("b2", Some("b"), "todo"));
    assert_eq!(u.update(&d), ["b"]);
    assert!(u.update(&d).is_empty(), "said once");
    let mut r = Rows::default();
    r.go(&d, "a");
    r.grew(&d, "b", true);
    assert_eq!(shown(&r, &d), ["a", " a1", "b"]);
    r.grew(&d, "b", false);
    assert_eq!(shown(&r, &d), ["a", "b", " b1", " b2"]);
    // On it, and folded by hand.
    r.toggle(&d, "b");
    assert_eq!(shown(&r, &d), ["a", "b"]);
    r.grew(&d, "b", true);
    assert_eq!(shown(&r, &d), ["a", "b", " b1", " b2"]);
}
