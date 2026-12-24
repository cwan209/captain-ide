//! The subtasks an agent cancelled, and why, for the 结果 tab of the task above them. An agent may
//! drop a subtask after any answer of the person's, and the task above then finishes without that
//! work: its row further down said only 已取消. Platform-free.

use crate::store::model::Data;
use crate::views::task::shipped::Item;
use crate::{t, tf};

/// Tasks whose history is read: more of them say little on one line.
const MOST: usize = 12;
/// Named in the line; the others are counted.
const NAMED: usize = 3;
/// Characters of a reason.
const WHY: usize = 80;

/// A subtask an agent dropped, with the reason it logged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dropped {
    pub title: String,
    pub why: Option<String>,
}

/// The cancelled subtasks below a finished `task`, at any depth: id and title. What is below a
/// cancelled one went with it.
#[must_use]
pub fn cancelled(d: &Data, task: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if d.node(task).is_none_or(|n| n.display_state != "done") {
        return out;
    }
    let mut open = vec![task.to_owned()];
    while let Some(at) = open.pop() {
        for n in d.children(&at).filter(|n| !n.is_option) {
            if n.display_state == "cancelled" {
                out.push((n.id.clone(), n.title.clone()));
            } else {
                open.push(n.id.clone());
            }
        }
    }
    out.truncate(MOST);
    out
}

/// Whether an agent cancelled the task last, from its history; `None`: a person or Captain did.
#[must_use]
pub fn by_agent(title: &str, items: &[Item]) -> Option<Dropped> {
    let at = items.iter().rposition(|i| {
        i.kind == "task.updated" && i.text.split("; ").any(|f| f.starts_with("intent: "))
    })?;
    let last = &items[at];
    let dropped = last.actor.starts_with("run:")
        && last.text.split("; ").any(|f| f.ends_with(" → cancelled"));
    dropped.then(|| Dropped {
        title: title.to_owned(),
        // Its newest words before that, unless they were about the work itself.
        why: items[..at]
            .iter()
            .rev()
            .find(|i| i.kind == "task.logged" && i.actor == last.actor)
            .and_then(|i| i.text.strip_prefix("note: "))
            .and_then(|w| w.lines().map(str::trim).find(|l| !l.is_empty()))
            .map(short),
    })
}

fn short(why: &str) -> String {
    match why.char_indices().nth(WHY) {
        Some((end, _)) => format!("{}…", &why[..end]),
        None => why.to_owned(),
    }
}

/// The one line for all of them.
#[must_use]
pub fn line(all: &[Dropped]) -> Option<String> {
    if all.is_empty() {
        return None;
    }
    let named: Vec<String> = all
        .iter()
        .take(NAMED)
        .map(|x| {
            let title = &x.title;
            match &x.why {
                Some(why) => tf!("{title}（{why}）", "{title} ({why})"),
                None => tf!("{title}（没写原因）", "{title} (no reason given)"),
            }
        })
        .collect();
    let named = named.join(t!("；", "; "));
    let more = all.len().saturating_sub(NAMED);
    Some(if more == 0 {
        tf!(
            "agent 取消了子任务：{named}",
            "Dropped by an agent: {named}"
        )
    } else {
        tf!(
            "agent 取消了子任务：{named}；还有 {more} 个",
            "Dropped by an agent: {named}; and {more} more"
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::model::Node;

    fn item(kind: &str, actor: &str, text: &str) -> Item {
        Item {
            kind: kind.into(),
            actor: actor.into(),
            text: text.into(),
        }
    }

    #[test]
    fn an_agents_cancel_counts_with_its_reason() {
        let log = item("task.logged", "run:r_1", "note: 要 20 毫秒，做不到\n细节");
        let cancel = |who: &str| item("task.updated", who, "intent: todo → cancelled");
        let said = by_agent("提速", &[log.clone(), cancel("run:r_1")]).unwrap();
        assert_eq!(said.why.as_deref(), Some("要 20 毫秒，做不到"));
        assert_eq!(by_agent("提速", &[log.clone(), cancel("user")]), None);
        let evidence = item("task.logged", "run:r_1", "evidence: 跑过测试");
        let quiet = by_agent("提速", &[evidence, cancel("run:r_1")]).unwrap();
        assert_eq!(quiet.why, None);
        // Taken up again, then cancelled by the person: that one counts.
        let again = item("task.updated", "user", "intent: cancelled → todo");
        let items = [log, cancel("run:r_1"), again, cancel("user")];
        assert_eq!(by_agent("提速", &items), None);
    }

    #[test]
    fn the_line_names_three_and_counts_the_rest() {
        let x = |title: &str, why: Option<&str>| Dropped {
            title: title.into(),
            why: why.map(Into::into),
        };
        assert_eq!(line(&[]), None);
        assert_eq!(
            line(&[x("提速", Some("做不到")), x("写文档", None)]).as_deref(),
            Some("agent 取消了子任务：提速（做不到）；写文档（没写原因）")
        );
        let five = ["一", "二", "三", "四", "五"].map(|t| x(t, None));
        assert!(line(&five).unwrap().ends_with("；还有 2 个"));
        assert_eq!(short(&"长".repeat(90)).chars().count(), 81);
    }

    #[test]
    fn only_a_finished_task_looks_below_itself() {
        let n = |id: &str, parent: Option<&str>, state: &str| Node {
            id: id.into(),
            title: id.into(),
            parent_id: parent.map(Into::into),
            display_state: state.into(),
            ..Node::default()
        };
        let mut d = Data {
            nodes: vec![
                n("root", None, "done"),
                n("mid", Some("root"), "done"),
                n("leaf", Some("mid"), "cancelled"),
                n("under", Some("leaf"), "cancelled"),
            ],
            ..Data::default()
        };
        assert_eq!(cancelled(&d, "root"), [("leaf".into(), "leaf".into())]);
        d.nodes[0].display_state = "running".into();
        assert!(cancelled(&d, "root").is_empty());
    }
}
