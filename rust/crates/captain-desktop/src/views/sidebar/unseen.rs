//! Main tasks that finished since the person last looked: the sidebar marks them "刚完成" (a neutral
//! mark: green is for success itself, and the row's shape already says done) until they are opened.

use std::collections::HashSet;

use crate::store::model::Data;

#[derive(Debug, Default, Clone)]
pub struct Unseen {
    seeded: bool,
    done: HashSet<String>,
    news: HashSet<String>,
}

impl Unseen {
    /// Takes in a new snapshot. The first loaded one only takes stock: what was done before the app
    /// opened is not news. Returns the finished trees that are at work again.
    pub fn update(&mut self, d: &Data) -> Vec<String> {
        let mut again = Vec::new();
        if !d.loaded {
            return again;
        }
        for n in d.top_level() {
            if n.display_state == "done" {
                if self.done.insert(n.id.clone()) && self.seeded {
                    self.news.insert(n.id.clone());
                }
            } else if self.done.remove(&n.id) {
                self.news.remove(&n.id);
                if d.children(&n.id).next().is_some() {
                    again.push(n.id.clone());
                }
            }
        }
        self.seeded = true;
        again
    }

    /// The person opened or selected it.
    pub fn seen(&mut self, id: &str) {
        self.news.remove(id);
    }

    #[must_use]
    pub fn is_new(&self, id: &str) -> bool {
        self.news.contains(id)
    }
}
