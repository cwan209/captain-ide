//! Every place in the app, as a value: navigation, the breadcrumb and Home (⌘0) all speak in
//! `Route`s, so a page never builds another page itself. Platform-free, so Linux CI tests it.
//!
//! Adding a page: add a variant here (one line, alphabetical within its group) and register its
//! view in `app/pages.rs`.

use crate::store::model::Data;
use crate::t;
use crate::views::library::{self, Shelf};
use crate::views::status::Status;

/// The tabs of a task page (P owns the page, R/C/E fill the tabs).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TaskTab {
    /// The whole tree, on a main task's page only.
    Tree,
    #[default]
    Work,
    Plan,
    Code,
    Report,
    Trial,
    /// Last: what came of it all (Luke 12/25).
    Result,
}

impl TaskTab {
    pub const ALL: [Self; 7] = [
        Self::Tree,
        Self::Work,
        Self::Plan,
        Self::Code,
        Self::Report,
        Self::Trial,
        Self::Result,
    ];

    /// The pages inside 结果 (Luke 12/25), what the task made first. Each stays a place of its own,
    /// so every link to a report or an eval still leads there.
    pub const RESULTS: [Self; 3] = [Self::Result, Self::Report, Self::Trial];

    /// The tabs a page has, in the order its bar shows them.
    pub fn shown(main: bool) -> impl Iterator<Item = Self> {
        Self::ALL
            .into_iter()
            .filter(move |t| t.on(main) == *t && t.in_bar() == *t)
    }

    /// The tab of the bar this page is under.
    #[must_use]
    pub fn in_bar(self) -> Self {
        if Self::RESULTS.contains(&self) {
            Self::Result
        } else {
            self
        }
    }

    /// The tab itself where the page has it: only a main task's has the tree.
    #[must_use]
    pub fn on(self, main: bool) -> Self {
        if self == Self::Tree && !main {
            Self::Work
        } else {
            self
        }
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Tree => t!("任务树", "Task tree"),
            Self::Work => t!("工作区", "Workspace"),
            Self::Result => t!("结果", "Result"),
            Self::Plan => t!("计划", "Plan"),
            Self::Code => t!("代码", "Code"),
            Self::Report => t!("报告", "Report"),
            Self::Trial => t!("评测", "Eval"),
        }
    }

    /// Its name in the row inside 结果, where the first page needs one of its own.
    #[must_use]
    pub fn inner_label(self) -> &'static str {
        match self {
            Self::Result => t!("产出", "Output"),
            other => other.label(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub enum Route {
    #[default]
    Home,
    /// The archive page (D).
    Archive,
    /// What every task made: the library's 成品 shelf (C).
    Artifacts,
    Connectors,
    /// What finished tasks taught: the library's 经验 shelf.
    Lessons,
    /// Only the Needs-you cards (H).
    NeedsYou,
    /// ⌘N (N).
    NewTask,
    /// The problems noted with 报告问题.
    Problems,
    /// A Markdown file on this Mac, by its full path, maybe at a line.
    Reader {
        path: String,
        line: Option<u32>,
    },
    Settings,
    /// A task's page at one tab.
    Task {
        id: String,
        tab: TaskTab,
    },
    /// The wiki list, or one page by slug: the library's 知识 shelf (C).
    Wiki {
        slug: Option<String>,
    },
}

impl Route {
    #[must_use]
    pub fn task(id: impl Into<String>) -> Self {
        Self::Task {
            id: id.into(),
            tab: TaskTab::Work,
        }
    }

    /// Where a click on a task leads: a finished one opens on its result (Luke 12/25), a main task
    /// on its tree, any other one, or a main task nothing was split off yet, on its work.
    #[must_use]
    pub fn opening(data: &Data, id: &str) -> Self {
        let node = data.node(id);
        let main = node.is_some_and(|n| n.parent_id.is_none());
        let tab = if node.is_some_and(|n| Status::work(data, n) == Status::Done) {
            TaskTab::Result
        } else if main && data.children(id).next().is_some() {
            TaskTab::Tree
        } else {
            TaskTab::Work
        };
        Self::Task { id: id.into(), tab }
    }

    /// Stable id for driver scripts and page caches (`route-task-t_1-plan`).
    #[must_use]
    pub fn key(&self) -> String {
        match self {
            Self::Home => "home".into(),
            Self::Archive => "archive".into(),
            Self::Artifacts => "artifacts".into(),
            Self::Connectors => "connectors".into(),
            Self::Lessons => "lessons".into(),
            Self::NeedsYou => "needs-you".into(),
            Self::NewTask => "new-task".into(),
            Self::Problems => "problems".into(),
            Self::Reader { path, .. } => format!("reader-{path}"),
            Self::Settings => "settings".into(),
            Self::Task { id, tab } => format!("task-{id}-{tab:?}").to_lowercase(),
            Self::Wiki { slug: None } => "wiki".into(),
            Self::Wiki { slug: Some(s) } => format!("wiki-{s}"),
        }
    }

    /// Which page view shows this route: a task's tabs share one view (its terminal stays put
    /// while the tab changes), so the frame keeps views by slot, and a page reads its tab from
    /// the navigator.
    #[must_use]
    pub fn slot(&self) -> String {
        match self {
            Self::Task { id, .. } => format!("task-{id}"),
            other => other.key(),
        }
    }

    /// What kind of page this is, for a problem report ("任务页 › 报告"): never a task's or a wiki
    /// page's title, since a report may leave the machine.
    #[must_use]
    pub fn kind(&self) -> String {
        match self {
            Self::Task { tab, .. } => {
                format!("{} › {}", t!("任务页", "Task page"), tab.label())
            }
            Self::Wiki { slug: Some(_) } => {
                format!("{} › {}", library::name(), t!("页面", "Page"))
            }
            Self::Reader { .. } => t!("文件", "File").to_owned(),
            // The fixed pages: their last crumb is their name.
            fixed => fixed
                .crumbs(&Data::default())
                .pop()
                .map_or_else(String::new, |c| c.0),
        }
    }

    /// The breadcrumb: Home first, then for a task its ancestors (by title, never by id: no ids on
    /// screen), then the page itself. Every entry but the last is a link.
    #[must_use]
    pub fn crumbs(&self, data: &Data) -> Vec<(String, Self)> {
        let mut out = vec![(t!("主页", "Home").to_owned(), Self::Home)];
        let fixed = |label: &str, out: &mut Vec<(String, Self)>| {
            out.push((label.to_owned(), self.clone()));
        };
        match self {
            Self::Home => {}
            Self::Archive => fixed(t!("归档", "Archive"), &mut out),
            Self::Artifacts => {
                out.push((library::name().to_owned(), Shelf::Knowledge.route()));
                fixed(Shelf::Outputs.label(), &mut out);
            }
            Self::Lessons => {
                out.push((library::name().to_owned(), Shelf::Knowledge.route()));
                fixed(Shelf::Lessons.label(), &mut out);
            }
            Self::Connectors => fixed(t!("连接器", "Connectors"), &mut out),
            Self::NeedsYou => fixed(t!("等你处理", "Needs you"), &mut out),
            Self::NewTask => fixed(t!("新任务", "New task"), &mut out),
            Self::Problems => fixed(t!("问题报告", "Problem reports"), &mut out),
            Self::Reader { path, .. } => {
                fixed(path.rsplit('/').next().unwrap_or(path), &mut out);
            }
            Self::Settings => fixed(t!("设置", "Settings"), &mut out),
            Self::Task { id, .. } => {
                let mut chain = Vec::new();
                let mut cur = data.node(id);
                // A cycle in bad data must not hang the frame.
                while let Some(n) = cur.filter(|_| chain.len() < 64) {
                    chain.push((n.title.clone(), Self::opening(data, &n.id)));
                    cur = n.parent_id.as_deref().and_then(|p| data.node(p));
                }
                if chain.is_empty() {
                    chain.push((t!("任务", "Task").to_owned(), Self::task(id.clone())));
                }
                chain.reverse();
                out.extend(chain);
                // The page itself is the last crumb, at the tab it is on.
                if let Some(last) = out.last_mut() {
                    last.1 = self.clone();
                }
            }
            Self::Wiki { slug } => {
                out.push((library::name().to_owned(), Shelf::Knowledge.route()));
                out.push((
                    Shelf::Knowledge.label().to_owned(),
                    Shelf::Knowledge.route(),
                ));
                // A link by id (task page, artifacts) has no title here: no ids on screen.
                if let Some(s) = slug {
                    // A slug can be a whole question: keep the bar to one short line.
                    let label = if s.starts_with("w_") {
                        t!("页面", "Page").to_owned()
                    } else if s.chars().count() > 24 {
                        format!("{}…", s.chars().take(24).collect::<String>())
                    } else {
                        s.clone()
                    };
                    out.push((label, self.clone()));
                }
            }
        }
        out
    }
}

/// Back/forward history; Home is always one step (⌘0) and does not clear it.
#[derive(Debug, Clone, Default)]
pub struct History {
    back: Vec<Route>,
    current: Route,
    forward: Vec<Route>,
}

impl History {
    const LIMIT: usize = 100;

    #[must_use]
    pub fn current(&self) -> &Route {
        &self.current
    }

    /// Returns false when `to` is where we already are.
    pub fn go(&mut self, to: Route) -> bool {
        if to == self.current {
            return false;
        }
        self.back.push(std::mem::replace(&mut self.current, to));
        if self.back.len() > Self::LIMIT {
            self.back.remove(0);
        }
        self.forward.clear();
        true
    }

    /// `to` in place of where we are: back leads to where we came from, not here again.
    pub fn replace(&mut self, to: Route) -> bool {
        let moved = to != self.current;
        self.current = to;
        moved
    }

    pub fn back(&mut self) -> bool {
        let Some(prev) = self.back.pop() else {
            return false;
        };
        self.forward
            .push(std::mem::replace(&mut self.current, prev));
        true
    }

    pub fn forward(&mut self) -> bool {
        let Some(next) = self.forward.pop() else {
            return false;
        };
        self.back.push(std::mem::replace(&mut self.current, next));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::model::Node;

    fn node(id: &str, parent: Option<&str>) -> Node {
        Node {
            id: id.into(),
            title: format!("T {id}"),
            parent_id: parent.map(Into::into),
            ..Node::default()
        }
    }

    #[test]
    fn task_crumbs_walk_up_by_title() {
        let data = Data {
            nodes: vec![node("a", None), node("b", Some("a")), node("c", Some("b"))],
            ..Data::default()
        };
        let r = Route::Task {
            id: "c".into(),
            tab: TaskTab::Plan,
        };
        let labels: Vec<_> = r.crumbs(&data).into_iter().map(|c| c.0).collect();
        assert_eq!(labels, ["主页", "T a", "T b", "T c"]);
        assert_eq!(r.crumbs(&data).last().map(|c| c.1.clone()), Some(r.clone()));
        // A main task opens on its tree, a part of it on its work.
        let tree = Route::Task {
            id: "a".into(),
            tab: TaskTab::Tree,
        };
        assert_eq!(r.crumbs(&data)[1].1, tree);
        assert_eq!(r.crumbs(&data)[2].1, Route::task("b"));
        let alone = Data {
            nodes: vec![node("a", None)],
            ..Data::default()
        };
        assert_eq!(Route::opening(&alone, "a"), Route::task("a"));
        // A finished one on its result, until it is taken up again.
        let mut done = data.clone();
        for n in &mut done.nodes {
            n.display_state = "done".into();
        }
        for id in ["a", "b"] {
            let result = Route::Task {
                id: id.into(),
                tab: TaskTab::Result,
            };
            assert_eq!(Route::opening(&done, id), result);
        }
        done.nodes[1].display_state = "running".into();
        assert_eq!(Route::opening(&done, "b"), Route::task("b"));
        // Unknown task (not loaded yet): no id on screen.
        let lost = Route::task("zzz").crumbs(&Data::default());
        assert_eq!(lost[1].0, "任务");
        assert_eq!(r.key(), "task-c-plan");
        assert_eq!(r.slot(), Route::task("c").slot());
    }

    #[test]
    fn the_report_and_the_eval_are_under_the_result() {
        for main in [true, false] {
            let bar: Vec<_> = TaskTab::shown(main).collect();
            assert!(bar.contains(&TaskTab::Result));
            assert!(!bar.contains(&TaskTab::Report) && !bar.contains(&TaskTab::Trial));
            // Every page lights a tab the bar has.
            assert!(
                TaskTab::ALL
                    .iter()
                    .all(|t| bar.contains(&t.on(main).in_bar()))
            );
        }
        assert_eq!(
            TaskTab::RESULTS.map(TaskTab::inner_label),
            ["产出", "报告", "评测"]
        );
    }

    #[test]
    fn a_page_kind_names_the_page_and_nothing_of_the_work() {
        let task = Route::Task {
            id: "t_secret".into(),
            tab: TaskTab::Report,
        };
        assert_eq!(task.kind(), "任务页 › 报告");
        let wiki = Route::Wiki {
            slug: Some("内部系统".into()),
        };
        assert_eq!(wiki.kind(), "资料 › 页面");
        let file = Route::Reader {
            path: "/work/秘密.md".into(),
            line: Some(3),
        };
        assert_eq!(file.kind(), "文件");
        assert_eq!(file.crumbs(&Data::default())[1].0, "秘密.md");
        assert_eq!(Route::Home.kind(), "主页");
        assert_eq!(Route::Settings.kind(), "设置");
    }

    #[test]
    fn the_library_shelves_sit_under_one_crumb() {
        let labels = |r: &Route| -> Vec<String> {
            r.crumbs(&Data::default())
                .into_iter()
                .map(|c| c.0)
                .collect()
        };
        assert_eq!(labels(&Route::Artifacts), ["主页", "资料", "成品"]);
        assert_eq!(labels(&Route::Lessons), ["主页", "资料", "经验"]);
        assert_eq!(
            labels(&Route::Wiki { slug: None }),
            ["主页", "资料", "知识"]
        );
        let page = Route::Wiki {
            slug: Some("缓存决定".into()),
        };
        assert_eq!(labels(&page), ["主页", "资料", "知识", "缓存决定"]);
        assert_eq!(
            Route::Artifacts.crumbs(&Data::default())[1].1,
            Route::Wiki { slug: None }
        );
    }

    #[test]
    fn history_goes_back_and_forward() {
        let mut h = History::default();
        assert!(!h.go(Route::Home));
        assert!(h.go(Route::task("a")));
        assert!(h.go(Route::Settings));
        assert!(h.back());
        assert_eq!(h.current(), &Route::task("a"));
        assert!(h.forward());
        assert_eq!(h.current(), &Route::Settings);
        assert!(!h.forward());
        assert!(h.replace(Route::Archive));
        h.back();
        assert_eq!(h.current(), &Route::task("a"));
        h.back();
        h.go(Route::Settings);
        assert!(!h.forward(), "a new step drops the forward list");
    }
}
