//! A finished subtask is merged into its parent's branch at once, so cancelling or deleting it
//! leaves its changes there and they ship (exploratory V7, 12/22). The daemon says so in its reply
//! (`stillShips`); the app says it in words, with the command that takes them out.

use serde::Deserialize;
use serde_json::Value;

use super::menu::calls::Call;
use crate::{t, tf};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct StillShips {
    /// The parent, whose branch has the changes.
    pub title: String,
    /// A shell command, for the person to run.
    pub undo: String,
}

/// `None` when nothing is left behind, or the daemon is older than 1.46.0.
#[must_use]
pub fn of(reply: &Value) -> Option<StillShips> {
    StillShips::deserialize(reply.get("stillShips")?).ok()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Words {
    pub title: &'static str,
    pub text: String,
}

#[must_use]
pub fn words(call: &Call, s: &StillShips) -> Words {
    let parent = &s.title;
    Words {
        title: if call.method == "task.delete" {
            t!(
                "任务删了，它的改动还在",
                "The task is deleted, its changes are not"
            )
        } else {
            t!(
                "任务取消了，它的改动还在",
                "The task is cancelled, its changes are not"
            )
        },
        text: tf!(
            "它的改动之前已经合进「{parent}」，会跟着「{parent}」一起交付。不想要的话，在终端运行这条命令撤掉：",
            "Its changes were already merged into “{parent}” and ship with it. If you don't want them, run this in a terminal:"
        ),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn only_a_reply_that_says_so_counts() {
        let ships =
            json!({"taskId": "t_1", "title": "登录", "branch": "captain/t_1", "undo": "git x"});
        let s = of(&json!({"task": {}, "stillShips": ships})).unwrap();
        assert_eq!((s.title.as_str(), s.undo.as_str()), ("登录", "git x"));
        assert_eq!(of(&json!({"task": {}})), None);
        assert_eq!(of(&json!({"tasks": 1, "stillShips": null})), None);
        let w = |method| words(&Call::new(method, json!({}), ""), &s);
        assert!(w("task.delete").title.contains("删了"));
        assert!(w("task.update").title.contains("取消了"));
        assert!(w("task.update").text.contains("合进「登录」"));
    }
}
