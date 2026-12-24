//! "继续拆分" on a task (Luke 12/24): the person wants to see its smaller steps. The plan's writer
//! splits it, for it read the code. While the plan waits for the person the tasks are picked like
//! decisions (`swaps.rs`) and go in one message, since that sends the plan back; else at once.

use gpui_kit::Context;

use super::actions::comment_node;
use super::data::{PlanData, PlanNode};
use super::model::bar;
use super::page::PlanPage;
use super::table::rows::{children, rows};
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

/// The picked tasks as the plan's writer reads them, with the ids its commands take.
#[must_use]
pub(super) fn note(d: &PlanData, picked: &[String]) -> Option<String> {
    let lines: Vec<String> = rows(d)
        .iter()
        .filter(|r| picked.contains(&r.id))
        .filter(|r| d.node(&r.id).is_some_and(|n| can_break_down(d, n)))
        .map(|r| {
            tf!(
                "- {}「{}」（{}）",
                "- {} “{}” ({})",
                r.number,
                r.title,
                r.id
            )
        })
        .collect();
    (!lines.is_empty()).then(|| {
        format!(
            "{}\n{}",
            t!(
                "这几个任务再往下拆一层，每个拆成几个子任务。我要看更细的步骤，就算一个 agent 一次能做完也拆：",
                "Break these tasks down one more level, each into a few subtasks. I want to see the smaller steps, even where one agent could do it all in one go:"
            ),
            lines.join("\n")
        )
    })
}

impl PlanPage {
    /// Tasks picked to be broken down that the plan still has, whole.
    fn picked_down(&self) -> usize {
        let can = |id: &&String| {
            let n = self.data.node(id);
            n.is_some_and(|n| can_break_down(&self.data, n))
        };
        self.down.iter().filter(can).count()
    }

    /// Everything picked on the page for the plan's writer to change.
    pub(super) fn changes(&self) -> usize {
        self.swapped() + self.picked_down()
    }

    /// Everything picked, as the plan's writer reads it; empty when nothing was.
    pub(super) fn picks_note(&self) -> String {
        let swaps = self
            .parts()
            .and_then(|p| super::swaps::note(p, &self.swaps));
        let down = note(&self.data, &self.down);
        let all: Vec<String> = swaps.into_iter().chain(down).collect();
        all.join("\n\n")
    }

    pub(super) fn break_down(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(i) = self.down.iter().position(|x| x == id) {
            self.down.remove(i);
            return self.show_down(cx);
        }
        if self.checking(cx) || self.reworking(cx) {
            let why = t!(
                "计划正在改或检查，等它停下来再点",
                "The plan is being changed or checked; try again once that stops"
            );
            return self.say((why.into(), true), cx);
        }
        if bar(&self.data).is_some_and(|b| b.can_send_back) {
            self.down.push(id.to_owned());
            let n = self.changes();
            let said = tf!(
                "记下了。还可以选别的任务，选完点上面的「交给负责人改 {n} 处」",
                "Noted. Pick more if you like, then press “Send the leader changes to make: {n}” above"
            );
            self.say((said, false), cx);
            return self.show_down(cx);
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
        let body = t!(
            "把这个任务再往下拆一层，拆成几个子任务。我要看更细的步骤，就算一个 agent 一次能做完也拆。",
            "Break this task down one more level, into a few subtasks. I want to see the smaller steps, even if one agent could do it all in one go."
        );
        if let Some(mut a) = comment_node(id, body) {
            t!(
                "已交给负责人，拆好后子任务会出现在这里",
                "Sent to the leader; the subtasks will show up here"
            )
            .clone_into(&mut a.ok);
            self.run(a, cx);
        }
    }

    /// The rows show what is picked.
    pub(super) fn show_down(&mut self, cx: &mut Context<Self>) {
        let down = self.down.clone();
        self.table.update(cx, |t, cx| {
            t.down = down;
            cx.notify();
        });
        cx.notify();
    }
}

#[cfg(test)]
#[path = "breakdown_tests.rs"]
mod tests;
