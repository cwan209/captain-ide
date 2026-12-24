//! What is worth a system notification: a new "needs you" ask, a main task that finished or
//! failed; when one is settled, and where a click on it goes. Decided from store snapshots, so it
//! is platform-free and testable; the poster (`app::notify`) only acts on what this returns.

use std::collections::HashSet;

use super::routes::{Route, TaskTab};
use crate::store::model::{Ask, Data};
use crate::store::picks;
use crate::views::asks::card::card;
use crate::{t, tf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    /// Same tag replaces the earlier notification (`ask-<id>`, `task-<id>`). A click on it brings
    /// only this back ([`target`]).
    pub tag: String,
    pub title: String,
    pub body: String,
}

const ASK: &str = "ask-";
/// Several cards that came while the app was closed.
const ASKS: &str = "asks";
const TASK: &str = "task-";

/// Notes for what changed from `before` to `after`. Nothing for the first load (the person did
/// not miss those while the app was closed: the needs-you count shows them).
#[must_use]
pub fn changes(before: &Data, after: &Data) -> Vec<Note> {
    if !before.loaded || !after.loaded {
        return Vec::new();
    }
    let mut out = Vec::new();
    // All of them: one a failed check's card told already is no news once that card is answered.
    // But a plan opens its review while it is still being checked: the news is that it is ready.
    let known: HashSet<&str> = before
        .all_asks()
        .filter(|a| !before.plan_not_ready(a))
        .map(|a| a.id.as_str())
        .collect();
    for ask in after.asks().filter(|a| !known.contains(a.id.as_str())) {
        out.push(about(after, ask));
    }
    for n in after.top_level() {
        let was = before.node(&n.id).map(|b| b.display_state.as_str());
        let word = match n.display_state.as_str() {
            "done" => t!("完成", "Done"),
            "failed" => t!("失败", "Failed"),
            _ => continue,
        };
        if was.is_some_and(|w| w != n.display_state) {
            out.push(Note {
                tag: format!("{TASK}{}", n.id),
                title: tf!("{word}：{}", "{word}: {}", n.title),
                body: String::new(),
            });
        }
    }
    out
}

fn about(d: &Data, ask: &Ask) -> Note {
    let task = ask.task_id.as_deref().and_then(|t| d.node(t));
    Note {
        tag: format!("{ASK}{}", ask.id),
        title: task.map_or_else(
            || t!("等你处理", "Needs you").to_owned(),
            |n| match ask.kind.as_str() {
                // Also each time its writer is done changing it: "needs you" did not say that the
                // new plan is there (Luke 12/24).
                "plan_review" => tf!("计划好了，等你看：{}", "Plan ready to review: {}", n.title),
                _ => tf!("等你处理：{}", "Needs you: {}", n.title),
            },
        ),
        body: if ask.kind == picks::KIND {
            t!("评测跑完了，等你选", "Eval done, waits for your pick").to_owned()
        } else {
            words(d, ask)
        },
    }
}

/// One note for those of `ids` that have a card now, and which they are. Several cards share a
/// note, and a click on it leads to the page of everything that waits.
#[must_use]
pub fn waiting(d: &Data, ids: &[String]) -> Option<(Note, Vec<String>)> {
    let cards: Vec<&Ask> = d.asks().filter(|a| ids.contains(&a.id)).collect();
    let covered = cards.iter().map(|a| a.id.clone()).collect();
    let note = match cards.as_slice() {
        [] => return None,
        [one] => about(d, one),
        more => {
            let said: Vec<String> = more.iter().take(2).map(|a| words(d, a)).collect();
            Note {
                tag: ASKS.to_owned(),
                title: tf!("{} 件事等你处理", "{} things need you", more.len()),
                body: said.join("\n"),
            }
        }
    };
    Some((note, covered))
}

/// The tags [`waiting`] may have used for what still waits.
#[must_use]
pub fn told_while_closed(d: &Data) -> Vec<String> {
    let each = d.all_asks().map(|a| format!("{ASK}{}", a.id));
    std::iter::once(ASKS.to_owned()).chain(each).collect()
}

/// The card's own words. The ask's text is often the daemon's English for agents, which names runs
/// by their ids (exploratory test 12/23).
fn words(d: &Data, ask: &Ask) -> String {
    let card = card(d, ask);
    let mut line = first_line(&card.body.join("\n"));
    if line.is_empty() {
        line = first_line(&card.command);
    }
    if line.is_empty() {
        return card.label.to_owned();
    }
    tf!("{}：{line}", "{}: {line}", card.label)
}

/// The tags of notifications whose ask is settled: they would wait in Notification Center for
/// nothing.
#[must_use]
pub fn settled(before: &Data, after: &Data) -> Vec<String> {
    if !after.loaded {
        return Vec::new();
    }
    let open: HashSet<&str> = after.all_asks().map(|a| a.id.as_str()).collect();
    before
        .all_asks()
        .filter(|a| !open.contains(a.id.as_str()))
        .map(|a| format!("{ASK}{}", a.id))
        .collect()
}

/// Where a click on the notification `tag` goes, as things are now. An ask that is settled or
/// belongs to no task: the page of everything that waits.
#[must_use]
pub fn target(tag: &str, d: &Data) -> Route {
    let page = |id: &str, tab| {
        let id = d.node(id)?.id.clone();
        Some(Route::Task { id, tab })
    };
    if let Some(id) = tag.strip_prefix(TASK) {
        return page(id, TaskTab::Result).unwrap_or_default();
    }
    let id = tag.strip_prefix(ASK).unwrap_or(tag);
    d.all_asks()
        .find(|a| a.id == id)
        .and_then(|a| {
            let tab = match a.kind.as_str() {
                "plan_review" => TaskTab::Plan,
                picks::KIND => TaskTab::Trial,
                _ => TaskTab::Work,
            };
            page(a.task_id.as_deref()?, tab)
        })
        .unwrap_or(Route::NeedsYou)
}

fn first_line(s: &str) -> String {
    let line = s
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    let mut out: String = line.chars().take(140).collect();
    if line.chars().count() > 140 {
        out.push('…');
    }
    out
}

/// The Dock badge text: the needs-you count, nothing at zero.
#[must_use]
pub fn badge(data: &Data) -> Option<String> {
    let n = data.asks().count();
    (n > 0).then(|| n.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::model::{Ask, Node, Run};

    fn data(asks: &[&str], root_state: &str) -> Data {
        Data {
            nodes: vec![Node {
                id: "t".into(),
                title: "登录".into(),
                display_state: root_state.into(),
                ..Node::default()
            }],
            loose_asks: asks
                .iter()
                .map(|id| Ask {
                    id: (*id).into(),
                    task_id: Some("t".into()),
                    body: "\n允许运行 cargo test？\n详情".into(),
                    ..Ask::default()
                })
                .collect(),
            loaded: true,
            ..Data::default()
        }
    }

    #[test]
    fn new_asks_and_finished_main_tasks_notify_once() {
        let a = data(&["a1"], "running");
        let b = data(&["a1", "a2"], "done");
        let notes = changes(&a, &b);
        assert_eq!(notes.len(), 2);
        assert_eq!(notes[0].title, "等你处理：登录");
        assert!(
            notes[0].body.ends_with("：允许运行 cargo test？"),
            "{notes:?}"
        );
        assert_eq!(notes[0].tag, "ask-a2");
        assert_eq!(notes[1].title, "完成：登录");
        assert!(changes(&b, &b).is_empty());
        assert!(changes(&Data::default(), &b).is_empty(), "first load");
        assert_eq!(badge(&b).as_deref(), Some("2"));
        assert_eq!(badge(&data(&[], "done")), None);
    }

    #[test]
    fn a_card_of_the_daemons_own_reads_as_on_screen() {
        let a = data(&[], "running");
        let mut b = data(&["a1"], "running");
        b.loose_asks[0].kind = "question".into();
        b.loose_asks[0].body = "A message could not be delivered safely yet (the agent's terminal \
            has a question): 先看这个"
            .into();
        let said = changes(&a, &b).remove(0).body;
        assert!(said.starts_with("消息没送到："), "{said}");
        assert!(!said.contains("delivered"), "{said}");
    }

    #[test]
    fn a_plan_review_is_told_once_the_plan_is_ready() {
        let a = data(&[], "draft");
        let mut checking = data(&["a1"], "draft");
        checking.loose_asks[0].kind = "plan_review".into();
        let ready = checking.clone();
        let check = Run {
            task_id: Some("t".into()),
            purpose: Some("plan_check".into()),
            ..Run::default()
        };
        checking.runs.insert("r".into(), check);
        assert!(changes(&a, &checking).is_empty());
        assert_eq!(changes(&checking, &ready).len(), 1);
        assert!(changes(&ready, &ready).is_empty());
    }

    #[test]
    fn cards_of_the_time_the_app_was_closed_share_a_note() {
        let mut d = data(&["a1", "a2", "a3"], "running");
        let ids = |ids: &[&str]| ids.iter().map(|i| (*i).to_owned()).collect::<Vec<_>>();
        let (one, covered) = waiting(&d, &ids(&["a2", "gone"])).unwrap();
        assert_eq!((one.tag.as_str(), covered), ("ask-a2", ids(&["a2"])));
        assert_eq!(one.title, "等你处理：登录");
        let (all, covered) = waiting(&d, &ids(&["a1", "a2", "a3"])).unwrap();
        assert_eq!(all.title, "3 件事等你处理");
        assert_eq!(all.body.lines().count(), 2, "{all:?}");
        assert_eq!(covered.len(), 3);
        assert_eq!(target(&all.tag, &d), Route::NeedsYou);
        assert_eq!(told_while_closed(&d).len(), 4);
        d.loose_asks.clear();
        assert_eq!(waiting(&d, &ids(&["a1"])), None);
    }

    #[test]
    fn a_click_goes_to_what_the_notification_is_about() {
        let mut d = data(&["a1", "a2", "a3"], "done");
        d.loose_asks[1].kind = "plan_review".into();
        d.loose_asks[2].task_id = None;
        let to = |tab| Route::Task {
            id: "t".into(),
            tab,
        };
        assert_eq!(target("ask-a1", &d), to(TaskTab::Work));
        assert_eq!(target("ask-a2", &d), to(TaskTab::Plan));
        assert_eq!(target("ask-a3", &d), Route::NeedsYou);
        assert_eq!(target("ask-gone", &d), Route::NeedsYou);
        assert_eq!(target("task-t", &d), to(TaskTab::Result));
        assert_eq!(target("task-gone", &d), Route::Home);
    }

    #[test]
    fn a_settled_ask_takes_its_notification_back() {
        let (a, b) = (data(&["a1", "a2"], "running"), data(&["a2"], "running"));
        assert_eq!(settled(&a, &b), ["ask-a1"]);
        assert!(settled(&a, &Data::default()).is_empty(), "only cut off");
    }
}
