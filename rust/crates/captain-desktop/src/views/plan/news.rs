//! What others changed in the plan since the person began to read it. The page shows a plan as it is
//! now, so a task that an agent added below the edge of the window was approved unseen
//! (exploratory test 12/23).

use super::data::{PlanData, PlanNode};
use crate::{t, tf};

/// How many changes the line names before it counts the rest.
const NAMED: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Row {
    id: String,
    title: String,
    version: u64,
}

/// The plan as it stood for one review.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Plan {
    rows: Vec<Row>,
    /// `None` until PLAN.md was read.
    prose: Option<String>,
}

impl Plan {
    fn of(d: &PlanData) -> Self {
        // The root changes when its leader comes or goes, which says nothing about the plan.
        let part = |n: &&PlanNode| n.live() && n.id != d.root_id;
        Self {
            rows: d
                .nodes
                .iter()
                .filter(part)
                .map(|n| Row {
                    id: n.id.clone(),
                    title: n.title.clone(),
                    version: n.version,
                })
                .collect(),
            prose: d.doc.as_ref().map(|p| p.prose().to_owned()),
        }
    }

    fn row(&self, id: &str) -> Option<&Row> {
        self.rows.iter().find(|r| r.id == id)
    }

    /// Takes over what changed between `before` and `now`.
    fn accept(&mut self, before: &Self, now: &Self) {
        for r in &before.rows {
            if now.row(&r.id).is_none() {
                self.rows.retain(|x| x.id != r.id);
            }
        }
        for r in now.rows.iter().filter(|r| before.row(&r.id) != Some(r)) {
            self.rows.retain(|x| x.id != r.id);
            self.rows.push(r.clone());
        }
        if before.prose != now.prose {
            self.prose.clone_from(&now.prose);
        }
    }

    fn changes(&self, now: &Self) -> Vec<String> {
        let mut out = Vec::new();
        for r in &now.rows {
            match self.row(&r.id) {
                None => out.push(tf!("加了「{}」", "added “{}”", r.title)),
                Some(old) if old.version != r.version => {
                    out.push(tf!("改了「{}」", "changed “{}”", r.title));
                }
                Some(_) => {}
            }
        }
        for r in self.rows.iter().filter(|r| now.row(&r.id).is_none()) {
            out.push(tf!("去掉了「{}」", "took out “{}”", r.title));
        }
        if self.prose != now.prose {
            out.push(t!("改了计划正文", "changed the plan's text").to_owned());
        }
        out
    }
}

/// Compares every reading of the plan with the first one of the review that waits.
#[derive(Debug, Default)]
pub struct News {
    review: Option<String>,
    first: Option<Plan>,
    last: Option<Plan>,
    changes: Vec<String>,
}

impl News {
    /// The page read `d`; `own` when the person changed the plan there a moment ago. Says whether
    /// someone else changed something new.
    pub fn read(&mut self, d: &PlanData, own: bool) -> bool {
        let review = d.review().map(|r| r.id.clone());
        if review.is_none() || review != self.review {
            *self = Self {
                review,
                ..Self::default()
            };
        }
        if self.review.is_none() || d.root().is_none() {
            return false;
        }
        let now = Plan::of(d);
        let (Some(first), Some(last)) = (&mut self.first, &mut self.last) else {
            self.first = Some(now.clone());
            self.last = Some(now);
            return false;
        };
        if first.prose.is_none() {
            first.prose.clone_from(&now.prose);
        }
        if own {
            first.accept(last, &now);
        }
        let changes = first.changes(&now);
        let new = !own && *last != now && !changes.is_empty();
        *last = now;
        self.changes = changes;
        new
    }

    /// The bar's line about it.
    #[must_use]
    pub fn line(&self) -> Option<String> {
        let n = self.changes.len();
        if n == 0 {
            return None;
        }
        let named = self.changes[..n.min(NAMED)].join(t!("，", ", "));
        Some(if n > NAMED {
            tf!(
                "你打开这页后计划又变了 {n} 处：{named}……",
                "The plan changed after you opened this page ({n}): {named}…"
            )
        } else {
            tf!(
                "你打开这页后计划又变了：{named}",
                "The plan changed after you opened this page: {named}"
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::data::ReviewAsk;
    use super::super::data::fixtures::node;
    use super::*;

    fn plan() -> PlanData {
        PlanData {
            root_id: "t_r".into(),
            nodes: vec![
                node("t_r", None, "登录"),
                node("t_a", Some("t_r"), "后端"),
                node("t_b", Some("t_r"), "前端"),
            ],
            reviews: vec![ReviewAsk {
                id: "a_1".into(),
                ..ReviewAsk::default()
            }],
            ..PlanData::default()
        }
    }

    #[test]
    fn it_names_what_others_changed_and_not_what_the_person_did() {
        let (mut d, mut news) = (plan(), News::default());
        assert!(!news.read(&d, false));
        // The leader came back: nothing about the plan.
        d.nodes[0].version += 1;
        assert!(!news.read(&d, false));
        assert_eq!(news.line(), None);
        d.nodes.push(node("t_c", Some("t_r"), "清库"));
        assert!(news.read(&d, false));
        assert!(!news.read(&d, false), "read again, nothing new");
        // The person's own edit neither shows nor hides what is there.
        d.nodes[1].version += 1;
        assert!(!news.read(&d, true));
        assert_eq!(
            news.line().as_deref(),
            Some("你打开这页后计划又变了：加了「清库」")
        );
        d.nodes[1].version += 1;
        assert!(news.read(&d, false));
        d.nodes.remove(2);
        assert!(news.read(&d, false));
        assert_eq!(
            news.line().as_deref(),
            Some("你打开这页后计划又变了：改了「后端」，加了「清库」，去掉了「前端」")
        );
        // Handed in again: that is what the person reads now.
        d.reviews[0].id = "a_2".into();
        assert!(!news.read(&d, false));
        assert_eq!(news.line(), None);
    }
}
