use captain_protocol::{CaptainError, ErrorCode};
use serde_json::json;

use super::*;
use crate::views::task::fixtures::{get, tree, with_run};
use crate::views::task::menu::Item;
use crate::views::task::menu::calls::{Action, action};

fn err(msg: &str) -> CaptainError {
    CaptainError::new(ErrorCode::Conflict, msg)
}

#[test]
fn sends_in_order_and_says_the_last_notice() {
    let mut d = tree();
    with_run(&mut d, "t_4", "r_9", "haiku");
    let Action::Calls(calls) = action(&d, get(&d, "t_2"), Item::Delete) else {
        unreachable!()
    };
    let mut s = Sequence::new(calls);
    assert_eq!(s.next().map(|c| c.method), Some("run.stop"));
    assert_eq!(s.answer(Ok(())), Step::More);
    assert_eq!(s.next().map(|c| c.method), Some("task.delete"));
    assert_eq!(s.answer(Ok(())), Step::Done("已彻底删除「任务t_2」".into()));
    assert!(s.next().is_none());
}

#[test]
fn a_stale_write_says_to_look_again() {
    let d = tree();
    let Action::Calls(calls) = action(&d, get(&d, "t_3"), Item::Done) else {
        unreachable!()
    };
    assert_eq!(calls[0].params["expectVersion"], json!(3));
    let mut s = Sequence::new(calls);
    let step = s.answer(Err(&err("task t_3 is at version 5, not 3")));
    assert_eq!(
        step,
        Step::Failed("改不了：任务刚被别处改过，看一眼最新内容再试".into())
    );
}
