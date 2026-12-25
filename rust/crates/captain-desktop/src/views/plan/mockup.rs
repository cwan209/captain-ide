//! How the pages of a plan will look (protocol 1.73): one HTML file with a page for each hash. What
//! the page needs to know of it, decided without GPUI; `mockup_view.rs` draws it.

use serde::{Deserialize, Serialize};

use super::data::PlanData;
use super::parts::Parts;

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Page {
    pub title: String,
    /// `#home`.
    pub at: String,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Mockup {
    /// Of the file; none where the leader said why there is no mockup.
    pub hash: Option<String>,
    pub pages: Vec<Page>,
    pub without: Option<String>,
}

/// Where on the mockup a comment was written.
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub struct Spot {
    pub page: String,
    /// The mockup that was looked at.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hash: Option<String>,
    /// A CSS path to the element; without one, the whole page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    /// The point in it, in thousandths of its size.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub x: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub y: Option<u32>,
    /// How wide the page was laid out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
}

/// An option of a decision that a page shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Look {
    pub decision: usize,
    pub side: usize,
}

/// The mockup that can be looked at.
#[must_use]
pub fn shown(d: &PlanData) -> Option<&Mockup> {
    let m = d.doc.as_ref()?.plan.as_ref()?.mockup.as_ref()?;
    (m.hash.is_some() && !m.pages.is_empty()).then_some(m)
}

/// The option that the page `at` shows. A page that every option of a decision shares decides
/// nothing.
#[must_use]
pub fn look(p: &Parts, at: &str) -> Option<Look> {
    p.decisions.iter().enumerate().find_map(|(decision, d)| {
        let sides = d.sides();
        let mut same = (sides.iter().enumerate()).filter(|(_, s)| s.page == Some(at));
        let (side, _) = same.next()?;
        (sides.len() > 1 && same.next().is_none()).then_some(Look { decision, side })
    })
}

/// What a page is called: its title, or its address where a newer mockup has it no more.
#[must_use]
pub fn title(d: &PlanData, at: &str) -> String {
    let page = shown(d).and_then(|m| m.pages.iter().find(|p| p.at == at));
    page.map_or_else(
        || at.trim_start_matches('#').to_owned(),
        |p| p.title.clone(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::plan::parts::{Alternative, Decision};

    #[test]
    fn a_page_shows_an_option_only_where_the_others_look_different() {
        let side = |page: &str| Alternative {
            choice: "B".into(),
            page: Some(page.into()),
            ..Alternative::default()
        };
        let mut p = Parts {
            decisions: vec![Decision {
                choice: "A".into(),
                page: Some("#a".into()),
                alternatives: vec![side("#b")],
                ..Decision::default()
            }],
            ..Parts::default()
        };
        let found = |p: &Parts, at| look(p, at).map(|l| (l.decision, l.side));
        assert_eq!(found(&p, "#a"), Some((0, 0)));
        assert_eq!(found(&p, "#b"), Some((0, 1)));
        assert_eq!(found(&p, "#times"), None);
        p.decisions[0].alternatives = vec![side("#a")];
        assert_eq!(found(&p, "#a"), None);
    }
}
