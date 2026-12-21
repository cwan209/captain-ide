//! 资料 (Library): one sidebar entry for what work leaves behind, with two shelves. 知识 are the
//! wiki pages (what agents and people know, read again later); 成品 are what tasks made (PRs,
//! plans and reports, evidence). Luke 12/21: Wiki and 产出 side by side read as the same thing
//! twice. The data stays two (`wiki.*`, `artifact.*`); only the way in is one.

#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod view;

use crate::app::routes::Route;
use crate::t;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shelf {
    Knowledge,
    Outputs,
}

impl Shelf {
    pub const ALL: [Self; 2] = [Self::Knowledge, Self::Outputs];

    /// The shelf a route is on, or `None` outside the library.
    #[must_use]
    pub fn of(route: &Route) -> Option<Self> {
        match route {
            Route::Wiki { .. } => Some(Self::Knowledge),
            Route::Artifacts => Some(Self::Outputs),
            _ => None,
        }
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Knowledge => t!("知识", "Knowledge"),
            Self::Outputs => t!("成品", "Outputs"),
        }
    }

    #[must_use]
    pub fn route(self) -> Route {
        match self {
            Self::Knowledge => Route::Wiki { slug: None },
            Self::Outputs => Route::Artifacts,
        }
    }

    /// Stable id for driver scripts and tests.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Knowledge => "library-knowledge",
            Self::Outputs => "library-outputs",
        }
    }
}

/// The sidebar entry's and the first crumb's name.
#[must_use]
pub fn name() -> &'static str {
    t!("资料", "Library")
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
}
