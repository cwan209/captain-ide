//! The menu's two "choose another task" entries. The TUI marks a node and then presses the key again
//! on the target; the desktop opens a list of the tree's tasks instead, greying the ones the daemon
//! would refuse and saying why.

use serde_json::json;

use super::menu::calls::{Call, Pick};
use super::menu::is_live;
use crate::store::model::{Data, Node};
use crate::{t, tf};

/// A task the picker lists; `refused` greys it and says why, `waited` = picking it removes the
/// dependency there already is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub id: String,
    pub title: String,
    pub depth: usize,
    pub refused: Option<&'static str>,
    pub waited: bool,
}

impl Choice {
    /// What its row says.
    #[must_use]
    pub fn text(&self) -> String {
        match self.refused {
            Some(why) => tf!("{}（{why}）", "{} ({why})", self.title),
            None if self.waited => tf!(
                "{}（已经在等，选它就去掉）",
                "{} (already waited for: picking it removes that)",
                self.title
            ),
            None => self.title.clone(),
        }
    }
}

/// Is `id` inside the subtree of `ancestor` (itself included)?
#[must_use]
pub fn is_under(d: &Data, id: &str, ancestor: &str) -> bool {
    let mut at = Some(id.to_owned());
    while let Some(cur) = at {
        if cur == ancestor {
            return true;
        }
        at = d.node(&cur).and_then(|n| n.parent_id.clone());
    }
    false
}

/// `n`'s own tree, depth first, the way the picker lists it (archived tasks left out).
fn tree<'a>(d: &'a Data, root: &str) -> Vec<(usize, &'a Node)> {
    let mut out = Vec::new();
    let mut stack: Vec<(usize, &Node)> = d.node(root).map(|r| (0, r)).into_iter().collect();
    while let Some((depth, n)) = stack.pop() {
        if n.archived_at.is_some() {
            continue;
        }
        out.push((depth, n));
        let kids: Vec<&Node> = d.children(&n.id).collect();
        stack.extend(kids.into_iter().rev().map(|k| (depth + 1, k)));
    }
    out
}

fn waits_on(d: &Data, task: &str, first: &str) -> bool {
    d.deps
        .iter()
        .any(|x| x.blocker_id == first && x.blocked_id == task)
}

/// What the picker for `n` lists.
#[must_use]
pub fn choices(d: &Data, n: &Node, pick: Pick) -> Vec<Choice> {
    tree(d, d.root_of(&n.id))
        .into_iter()
        .map(|(depth, c)| {
            let refused = match pick {
                _ if c.id == n.id => Some(t!("就是它自己", "that's the task itself")),
                Pick::Move if is_under(d, &c.id, &n.id) => Some(t!(
                    "不能移到它自己的子任务下面",
                    "can't move under its own subtask"
                )),
                Pick::Move if n.parent_id.as_deref() == Some(c.id.as_str()) => {
                    Some(t!("已经在它下面了", "already under it"))
                }
                // Other deadlocks (§5.2) need the scheduler's view: the daemon refuses those.
                Pick::Dep if is_under(d, &n.id, &c.id) => Some(t!(
                    "不能等自己的上级：会卡死",
                    "can't wait for its own parent: it would deadlock"
                )),
                _ => None,
            };
            Choice {
                id: c.id.clone(),
                title: c.title.clone(),
                depth,
                refused,
                waited: pick == Pick::Dep && waits_on(d, &n.id, &c.id),
            }
        })
        .collect()
}

/// The call for picking `target`: move `n` under it, or make `n` wait on it (picking a task `n`
/// already waits on removes that dependency, like the TUI's second `b`).
#[must_use]
pub fn chosen(d: &Data, n: &Node, pick: Pick, target: &Node) -> Call {
    match pick {
        Pick::Move => Call::new(
            "task.move",
            json!({"id": n.id, "expectVersion": n.version, "newParentId": target.id}),
            moved(n, target),
        ),
        Pick::Dep if waits_on(d, &n.id, &target.id) => Call::new(
            "task.removeDep",
            json!({"blockerId": target.id, "blockedId": n.id}),
            tf!(
                "已去掉：「{}」不再等「{}」",
                "Removed: “{}” no longer waits for “{}”",
                n.title,
                target.title
            ),
        ),
        Pick::Dep => Call::new(
            "task.addDep",
            json!({"blockerId": target.id, "blockedId": n.id}),
            now_waits(d, n, target),
        ),
    }
}

/// A move of open work into a finished task opens that again; under a paused or cancelled one it
/// waits, and nothing said so (exploratory P62d, 12/23).
fn moved(n: &Node, to: &Node) -> String {
    let (what, title) = (&n.title, &to.title);
    let open = n.phase != "draft" && !matches!(n.intent.as_str(), "done" | "cancelled");
    match to.intent.as_str() {
        "done" if open => tf!(
            "已把「{what}」移到「{title}」下面，「{title}」因此重新打开，做完会再验收",
            "Moved “{what}” under “{title}”, which is open again and is verified once more when it's done"
        ),
        "blocked" if open => tf!(
            "已把「{what}」移到「{title}」下面，「{title}」继续后才会接着做",
            "Moved “{what}” under “{title}”; it goes on once “{title}” is resumed"
        ),
        "cancelled" if open => tf!(
            "已把「{what}」移到「{title}」下面，重新打开「{title}」后才会接着做",
            "Moved “{what}” under “{title}”; it goes on once “{title}” is reopened"
        ),
        _ => tf!(
            "已把「{what}」移到「{title}」下面",
            "Moved “{what}” under “{title}”"
        ),
    }
}

/// What a new dependency does: `n` does not stop for it once it is at work, and nobody waits for a
/// task that is over.
#[must_use]
pub fn now_waits(d: &Data, n: &Node, first: &Node) -> String {
    let (then, first_title) = (&n.title, &first.title);
    if matches!(first.intent.as_str(), "done" | "cancelled") {
        tf!(
            "「{then}」排在「{first_title}」后面了。「{first_title}」已经结束，不用等",
            "“{then}” comes after “{first_title}”, which is over: nothing to wait for"
        )
    } else if d
        .run_of(n)
        .is_some_and(|r| is_live(r) && r.state != "queued")
    {
        tf!(
            "已记下，但「{then}」已经在干活，不会停下来等「{first_title}」",
            "Saved, but “{then}” is already at work and does not stop to wait for “{first_title}”"
        )
    } else {
        tf!(
            "「{then}」现在等「{first_title}」做完",
            "“{then}” now waits for “{first_title}” to finish"
        )
    }
}

/// task.addDep / task.move refusals in words, as the TUI says them.
#[must_use]
pub fn refusal(message: &str, pick: Pick) -> String {
    let verb = match pick {
        Pick::Move => t!("移不了", "Can't move"),
        Pick::Dep => t!("加不了依赖", "Can't add the dependency"),
    };
    if message.contains("deadlock") {
        tf!(
            "{verb}：会卡死，上级要等子任务都做完，子任务就不能再等上级",
            "{verb}: it would deadlock; a parent waits for all its subtasks, so a subtask can't wait for its parent"
        )
    } else if message.contains("cycle") {
        tf!(
            "{verb}：依赖会绕成一圈，谁都开始不了",
            "{verb}: the dependencies would form a loop and nothing could start"
        )
    } else if message.contains("under itself") || message.contains("own subtree") {
        tf!(
            "{verb}：不能移到它自己或它的子任务下面",
            "{verb}: can't move under itself or its own subtask"
        )
    } else {
        tf!("{verb}：{message}", "{verb}: {message}")
    }
}

#[cfg(test)]
mod tests;
