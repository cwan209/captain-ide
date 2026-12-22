//! ✅ on the person's messages: the work they asked for is done (Luke 12/22). It follows the state of
//! the tasks Captain created for a message, which the daemon keeps in the history, never what
//! Captain says about them, and goes away when a task is opened again.

use std::collections::{HashMap, HashSet};

use serde::Deserialize as _;
use serde_json::Value;

use super::chat::{Line, Page, Who};
use super::quiet::is_bare_ok;
use crate::store::model::Node;

/// The task in the daemon's row `task <id> created`.
#[must_use]
pub fn created(kind: &str, body: &str) -> Option<String> {
    let id = body.strip_prefix("task ")?.strip_suffix(" created")?;
    (kind == "event" && id.starts_with("t_")).then(|| id.to_owned())
}

/// The tasks each message led to, and how those are that the task list leaves out.
#[derive(Debug, Default)]
pub struct Made {
    /// Turn → tasks.
    by: HashMap<String, Vec<String>>,
    /// Archived tasks → intent, as asked for one by one. `None` for one that is gone.
    away: HashMap<String, Option<String>>,
}

impl Made {
    pub fn read(&mut self, history: &Value) {
        let Ok(page) = Page::deserialize(history) else {
            return;
        };
        self.by.clear();
        for i in page.items {
            if let Some(id) = created(&i.kind, &i.body) {
                self.by.entry(i.turn_id).or_default().push(id);
            }
        }
    }

    /// The tasks that left the task list since the last time: their state is to be asked for.
    pub fn left(&mut self, nodes: &[Node]) -> Vec<String> {
        if self.by.is_empty() {
            return Vec::new();
        }
        let here: HashSet<&str> = nodes.iter().map(|n| n.id.as_str()).collect();
        self.away.retain(|id, _| !here.contains(id.as_str()));
        let mut left = Vec::new();
        for id in self.by.values().flatten() {
            if !here.contains(id.as_str()) && !self.away.contains_key(id) {
                self.away.insert(id.clone(), None);
                left.push(id.clone());
            }
        }
        left
    }

    pub fn told(&mut self, id: String, intent: Option<String>) {
        self.away.insert(id, intent);
    }

    /// Which lines are done: all their tasks are, a cancelled one aside. A go-ahead, as a 👍 on
    /// Captain's proposal or a bare "可以" right under it, counts for the message Captain answered
    /// with that proposal. `on` is
    /// [`super::marks::placed`]'s.
    #[must_use]
    pub fn done(
        &self,
        lines: &[&Line],
        on: &HashMap<usize, (usize, &'static str)>,
        nodes: &[Node],
    ) -> HashSet<usize> {
        let mut led: HashMap<usize, Vec<&str>> = HashMap::new();
        for (i, line) in lines.iter().enumerate() {
            let tasks = self.by.get(&line.turn).filter(|_| line.who == Who::You);
            if let Some(tasks) = tasks
                && let Some(at) = request(i, lines, on)
            {
                led.entry(at)
                    .or_default()
                    .extend(tasks.iter().map(String::as_str));
            }
        }
        let intent = |id: &str| {
            let here = nodes.iter().find(|n| n.id == id).map(|n| n.intent.as_str());
            here.or_else(|| self.away.get(id)?.as_deref())
        };
        led.retain(|_, tasks| {
            tasks.iter().any(|t| intent(t) == Some("done"))
                && tasks
                    .iter()
                    .all(|t| matches!(intent(t), Some("done" | "cancelled")))
        });
        led.into_keys().collect()
    }
}

/// Nothing but yes: what to do was said before. Any word more, and it is a request of its own.
fn is_go_ahead(text: &str) -> bool {
    let t = text
        .trim()
        .trim_end_matches(['.', '。', '!', '！', '~', '～']);
    let mut zh = "可以 可以的 行 嗯 对 是 是的 要 开始 开始吧".split(' '); // lang: as-is
    let mut more = "做吧 去做吧 同意 没问题".split(' '); // lang: as-is
    let en = [
        "yes",
        "yep",
        "sure",
        "go",
        "go ahead",
        "do it",
        "sounds good",
    ];
    is_bare_ok(t)
        || zh.any(|w| w == t)
        || more.any(|w| w == t)
        || en.iter().any(|w| t.eq_ignore_ascii_case(w))
}

/// The message a task of line `i` is for: the line's own, or for a go-ahead the one before
/// Captain's proposal.
fn request(
    mut i: usize,
    lines: &[&Line],
    on: &HashMap<usize, (usize, &'static str)>,
) -> Option<usize> {
    // Each step goes up, so this ends.
    loop {
        let marked = on.get(&i).map(|(captains, _)| *captains);
        let under = || {
            let above = i.checked_sub(1)?;
            (lines[above].who == Who::Captain && is_go_ahead(&lines[i].text)).then_some(above)
        };
        let Some(captains) = marked.or_else(under) else {
            return Some(i);
        };
        let turn = &lines[captains].turn;
        let asked = lines[..captains]
            .iter()
            .rposition(|l| l.who == Who::You && l.turn == *turn);
        match asked {
            Some(at) => i = at,
            // Captain proposed it unasked: typed words still show, a mark has no message.
            None => return marked.is_none().then_some(i),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::views::captain::chat::Sent;
    use crate::views::captain::marks::THUMB;

    fn line(who: Who, turn: &str) -> Line {
        Line {
            who,
            text: "x".into(),
            at: None,
            sent: Sent::Plain,
            turn: turn.into(),
        }
    }

    fn node(id: &str, intent: &str) -> Node {
        Node {
            id: id.into(),
            intent: intent.into(),
            ..Node::default()
        }
    }

    fn made(rows: &[(&str, &str)]) -> Made {
        let row = |(turn, body): &(&str, &str)| json!({"turnId": turn, "origin": "user", "kind": "event", "body": body});
        let items: Vec<Value> = rows.iter().map(row).collect();
        let mut m = Made::default();
        m.read(&json!({ "items": items }));
        m
    }

    #[test]
    fn a_message_is_done_when_all_its_tasks_are() {
        let m = made(&[
            ("a", "task t_1 created"),
            ("a", "task t_2 created"),
            ("b", "Checkpoint c_1 written"),
        ]);
        let lines = [
            line(Who::You, "a"),
            line(Who::Captain, "a"),
            line(Who::You, "b"),
        ];
        let lines: Vec<&Line> = lines.iter().collect();
        let done = |one: &str, two: &str| {
            let nodes = [node("t_1", one), node("t_2", two)];
            m.done(&lines, &HashMap::new(), &nodes)
                .into_iter()
                .collect::<Vec<_>>()
        };
        assert_eq!(done("done", "done"), [0]);
        assert_eq!(done("done", "cancelled"), [0]);
        for (one, two) in [
            ("done", "todo"),
            ("verify", "done"),
            ("cancelled", "cancelled"),
        ] {
            assert!(done(one, two).is_empty(), "{one} {two}");
        }
    }

    #[test]
    fn a_go_ahead_by_thumb_counts_for_the_request() {
        let m = made(&[("ok", "task t_1 created")]);
        let lines = [
            line(Who::You, "a"),
            line(Who::Captain, "a"),
            line(Who::You, "ok"),
        ];
        let lines: Vec<&Line> = lines.iter().collect();
        let on = HashMap::from([(2, (1, THUMB))]);
        let nodes = [node("t_1", "done")];
        assert_eq!(m.done(&lines, &on, &nodes), HashSet::from([0]));
        // Captain's message was news of its own: no request to mark.
        assert!(
            m.done(&lines[1..], &HashMap::from([(1, (0, THUMB))]), &nodes)
                .is_empty()
        );
    }

    #[test]
    fn a_typed_go_ahead_counts_for_the_request_too() {
        let m = made(&[("ok", "task t_1 created")]);
        let nodes = [node("t_1", "done")];
        let done = |said: &str, from: usize| {
            let mut lines = [
                line(Who::You, "a"),
                line(Who::Captain, "a"),
                line(Who::You, "ok"),
            ];
            lines[2].text = said.into();
            let lines: Vec<&Line> = lines[from..].iter().collect();
            m.done(&lines, &HashMap::new(), &nodes)
        };
        for yes in ["可以", "好的。", "Go ahead!", "行"] {
            assert_eq!(done(yes, 0), HashSet::from([0]), "{yes}");
        }
        assert_eq!(done("可以，先做登录", 0), HashSet::from([2]));
        assert_eq!(done("可以", 1), HashSet::from([1]), "Captain's own idea");
    }

    #[test]
    fn an_archived_task_is_asked_for_once() {
        let mut m = made(&[("a", "task t_1 created")]);
        let lines = [line(Who::You, "a")];
        let lines: Vec<&Line> = lines.iter().collect();
        assert!(m.left(&[node("t_1", "done")]).is_empty());
        assert_eq!(m.left(&[]), ["t_1"]);
        assert!(m.left(&[]).is_empty());
        assert!(m.done(&lines, &HashMap::new(), &[]).is_empty());
        m.told("t_1".into(), Some("done".into()));
        assert_eq!(m.done(&lines, &HashMap::new(), &[]).len(), 1);
        // Back in the list, that is what counts.
        assert!(
            m.done(&lines, &HashMap::new(), &[node("t_1", "todo")])
                .is_empty()
        );
    }
}
