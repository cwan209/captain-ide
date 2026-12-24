use serde_json::json;

use super::*;
use crate::views::task::fixtures::{dep, get, tree, with_run};

fn refused(d: &Data, id: &str, pick: Pick) -> Vec<(String, Option<&'static str>)> {
    choices(d, get(d, id), pick)
        .into_iter()
        .map(|c| (c.id, c.refused))
        .collect()
}

#[test]
fn move_greys_itself_its_subtree_and_its_parent() {
    let d = tree();
    let got = refused(&d, "t_2", Pick::Move);
    let ids: Vec<&str> = got.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(ids, ["t_1", "t_2", "t_4", "t_3"], "tree order");
    let open: Vec<&str> = got
        .iter()
        .filter(|(_, r)| r.is_none())
        .map(|(id, _)| id.as_str())
        .collect();
    assert_eq!(open, ["t_3"]);
    let depths: Vec<usize> = choices(&d, get(&d, "t_2"), Pick::Move)
        .iter()
        .map(|c| c.depth)
        .collect();
    assert_eq!(depths, [0, 1, 2, 1]);
}

#[test]
fn dep_greys_itself_and_its_ancestors() {
    let d = tree();
    let open: Vec<String> = refused(&d, "t_4", Pick::Dep)
        .into_iter()
        .filter(|(_, r)| r.is_none())
        .map(|(id, _)| id)
        .collect();
    assert_eq!(open, ["t_3"]);
}

#[test]
fn picking_an_existing_blocker_removes_the_dependency() {
    let mut d = tree();
    let (n, t) = (get(&d, "t_2").clone(), get(&d, "t_3").clone());
    let add = chosen(&d, &n, Pick::Dep, &t);
    assert_eq!(add.method, "task.addDep");
    assert_eq!(add.params, json!({"blockerId": "t_3", "blockedId": "t_2"}));
    d.deps.push(dep("t_3", "t_2"));
    assert_eq!(chosen(&d, &n, Pick::Dep, &t).method, "task.removeDep");
    let says = |pick| {
        let all = choices(&d, &n, pick);
        all.iter().filter(|c| c.text().contains("已经在等")).count()
    };
    assert_eq!(says(Pick::Dep), 1, "the list says which one that is");
    assert_eq!(says(Pick::Move), 0);
    let mv = chosen(&d, &n, Pick::Move, &t);
    assert_eq!(
        mv.params,
        json!({"id": "t_2", "expectVersion": 3, "newParentId": "t_3"})
    );
}

#[test]
fn refusals_read_as_words() {
    assert!(refusal("would deadlock with the task tree", Pick::Dep).contains("会卡死"));
    assert!(refusal("dependency cycle", Pick::Dep).contains("绕成一圈"));
    assert_eq!(refusal("boom", Pick::Move), "移不了：boom");
}

#[test]
fn a_new_dependency_says_wait_only_when_it_does() {
    let mut d = tree();
    let says = |d: &Data| now_waits(d, get(d, "t_2"), get(d, "t_3"));
    assert!(says(&d).contains("现在等"));
    with_run(&mut d, "t_2", "r_1", "opus");
    assert!(says(&d).contains("已经在干活，不会停下来等"));
    for n in d.nodes.iter_mut().filter(|n| n.id == "t_3") {
        n.intent = "done".into();
    }
    assert!(says(&d).contains("已经结束，不用等"));
}

#[test]
fn moving_open_work_under_an_ended_or_paused_task_says_what_follows() {
    let mut d = tree();
    let at = |d: &Data, id: &str| d.nodes.iter().position(|n| n.id == id).unwrap();
    let (n, to) = (at(&d, "t_3"), at(&d, "t_2"));
    d.nodes[n].phase = "approved".into();
    d.nodes[n].intent = "todo".into();
    d.nodes[to].intent = "done".into();
    let said = |d: &Data| chosen(d, &d.nodes[n], Pick::Move, &d.nodes[to]).ok;
    assert!(said(&d).contains("重新打开"));
    d.nodes[to].intent = "cancelled".into();
    assert!(said(&d).contains("后才会接着做"));
    d.nodes[to].intent = "blocked".into();
    assert!(said(&d).contains("继续后才会接着做"));
    d.nodes[n].intent = "done".into();
    assert!(!said(&d).contains("接着做"));
    d.nodes[to].intent = "done".into();
    assert!(!said(&d).contains("重新打开"));
}
