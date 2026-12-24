use super::super::super::actions::tests::tree;
use super::super::super::data::{Dep, fixtures::node};
use super::super::rows::rows;
use super::*;

fn with(deps: &[(&str, &str)]) -> PlanData {
    let mut d = tree();
    d.nodes.push(node("t_0005", Some("t_0002"), "数据库"));
    d.nodes.push(node("t_0006", Some("t_0001"), "发布"));
    d.deps = deps
        .iter()
        .map(|(a, b)| Dep {
            blocker_id: format!("t_000{a}"),
            blocked_id: format!("t_000{b}"),
        })
        .collect();
    d
}

fn arrows(d: &PlanData) -> Vec<(String, String)> {
    let Some((g, ids)) = graph(d, &rows(d)) else {
        return Vec::new();
    };
    let short = |i: usize| ids[i].trim_start_matches("t_000").to_owned();
    let mut a: Vec<_> = g
        .edges
        .iter()
        .map(|e| (short(e.from), short(e.to)))
        .collect();
    a.sort();
    a
}

fn pairs(p: &[(&str, &str)]) -> Vec<(String, String)> {
    p.iter().map(|(a, b)| ((*a).into(), (*b).into())).collect()
}

#[test]
fn a_wait_on_a_group_is_on_what_the_group_ends_with() {
    // 5 then 3 are the group 2; 4 waits for the group.
    assert_eq!(
        arrows(&with(&[("5", "3"), ("2", "4")])),
        pairs(&[("3", "4"), ("5", "3")])
    );
    assert_eq!(
        arrows(&with(&[("5", "3"), ("4", "2")])),
        pairs(&[("4", "5"), ("5", "3")])
    );
}

#[test]
fn a_wait_that_follows_from_others_is_not_drawn() {
    assert_eq!(
        arrows(&with(&[("3", "4"), ("4", "6"), ("3", "6")])),
        pairs(&[("3", "4"), ("4", "6")])
    );
    assert!(graph(&with(&[]), &rows(&with(&[]))).is_none());
}

#[test]
fn members_stand_in_their_groups_frame() {
    let d = with(&[("3", "4")]);
    let (g, _) = graph(&d, &rows(&d)).unwrap();
    assert_eq!(g.groups.len(), 1);
    assert_eq!(g.groups[0].title, "1 后端");
    let framed = g.nodes.iter().filter(|n| n.group == Some(0)).count();
    assert_eq!(framed, 2);
}

#[test]
fn a_picture_with_few_steps_is_wide_rather_than_high() {
    let title = "重试日志接进 capi doctor";
    let lines = |deps: &[(&str, &str)]| {
        let mut d = with(deps);
        d.nodes.iter_mut().find(|n| n.id == "t_0006").unwrap().title = title.into();
        let (g, ids) = graph(&d, &rows(&d)).unwrap();
        let at = ids.iter().position(|i| i == "t_0006").unwrap();
        g.nodes[at].label.len()
    };
    assert_eq!(lines(&[("3", "4"), ("4", "6")]), 1);
    assert_eq!(lines(&[("5", "3"), ("3", "4"), ("4", "6")]), 2);
}

#[test]
fn a_long_title_takes_two_lines() {
    assert_eq!(label("1", "接口", LINE), ["1 接口"]);
    assert_eq!(
        label("2.1", "Write the stock reservation endpoint and more", LINE),
        ["2.1 Write the stock", "reservation endpoint…"]
    );
    assert_eq!(label("1", &"字".repeat(40), LINE).len(), 2);
}
