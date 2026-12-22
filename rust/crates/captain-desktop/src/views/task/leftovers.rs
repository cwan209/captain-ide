//! Uncommitted work a delete (or, rarely, an archive) would lose. The daemon refuses and lists it;
//! the app names the tasks and files and asks (Luke 12/22: the refusal reached him as a worktree
//! path and "pass --force"). Archiving keeps uncommitted work, so it is only refused for work the
//! daemon cannot keep, such as a second repository inside the worktree.

use captain_protocol::CaptainError;
use serde::Deserialize;
use serde_json::{Value, json};

use super::menu::calls::Call;
use crate::store::model::Data;
use crate::{t, tf};

/// Files listed per task; the rest are counted.
const SHOWN: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Left {
    pub task_id: String,
    pub title: String,
    pub files: Vec<String>,
}

impl Left {
    /// The files to list, and a last line for those not listed.
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        let mut out: Vec<String> = self.files.iter().take(SHOWN).cloned().collect();
        let more = self.files.len().saturating_sub(SHOWN);
        if more > 0 {
            out.push(tf!("还有 {more} 个文件", "and {more} more files"));
        }
        out
    }
}

/// What the daemon refused to throw away; `None` when `e` is some other failure.
#[must_use]
pub fn of(e: &CaptainError, d: &Data) -> Option<Vec<Left>> {
    let mut left = parse(e.body.data.as_ref()?);
    for l in &mut left {
        if let Some(n) = d.node(&l.task_id) {
            l.title.clone_from(&n.title);
        }
    }
    (!left.is_empty()).then_some(left)
}

/// The `dirtyWorktrees` of a refusal or of a delete's dry run. The caller knows the titles; a task
/// it does not find is an archived one, which the store leaves out.
#[must_use]
pub fn parse(v: &Value) -> Vec<Left> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Lost {
        dirty_worktrees: Vec<Dirty>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Dirty {
        task_id: String,
        files: Vec<String>,
    }
    Lost::deserialize(v).map_or_else(
        |_| Vec::new(),
        |l| {
            l.dirty_worktrees
                .into_iter()
                .map(|w| Left {
                    task_id: w.task_id,
                    title: t!("已归档的子任务", "An archived subtask").to_owned(),
                    files: w.files,
                })
                .collect()
        },
    )
}

/// The dialog's words for the refused `call`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Words {
    pub title: &'static str,
    pub text: &'static str,
    pub discard: &'static str,
}

#[must_use]
pub fn words(call: &Call) -> Words {
    if call.method == "task.archive" {
        Words {
            title: t!(
                "有些改动归档时留不下来",
                "Some changes can't be kept in the archive"
            ),
            text: t!(
                "这些文件没提交，而且里面另有一个 git 仓库，Captain 存不了。现在归档，它们就没了。",
                "These files are not committed, and they contain another git repository, which Captain can't save. Archiving now loses them."
            ),
            discard: t!("丢弃并归档", "Discard and archive"),
        }
    } else {
        Words {
            title: t!("还有没提交的改动", "There are uncommitted changes"),
            text: t!(
                "这些文件只在任务的工作目录里，没提交。删除任务后它们就没了，不能恢复。",
                "These files exist only in the task's working folder and are not committed. Deleting the task loses them for good."
            ),
            discard: t!("丢弃并删除", "Discard and delete"),
        }
    }
}

/// The refused call again, once the person said the files may go.
#[must_use]
pub fn forced(call: &Call) -> Call {
    let mut c = call.clone().confirmed();
    c.params["force"] = json!(true);
    c
}

#[cfg(test)]
mod tests {
    use captain_protocol::ErrorCode;

    use super::super::menu::Item;
    use super::super::menu::calls::{Action, action};
    use super::*;
    use crate::store::model::Node;

    fn data() -> Data {
        Data {
            nodes: vec![Node {
                id: "t_1".into(),
                title: "加重试".into(),
                ..Node::default()
            }],
            ..Data::default()
        }
    }

    #[test]
    fn a_refusal_names_tasks_and_files_not_paths() {
        let files: Vec<String> = (0..10).map(|i| format!("f{i}.txt")).collect();
        let e = CaptainError::new(ErrorCode::Forbidden, "1 worktree(s) …").with_data(json!({
            "dirtyWorktrees": [
                {"taskId": "t_1", "path": "/h/.captain/worktrees/t_1", "files": files},
                {"taskId": "t_gone", "path": "/h/.captain/worktrees/t_gone", "files": ["a"]},
            ]
        }));
        let left = of(&e, &data()).unwrap_or_default();
        assert_eq!(left[0].title, "加重试");
        assert_eq!(left[0].lines().len(), 9);
        assert_eq!(left[0].lines()[8], "还有 2 个文件");
        assert_eq!(left[1].title, "已归档的子任务");
        let other = CaptainError::new(ErrorCode::Conflict, "busy");
        assert_eq!(of(&other, &data()), None);
    }

    #[test]
    fn only_the_answer_to_the_dialog_forces() {
        let d = data();
        let Action::Calls(calls) = action(&d, &d.nodes[0], Item::Delete) else {
            unreachable!()
        };
        assert_eq!(calls[0].params, json!({"id": "t_1"}));
        let again = forced(&calls[0]);
        assert_eq!(again.params, json!({"id": "t_1", "force": true}));
        assert!(again.confirmed);
    }
}
