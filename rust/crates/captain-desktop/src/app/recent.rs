//! The tasks looked at, latest first, for ⌃Tab. As with a browser's tabs or the system's app
//! switcher, a press goes to the one before, more presses while ⌃ is held go further back, and
//! letting go makes the task on screen the latest. Platform-free, so Linux CI tests it.

use super::routes::Route;
use crate::store::model::Data;

/// Far more than anyone tabs through.
const KEEP: usize = 50;

#[derive(Debug, Default)]
pub struct Recent {
    /// Task routes, each with the tab it was left at.
    seen: Vec<Route>,
    /// Where a walk with ⌃ held is in `seen`. The order stays until it ends.
    walk: Option<usize>,
}

impl Recent {
    /// The page moved to `route`.
    pub fn saw(&mut self, route: &Route) {
        let Some(id) = task(route) else { return };
        if let Some(at) = self.walk.and_then(|i| self.seen.get_mut(i))
            && task(at) == Some(id)
        {
            *at = route.clone();
            return;
        }
        self.settle();
        self.seen.retain(|r| task(r) != Some(id));
        self.seen.insert(0, route.clone());
        self.seen.truncate(KEEP);
    }

    /// Where ⌃Tab goes (⌃⇧Tab with `back`) from `now`, round and round. From a page that is no
    /// task's, first to the task looked at last. Tasks that are gone are passed over.
    pub fn step(&mut self, d: &Data, now: &Route, back: bool) -> Option<Route> {
        if self.walk.is_none() {
            self.seen.retain(|r| task(r).is_some_and(|id| there(d, id)));
        }
        let last = self.seen.len().checked_sub(1)?;
        let here = task(now).and_then(|id| self.seen.iter().position(|r| task(r) == Some(id)));
        let to = match (here, back) {
            (None, _) => 0,
            (Some(0), true) => last,
            (Some(i), true) => i - 1,
            (Some(i), false) if i == last => 0,
            (Some(i), false) => i + 1,
        };
        self.walk = Some(to);
        self.seen.get(to).filter(|r| *r != now).cloned()
    }

    #[must_use]
    pub fn walking(&self) -> bool {
        self.walk.is_some()
    }

    /// ⌃ was let go: the task on screen is now the latest.
    pub fn settle(&mut self) {
        if let Some(i) = self.walk.take().filter(|i| *i < self.seen.len()) {
            let on = self.seen.remove(i);
            self.seen.insert(0, on);
        }
    }
}

fn task(route: &Route) -> Option<&str> {
    match route {
        Route::Task { id, .. } => Some(id),
        _ => None,
    }
}

fn there(d: &Data, id: &str) -> bool {
    d.node(id).is_some_and(|n| n.archived_at.is_none())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::routes::TaskTab;
    use crate::store::model::Node;

    fn data(ids: &[&str]) -> Data {
        let node = |id: &&str| Node {
            id: (*id).into(),
            ..Node::default()
        };
        Data {
            nodes: ids.iter().map(node).collect(),
            ..Data::default()
        }
    }

    /// Presses, going where each says.
    fn press(r: &mut Recent, d: &Data, now: &mut Route, back: bool) -> String {
        if let Some(to) = r.step(d, now, back) {
            r.saw(&to);
            *now = to;
        }
        task(now).unwrap_or("-").to_owned()
    }

    #[test]
    fn one_press_goes_back_and_forth_and_holding_goes_further() {
        let d = data(&["a", "b", "c"]);
        let mut r = Recent::default();
        for id in ["a", "b", "c"] {
            r.saw(&Route::task(id));
        }
        let mut now = Route::task("c");
        assert_eq!(press(&mut r, &d, &mut now, false), "b");
        r.settle();
        assert_eq!(press(&mut r, &d, &mut now, false), "c");
        r.settle();
        // Held: b, then a, one back to b, and that is where it is let go.
        assert_eq!(press(&mut r, &d, &mut now, false), "b");
        assert_eq!(press(&mut r, &d, &mut now, false), "a");
        assert_eq!(press(&mut r, &d, &mut now, true), "b");
        r.settle();
        assert_eq!(press(&mut r, &d, &mut now, false), "c");
    }

    #[test]
    fn from_another_page_it_returns_to_the_last_task_at_its_tab() {
        let d = data(&["a", "b"]);
        let mut r = Recent::default();
        r.saw(&Route::task("a"));
        let plan = Route::Task {
            id: "b".into(),
            tab: TaskTab::Plan,
        };
        r.saw(&plan);
        r.saw(&Route::Settings);
        assert_eq!(r.step(&d, &Route::Settings, false), Some(plan));
    }

    #[test]
    fn a_task_that_is_gone_is_passed_over() {
        let mut r = Recent::default();
        assert_eq!(r.step(&data(&["a"]), &Route::Home, false), None);
        for id in ["a", "b", "c"] {
            r.saw(&Route::task(id));
        }
        let d = data(&["a", "c"]);
        let to = r.step(&d, &Route::task("c"), false);
        assert_eq!(to, Some(Route::task("a")));
        // The only task left: nowhere to go.
        let mut r = Recent::default();
        r.saw(&Route::task("a"));
        assert_eq!(r.step(&d, &Route::task("a"), false), None);
    }
}
