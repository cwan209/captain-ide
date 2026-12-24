#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::super::data::fixtures::node;
use super::super::parts::Decision;
use super::*;

pub fn plan() -> PlanData {
    PlanData {
        root_id: "t_0".into(),
        nodes: vec![
            node("t_0", None, "Checkout"),
            node("t_1", Some("t_0"), "Hold stock"),
            node("t_11", Some("t_1"), "Table"),
            node("t_2", Some("t_0"), "Write the notes"),
            node("t_3", Some("t_0"), "Queue"),
            node("t_31", Some("t_3"), "Worker"),
            node("t_311", Some("t_31"), "Retry"),
        ],
        loaded: true,
        ..PlanData::default()
    }
}

#[test]
fn every_top_level_task_is_a_section_in_its_place() {
    let d = plan();
    let part = |id: &str| Section::Part(id.into());
    assert_eq!(
        sections(&d),
        [Section::Overview, part("t_1"), part("t_2"), part("t_3")]
    );
    assert_eq!(of_task(&d, "t_0"), Section::Overview);
    assert_eq!(of_task(&d, "t_311"), part("t_3"));
    assert_eq!(of_task(&d, "t_2"), part("t_2"));
    // `:::part3` in the drawing means number 3 in the list.
    assert_eq!(part_of(&d, "t_31"), Some(2));
    assert_eq!(part_of(&d, "t_2"), Some(1));
}

#[test]
fn a_flat_plan_and_ways_to_split_are_one_page() {
    let mut d = plan();
    d.nodes[1].is_option = true;
    assert!(sections(&d).is_empty() && part_of(&d, "t_3").is_none());
    d.nodes[1].is_option = false;
    d.nodes
        .retain(|n| ["t_0", "t_1", "t_2"].contains(&n.id.as_str()));
    assert!(sections(&d).is_empty());
    // The drawings of the opening colour what each task makes, so the list does too.
    assert_eq!(part_of(&d, "t_2"), Some(1));
}

#[test]
fn a_decision_is_shown_with_the_task_it_names() {
    let d = plan();
    let about = |task: Option<&str>| {
        let decision = Decision {
            task: task.map(Into::into),
            ..Decision::default()
        };
        let p = Parts {
            decisions: vec![decision],
            ..Parts::default()
        };
        of_decision(&d, &p, 0)
    };
    assert_eq!(about(None), Section::Overview);
    assert_eq!(about(Some("t_311")), Section::Part("t_3".into()));
    // Gone, or of another plan.
    for other in ["t_9", "t_"] {
        assert_eq!(about(Some(other)), Section::Overview, "{other}");
    }
}

/// Run with real Claude 12/24: parts the leader had cancelled stood first, as numbers 1 to 3.
#[test]
fn a_cancelled_part_is_not_in_the_plan() {
    let mut d = plan();
    d.nodes[1].intent = "cancelled".into();
    d.nodes[2].intent = "cancelled".into();
    assert_eq!(
        sections(&d),
        [
            Section::Overview,
            Section::Part("t_2".into()),
            Section::Part("t_3".into())
        ]
    );
    let rows = super::super::table::rows::rows(&d);
    let named: Vec<_> = rows.iter().map(|r| (r.number.as_str(), &*r.id)).collect();
    let left = [
        ("1", "t_2"),
        ("2", "t_3"),
        ("2.1", "t_31"),
        ("2.1.1", "t_311"),
    ];
    assert_eq!(named, left);
}
