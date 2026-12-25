//! `lesson.list` as the 经验 shelf needs it, and the calls its buttons make.

use captain_protocol::{CaptainError, ErrorCode};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::views::{Call, newtask};
use crate::{t, tf};

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Lesson {
    pub id: String,
    pub repo: String,
    /// rule, pitfall, fact or script.
    pub kind: String,
    pub title: String,
    pub body: String,
    pub evidence: String,
    /// proposed, kept or removed.
    pub state: String,
    /// Why the weekly tidy-up removed it.
    pub removed_why: Option<String>,
    pub task_id: String,
    pub task_title: String,
    pub updated_at: String,
}

#[derive(Debug, Deserialize)]
struct Listed {
    items: Vec<Lesson>,
}

impl Lesson {
    #[must_use]
    pub fn waits(&self) -> bool {
        self.state == "proposed"
    }

    /// Taken out by the weekly tidy-up; the person can bring it back.
    #[must_use]
    pub fn removed(&self) -> bool {
        self.state == "removed"
    }

    /// A step agents repeat (1.81.0): for the person, who hands it to Quoll; agents never get it.
    #[must_use]
    pub fn is_script(&self) -> bool {
        self.kind == "script"
    }

    /// What Quoll is told when the person wants the script: it starts at once, since they have
    /// decided. A script that only the README names is used by no later agent (Mac mini 12/25).
    #[must_use]
    pub fn as_task(&self) -> Option<String> {
        let words = tf!(
            "{}\n{}\n写好后在 AGENTS.md（没有就 CLAUDE.md）里加一句：什么时候用它、怎么运行。\n\n仓库：{}\n记录里数出来的：{}",
            "{}\n{}\nThen say in AGENTS.md (or CLAUDE.md, if there is no such file) when to use it and how to run it.\n\nRepository: {}\nCounted in the records: {}",
            self.title,
            self.body,
            self.repo,
            self.evidence
        );
        newtask::message(&words, false)
    }

    #[must_use]
    pub fn kind_label(&self) -> &'static str {
        match self.kind.as_str() {
            "rule" => t!("你的要求", "Your rule"),
            "pitfall" => t!("踩过的坑", "Pitfall"),
            "script" => t!("可以换成脚本", "Could be a script"),
            _ => t!("仓库的情况", "About the repo"),
        }
    }

    /// The repository by its folder's name; the whole path says little more.
    #[must_use]
    pub fn repo_name(&self) -> &str {
        self.repo.rsplit('/').next().unwrap_or(&self.repo)
    }

    /// Under the title in the list.
    #[must_use]
    pub fn sub(&self) -> String {
        let repo = self.repo_name();
        if self.waits() {
            tf!("等你决定 · {repo}", "Up to you · {repo}")
        } else if self.removed() {
            tf!(
                "每周整理时删掉的 · {repo}",
                "Removed by the weekly tidy-up · {repo}"
            )
        } else {
            repo.to_owned()
        }
    }

    /// Whether all of `words` are in it, or in its repository's or task's name.
    #[must_use]
    pub fn matches(&self, words: &str) -> bool {
        let all = [
            &self.title,
            &self.body,
            self.repo_name(),
            &self.task_title,
            self.kind_label(),
        ]
        .join("\n")
        .to_lowercase();
        let words = words.to_lowercase();
        words.split_whitespace().all(|w| all.contains(w))
    }

    /// Keeps it as it stands.
    #[must_use]
    pub fn keep(&self) -> Call {
        Call::new("lesson.keep", json!({ "id": self.id }))
    }

    /// Keeps it in the person's words. `None` while one of the two is empty.
    #[must_use]
    pub fn reword(&self, title: &str, body: &str) -> Option<Call> {
        let (title, body) = (title.trim(), body.trim());
        (!title.is_empty() && !body.is_empty()).then(|| {
            Call::new(
                "lesson.keep",
                json!({ "id": self.id, "title": title, "body": body }),
            )
        })
    }

    #[must_use]
    pub fn drop_it(&self) -> Call {
        Call::new("lesson.drop", json!({ "id": self.id }))
    }
}

/// Those waiting for the person first, as the daemon sorts them.
pub fn parse_list(v: Value) -> Result<Vec<Lesson>, CaptainError> {
    serde_json::from_value::<Listed>(v)
        .map(|l| l.items)
        .map_err(|e| {
            CaptainError::new(
                ErrorCode::Validation,
                tf!(
                    "lesson.list 的结果读不懂：{e}",
                    "Cannot read the lesson.list result: {e}"
                ),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_script_becomes_a_task_quoll_starts_at_once() {
        let l = Lesson {
            repo: "/w/osteria".into(),
            kind: "script".into(),
            title: "登录做成脚本".into(),
            body: "打开页面，登录。".into(),
            evidence: "capi browser × 31".into(),
            ..Lesson::default()
        };
        assert_eq!(
            l.as_task().as_deref(),
            Some(
                "新任务，直接跑：\n\n登录做成脚本\n打开页面，登录。\n写好后在 AGENTS.md（没有就 CLAUDE.md）里加一句：什么时候用它、怎么运行。\n\n仓库：/w/osteria\n记录里数出来的：capi browser × 31"
            )
        );
    }

    #[test]
    fn a_lesson_is_found_by_its_repository_and_task_and_never_saved_empty() {
        let l = Lesson {
            id: "l_1".into(),
            repo: "/w/osteria".into(),
            title: "价格带 A$".into(),
            body: "Menu too.".into(),
            state: "proposed".into(),
            task_title: "菜单页".into(),
            ..Lesson::default()
        };
        assert!(l.matches("osteria 菜单") && l.matches("MENU") && !l.matches("w/"));
        assert_eq!(l.sub(), "等你决定 · osteria");
        assert_eq!(l.reword("x", " \n"), None);
        let call = l.reword(" x ", "y").unwrap();
        assert_eq!(
            call.params,
            json!({ "id": "l_1", "title": "x", "body": "y" })
        );
    }
}
