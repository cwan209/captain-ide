//! Merging two tasks, safe against someone else changing them meanwhile. The last step deletes a
//! task for good, so the steps are decided from the tree as it is when the person says yes (not
//! when the menu opened), and the delete goes out only if nothing new turned up on that task
//! (P2, 12/22: a done-when line added while the question was open was deleted with it).

use super::super::data::{PlanData, PlanNode};
use super::ops::Edit;
use super::rows::children;
use super::shape::merge;
use crate::{t, tf};

/// Which two tasks a merge is about: `gone` is folded into `keep`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Merge {
    pub keep: String,
    pub gone: String,
}

impl Merge {
    /// The steps on the tree as it is now.
    pub fn plan(&self, now: &PlanData) -> Result<Edit, String> {
        merge(
            now,
            live(now, &self.keep).ok_or_else(missing)?,
            live(now, &self.gone).ok_or_else(missing)?,
        )
    }

    /// Whether `gone` can be deleted in `now`, after the other steps planned on `then` went out:
    /// all it holds has been carried over, and the task it was carried to is still there.
    pub fn may_delete(&self, then: &PlanData, now: &PlanData) -> Result<(), String> {
        live(now, &self.keep).ok_or_else(missing)?;
        let (was, is) = (then.node(&self.gone), live(now, &self.gone));
        let (Some(was), Some(is)) = (was, is) else {
            return Err(missing());
        };
        let waits = |d: &PlanData| -> Vec<(String, String)> {
            d.deps
                .iter()
                .filter(|x| x.blocker_id == self.gone || x.blocked_id == self.gone)
                .map(|x| (x.blocker_id.clone(), x.blocked_id.clone()))
                .collect()
        };
        let carried = waits(then);
        let same = was.title == is.title
            && was.brief == is.brief
            && was.acceptance == is.acceptance
            && was.phase == is.phase
            && children(now, &self.gone).is_empty()
            && waits(now).iter().all(|w| carried.contains(w));
        if same {
            Ok(())
        } else {
            Err(tf!(
                "「{}」刚被别处改过",
                "“{}” was just changed elsewhere",
                is.title
            ))
        }
    }

    /// The notice for a merge that stopped after `done` steps. Merging again is safe: what was
    /// carried over already is not added twice.
    #[must_use]
    pub fn stopped(&self, then: &PlanData, done: usize, why: &str) -> String {
        if done == 0 {
            return why.to_owned();
        }
        let title = then.node(&self.gone).map_or("", |n| n.title.as_str());
        tf!(
            "合并停在一半：{why}。「{title}」没有删；再合并一次会接着做完，不会重复",
            "The merge stopped halfway: {why}. “{title}” was not deleted; merge again to finish, nothing is added twice"
        )
    }
}

fn live<'a>(d: &'a PlanData, id: &str) -> Option<&'a PlanNode> {
    d.node(id).filter(|n| n.live())
}

fn missing() -> String {
    t!("任务已经不在了", "That task is gone").into()
}

#[cfg(test)]
#[path = "merge_tests.rs"]
mod tests;
