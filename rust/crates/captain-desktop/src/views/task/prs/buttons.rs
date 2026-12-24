//! The person's own step on a PR from the strip (Luke 12/24): merge it, or call a draft ready for
//! review. Offered only where GitHub would do it.

use serde_json::json;

use super::{Pr, PrStatus};
use crate::t;
use crate::views::task::menu::calls::Call;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Press {
    /// With the commit the person sees: a newer one is not merged unseen.
    Merge {
        sha: Option<String>,
    },
    Ready,
}

impl Press {
    pub(super) fn of(p: &Pr, s: &PrStatus) -> Option<Self> {
        // An agent at it is about to push: what would go in is not what the person sees.
        if s.state != "OPEN" || p.doing.state == "working" {
            return None;
        }
        if s.draft {
            return Some(Self::Ready);
        }
        let green = matches!(s.checks.as_deref(), None | Some("SUCCESS"));
        let reviewed = matches!(s.review.as_deref(), None | Some("APPROVED"));
        (green && reviewed && s.mergeable == "MERGEABLE").then(|| Self::Merge {
            sha: s.head_sha.clone(),
        })
    }

    #[must_use]
    pub fn label(&self) -> &'static str {
        match self {
            Self::Merge { .. } => t!("合并", "Merge"),
            Self::Ready => t!("可以 review 了", "Ready for review"),
        }
    }

    /// The row's state while GitHub is at it.
    #[must_use]
    pub fn under_way(&self) -> &'static str {
        match self {
            Self::Merge { .. } => t!("正在合并", "Merging"),
            Self::Ready => t!("正在标成可以 review", "Marking ready"),
        }
    }

    /// For the PR at `url`, of `task` or one under it.
    #[must_use]
    pub fn call(&self, task: &str, url: &str) -> Call {
        match self {
            Self::Merge { sha } => {
                let mut params = json!({"id": task, "url": url});
                if let Some(sha) = sha {
                    params["headSha"] = json!(sha);
                }
                Call::new("task.mergePr", params, t!("PR 已合并", "PR merged")).confirmed()
            }
            Self::Ready => Call::new(
                "task.readyPr",
                json!({"id": task, "url": url}),
                t!("已标成可以 review", "Marked ready for review"),
            ),
        }
    }

    /// What GitHub just did, before anyone has read it there again.
    pub fn done_to(&self, s: &mut PrStatus) {
        match self {
            Self::Merge { .. } => "MERGED".clone_into(&mut s.state),
            Self::Ready => s.draft = false,
        }
    }
}
