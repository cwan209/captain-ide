//! 换仓库…: Captain picks a new task's repository from its description (⌘N asks for nothing
//! else), so the person must be able to correct it. Before anything ran it is one `task.update`.
//! Once a run made a worktree the daemon keeps the tree where it is, and that is the usual case:
//! a leader or worker starts seconds after the task exists. Then Captain gets the correction as
//! the person's message and makes the task again in the right place.

use serde_json::{Value, json};

use super::menu::calls::Call;
use super::menu::subtree;
use crate::store::model::{Data, Node};
use crate::{t, tf};

/// Where a tree can work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    /// The workspace, when it is itself a repository.
    Workspace,
    Repo(String),
    None,
}

impl Place {
    #[must_use]
    pub fn of(n: &Node) -> Self {
        match &n.repo {
            _ if n.no_repo => Self::None,
            Some(r) => Self::Repo(r.clone()),
            None => Self::Workspace,
        }
    }

    #[must_use]
    pub fn label(&self) -> String {
        match self {
            Self::Workspace => t!("工作区", "Workspace").to_owned(),
            // One outside the workspace is a whole path; its folder's name is enough.
            Self::Repo(r) if r.starts_with('/') => r.rsplit('/').next().unwrap_or(r).to_owned(),
            Self::Repo(r) => r.clone(),
            Self::None => t!("不用仓库", "No repo").to_owned(),
        }
    }
}

/// `system.repos`' answer as places. One it cannot read counts as a workspace of repositories.
#[must_use]
pub fn places(v: &Value) -> Vec<Place> {
    let ws = v.get("workspaceIsRepo").and_then(Value::as_bool) == Some(true);
    let names = v.get("repos").and_then(Value::as_array);
    ws.then_some(Place::Workspace)
        .into_iter()
        .chain(
            names
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(|r| Place::Repo(r.to_owned())),
        )
        .chain([Place::None])
        .collect()
}

/// With more places than this the dialog has a search box and shows only this many.
pub const SHOWN: usize = 12;

/// The places to show for what is typed, and how many more match.
#[must_use]
pub fn shown<'a>(all: &'a [Place], query: &str) -> (Vec<&'a Place>, usize) {
    let query = query.trim().to_lowercase();
    let hits: Vec<&Place> = all
        .iter()
        .filter(|p| p.label().to_lowercase().contains(&query))
        .collect();
    let more = hits.len().saturating_sub(SHOWN);
    (hits.into_iter().take(SHOWN).collect(), more)
}

/// Did anything run in `n`'s tree? Then its worktree holds it to its repository.
#[must_use]
pub fn started(d: &Data, n: &Node) -> bool {
    let tree = subtree(d, &n.id);
    d.runs
        .values()
        .any(|r| tree.iter().any(|t| r.task_id.as_deref() == Some(&t.id)))
}

/// What a pick does.
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    Update(Call),
    /// The person's message to Captain, once `pause` went through: the old tree must not pass its
    /// check and land in the wrong repository while Captain makes the new one (Mac mini 12/22).
    Tell {
        pause: Option<Call>,
        text: String,
    },
}

/// `None`: it works there already.
#[must_use]
pub fn change(d: &Data, n: &Node, to: &Place) -> Option<Change> {
    if *to == Place::of(n) {
        return None;
    }
    let name = to.label();
    if started(d, n) {
        let task = format!(
            "[{}](captain://task/{})",
            n.title.replace(['[', ']'], ""),
            n.id
        );
        // Blocked by the person stops its runs, and a passing check no longer finishes it (#663).
        let pause = (!matches!(n.intent.as_str(), "done" | "cancelled" | "blocked")).then(|| {
            Call::new(
                "task.update",
                json!({"id": n.id, "expectVersion": n.version, "patch": {"intent": "blocked"}}),
                "",
            )
        });
        let text = match to {
            Place::None => tf!(
                "{task} 不用仓库：照原样重建一个不用仓库的任务，按原来的方式开始，再把旧的归档。",
                "{task} needs no repo: make the same task again without one, start it the same way, then archive the old one."
            ),
            _ => tf!(
                "{task} 的仓库选错了，应该是 {name}：在那里照原样重建这个任务，按原来的方式开始，再把旧的归档。",
                "{task} is in the wrong repo, it should be {name}: make the same task again there, start it the same way, then archive the old one."
            ),
        };
        return Some(Change::Tell { pause, text });
    }
    let patch = match to {
        Place::Workspace => json!({"repo": null, "noRepo": false}),
        Place::Repo(r) => json!({"repo": r}),
        Place::None => json!({"noRepo": true}),
    };
    Some(Change::Update(Call::new(
        "task.update",
        json!({"id": n.id, "expectVersion": n.version, "patch": patch}),
        tf!("「{}」的仓库：{name}", "Repo of “{}”: {name}", n.title),
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::task::fixtures::{get, tree, with_run};

    fn repo(r: &str) -> Place {
        Place::Repo(r.into())
    }

    #[test]
    fn before_a_run_it_is_one_update() {
        let mut d = tree();
        d.nodes[0].repo = Some("web".into());
        let n = get(&d, "t_1").clone();
        assert_eq!(change(&d, &n, &repo("web")), None);
        let Some(Change::Update(c)) = change(&d, &n, &repo("acme/api")) else {
            panic!("an update");
        };
        assert_eq!(c.method, "task.update");
        assert_eq!(
            c.params,
            json!({"id": "t_1", "expectVersion": 3, "patch": {"repo": "acme/api"}})
        );
        let Some(Change::Update(c)) = change(&d, &n, &Place::None) else {
            panic!("an update");
        };
        assert_eq!(c.params["patch"], json!({"noRepo": true}));
    }

    #[test]
    fn after_a_run_anywhere_in_the_tree_captain_is_told() {
        let mut d = tree();
        d.nodes[0].repo = Some("web".into());
        with_run(&mut d, "t_4", "r_1", "opus");
        let Some(Change::Tell { pause, text }) = change(&d, get(&d, "t_1"), &repo("api")) else {
            panic!("a message");
        };
        assert_eq!(
            pause.map(|c| c.params),
            Some(json!({"id": "t_1", "expectVersion": 3, "patch": {"intent": "blocked"}}))
        );
        assert!(
            text.starts_with("[任务t_1](captain://task/t_1) 的仓库选错了，应该是 api："),
            "{text}"
        );
        // A finished task is left as it is.
        d.nodes[0].intent = "done".into();
        let c = change(&d, get(&d, "t_1"), &repo("api"));
        assert!(matches!(c, Some(Change::Tell { pause: None, .. })), "{c:?}");
    }

    #[test]
    fn places_and_search() {
        let all = places(&json!({"workspaceIsRepo": false, "repos": ["acme/api", "web"]}));
        assert_eq!(all, [repo("acme/api"), repo("web"), Place::None]);
        assert_eq!(shown(&all, " API ").0, [&repo("acme/api")]);
        let many: Vec<Place> = (0..30).map(|n| repo(&format!("r{n}"))).collect();
        assert_eq!((shown(&many, "").0.len(), shown(&many, "").1), (SHOWN, 18));
        assert_eq!(
            places(&json!({"workspaceIsRepo": true, "repos": []})),
            [Place::Workspace, Place::None]
        );
    }
}
