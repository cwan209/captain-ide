//! `lesson.list` as the 经验 shelf needs it, and the calls its buttons make.

use captain_protocol::{CaptainError, ErrorCode};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::views::Call;
use crate::{t, tf};

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Lesson {
    pub id: String,
    pub repo: String,
    /// rule, pitfall or fact.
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

    #[must_use]
    pub fn kind_label(&self) -> &'static str {
        match self.kind.as_str() {
            "rule" => t!("你的要求", "Your rule"),
            "pitfall" => t!("踩过的坑", "Pitfall"),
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
