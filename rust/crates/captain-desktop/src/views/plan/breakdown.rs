//! "继续拆分" on a task (Luke 12/24): the person wants to see its smaller steps. The plan's writer
//! splits it, for it read the code: a comment on the task tells it at once.

use gpui_kit::Context;

use super::actions::comment_node;
use super::comments::in_one;
use super::data::{PlanData, PlanNode};
use super::page::PlanPage;
use super::table::rows::children;
use crate::{t, tf};

/// A task that can still become a group: nobody has worked on it.
#[must_use]
pub fn can_break_down(d: &PlanData, n: &PlanNode) -> bool {
    n.live()
        && n.parent_id.is_some()
        && !n.is_option
        && n.intent == "todo"
        && children(d, &n.id).is_empty()
}

fn words() -> &'static str {
    t!(
        "把这个任务再往下拆一层，拆成几个子任务。我要看更细的步骤，就算一个 agent 一次能做完也拆。",
        "Break this task down one more level, into a few subtasks. I want to see the smaller steps, even if one agent could do it all in one go."
    )
}

/// How the bar names what the person wrote. The button's words are not theirs (real use, 12/24).
#[must_use]
pub fn said(body: &str) -> String {
    if body == words() {
        return t!("你按了「继续拆分」", "You pressed “Break down”").to_owned();
    }
    let body = in_one(body);
    tf!("你说「{body}」", "You: “{body}”")
}

/// The writer has it and did not answer yet.
#[must_use]
pub fn is_asked(d: &PlanData, task: &str) -> bool {
    d.threads.iter().any(|t| {
        let last = t.comments.last();
        t.task_id == task && !t.resolved() && last.is_some_and(|c| c.body == words())
    })
}

impl PlanPage {
    pub(super) fn break_down(&mut self, id: &str, cx: &mut Context<Self>) {
        if is_asked(&self.data, id) {
            return;
        }
        let d = self.store.read(cx).data();
        if d.runs
            .values()
            .any(|r| r.task_id.as_deref() == Some(id) && r.ended_at.is_none())
        {
            let why = t!(
                "已经有 agent 在做它，现在拆就晚了",
                "An agent is at work on it already; it is too late to break it down"
            );
            return self.say((why.into(), true), cx);
        }
        if let Some(mut a) = comment_node(id, words()) {
            t!(
                "已交给负责人，拆好的子任务会出现在这个任务下面",
                "Sent to the leader; the subtasks will show up under this task"
            )
            .clone_into(&mut a.ok);
            self.run(a, cx);
        }
    }
}

#[cfg(test)]
#[path = "breakdown_tests.rs"]
mod tests;
