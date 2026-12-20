use serde_json::json;

use super::super::actions::tests::{tree, valid};
use super::*;

#[test]
fn tree_edits() {
    let mut d = tree();
    let c = set(&d.nodes[2], Setting::Model, Some("sonnet"));
    valid(&c);
    assert_eq!(c.call.params["patch"], json!({"model": "sonnet"}));
    let c = set(&d.nodes[2], Setting::Effort, None);
    valid(&c);
    assert_eq!(c.ok, "effort → 默认");
    valid(&split(&d.nodes[2], "写测试").unwrap_or_else(|| unreachable!()));
    let c = delete(&d.nodes[2]);
    assert!(c.confirm);
    assert_eq!(c.call.method, "task.delete");
    valid(&c);
    d.nodes[2].phase = "approved".into();
    let c = delete(&d.nodes[2]);
    assert_eq!((c.call.method, c.confirm), ("task.archive", true));
    valid(&c);
}

#[test]
fn reparent_refuses_cycles_and_no_ops() {
    let d = tree();
    let (root, back, api, front) = (&d.nodes[0], &d.nodes[1], &d.nodes[2], &d.nodes[3]);
    let c = reparent(&d, api, front).unwrap_or_else(|e| unreachable!("{e}"));
    valid(&c);
    assert_eq!(c.call.params["newParentId"], "t_0004");
    assert!(reparent(&d, back, api).is_err());
    assert!(reparent(&d, back, back).is_err());
    assert!(reparent(&d, api, back).is_err());
    assert!(reparent(&d, root, front).is_err());
}
