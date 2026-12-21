//! `code.dir` (1.30.0): the directory a task's code is in, for an editor to open. The client
//! launches the editor; only the daemon knows where worktrees and no-repo directories are.

use std::path::Path;

use captain_protocol::CaptainError;
use serde::{Deserialize, Serialize};

use super::{Code, not_found};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DirParams {
    pub task_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DirOut {
    pub path: String,
    pub kind: &'static str,
    pub task_id: Option<String>,
    pub note: Option<String>,
}

impl Code {
    /// The live worktree, a no-repo tree's directory, else the repository checkout with a note:
    /// opening the checkout beats an error when the task never ran or its worktree was cleaned up.
    pub async fn dir(&self, p: &DirParams) -> Result<DirOut, CaptainError> {
        let Some(r) = p.task_id.as_deref() else {
            return Ok(DirOut {
                path: self.worktrees.repo_for(None).await?,
                kind: "repo",
                task_id: None,
                note: None,
            });
        };
        let task = self.store.query(|c| c.task_get(r))?.task.task;
        if let Some(plain) = self.worktrees.plain_path_of(&task.id)? {
            if !Path::new(&plain).is_dir() {
                return Err(not_found(format!("task {} has no files yet", task.id))
                    .with_hint("its directory is made when it first runs"));
            }
            return Ok(DirOut {
                path: plain,
                kind: "plain",
                task_id: Some(task.id),
                note: None,
            });
        }
        let rec = self.store.query(|c| c.worktree_for_task(&task.id))?;
        if self.live(rec.as_ref()).await
            && let Some(rec) = rec
        {
            return Ok(DirOut {
                path: rec.path,
                kind: "worktree",
                task_id: Some(task.id),
                note: None,
            });
        }
        let repo = self.worktrees.repo_for(Some(&task.id)).await?;
        let note = match rec {
            Some(rec) => format!(
                "its worktree was cleaned up: this is the repository checkout; its work is on branch {}",
                rec.branch
            ),
            None => "it has not run yet: this is the repository checkout".to_owned(),
        };
        Ok(DirOut {
            path: repo,
            kind: "repo",
            task_id: Some(task.id),
            note: Some(note),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use serde_json::json;

    use crate::testkit::{Harness, create};

    #[tokio::test]
    async fn worktree_then_repo_with_a_note() {
        let h = Harness::new(true).await;
        let repo = h.ok("code.dir", json!({})).await;
        assert_eq!(repo["kind"], "repo");
        assert_eq!(repo["taskId"], json!(null));
        let ws = repo["path"].as_str().unwrap().to_owned();

        let t = create(&h.store, json!({"title": "a", "brief": "b"})).id;
        let never = h.ok("code.dir", json!({"taskId": t})).await;
        assert_eq!(never["kind"], "repo");
        assert_eq!(never["path"], ws.as_str());
        assert!(never["note"].as_str().unwrap().contains("not run yet"));

        let wt = h.domains.worktrees.ensure(&t).await.unwrap();
        let live = h.ok("code.dir", json!({"taskId": t})).await;
        assert_eq!(
            live,
            json!({"path": wt.path, "kind": "worktree", "taskId": t, "note": null})
        );

        // Gone from disk (cleaned up): back to the checkout, naming the branch that holds the work.
        fs::remove_dir_all(&wt.path).unwrap();
        let gone = h.ok("code.dir", json!({"taskId": t})).await;
        assert_eq!(gone["kind"], "repo");
        assert!(
            gone["note"].as_str().unwrap().contains(&wt.branch),
            "{gone}"
        );
    }

    #[tokio::test]
    async fn an_unknown_task_is_not_found() {
        let h = Harness::new(true).await;
        let e = h
            .user(
                "code.dir",
                json!({"taskId": "t_00000000000000000000000000000000"}),
            )
            .await
            .unwrap_err();
        assert_eq!(e.code, captain_protocol::ErrorCode::NotFound);
    }
}
