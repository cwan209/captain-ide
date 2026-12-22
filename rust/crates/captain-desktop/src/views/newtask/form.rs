//! The form's fields and what it takes for them to be sent.

use crate::{t, tf};
use serde_json::{Value, json};

/// Models and efforts offered, as in the TUI tree (`panel/task/tree.rs`). Empty = the default.
pub const MODELS: [&str; 3] = ["haiku", "sonnet", "opus"];
pub const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// `repo.create`'s name rule, checked here so a typo is caught before anything is made.
const MAX_REPO_NAME: usize = 100;
/// `task.create`'s title limit, in characters.
const MAX_TITLE: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    /// 先做计划: a draft, nothing runs until its plan is approved.
    #[default]
    Plan,
    /// 直接跑: approved as soon as it exists, the plan tab's `y y`.
    Run,
}

/// Where the task's work lives.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum RepoChoice {
    /// Nothing picked yet; fine only when the workspace is itself a repository.
    #[default]
    Unset,
    Existing(String),
    /// `+name`: made with `repo.create` before the task.
    New {
        name: String,
        github: bool,
    },
    /// Files go in the workspace's Artifacts/ (§15.2).
    None,
}

/// `system.repos`: whether a repository must be picked, and which there are.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Repos {
    pub workspace_is_repo: bool,
    pub names: Vec<String>,
}

impl Repos {
    /// A missing or odd answer counts as "the workspace is a repository", as the TUI reads it:
    /// asking for a choice that does not exist would block the form.
    #[must_use]
    pub fn from_result(v: &Value) -> Self {
        Self {
            workspace_is_repo: v
                .get("workspaceIsRepo")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            names: v
                .get("repos")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default(),
        }
    }
}

/// With more repositories than this the page shows a search box and only this many buttons.
pub const REPOS_SHOWN: usize = 12;

/// The repositories to show as buttons for what is typed in the search box, and how many more
/// match. The picked one always shows, or a search would hide what the task will use.
#[must_use]
pub fn shown_repos(names: &[String], query: &str, picked: &RepoChoice) -> (Vec<String>, usize) {
    let query = query.trim().to_lowercase();
    let is_picked = |n: &String| matches!(picked, RepoChoice::Existing(p) if p == n);
    let mut shown = Vec::new();
    let (mut matched, mut more) = (0, 0);
    for name in names {
        let hit = name.to_lowercase().contains(&query);
        matched += usize::from(hit);
        if is_picked(name) || (hit && matched <= REPOS_SHOWN) {
            shown.push(name.clone());
        } else if hit {
            more += 1;
        }
    }
    (shown, more)
}

/// The fields a message can point at, so the page puts it under the right one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Title,
    Repo,
    Brief,
    Acceptance,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Form {
    pub title: String,
    pub brief: String,
    pub acceptance: String,
    pub mode: Mode,
    pub repo: RepoChoice,
    /// `None` = the daemon's default.
    pub model: Option<String>,
    pub effort: Option<String>,
}

/// What the form sends, checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewTask {
    pub title: String,
    pub brief: String,
    pub acceptance: String,
    pub run: bool,
    pub repo: RepoChoice,
    pub model: Option<String>,
    pub effort: Option<String>,
}

impl Form {
    /// Every problem at once, each under its field, so the person fixes them in one pass.
    ///
    /// # Errors
    /// The fields that stop the form from being sent, with what to do.
    pub fn check(&self, repos: &Repos) -> Result<NewTask, Vec<(Field, String)>> {
        let mut errs = Vec::new();
        let title = self.title.trim();
        if title.is_empty() {
            errs.push((Field::Title, t!("写个标题", "Write a title").to_owned()));
        } else if title.chars().count() > MAX_TITLE {
            errs.push((
                Field::Title,
                tf!(
                    "标题最多 {MAX_TITLE} 个字",
                    "Title is at most {MAX_TITLE} characters"
                ),
            ));
        }
        match &self.repo {
            RepoChoice::Unset if !repos.workspace_is_repo => {
                errs.push((
                    Field::Repo,
                    t!(
                        "选一个仓库，或新建，或不用仓库",
                        "Pick a repo, create one, or go without a repo"
                    )
                    .to_owned(),
                ));
            }
            RepoChoice::New { name, .. } => {
                if let Some(e) = repo_name_problem(name.trim(), repos) {
                    errs.push((Field::Repo, e));
                }
            }
            _ => {}
        }
        let run = self.mode == Mode::Run;
        for (field, text) in [
            (Field::Brief, &self.brief),
            (Field::Acceptance, &self.acceptance),
        ] {
            if run && text.trim().is_empty() {
                errs.push((
                    field,
                    t!(
                        "直接跑不会先给你看计划，所以这里要写：agent 照它做，做完照它检查",
                        "Run now starts without showing you a plan, so write this: the agent works from it and is checked against it"
                    )
                    .to_owned(),
                ));
            }
        }
        if !errs.is_empty() {
            return Err(errs);
        }
        let repo = match &self.repo {
            RepoChoice::New { name, github } => RepoChoice::New {
                name: name.trim().to_owned(),
                github: *github,
            },
            other => other.clone(),
        };
        Ok(NewTask {
            title: title.to_owned(),
            brief: self.brief.trim().to_owned(),
            acceptance: self.acceptance.trim().to_owned(),
            run,
            repo,
            model: self.model.clone().filter(|m| !m.is_empty()),
            effort: self.effort.clone().filter(|e| !e.is_empty()),
        })
    }
}

/// The repository name rule of `repo.create`, and a name that is already there (#414: say to
/// pick it instead of making it again).
fn repo_name_problem(name: &str, repos: &Repos) -> Option<String> {
    if name.is_empty() {
        return Some(t!("新仓库要个名字", "The new repo needs a name").to_owned());
    }
    let ok_first = name
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    let ok_rest = name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if !ok_first || !ok_rest || name.len() > MAX_REPO_NAME {
        return Some(
            t!(
                "仓库名只能用英文字母、数字、. _ -，不能以 . 开头",
                "Repo names may only use English letters, digits, . _ - and cannot start with ."
            )
            .to_owned(),
        );
    }
    if repos.names.iter().any(|n| n == name) {
        return Some(tf!(
            "已经有 {name} 了：直接在列表里选它",
            "{name} already exists: pick it in the list"
        ));
    }
    None
}

impl NewTask {
    /// `task.create` for the draft; 直接跑 approves it afterwards, as the TUI does, so the
    /// approval's own checks (brief, acceptance, plan check) still apply.
    #[must_use]
    pub fn create_params(&self) -> Value {
        let mut p = json!({"title": self.title, "phase": "draft"});
        for (k, v) in [("brief", &self.brief), ("acceptance", &self.acceptance)] {
            if !v.is_empty() {
                p[k] = json!(v);
            }
        }
        match &self.repo {
            RepoChoice::Unset => {}
            RepoChoice::Existing(name) | RepoChoice::New { name, .. } => p["repo"] = json!(name),
            RepoChoice::None => p["noRepo"] = json!(true),
        }
        if let Some(m) = &self.model {
            p["model"] = json!(m);
        }
        if let Some(e) = &self.effort {
            p["effort"] = json!(e);
        }
        p
    }
}
