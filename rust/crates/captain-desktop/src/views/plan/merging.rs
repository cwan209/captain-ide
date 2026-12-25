//! Sends a merge from the task table. Unlike other edits its last step destroys something, so it
//! reads the tree again before the first step and before the last (`table/merge.rs` decides).

use captain_client::CallOptions;
use gpui_kit::{AsyncApp, Context, Entity};
use serde_json::Value;

use super::actions::{Action, refusal};
use super::data::PlanData;
use super::fetch::{Part, apply, reads};
use super::page::PlanPage;
use super::table::merge::Merge;
use super::table_edit::settle;
use crate::store::Store;

impl PlanPage {
    pub(super) fn run_merge(&mut self, m: Merge, cx: &mut Context<Self>) {
        let (store, root) = (self.store.clone(), self.data.root_id.clone());
        // Before the tree is read again. A draft is deleted, not archived.
        if self.data.node(&m.gone).is_some_and(|n| n.phase != "draft") {
            store.update(cx, |s, cx| s.archiving_alone(&m.gone, cx));
        }
        cx.spawn(async move |this, cx| {
            let said = match send(&store, &root, &m, cx).await {
                Ok(ok) => (ok, false),
                Err(why) => (why, true),
            };
            settle(&store, &m.gone, !said.1, cx);
            let _ = this.update(cx, |p, cx| {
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

/// Every step of the merge; the notice when it is done, or why it stopped.
async fn send(
    store: &Entity<Store>,
    root: &str,
    m: &Merge,
    cx: &mut AsyncApp,
) -> Result<String, String> {
    let then = read_tree(store, root, cx).await?;
    let edit = m.plan(&then)?;
    // Approved since the page read it.
    if let Some(id) = edit.archives() {
        store.update(cx, |s, cx| s.archiving_alone(id, cx));
    }
    let steps = edit.steps;
    let last = steps.len().saturating_sub(1);
    let mut ok = String::new();
    for (i, a) in steps.iter().enumerate() {
        let stopped = |why: String| m.stopped(&then, i, &why);
        if i == last {
            let now = read_tree(store, root, cx).await.map_err(stopped)?;
            m.may_delete(&then, &now).map_err(stopped)?;
        }
        call(store, a, cx).await.map_err(stopped)?;
        ok.clone_from(&a.ok);
    }
    Ok(ok)
}

async fn call(store: &Entity<Store>, a: &Action, cx: &mut AsyncApp) -> Result<Value, String> {
    let opts = CallOptions {
        confirmed: a.call.confirmed,
        ..CallOptions::default()
    };
    let reply = cx.update(|cx| {
        store
            .read(cx)
            .call(a.call.method, &a.call.params, &opts, cx)
    });
    reply.await.map_err(|e| refusal(a, &e))
}

/// The tree as the daemon has it now: the page's own copy may be a moment behind.
async fn read_tree(
    store: &Entity<Store>,
    root: &str,
    cx: &mut AsyncApp,
) -> Result<PlanData, String> {
    let mut d = PlanData {
        root_id: root.to_owned(),
        ..PlanData::default()
    };
    for (part, method, params) in reads(root) {
        if part != Part::Tree {
            continue;
        }
        let reply = cx.update(|cx| {
            store
                .read(cx)
                .call(method, &params, &CallOptions::default(), cx)
        });
        apply(&mut d, part, reply.await);
    }
    d.error.take().map_or(Ok(d), Err)
}
