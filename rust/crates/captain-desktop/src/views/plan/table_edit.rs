//! Sends what an edit of the task table asks for.

use std::rc::Rc;

use captain_client::CallOptions;
use gpui_kit::{AsyncApp, AsyncWindowContext, Context, Entity, Window};
use serde_json::{Value, json};

use super::actions::{Action, action, refusal};
use super::comments::Draft;
use super::page::PlanPage;
use super::table::ops::Edit;
use super::table::{TableEvent, Typed};
use crate::store::Store;
use crate::views::sidebar::menu::{self, Say};
use crate::views::task::menu::Item;
use crate::{t, tf};

impl PlanPage {
    /// What the task table asks of the page.
    pub(super) fn on_table(
        &mut self,
        ev: &TableEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ev {
            TableEvent::Edit(e) => {
                // The last edit's notice must not stand for this one while it runs.
                self.notice = None;
                self.run_edit(e.clone(), None, window, cx);
            }
            TableEvent::Typed(e, typed) => {
                self.notice = None;
                self.run_edit(e.clone(), Some(typed.clone()), window, cx);
            }
            TableEvent::Notice(text, bad) => self.say((text.clone(), *bad), cx),
            TableEvent::Comment(id) => self.start(Draft::Node(id.clone()), window, cx),
            TableEvent::Words(id, r, at) => self.open_words(id, r, *at, window, cx),
            TableEvent::Talk(id, at) => self.open_talk(id, *at, window, cx),
            TableEvent::Form(id) => self.open_form(id, window, cx),
            TableEvent::BreakDown(id) => self.break_down(id, cx),
            TableEvent::Link(url) => self.follow_link(url, cx),
            TableEvent::Left => window.focus(&self.focus, cx),
        }
    }

    /// The sidebar's edit form for `id`: the table has no room for a brief, and a task added by its
    /// title could not be approved without one (12/23).
    pub(super) fn open_form(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let page = cx.entity().downgrade();
        let say: Say = Rc::new(move |text, bad, cx| {
            let _ = page.update(cx, |p, cx| p.say((text, bad), cx));
        });
        let store = self.store.clone();
        menu::pick(&say, &store, id, Item::Edit, window, cx);
    }

    /// Sends a task table edit's calls one after another, stopping at the first refusal. A split
    /// refused after its new task was made takes that task away again: left there, both tasks had
    /// the same done-when lines (P10, 12/22).
    /// Words typed for an edit that was refused go back where they were typed (12/22).
    pub(super) fn run_edit(
        &mut self,
        e: Edit,
        typed: Option<Typed>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(m) = e.merges {
            return self.run_merge(m, cx);
        }
        let store = self.store.clone();
        // Before the first step: that may only be a wait, and the task goes in the last one.
        let archived = e.archives().map(str::to_owned);
        if let Some(id) = &archived {
            store.update(cx, |s, cx| s.archiving(id, cx));
        }
        cx.spawn_in(window, async move |this, cx| {
            let mut steps = e.steps.clone();
            let mut outcome = None;
            // The task a split made, until the task it was split from has given up its lines.
            let mut made: Option<String> = None;
            let mut waits_missed: Option<String> = None;
            let mut i = 0;
            while let Some(a) = steps.get(i).cloned() {
                match send(&store, &a, cx).await {
                    Ok(v) if a.call.method == "task.create" => {
                        // The new task's id, once it exists, carries the waits it takes over.
                        let parent = a.call.params["parentId"].as_str().map(str::to_owned);
                        let _ = this.update(cx, |p, _| p.split = parent);
                        if let Some(id) = v["task"]["id"].as_str() {
                            steps.extend(e.wires.calls(id));
                            made = Some(id.to_owned());
                        }
                    }
                    Ok(_) => {}
                    // Everything else is in place: one wait refused must not keep the others out.
                    Err(why) if i >= e.steps.len() => waits_missed = Some(why),
                    Err(why) if i == 0 => {
                        outcome = Some((why, true));
                        break;
                    }
                    Err(why) => {
                        let undone = match &made {
                            Some(id) => send(&store, &undo(id), cx).await.is_ok(),
                            None => false,
                        };
                        // Only a split leaves something half made; a delete stops before its last step.
                        let said = if made.is_some() {
                            stopped(&why, undone)
                        } else {
                            why
                        };
                        outcome = Some((said, true));
                        break;
                    }
                }
                i += 1;
            }
            if let (None, Some(why)) = (&outcome, waits_missed) {
                outcome = Some((
                    tf!(
                        "已拆成两个任务，但有等待关系没接到新任务上：{why}",
                        "Split into two tasks, but the new one did not get all the waits: {why}"
                    ),
                    true,
                ));
            }
            if let Some(id) = &archived {
                settle(&store, id, outcome.is_none(), cx);
            }
            let ok = e.steps.last().map(|a| a.ok.clone()).unwrap_or_default();
            let _ = this.update_in(cx, |p, window, cx| {
                if let (Some((why, _)), Some(typed), 0) = (&mut outcome, typed, i) {
                    let text = typed.text.clone();
                    if !p.table.update(cx, |t, cx| t.put_back(typed, window, cx)) {
                        why.push_str(&tf!("（没存下的：{text}）", " (not saved: {text})"));
                    }
                }
                let said = outcome.unwrap_or((ok, false));
                if said.1 {
                    p.data.archiving.clear();
                }
                p.say(said, cx);
                p.reread(cx);
            });
        })
        .detach();
    }
}

/// The archiving of `id` is over: a refused or half done one leaves the task what it was.
pub(super) fn settle(store: &Entity<Store>, id: &str, archived: bool, cx: &mut AsyncApp) {
    store.update(cx, |s, cx| {
        if archived {
            s.archived(id, cx);
        } else {
            s.archive_failed(id, cx);
        }
    });
}

/// One call; a refusal in words.
async fn send(
    store: &Entity<Store>,
    a: &Action,
    cx: &mut AsyncWindowContext,
) -> Result<Value, String> {
    let opts = CallOptions {
        confirmed: a.call.confirmed,
        ..CallOptions::default()
    };
    let reply = cx
        .update(|_, cx| {
            store
                .read(cx)
                .call(a.call.method, &a.call.params, &opts, cx)
        })
        .map_err(|e| e.to_string())?;
    reply.await.map_err(|e| refusal(a, &e))
}

/// Takes the task a split just made away again.
fn undo(id: &str) -> Action {
    let mut a = action(
        t!("撤掉新任务", "Remove the new task"),
        "",
        "task.delete",
        json!({"id": id}),
    );
    a.call.confirmed = true;
    a
}

fn stopped(why: &str, undone: bool) -> String {
    if undone {
        tf!(
            "没有拆：{why}。两边都和原来一样",
            "Not split: {why}. Everything is as it was"
        )
    } else {
        tf!(
            "拆到一半停了：{why}。新任务已经建好，和原任务有重复的验收条，请删掉一边",
            "The split stopped halfway: {why}. The new task exists and repeats done-when lines of the old one; remove them from one of the two"
        )
    }
}
