//! `captain.history` read page by page and joined. The newest hundred rows are most of them tool
//! calls, so on a busy day they held only the last few messages and nothing brought the older ones
//! (12/22). What tells one message from another, like who asked what an answer is to, may stand on
//! an older page, so everything reads the joined pages.

use std::rc::Rc;

use serde_json::{Value, json};

/// Rows of the newest page, read again with every news from Captain.
pub const NEWEST: usize = 100;
/// Rows of an older one.
pub const OLDER: usize = 200;
/// Messages to have before the person scrolls: more than a tall window shows.
const ENOUGH: usize = 40;
/// Messages to add each time they reach the oldest one.
const MORE: usize = 20;
/// The person is near the oldest message.
pub const NEAR: usize = 5;

#[derive(Debug)]
pub struct Pages {
    /// The rows read so far, oldest first, in the shape of one page.
    joined: Rc<Value>,
    /// Where the rows before them are, if there are any.
    older: Option<String>,
    /// How many messages the conversation should have, if it is that long.
    want: usize,
}

impl Default for Pages {
    fn default() -> Self {
        Self {
            joined: Rc::new(json!({"items": []})),
            older: None,
            want: ENOUGH,
        }
    }
}

fn cursor(page: &Value) -> Option<String> {
    page["nextCursor"].as_str().map(str::to_owned)
}

fn rows(page: &mut Value) -> Vec<Value> {
    match page["items"].take() {
        Value::Array(rows) => rows,
        _ => Vec::new(),
    }
}

impl Pages {
    #[must_use]
    pub fn joined(&self) -> Rc<Value> {
        Rc::clone(&self.joined)
    }

    /// The newest page, read again. It joins on where it begins among the rows known; one that
    /// does not touch them (the app slept through a page's worth) starts over.
    pub fn newest(&mut self, mut page: Value) {
        let older = cursor(&page);
        let new = rows(&mut page);
        let first = new.first().map(|r| &r["id"]);
        let known = self.joined["items"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        let at = known.iter().position(|r| Some(&r["id"]) == first);
        if let Some(at) = at.filter(|_| older.is_some()) {
            let items: Vec<Value> = known[..at].iter().cloned().chain(new).collect();
            self.joined = Rc::new(json!({ "items": items }));
        } else {
            self.joined = Rc::new(json!({ "items": new }));
            self.older = older;
        }
    }

    /// The page before `at`, unless the rows have started over since it was asked for.
    pub fn older(&mut self, at: &str, mut page: Value) {
        if self.older.as_deref() != Some(at) {
            return;
        }
        let next = cursor(&page);
        let mut items = rows(&mut page);
        // One that brings nothing would be asked for again and again.
        self.older = next.filter(|n| n != at && !items.is_empty());
        let known = self.joined["items"].as_array();
        items.extend(known.into_iter().flatten().cloned());
        self.joined = Rc::new(json!({ "items": items }));
    }

    /// The person is at the oldest of `messages`: there should be more.
    pub fn want_more(&mut self, messages: usize) {
        self.want = self.want.max(messages + MORE);
    }

    /// Where to read on, when there are more than these `messages` and they are wanted.
    #[must_use]
    pub fn next(&self, messages: usize) -> Option<String> {
        self.older.clone().filter(|_| messages < self.want)
    }

    #[must_use]
    pub fn has_older(&self) -> bool {
        self.older.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(ids: std::ops::Range<usize>, more: bool) -> Value {
        let cursor = more.then(|| format!("m_{}", ids.start));
        let items: Vec<_> = ids.map(|n| json!({"id": format!("m_{n}")})).collect();
        json!({"items": items, "nextCursor": cursor})
    }

    fn ids(p: &Pages) -> Vec<usize> {
        let joined = p.joined();
        let items = joined["items"].as_array().unwrap();
        let id = |r: &Value| r["id"].as_str().unwrap()[2..].parse().unwrap();
        items.iter().map(id).collect()
    }

    fn range(r: std::ops::Range<usize>) -> Vec<usize> {
        r.collect()
    }

    #[test]
    fn pages_join_without_a_gap_or_a_row_twice() {
        let mut p = Pages::default();
        p.newest(page(50..60, true));
        p.older("m_50", page(30..50, true));
        assert_eq!(ids(&p), range(30..60));
        // News: the newest page moved on by three.
        p.newest(page(53..63, true));
        assert_eq!(ids(&p), range(30..63));
        assert_eq!(p.next(0).as_deref(), Some("m_30"));
        // An answer to a read from before is not put in front again.
        p.older("m_50", page(30..50, true));
        assert_eq!(ids(&p), range(30..63));
        p.older("m_30", page(0..30, false));
        assert_eq!(ids(&p), range(0..63));
        assert!(!p.has_older());
        // Nothing in common with what is known.
        p.newest(page(80..90, true));
        assert_eq!(ids(&p), range(80..90));
        assert!(p.has_older());
    }

    #[test]
    fn older_rows_are_read_until_there_are_enough_messages() {
        let mut p = Pages::default();
        assert_eq!(p.next(0), None);
        p.newest(page(500..600, true));
        assert!(p.next(3).is_some());
        assert_eq!(p.next(ENOUGH), None);
        p.want_more(ENOUGH);
        assert!(p.next(ENOUGH).is_some());
        // A daemon that has nothing at its own cursor is not asked again.
        p.older("m_500", json!({"items": [], "nextCursor": "m_500"}));
        assert_eq!(p.next(0), None);
    }
}
