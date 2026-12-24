//! 资料 (Library): one sidebar entry for what work leaves behind, with three shelves. 知识 are the
//! wiki pages (what agents and people know, read again later); 成品 are what tasks made (PRs,
//! plans and reports, evidence); 经验 are what finished tasks taught. Luke 12/21: Wiki and 产出 side by side read as the same thing
//! twice. The data stays apart (`wiki.*`, `artifact.*`, `lesson.*`); only the way in is one.

#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod article;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod view;

use crate::app::routes::Route;
use crate::store::model::{Data, unix_seconds};
use crate::t;
use crate::views::captain::chat::stamp;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shelf {
    Knowledge,
    Outputs,
    Lessons,
}

impl Shelf {
    pub const ALL: [Self; 3] = [Self::Knowledge, Self::Outputs, Self::Lessons];

    /// The shelf a route is on, or `None` outside the library.
    #[must_use]
    pub fn of(route: &Route) -> Option<Self> {
        match route {
            Route::Wiki { .. } => Some(Self::Knowledge),
            Route::Artifacts => Some(Self::Outputs),
            Route::Lessons => Some(Self::Lessons),
            _ => None,
        }
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Knowledge => t!("知识", "Knowledge"),
            Self::Outputs => t!("成品", "Outputs"),
            Self::Lessons => t!("经验", "Lessons"),
        }
    }

    #[must_use]
    pub fn route(self) -> Route {
        match self {
            Self::Knowledge => Route::Wiki { slug: None },
            Self::Outputs => Route::Artifacts,
            Self::Lessons => Route::Lessons,
        }
    }

    /// Stable id for driver scripts and tests.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Knowledge => "library-knowledge",
            Self::Outputs => "library-outputs",
            Self::Lessons => "library-lessons",
        }
    }
}

/// The sidebar entry's and the first crumb's name.
#[must_use]
pub fn name() -> &'static str {
    t!("资料", "Library")
}

/// Who made it, in words: an agent goes by its task, since every one of them is "agent".
#[must_use]
pub fn author(who: &str, data: &Data) -> String {
    who.strip_prefix("run:")
        .and_then(|id| data.runs.get(id))
        .filter(|r| r.role != "captain")
        .and_then(|r| data.node(r.task_id.as_deref()?))
        .map_or_else(
            || crate::views::wiki::model::author_label(who).to_owned(),
            |n| n.title.clone(),
        )
}

/// When, as the chat writes it: the time today, else the day too.
#[must_use]
pub fn when(at: &str) -> String {
    let now = jiff::Timestamp::now().as_second();
    unix_seconds(at).map_or_else(String::new, |at| stamp(at, now))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_shelf_is_its_own_route_and_back() {
        for s in Shelf::ALL {
            assert_eq!(Shelf::of(&s.route()), Some(s));
        }
        let page = Route::Wiki {
            slug: Some("x".into()),
        };
        assert_eq!(Shelf::of(&page), Some(Shelf::Knowledge));
        assert_eq!(Shelf::of(&Route::Home), None);
    }

    #[test]
    fn an_agent_goes_by_its_task() {
        let mut d = Data::default();
        d.nodes.push(crate::store::model::Node {
            id: "t_1".into(),
            title: "写周报".into(),
            ..Default::default()
        });
        d.runs.insert(
            "r_1".into(),
            crate::store::model::Run {
                task_id: Some("t_1".into()),
                ..Default::default()
            },
        );
        assert_eq!(author("run:r_1", &d), "写周报");
        assert_eq!(author("run:r_gone", &d), "agent");
        assert_eq!(author("user", &d), "你");
    }
}
