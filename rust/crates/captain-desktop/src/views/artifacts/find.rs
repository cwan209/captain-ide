//! Reads what a task made. Once its worktree was cleaned up (it is archived), the repository's
//! checkout may lack the file or hold an older one, so the task's branch is read (HS195, 12/26: the
//! shelf said "no longer there" of a report that was).

use std::path::{Path, PathBuf};

use captain_client::CallOptions;
use gpui_kit::{App, AppContext as _, Task};
use serde::Deserialize;
use serde_json::json;

use super::preview::{self, MOST, Preview};
use crate::app::nav;
use crate::ui::open_path;
use crate::ui::paths::Made;
use crate::views::task::editor::Dir;

/// `code.read`: no text for a picture, or for a long file.
#[derive(Deserialize)]
struct Read {
    content: Option<String>,
}

pub fn read(made: &Made, cx: &mut App) -> Task<Preview> {
    let made = within(made);
    let file = open_path::find_made(&made, cx);
    let here = cx.background_spawn(async move {
        match file.await {
            Ok(Some(path)) => preview::read(&path),
            Ok(None) => Preview::Missing,
            // The button says why.
            Err(_) => Preview::Elsewhere,
        }
    });
    if made.path.starts_with(['/', '~']) {
        return here;
    }
    let ask = |method, params, cx: &mut App| {
        nav::store(cx).update(cx, |s, cx| {
            s.call(method, &params, &CallOptions::default(), cx)
        })
    };
    let dir = ask("code.dir", json!({"taskId": made.task_id}), cx);
    cx.spawn(async move |cx| {
        let dir = dir.await.ok();
        let dir = dir.and_then(|d| serde_json::from_value::<Dir>(d).ok());
        let Some(repo) = dir.filter(|d| d.kind == "repo").map(|d| d.path) else {
            return here.await;
        };
        let params = json!({"path": made.path, "taskId": made.task_id, "maxBytes": MOST});
        let read = cx.update(|cx| ask("code.read", params, cx)).await.ok();
        match read.and_then(|r| serde_json::from_value::<Read>(r).ok()) {
            Some(Read {
                content: Some(text),
            }) => {
                let path = Path::new(&repo).join(&made.path);
                Preview::OnBranch(Some((
                    preview::as_markdown(&path, &text),
                    path.parent().map(Path::to_owned),
                )))
            }
            // A picture: the checkout has it once the work is merged.
            Some(_) => match here.await {
                Preview::Missing => Preview::OnBranch(None),
                there => there,
            },
            None => here.await,
        }
    })
}

/// A full path into the task's worktree, as one that starts there: the folder may be gone.
fn within(made: &Made) -> Made {
    let inside = format!("/worktrees/{}/", made.task_id);
    let gone = made.path.starts_with('/') && !PathBuf::from(&made.path).exists();
    let rest = made.path.split_once(&inside).filter(|_| gone);
    Made {
        path: rest.map_or(made.path.as_str(), |(_, r)| r).to_owned(),
        task_id: made.task_id.clone(),
    }
}
