//! What changed in a plan after the person read it, and by whose hand. The page follows the daemon,
//! so a plan rewritten under the person's eyes looked as if it had always been so, and was approved
//! unread (exploratory test, 12/23). What they changed themselves is not news to them.

use std::collections::{BTreeSet, HashMap, HashSet};

use captain_protocol::{CaptainError, for_the_person};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::data::{Dep, PlanData, PlanNode};
use super::marks::{Block, blocks};
use super::parts::Decision;
use super::plain;
use crate::store::model::Hands;
use crate::{t, tf};

/// Texts longer than this are not compared line by line: all of the old one went.
const COMPARED: usize = 2_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Added,
    Removed,
    Note,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Text,
    Added,
    Edited,
    /// To another place in the tree, whatever else changed on it.
    Moved,
    Removed,
    Order,
}

/// One thing that changed: a text, a task, or the order of two.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub kind: Kind,
    pub what: String,
    /// The task that is new or says something else; `None` for one that is gone.
    pub task: Option<String>,
    pub lines: Vec<(Mark, String)>,
}

/// The plan as the person last had it before them.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Read {
    /// The review it was read for. A plan handed in again is a new one, read from the start.
    ask: String,
    prose: String,
    /// The places of that text, to mark those that change.
    pub blocks: Vec<Block>,
    pub(super) decisions: Vec<Decision>,
    pub(super) nodes: Vec<PlanNode>,
    deps: Vec<Dep>,
    /// Counted from the start of the app (`store/live.rs`), so not kept beyond it.
    #[serde(skip)]
    hands: HashMap<String, Hands>,
    /// Tasks a refused approval named: the event that tells of them may still be on its way.
    #[serde(skip)]
    named: HashSet<String>,
    /// The person wrote about it or approved it, so what came since is known. One only shown may have
    /// changed before.
    pub(super) answered: bool,
}

impl Read {
    /// `None` when no plan waits for the person here.
    #[must_use]
    pub fn of(d: &PlanData, hands: &HashMap<String, Hands>) -> Option<Self> {
        let ask = d.review().filter(|_| d.loaded)?;
        Some(Self {
            ask: ask.id.clone(),
            prose: d.doc.as_ref().map_or("", |p| p.prose()).to_owned(),
            blocks: blocks(d),
            decisions: d.decisions().to_vec(),
            nodes: d.live().cloned().collect(),
            deps: d.deps.clone(),
            hands: hands.clone(),
            named: HashSet::new(),
            answered: false,
        })
    }

    /// Nothing to write down again: the same but for what is not kept.
    #[must_use]
    pub fn same_plan(&self, o: &Self) -> bool {
        self.ask == o.ask
            && self.answered == o.answered
            && self.prose == o.prose
            && self.blocks == o.blocks
            && self.decisions == o.decisions
            && self.nodes == o.nodes
            && self.deps == o.deps
    }

    #[must_use]
    pub fn is_for(&self, d: &PlanData) -> bool {
        d.review().is_some_and(|a| a.id == self.ask)
    }

    /// Whether a refused approval still waits for the change to show.
    #[must_use]
    pub fn expects_more(&self) -> bool {
        !self.named.is_empty()
    }

    /// Takes the tasks out of the daemon's refusal of an approval that missed a change.
    pub fn refused(&mut self, root: &str, e: &CaptainError) {
        let Some(c) = changed_in(e) else { return };
        let tasks = c.get("tasks").and_then(Value::as_array);
        let ids = tasks.into_iter().flatten().filter_map(Value::as_str);
        self.named.extend(ids.map(ToOwned::to_owned));
        self.named.insert(root.to_owned());
    }

    /// Only the person touched `id` since: the change is their own.
    fn own(&self, id: &str, hands: &HashMap<String, Hands>) -> bool {
        let of = |h: &HashMap<String, Hands>| h.get(id).copied().unwrap_or_default();
        let (was, now) = (of(&self.hands), of(hands));
        now.own != was.own && now.others == was.others && !self.named.contains(id)
    }

    /// `id` left the plan by the person's hand: on itself or on a task it was under.
    fn own_gone(&self, id: &str, hands: &HashMap<String, Hands>) -> bool {
        let mut cur = Some(id);
        while let Some(c) = cur {
            if self.own(c, hands) {
                return true;
            }
            cur = self
                .nodes
                .iter()
                .find(|n| n.id == c)
                .and_then(|n| n.parent_id.as_deref());
        }
        false
    }

    /// What someone else changed since, in the order of the page.
    #[must_use]
    pub fn changes(&self, d: &PlanData, hands: &HashMap<String, Hands>) -> Vec<Change> {
        let mut out = Vec::new();
        let prose = d.doc.as_ref().map_or("", |p| p.prose());
        if prose != self.prose && !self.own(&d.root_id, hands) {
            out.push(Change {
                kind: Kind::Text,
                what: t!("计划正文", "The plan's text").into(),
                task: None,
                lines: diff(&self.prose, prose, true),
            });
        }
        for n in d.live() {
            if self.own(&n.id, hands) {
                continue;
            }
            match self.nodes.iter().find(|o| o.id == n.id) {
                None => out.push(Change {
                    kind: Kind::Added,
                    what: tf!("加了「{}」", "Added “{}”", n.title),
                    task: Some(n.id.clone()),
                    lines: [for_the_person(&n.brief).0, &n.acceptance]
                        .into_iter()
                        .flat_map(|x| diff("", x, false))
                        .collect(),
                }),
                Some(o) => out.extend(edited(self, d, o, n)),
            }
        }
        for o in &self.nodes {
            if !d.live().any(|n| n.id == o.id) && !self.own_gone(&o.id, hands) {
                out.push(Change {
                    kind: Kind::Removed,
                    what: tf!("去掉了「{}」", "Removed “{}”", o.title),
                    task: None,
                    lines: Vec::new(),
                });
            }
        }
        out.extend(self.order(d, hands));
        out
    }

    /// Dependencies between tasks that are in both; the others went or came with their task.
    fn order(&self, d: &PlanData, hands: &HashMap<String, Hands>) -> Option<Change> {
        let title = |id: &str| {
            let was = || self.nodes.iter().any(|o| o.id == id);
            d.live()
                .find(|n| n.id == id && was())
                .map(|n| n.title.clone())
        };
        let line = |x: &Dep| {
            if self.own(&x.blocked_id, hands) {
                return None;
            }
            let (first, then) = (title(&x.blocker_id)?, title(&x.blocked_id)?);
            Some(tf!(
                "「{then}」等「{first}」做完",
                "“{then}” waits for “{first}”"
            ))
        };
        let new = d.deps.iter().filter(|x| !self.deps.contains(x));
        let old = self.deps.iter().filter(|x| !d.deps.contains(x));
        let lines: Vec<(Mark, String)> = old
            .filter_map(|x| Some((Mark::Removed, line(x)?)))
            .chain(new.filter_map(|x| Some((Mark::Added, line(x)?))))
            .collect();
        (!lines.is_empty()).then(|| Change {
            kind: Kind::Order,
            what: t!("先后顺序", "The order").into(),
            task: None,
            lines,
        })
    }
}

/// What differs between the same task then (`o`) and now (`n`).
fn edited(read: &Read, d: &PlanData, o: &PlanNode, n: &PlanNode) -> Option<Change> {
    let mut lines = Vec::new();
    let (was, now) = (for_the_person(&o.brief), for_the_person(&n.brief));
    lines.extend(diff(&o.title, &n.title, false));
    lines.extend(diff(was.0, now.0, false));
    // The page does not show them, so it says that they changed and not what.
    if was.1 != now.1 {
        lines.push((
            Mark::Note,
            t!(
                "只给 agent 看的细节改过，想知道改了什么就在评论里问",
                "Details only for its agent changed; ask in a comment what they are"
            )
            .to_owned(),
        ));
    }
    lines.extend(diff(&o.acceptance, &n.acceptance, false));
    let default = || t!("默认", "default").to_owned();
    for (name, was, now) in [
        (t!("模型", "model"), &o.model, &n.model),
        ("effort", &o.effort, &n.effort),
    ] {
        if was != now {
            let (was, now) = (
                was.clone().unwrap_or_else(default),
                now.clone().unwrap_or_else(default),
            );
            lines.push((
                Mark::Note,
                tf!("{name}：{was} → {now}", "{name}: {was} → {now}"),
            ));
        }
    }
    let own = |x: &PlanNode| x.verify.as_deref() == Some("own");
    if own(o) != own(n) {
        let now = if own(n) {
            t!("单独验收", "gets a check of its own")
        } else {
            t!("不再单独验收", "no longer gets a check of its own")
        };
        lines.push((Mark::Note, now.to_owned()));
    }
    let moved = o.parent_id != n.parent_id;
    if moved {
        let title = |id: &Option<String>| {
            let id = id.as_deref()?;
            let old = || read.nodes.iter().find(|x| x.id == id);
            d.node(id).or_else(old).map(|x| x.title.clone())
        };
        lines.push((
            Mark::Note,
            tf!(
                "移到了「{}」下面",
                "moved under “{}”",
                title(&n.parent_id).unwrap_or_default()
            ),
        ));
    }
    if o.is_option != n.is_option {
        lines.push((
            Mark::Note,
            t!("可选方案变了", "is an option or no longer one").to_owned(),
        ));
    }
    (!lines.is_empty()).then(|| Change {
        kind: if moved { Kind::Moved } else { Kind::Edited },
        what: tf!("「{}」", "“{}”", o.title),
        task: Some(n.id.clone()),
        lines,
    })
}

/// The lines that went and came, in the order they stand, as plain words (`plain.rs`).
#[must_use]
pub fn diff(was: &str, now: &str, prose: bool) -> Vec<(Mark, String)> {
    let (old, new) = (plain::lines(was, prose), plain::lines(now, prose));
    let mut out = Vec::new();
    if old.len().max(new.len()) > COMPARED {
        out.extend(old.into_iter().map(|(_, l)| (Mark::Removed, l)));
        out.extend(new.into_iter().map(|(_, l)| (Mark::Added, l)));
        return out;
    }
    // `common[row][col]`: how many lines `old[row..]` and `new[col..]` share, in order.
    let mut common = vec![vec![0_u32; new.len() + 1]; old.len() + 1];
    let at = |c: &[Vec<u32>], row: usize, col: usize| {
        c.get(row)
            .and_then(|r| r.get(col))
            .copied()
            .unwrap_or_default()
    };
    for (row, was) in old.iter().enumerate().rev() {
        for (col, now) in new.iter().enumerate().rev() {
            let best = if was == now {
                at(&common, row + 1, col + 1) + 1
            } else {
                at(&common, row + 1, col).max(at(&common, row, col + 1))
            };
            if let Some(cell) = common.get_mut(row).and_then(|r| r.get_mut(col)) {
                *cell = best;
            }
        }
    }
    let (mut row, mut col) = (0, 0);
    loop {
        match (old.get(row), new.get(col)) {
            (None, None) => return out,
            (Some(was), Some(now)) if was == now => (row, col) = (row + 1, col + 1),
            (Some(was), now)
                if now.is_none() || at(&common, row + 1, col) >= at(&common, row, col + 1) =>
            {
                out.push((Mark::Removed, was.1.clone()));
                row += 1;
            }
            (_, Some(now)) => {
                out.push((Mark::Added, now.1.clone()));
                col += 1;
            }
            (Some(_), None) => row += 1,
        }
    }
}

/// `plan.approve`'s `seen`: the part of `d` under `root`, as the page shows it.
#[must_use]
pub fn seen(d: &PlanData, root: &str) -> Value {
    let mut under: BTreeSet<&str> = BTreeSet::from([root]);
    // Parents come before their children (`task.tree`), but a wrong order must not hide one.
    loop {
        let before = under.len();
        for n in d.live() {
            if n.parent_id.as_deref().is_some_and(|p| under.contains(p)) {
                under.insert(&n.id);
            }
        }
        if under.len() == before {
            break;
        }
    }
    let has = |id: &str| under.contains(id);
    let mut out = json!({
        "tasks": d.live().filter(|n| has(&n.id))
            .map(|n| json!({"id": n.id, "version": n.version})).collect::<Vec<_>>(),
        "deps": d.deps.iter().filter(|x| has(&x.blocker_id) && has(&x.blocked_id))
            .map(|x| json!({"blockerId": x.blocker_id, "blockedId": x.blocked_id}))
            .collect::<Vec<_>>(),
    });
    // A subtask's own plan text is not on this page.
    if root == d.root_id {
        let plan = d.doc.as_ref().and_then(|p| p.plan.as_ref());
        out["planVersion"] = json!(plan.map_or(0, |p| p.version));
    }
    out
}

/// What the daemon says changed, when it refused an approval for that.
#[must_use]
pub fn changed_in(e: &CaptainError) -> Option<&Value> {
    e.body.data.as_ref()?.get("changed")
}

#[cfg(test)]
#[path = "changed_tests.rs"]
mod tests;
